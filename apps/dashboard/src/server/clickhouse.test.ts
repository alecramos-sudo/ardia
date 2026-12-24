import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import { query, queryWithMeta, recentQueryStats, withAdminSlot } from "./clickhouse.ts";

type Pending = { sql: string; signal: AbortSignal | null; settle: (rows: unknown[][]) => void };

const realFetch = globalThis.fetch;
let pending: Pending[] = [];
let running = 0;
let peak = 0;

function reply(rows: unknown[][]) {
  return new Response(JSON.stringify({ meta: [], data: rows, statistics: { elapsed: 0, rows_read: 0, bytes_read: 0 } }), { status: 200 });
}

function nextTick() {
  return new Promise((resolve) => setImmediate(resolve));
}

async function waitFor(condition: () => boolean) {
  for (let i = 0; i < 200 && !condition(); i++) await nextTick();
  assert.ok(condition(), "condition never became true");
}

beforeEach(() => {
  process.env.CLICKHOUSE_URL = "http://clickhouse.test:8123/";
  process.env.CLICKHOUSE_USER = "dashboard";
  process.env.CLICKHOUSE_PASSWORD = "secret";
  pending = [];
  running = 0;
  peak = 0;
  globalThis.fetch = ((_: string | URL | Request, init?: RequestInit) =>
    new Promise<Response>((resolve, reject) => {
      const signal = init?.signal ?? null;
      running++;
      peak = Math.max(peak, running);
      const done = () => {
        running--;
      };
      const entry: Pending = {
        sql: String(init?.body ?? ""),
        signal,
        settle: (rows) => {
          done();
          resolve(reply(rows));
        },
      };
      signal?.addEventListener(
        "abort",
        () => {
          done();
          reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
        },
        { once: true },
      );
      pending.push(entry);
    })) as typeof fetch;
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

test("ad-hoc admin queries run one at a time on the global admin slot", async () => {
  const first = queryWithMeta("SELECT 'global-1'", { source: "mcp" });
  const second = queryWithMeta("SELECT 'global-2'", { source: "mcp" });
  await waitFor(() => pending.length === 1);
  assert.equal(recentQueryStats().adminQueued, 1);
  pending[0]!.settle([[1]]);
  await waitFor(() => pending.length === 2);
  assert.equal(peak, 1);
  pending[1]!.settle([[2]]);
  assert.deepEqual((await first).rows, [[1]]);
  assert.deepEqual((await second).rows, [[2]]);
});

test("an admin scope runs its analysis queries two at a time and serves fresh cache hits without ClickHouse", async () => {
  const result = withAdminSlot(undefined, async () => {
    const a = query("SELECT 'lane-a'");
    const b = query("SELECT 'lane-b'");
    const c = query("SELECT 'lane-c'");
    return Promise.all([a, b, c]);
  });
  await waitFor(() => pending.length === 2);
  assert.equal(peak, 2);
  pending[0]!.settle([["a"]]);
  await waitFor(() => pending.length === 3);
  pending[1]!.settle([["b"]]);
  pending[2]!.settle([["c"]]);
  assert.deepEqual(await result, [[["a"]], [["b"]], [["c"]]]);

  const calls = pending.length;
  const cached = await withAdminSlot(undefined, () => query("SELECT 'lane-a'"));
  assert.deepEqual(cached, [["a"]]);
  assert.equal(pending.length, calls);
});

test("leaving an admin scope aborts its unfinished queries and only then frees the admin slot", async () => {
  let leaked: Promise<unknown> | null = null;
  const scope = withAdminSlot(undefined, async () => {
    leaked = query("SELECT 'abandoned'");
    leaked.catch(() => undefined);
    return "done";
  });
  await waitFor(() => pending.length === 1);
  assert.equal(await scope, "done");
  assert.equal(pending[0]!.signal?.aborted, true);
  await assert.rejects(leaked!);
  assert.equal(recentQueryStats().adminInFlight, 0);

  const next = queryWithMeta("SELECT 'after-scope'", { source: "mcp" });
  await waitFor(() => pending.length === 2);
  pending[1]!.settle([[3]]);
  assert.deepEqual((await next).rows, [[3]]);
});

test("a scope that throws still releases the admin slot", async () => {
  await assert.rejects(
    withAdminSlot(undefined, async () => {
      throw new Error("boom");
    }),
    /boom/,
  );
  assert.equal(recentQueryStats().adminInFlight, 0);
});

test("aborting the caller cancels queued admin work before it reaches ClickHouse", async () => {
  const blocker = queryWithMeta("SELECT 'blocker'", { source: "mcp" });
  const controller = new AbortController();
  const queued = queryWithMeta("SELECT 'queued'", { source: "mcp", signal: controller.signal });
  await waitFor(() => pending.length === 1);
  controller.abort();
  await assert.rejects(queued, { name: "AbortError" });
  pending[0]!.settle([[0]]);
  await blocker;
  assert.equal(pending.length, 1);
  assert.equal(recentQueryStats().adminQueued, 0);
});
