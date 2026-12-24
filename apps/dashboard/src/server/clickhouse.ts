import { AsyncLocalStorage } from "node:async_hooks";
import { serverEnv } from "./env";
import { paramSearch } from "./query-params";
import { readCappedText } from "./capped-body";
import { createSlots } from "./query-slots";

const FRESH_MS = 5 * 60_000;
const KEEP_MS = 6 * 60 * 60_000;
const MAX_IN_FLIGHT = 2;
const MAX_ADMIN_IN_FLIGHT = 1;
const MAX_ADMIN_QUEUED = 8;
const ADMIN_SCOPE_TIMEOUT_MS = 120_000;
const MAX_ADMIN_RESULT_BYTES = 8 * 1024 * 1024;
const MAX_CACHE_ENTRIES = 400;
const MAX_CACHE_BYTES = 96 * 1024 * 1024;
const MAX_RECENT_QUERIES = 60;
const SETTINGS = {
  max_execution_time: "15",
  cancel_http_readonly_queries_on_client_close: "1",
  max_memory_usage: "500000000",
  do_not_merge_across_partitions_select_final: "1",
  output_format_json_quote_64bit_integers: "0",
  session_timezone: "UTC",
};

type Rows = unknown[][];

export type CachePolicy = { freshMs: number; keepMs: number };

const DEFAULT_POLICY: CachePolicy = { freshMs: FRESH_MS, keepMs: KEEP_MS };

type Entry = { at: number; rows: Rows; bytes: number; policy: CachePolicy };

export type QueryParams = Record<string, string | number>;

export type QueryColumn = { name: string; type: string };

export type QueryMetaResult = {
  columns: QueryColumn[];
  rows: Rows;
  rowCount: number;
  rowsBeforeLimit: number | null;
  elapsedMs: number;
  serverMs: number;
  rowsRead: number;
  bytesRead: number;
};

export type QueryTelemetryRecord = {
  at: number;
  label: string;
  totalMs: number;
  serverMs: number;
  rowsRead: number;
  bytesRead: number;
  rowsReturned: number;
  cached: boolean;
  source: "dashboard" | "mcp" | "workbench";
};

type Job = {
  key: string;
  sql: string;
  params: QueryParams;
  policy: CachePolicy;
  label: string;
  waiters: number;
  controller: AbortController;
  started: boolean;
  promise: Promise<Rows>;
  resolve: (rows: Rows) => void;
  reject: (error: unknown) => void;
};

const cache = new Map<string, Entry>();
let cacheBytes = 0;
let cacheHits = 0;
let cacheMisses = 0;
const inFlight = new Map<string, Job>();
const queue: Job[] = [];
const recentLog: QueryTelemetryRecord[] = [];
type AdminLaneContext = {
  slots: ReturnType<typeof createSlots>;
  signal: AbortSignal;
  pending: Set<Promise<unknown>>;
};

let running = 0;
const adminSlots = createSlots(MAX_ADMIN_IN_FLIGHT, MAX_ADMIN_QUEUED, "Too many admin queries are waiting on ClickHouse; try again in a moment.");
const adminLane = new AsyncLocalStorage<AdminLaneContext>();

function safeAdminLabel(sql: string, source: "mcp" | "workbench", explicit?: string): string {
  if (explicit) return explicit;
  const verb = /^\s*([A-Za-z]+)/.exec(sql)?.[1]?.toUpperCase() ?? "SQL";
  return `${source}:${verb}`;
}

function recordTelemetry(entry: QueryTelemetryRecord) {
  recentLog.unshift(entry);
  if (recentLog.length > MAX_RECENT_QUERIES) recentLog.length = MAX_RECENT_QUERIES;
}

export function recentQueryStats() {
  return {
    cacheEntries: cache.size,
    cacheBytes,
    cacheHits,
    cacheMisses,
    inFlight: running,
    queued: queue.length,
    adminInFlight: adminSlots.running(),
    adminQueued: adminSlots.waiting(),
    recent: [...recentLog],
  };
}

function safeHost(url: string): string | null {
  try {
    return new URL(url).host;
  } catch {
    return null;
  }
}

export function clickhouseConnectionInfo() {
  const host = serverEnv("CLICKHOUSE_HOST");
  const url = serverEnv("CLICKHOUSE_URL");
  const mode: "url" | "internal" | "unconfigured" = url ? "url" : host ? "internal" : "unconfigured";
  return {
    configured: Boolean(url || host) && Boolean(serverEnv("CLICKHOUSE_USER") && serverEnv("CLICKHOUSE_PASSWORD")),
    mode,
    target: url ? safeHost(url) : host ? `${host}:8123` : null,
    user: serverEnv("CLICKHOUSE_USER") ?? null,
  };
}

function endpoint(params: QueryParams, extraSettings?: Record<string, string>) {
  const base = serverEnv("CLICKHOUSE_URL") ?? (serverEnv("CLICKHOUSE_HOST") ? `http://${serverEnv("CLICKHOUSE_HOST")}:8123/` : null);
  if (!base) throw new Error("ClickHouse is not configured: set CLICKHOUSE_URL or CLICKHOUSE_HOST");
  const url = new URL(base);
  url.username = "";
  url.password = "";
  for (const [key, value] of Object.entries({ ...SETTINGS, ...extraSettings })) url.searchParams.set(key, value);
  for (const [name, value] of paramSearch(params)) url.searchParams.set(name, value);
  return url;
}

async function executeRaw(
  sql: string,
  params: QueryParams,
  signal: AbortSignal | undefined,
  opts: { timeoutMs?: number; settings?: Record<string, string>; source: "dashboard" | "mcp" | "workbench"; maxResponseBytes?: number; label?: string },
): Promise<QueryMetaResult> {
  const user = serverEnv("CLICKHOUSE_USER");
  const password = serverEnv("CLICKHOUSE_PASSWORD");
  if (!user || !password) throw new Error("ClickHouse credentials are not configured");
  const timeoutMs = opts.timeoutMs ?? 20_000;
  const timeout = AbortSignal.timeout(timeoutMs);
  const combined = signal ? AbortSignal.any([signal, timeout]) : timeout;
  const started = performance.now();
  const res = await fetch(endpoint(params, opts.settings), {
    method: "POST",
    headers: { "X-ClickHouse-User": user, "X-ClickHouse-Key": password, "Content-Type": "text/plain" },
    body: `${sql}\nFORMAT JSONCompact`,
    signal: combined,
  });
  if (!res.ok) {
    let text = "";
    try {
      text = await readCappedText(res.body, 64 * 1024, "ClickHouse error body too large");
    } catch {
      text = `HTTP ${res.status} error response exceeded 64 KB`;
    }
    if (/^\s*</.test(text)) throw new Error(`ClickHouse is unavailable right now (HTTP ${res.status}).`);
    const code = /Code: (\d+)/.exec(text)?.[1];
    if (code === "159") throw new Error("ClickHouse took longer than the execution limit on this query, so it was stopped.");
    throw new Error(`ClickHouse ${res.status}: ${text.slice(0, 320).replace(/\s+/g, " ")}`);
  }
  const raw = opts.maxResponseBytes
    ? await readCappedText(res.body, opts.maxResponseBytes, `The result is larger than ${Math.round(opts.maxResponseBytes / 1_048_576)} MB; add a LIMIT or select fewer columns.`)
    : await res.text();
  const body = JSON.parse(raw) as {
    meta?: QueryColumn[];
    data: Rows;
    rows_before_limit_at_least?: number;
    statistics?: { elapsed?: number; rows_read?: number; bytes_read?: number };
  };
  const elapsedMs = Math.round(performance.now() - started);
  const serverMs = Math.round((body.statistics?.elapsed ?? 0) * 1000);
  const rowsRead = body.statistics?.rows_read ?? 0;
  const bytesRead = body.statistics?.bytes_read ?? 0;
  const label = opts.source === "dashboard" ? (opts.label ?? sql.replace(/\s+/g, " ").trim().slice(0, 84)) : safeAdminLabel(sql, opts.source, opts.label);
  recordTelemetry({
    at: Date.now(),
    label,
    totalMs: elapsedMs,
    serverMs,
    rowsRead,
    bytesRead,
    rowsReturned: body.data.length,
    cached: false,
    source: opts.source,
  });
  console.log(
    `[clickhouse] ${elapsedMs} ms total, ${serverMs} ms server, ${rowsRead} rows read, ${(bytesRead / 1_048_576).toFixed(1)} MB, ${body.data.length} rows, ${label}`,
  );
  return {
    columns: body.meta ?? [],
    rows: body.data,
    rowCount: body.data.length,
    rowsBeforeLimit: typeof body.rows_before_limit_at_least === "number" ? body.rows_before_limit_at_least : null,
    elapsedMs,
    serverMs,
    rowsRead,
    bytesRead,
  };
}

export async function withAdminSlot<T>(signal: AbortSignal | undefined, run: () => Promise<T>): Promise<T> {
  const release = await adminSlots.acquire(signal);
  const slots = createSlots(MAX_IN_FLIGHT, 64, "Too many nested admin queries are waiting on ClickHouse.");
  const scoped = new AbortController();
  const deadline = AbortSignal.timeout(ADMIN_SCOPE_TIMEOUT_MS);
  const bound = signal ? AbortSignal.any([signal, scoped.signal, deadline]) : AbortSignal.any([scoped.signal, deadline]);
  const pending = new Set<Promise<unknown>>();
  try {
    return await adminLane.run({ slots, signal: bound, pending }, run);
  } finally {
    scoped.abort();
    await Promise.allSettled([...pending]);
    release();
  }
}

export async function queryWithMeta(
  sql: string,
  options: {
    params?: QueryParams;
    signal?: AbortSignal;
    timeoutSeconds?: number;
    maxResultRows?: number;
    source?: "dashboard" | "mcp" | "workbench";
    label?: string;
  } = {},
): Promise<QueryMetaResult> {
  const timeoutSec = Math.min(30, Math.max(2, Math.floor(options.timeoutSeconds ?? 20)));
  const maxRows = Math.min(10_000, Math.max(1, Math.floor(options.maxResultRows ?? 5_000)));
  const lane = adminLane.getStore();
  const signal = lane ? (options.signal ? AbortSignal.any([options.signal, lane.signal]) : lane.signal) : options.signal;
  const task = (async () => {
    const release = await (lane ? lane.slots : adminSlots).acquire(signal);
    try {
      return await executeRaw(sql, options.params ?? {}, signal, {
        timeoutMs: (timeoutSec + 5) * 1000,
        settings: {
          readonly: "2",
          max_execution_time: String(timeoutSec),
          max_result_rows: String(maxRows),
          result_overflow_mode: "break",
          output_format_json_quote_64bit_integers: "1",
          limit: String(maxRows),
        },
        source: options.source ?? "workbench",
        maxResponseBytes: MAX_ADMIN_RESULT_BYTES,
        label: options.label,
      });
    } finally {
      release();
    }
  })();
  if (lane) {
    lane.pending.add(task);
    task.finally(() => lane.pending.delete(task)).catch(() => undefined);
  }
  return task;
}

async function execute(job: Job): Promise<Rows> {
  const result = await executeRaw(job.sql, job.params, job.controller.signal, { source: "dashboard", label: job.label });
  return result.rows;
}

function pump() {
  while (running < MAX_IN_FLIGHT && queue.length) {
    const job = queue.shift()!;
    if (job.waiters <= 0) {
      if (inFlight.get(job.key) === job) inFlight.delete(job.key);
      job.reject(new DOMException("Aborted", "AbortError"));
      continue;
    }
    running++;
    job.started = true;
    execute(job)
      .then((rows) => {
        remember(job.key, rows, job.policy);
        job.resolve(rows);
      }, job.reject)
      .finally(() => {
        running--;
        if (inFlight.get(job.key) === job) inFlight.delete(job.key);
        pump();
      });
  }
}

function forget(sql: string) {
  const entry = cache.get(sql);
  if (!entry) return;
  cacheBytes -= entry.bytes;
  cache.delete(sql);
}

function remember(sql: string, rows: Rows, policy: CachePolicy) {
  forget(sql);
  const bytes = JSON.stringify(rows).length * 2 + sql.length * 2;
  if (bytes > MAX_CACHE_BYTES / 4) return;
  cache.set(sql, { at: Date.now(), rows, bytes, policy });
  cacheBytes += bytes;
  const now = Date.now();
  for (const [key, entry] of cache) {
    if (cache.size <= MAX_CACHE_ENTRIES && cacheBytes <= MAX_CACHE_BYTES && now - entry.at < entry.policy.keepMs) break;
    forget(key);
  }
}

function refreshInBackground(key: string, sql: string, params: QueryParams, policy: CachePolicy) {
  if (inFlight.has(key)) return;
  run(key, sql, params, new AbortController().signal, policy).catch(() => undefined);
}

async function runOnAdminLane(key: string, sql: string, params: QueryParams, signal: AbortSignal | undefined, policy: CachePolicy, lane: AdminLaneContext): Promise<Rows> {
  const combined = signal ? AbortSignal.any([signal, lane.signal]) : lane.signal;
  const task = (async () => {
    const release = await lane.slots.acquire(combined);
    try {
      const freshHit = cache.get(key);
      if (freshHit && Date.now() - freshHit.at < freshHit.policy.freshMs) return freshHit.rows;
      const result = await executeRaw(sql, params, combined, { source: "mcp", label: "mcp:analysis" });
      remember(key, result.rows, policy);
      return result.rows;
    } finally {
      release();
    }
  })();
  lane.pending.add(task);
  task.finally(() => lane.pending.delete(task)).catch(() => undefined);
  return task;
}

export function query(sql: string, signal?: AbortSignal, policy: CachePolicy = DEFAULT_POLICY, params: QueryParams = {}): Promise<Rows> {
  const key = Object.keys(params).length ? `${sql}\n${JSON.stringify(params)}` : sql;
  const now = Date.now();
  const lane = adminLane.getStore();
  const hit = cache.get(key);
  if (hit && now - hit.at < hit.policy.keepMs) {
    const fresh = now - hit.at < hit.policy.freshMs;
    if (fresh || !lane) {
      cacheHits++;
      cache.delete(key);
      cache.set(key, hit);
      if (!fresh) refreshInBackground(key, sql, params, policy);
      return Promise.resolve(hit.rows);
    }
  }
  cacheMisses++;
  if (hit && now - hit.at >= hit.policy.keepMs) forget(key);
  if (lane && !inFlight.has(key)) return runOnAdminLane(key, sql, params, signal, policy, lane);
  if (lane) {
    const combined = signal ? AbortSignal.any([signal, lane.signal]) : lane.signal;
    const joined = run(key, sql, params, combined, policy);
    lane.pending.add(joined);
    joined.finally(() => lane.pending.delete(joined)).catch(() => undefined);
    return joined;
  }
  return run(key, sql, params, signal, policy);
}

function run(key: string, sql: string, params: QueryParams, signal: AbortSignal | undefined, policy: CachePolicy): Promise<Rows> {
  let job = inFlight.get(key);
  if (!job) {
    let resolve!: (rows: Rows) => void;
    let reject!: (error: unknown) => void;
    const promise = new Promise<Rows>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    promise.catch(() => undefined);
    job = { key, sql, params, policy, label: sql.replace(/\s+/g, " ").trim().slice(0, 70), waiters: 0, controller: new AbortController(), started: false, promise, resolve, reject };
    inFlight.set(key, job);
    queue.push(job);
  }
  const current = job;
  current.waiters++;

  return new Promise<Rows>((resolve, reject) => {
    let settled = false;
    const leave = () => {
      if (settled) return;
      settled = true;
      current.waiters--;
      if (current.waiters <= 0 && current.started) {
        if (inFlight.get(current.key) === current) inFlight.delete(current.key);
        current.controller.abort();
      }
      reject(new DOMException("Aborted", "AbortError"));
    };
    if (signal?.aborted) return leave();
    signal?.addEventListener("abort", leave, { once: true });
    current.promise.then(
      (rows) => {
        if (settled) return;
        settled = true;
        signal?.removeEventListener("abort", leave);
        resolve(rows);
      },
      (error) => {
        if (settled) return;
        settled = true;
        signal?.removeEventListener("abort", leave);
        reject(error);
      },
    );
    pump();
  });
}

export const num = (value: unknown): number => {
  const n = typeof value === "number" ? value : Number(value);
  return Number.isFinite(n) ? n : 0;
};

export const str = (value: unknown): string => (value == null ? "" : String(value));
