import {
  COHORT_OUTCOMES,
  CORRELATION_METRICS,
  CORRELATION_SEGMENTS,
  TIMESERIES_METRICS,
  type CohortOutcomeId,
  type CorrelationMetricId,
  type SegmentId,
  type TimeSeriesMetricId,
} from "../lib/correlations";
import { parseRange } from "../lib/range";
import { BodyTooLargeError, readCappedText } from "./capped-body";
import { clickhouseConnectionInfo, num, queryWithMeta, recentQueryStats, str, withAdminSlot } from "./clickhouse";
import { isDev, serverEnv } from "./env";
import { authenticateMcpRequest, type McpAuthResult } from "./mcp-auth";
import { validateReadOnlySql } from "./mcp-sql";
import {
  MAX_BATCH_MESSAGES,
  MAX_MCP_REQUEST_BYTES,
  MAX_MCP_RESPONSE_BYTES,
  allowsBatching,
  buildAllowedOrigins,
  classifyMessage,
  isJsonContentType,
  negotiateProtocolVersion,
  originAllowed,
  unsupportedProtocolHeader,
  type JsonRpcRequest,
} from "./mcp-transport";
import { correlateCohorts, correlateMetrics, correlateTimeSeries } from "./sections/correlations";
import { executiveInsights } from "./sections/insights";

const RESPONSE_ENVELOPE_BYTES = 4096;

const SERVER_INFO = { name: "ardia-clickhouse-mcp", version: "1.0.0" };

const QUERY_GUIDE = `# Ardia ClickHouse Query Guide

## Fast Path Rules (4x–130x faster)
1. Query \`telemetry.otel_logs\` directly instead of \`telemetry.events\` whenever you don't need Sept 29–30, 2026 PostHog history.
   - \`telemetry.events\` wraps \`Timestamp\` in \`toDateTime64(Timestamp, 6, 'UTC')\` (breaking partition & primary key pruning), runs \`FINAL\`, and casts the entire \`LogAttributes\` map.
2. Always include \`Event = '...'\` and \`toDate(Timestamp) >= today() - N AND toDate(Timestamp) <= today()\` so ClickHouse prunes partitions (\`toYYYYMM(Timestamp)\`) and uses the primary key \`(Event, toDate(Timestamp), Uuid)\`.
3. Add \`Timestamp <= now() + INTERVAL 5 MINUTE\` to exclude client devices with future clock skew (partitions 202712, 207311).
4. Filter selftest traffic: \`ServiceName NOT IN ('ardia-selftest', 'netnyahoo-selftest') AND ServiceVersion != '0.0.0-selftest'\`.
5. Prefer materialized columns over \`LogAttributes[...]\`:
   - \`Event\`, \`Uuid\`, \`DistinctId\`, \`SessionId\`, \`ServiceName\`, \`ServiceVersion\`
   - \`Lib\`, \`Host\`, \`Os\`, \`DeviceType\`, \`Browser\`, \`AppVersion\`, \`Version\`, \`Pathname\`, \`ReferringDomain\`, \`Country\`
6. Service filters:
   - Desktop app: \`ServiceName IN ('ardia-app', 'netnyahoo-app') AND Lib IN ('ardia-telemetry', 'netnyahoo-telemetry')\`
   - Daily active anonymous ping: \`Event = 'daily_active' AND ServiceName = 'ardia-app' AND Lib = 'ardia-daily' AND LogAttributes['$environment'] = 'production'\`
   - Website: \`ServiceName IN ('ardia-site', 'netnyahoo-site') AND Lib IN ('ardia-web', 'web', 'netnyahoo-web') AND Host IN ('ardia.dev', 'www.ardia.dev', 'netnyahoo.com', 'www.netnyahoo.com')\`
   - CLI: \`ServiceName = 'ardia-cli'\`
   - Feedback: \`Event = 'feedback_submitted' AND ServiceName = 'ardia-feedback'\`
`;

class RpcError extends Error {
  readonly code: number;
  constructor(code: number, message: string) {
    super(message);
    this.code = code;
  }
}

export const MCP_TOOLS = [
  {
    name: "clickhouse_query",
    description: "Run a safe, read-only ClickHouse SQL query against Ardia's internal telemetry ClickHouse server. Returns columns, rows, execution stats, and optimization hints.",
    inputSchema: {
      type: "object",
      properties: {
        sql: { type: "string", description: "Read-only ClickHouse SQL query (SELECT, WITH, SHOW, DESCRIBE, EXPLAIN). Omit FORMAT clause." },
        max_rows: { type: "number", description: "Maximum rows to return (1–2000, default 200)." },
        timeout_seconds: { type: "number", description: "Query timeout in seconds (2–30, default 20)." },
      },
      required: ["sql"],
    },
  },
  {
    name: "clickhouse_schema",
    description: "Inspect ClickHouse databases, tables, views, columns, and partition sizes in telemetry and sandbox.",
    inputSchema: {
      type: "object",
      properties: {
        database: { type: "string", description: "Optional database name (omit to list telemetry and sandbox; defaults to telemetry when table is provided)." },
        table: { type: "string", description: "Optional specific table or view name to inspect columns and partitions." },
      },
    },
  },
  {
    name: "clickhouse_events",
    description: "List telemetry event counts and date spans, or inspect the exact LogAttributes keys for a specific event.",
    inputSchema: {
      type: "object",
      properties: {
        event: { type: "string", description: "Optional event name (e.g. perf_memory, app_freeze, daily_active) to inspect its LogAttributes keys and sample values." },
        days: { type: "number", description: "Lookback window in days (1–90, default 7)." },
        limit: { type: "number", description: "Max events to return when listing (default 40)." },
      },
    },
  },
  {
    name: "clickhouse_explain",
    description: "Run EXPLAIN on a SELECT query to inspect partition pruning, primary-key granule reads, and execution plan.",
    inputSchema: {
      type: "object",
      properties: {
        sql: { type: "string", description: "SELECT or WITH query to explain." },
        mode: { type: "string", enum: ["indexes", "plan", "pipeline"], description: "EXPLAIN mode (default: indexes)." },
      },
      required: ["sql"],
    },
  },
  {
    name: "clickhouse_correlate",
    description: "Compute correlations across Ardia telemetry: metric-vs-metric scatter & Pearson r, feature-vs-outcome cohort lift matrix, or dual time-series lag correlation.",
    inputSchema: {
      type: "object",
      properties: {
        mode: { type: "string", enum: ["scatter", "cohorts", "timeseries"], description: "Correlation analysis mode." },
        range: { type: "string", enum: ["24h", "7d", "30d", "90d", "all"], description: "Time range (default: 7d)." },
        x: { type: "string", enum: CORRELATION_METRICS.map((m) => m.id), description: "X-axis metric for scatter mode." },
        y: { type: "string", enum: CORRELATION_METRICS.map((m) => m.id), description: "Y-axis metric for scatter mode." },
        segment: { type: "string", enum: CORRELATION_SEGMENTS.map((s) => s.id), description: "Segment breakdown for scatter mode." },
        outcome: { type: "string", enum: COHORT_OUTCOMES.map((o) => o.id), description: "Target outcome for cohorts mode." },
        left: { type: "string", enum: TIMESERIES_METRICS.map((m) => m.id), description: "Left metric for timeseries mode." },
        right: { type: "string", enum: TIMESERIES_METRICS.map((m) => m.id), description: "Right metric for timeseries mode." },
      },
      required: ["mode"],
    },
  },
  {
    name: "ardia_insights",
    description: "Get Ardia's computed executive pulse, automated insights, top retention drivers, referrer conversion efficiency, and query health for a time window.",
    inputSchema: {
      type: "object",
      properties: {
        range: { type: "string", enum: ["24h", "7d", "30d", "90d"], description: "Time window (default: 7d)." },
      },
    },
  },
] as const;

const MCP_RESOURCES = [
  { uri: "clickhouse://query-guide", name: "ClickHouse Query Guide", description: "Fast partition-pruned SQL patterns and service filters for Ardia telemetry.", mimeType: "text/markdown" },
  { uri: "clickhouse://schema", name: "ClickHouse Schema", description: "Live list of tables, views, engines, and sizes in ClickHouse.", mimeType: "application/json" },
  { uri: "clickhouse://events", name: "Telemetry Event Catalog", description: "Top telemetry events over the last 7 days with counts and freshness.", mimeType: "application/json" },
] as const;

const MCP_PROMPTS = [
  {
    name: "investigate_regression",
    description: "Investigate a performance or crash regression across Ardia versions.",
    arguments: [{ name: "version", description: "Target version (e.g. 0.2.50)", required: false }],
  },
  {
    name: "find_retention_drivers",
    description: "Identify which features and workflows most strongly predict user retention.",
    arguments: [{ name: "range", description: "Time range (7d, 30d, 90d)", required: false }],
  },
  {
    name: "debug_crash_or_freeze",
    description: "Inspect top crashes or freezes and correlate them with hardware, tabs, and versions.",
    arguments: [{ name: "signature", description: "Optional crash or freeze signature substring", required: false }],
  },
] as const;

export async function runSchemaInspection(database?: string, table?: string, signal?: AbortSignal) {
  const hasDb = database !== undefined;
  if (hasDb && !/^[a-zA-Z0-9_]{1,64}$/.test(database)) throw new Error("Invalid database name");
  if (table) {
    const safeDb = hasDb ? database : "telemetry";
    if (!/^[a-zA-Z0-9_]{1,64}$/.test(table)) throw new Error("Invalid table name");
    const [columns, partitions] = await Promise.all([
      queryWithMeta(
        `SELECT name, type, default_kind, default_expression FROM system.columns WHERE database = '${safeDb}' AND table = '${table}' ORDER BY position`,
        { signal, source: "mcp", maxResultRows: 200, label: "mcp:schema:columns" },
      ),
      queryWithMeta(
        `SELECT partition, count() AS parts, sum(rows) AS rows, formatReadableSize(sum(bytes_on_disk)) AS size FROM system.parts WHERE database = '${safeDb}' AND table = '${table}' AND active GROUP BY partition ORDER BY partition DESC LIMIT 24`,
        { signal, source: "mcp", maxResultRows: 50, label: "mcp:schema:partitions" },
      ),
    ]);
    return {
      database: safeDb,
      table,
      columns: columns.rows.map((r) => ({ name: str(r[0]), type: str(r[1]), defaultKind: str(r[2]), defaultExpr: str(r[3]) })),
      partitions: partitions.rows.map((r) => ({ partition: str(r[0]), parts: num(r[1]), rows: num(r[2]), size: str(r[3]) })),
    };
  }
  const whereDb = hasDb ? `database = '${database}'` : `database IN ('telemetry', 'sandbox')`;
  const tables = await queryWithMeta(
    `SELECT database, name, engine, total_rows, formatReadableSize(total_bytes) AS size FROM system.tables WHERE ${whereDb} ORDER BY database, name`,
    { signal, source: "mcp", maxResultRows: 100, label: "mcp:schema:tables" },
  );
  return {
    connection: clickhouseConnectionInfo(),
    tables: tables.rows.map((r) => ({ database: str(r[0]), name: str(r[1]), engine: str(r[2]), rows: r[3] == null ? null : num(r[3]), size: str(r[4]) })),
    queryStats: recentQueryStats(),
  };
}

export async function runEventsInspection(event?: string, days = 7, limit = 40, signal?: AbortSignal) {
  const safeDays = Math.max(1, Math.min(90, Math.floor(days || 7)));
  const safeLimit = Math.max(1, Math.min(100, Math.floor(limit || 40)));
  if (event) {
    if (event.length > 200 || /['\\\u0000-\u001f]/.test(event)) throw new Error("Invalid event name");
    const [summary, keys] = await Promise.all([
      queryWithMeta(
        `SELECT count() AS events, uniq(DistinctId) AS users, min(Timestamp) AS first_seen, max(Timestamp) AS last_seen, groupUniqArray(5)(toString(ServiceName)) AS services
         FROM telemetry.otel_logs FINAL
         WHERE Event = '${event}' AND ServiceName NOT IN ('ardia-selftest', 'netnyahoo-selftest') AND ServiceVersion != '0.0.0-selftest' AND toDate(Timestamp) >= today() - ${safeDays} AND toDate(Timestamp) <= today() AND Timestamp <= now() + INTERVAL 5 MINUTE`,
        { signal, source: "mcp", maxResultRows: 10, label: "mcp:events:summary" },
      ),
      queryWithMeta(
        `SELECT k, count() AS seen, any(v) AS sample
         FROM (
           SELECT arrayJoin(mapKeys(LogAttributes)) AS k, LogAttributes[k] AS v
           FROM (
             SELECT LogAttributes
             FROM telemetry.otel_logs FINAL
             WHERE Event = '${event}' AND ServiceName NOT IN ('ardia-selftest', 'netnyahoo-selftest') AND ServiceVersion != '0.0.0-selftest' AND toDate(Timestamp) >= today() - ${safeDays} AND toDate(Timestamp) <= today() AND Timestamp <= now() + INTERVAL 5 MINUTE
             LIMIT 200
           )
         )
         GROUP BY k
         ORDER BY seen DESC, k
         LIMIT 80`,
        { signal, source: "mcp", maxResultRows: 100, label: "mcp:events:attributes" },
      ),
    ]);
    const s = summary.rows[0] ?? [];
    return {
      event,
      days: safeDays,
      count: num(s[0]),
      users: num(s[1]),
      firstSeen: str(s[2]),
      lastSeen: str(s[3]),
      services: (s[4] as string[]) ?? [],
      attributes: keys.rows.map((r) => ({ key: str(r[0]), seenInSample: num(r[1]), sampleValue: str(r[2]).slice(0, 120) })),
    };
  }
  const list = await queryWithMeta(
    `SELECT toString(Event) AS event, count() AS events, uniq(DistinctId) AS users, min(Timestamp) AS first_seen, max(Timestamp) AS last_seen
     FROM telemetry.otel_logs FINAL
     WHERE Event != '' AND ServiceName NOT IN ('ardia-selftest', 'netnyahoo-selftest') AND ServiceVersion != '0.0.0-selftest'
       AND toDate(Timestamp) >= today() - ${safeDays} AND toDate(Timestamp) <= today() AND Timestamp <= now() + INTERVAL 5 MINUTE
     GROUP BY Event
     ORDER BY events DESC
     LIMIT ${safeLimit}`,
    { signal, source: "mcp", maxResultRows: safeLimit, label: "mcp:events:list" },
  );
  return {
    days: safeDays,
    events: list.rows.map((r) => ({ event: str(r[0]), count: num(r[1]), users: num(r[2]), firstSeen: str(r[3]), lastSeen: str(r[4]) })),
  };
}

type CellValue = string | number | boolean | null;

function serializeCell(value: unknown): CellValue {
  if (value === null || value === undefined) return null;
  if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") return value;
  return JSON.stringify(value);
}

export async function runAdminQuery(sql: string, options: { maxRows?: number; timeoutSeconds?: number; source?: "mcp" | "workbench"; signal?: AbortSignal } = {}) {
  const checked = validateReadOnlySql(sql);
  if (!checked.ok) throw new Error(checked.error);
  const maxRows = Math.max(1, Math.min(2000, Math.floor(options.maxRows ?? 200)));
  const timeoutSeconds = Math.max(2, Math.min(30, Math.floor(options.timeoutSeconds ?? 20)));
  const source = options.source ?? "mcp";
  const result = await queryWithMeta(checked.sql, {
    maxResultRows: maxRows + 1,
    timeoutSeconds,
    source,
    signal: options.signal,
    label: `${source}:${checked.leadingKeyword}`,
  });
  return {
    columns: result.columns,
    rows: result.rows.slice(0, maxRows).map((row) => row.map(serializeCell)),
    rowCount: Math.min(result.rowCount, maxRows),
    truncated: result.rowCount > maxRows,
    elapsedMs: result.elapsedMs,
    serverMs: result.serverMs,
    rowsRead: result.rowsRead,
    bytesRead: result.bytesRead,
    hints: checked.hints,
  };
}

async function callTool(name: string, args: Record<string, unknown>, signal?: AbortSignal) {
  if (name === "clickhouse_query") {
    const out = await runAdminQuery(String(args.sql ?? ""), {
      maxRows: typeof args.max_rows === "number" ? args.max_rows : 200,
      timeoutSeconds: typeof args.timeout_seconds === "number" ? args.timeout_seconds : 20,
      source: "mcp",
      signal,
    });
    return out;
  }
  if (name === "clickhouse_schema") {
    if ("database" in args && args.database !== undefined && typeof args.database !== "string") {
      throw new Error("Invalid database name");
    }
    if ("table" in args && args.table !== undefined && typeof args.table !== "string") {
      throw new Error("Invalid table name");
    }
    return runSchemaInspection(args.database as string | undefined, args.table as string | undefined, signal);
  }
  if (name === "clickhouse_events") {
    return runEventsInspection(
      typeof args.event === "string" ? args.event : undefined,
      typeof args.days === "number" ? args.days : 7,
      typeof args.limit === "number" ? args.limit : 40,
      signal,
    );
  }
  if (name === "clickhouse_explain") {
    const checked = validateReadOnlySql(String(args.sql ?? ""));
    if (!checked.ok) throw new Error(checked.error);
    if (checked.leadingKeyword !== "SELECT" && checked.leadingKeyword !== "WITH") {
      throw new Error("clickhouse_explain accepts SELECT or WITH queries only");
    }
    const mode = args.mode === "pipeline" ? "EXPLAIN PIPELINE" : args.mode === "plan" ? "EXPLAIN" : "EXPLAIN indexes = 1";
    const res = await queryWithMeta(`${mode} ${checked.sql}`, { maxResultRows: 500, timeoutSeconds: 15, source: "mcp", signal, label: "mcp:explain" });
    return { mode, plan: res.rows.map((r) => str(r[0])).join("\n"), hints: checked.hints };
  }
  if (name === "clickhouse_correlate") {
    const mode = String(args.mode ?? "scatter");
    const range = parseRange(args.range);
    if (mode === "cohorts") {
      const outcome = COHORT_OUTCOMES.some((o) => o.id === args.outcome) ? (args.outcome as CohortOutcomeId) : "retained_2d";
      return withAdminSlot(signal, () => correlateCohorts({ range, outcome }, signal));
    }
    if (mode === "timeseries") {
      const left = TIMESERIES_METRICS.some((m) => m.id === args.left) ? (args.left as TimeSeriesMetricId) : "site_mac_visitors";
      const right = TIMESERIES_METRICS.some((m) => m.id === args.right) ? (args.right as TimeSeriesMetricId) : "new_installs";
      return withAdminSlot(signal, () => correlateTimeSeries({ range, left, right }, signal));
    }
    const x = CORRELATION_METRICS.some((m) => m.id === args.x) ? (args.x as CorrelationMetricId) : "tabs";
    const y = CORRELATION_METRICS.some((m) => m.id === args.y) ? (args.y as CorrelationMetricId) : "total_mb";
    const segment = CORRELATION_SEGMENTS.some((s) => s.id === args.segment) ? (args.segment as SegmentId) : "channel";
    return withAdminSlot(signal, () => correlateMetrics({ range, x, y, segment }, signal));
  }
  if (name === "ardia_insights") {
    return withAdminSlot(signal, () => executiveInsights(parseRange(args.range), signal));
  }
  throw new RpcError(-32602, `Unknown tool: ${name}`);
}

async function readResource(uri: string, signal?: AbortSignal) {
  if (uri === "clickhouse://query-guide") {
    return [{ uri, mimeType: "text/markdown", text: QUERY_GUIDE }];
  }
  if (uri === "clickhouse://schema") {
    const data = await runSchemaInspection(undefined, undefined, signal);
    return [{ uri, mimeType: "application/json", text: JSON.stringify(data) }];
  }
  if (uri === "clickhouse://events") {
    const data = await runEventsInspection(undefined, 7, 50, signal);
    return [{ uri, mimeType: "application/json", text: JSON.stringify(data) }];
  }
  throw new RpcError(-32002, `Resource not found: ${uri}`);
}

function getPrompt(name: string, args: Record<string, unknown>) {
  if (name === "investigate_regression") {
    const version = typeof args.version === "string" && args.version ? ` on version ${args.version}` : "";
    return {
      description: "Investigate a performance or crash regression across Ardia versions.",
      messages: [
        {
          role: "user",
          content: {
            type: "text",
            text: `Use ardia_insights and clickhouse_query to investigate regressions${version}. Compare median and p95 launch time, memory, CPU, tab switch p95, freezes, and native crash rate against the previous version, and break down by chip (arm64 vs x86_64) and macOS version.`,
          },
        },
      ],
    };
  }
  if (name === "find_retention_drivers") {
    const range = typeof args.range === "string" ? args.range : "30d";
    return {
      description: "Find the strongest behavioral predictors of user retention.",
      messages: [
        {
          role: "user",
          content: {
            type: "text",
            text: `Call clickhouse_correlate with mode="cohorts", range="${range}", outcome="retained_2d" and outcome="retained_4d". Summarize the statistically significant features with highest lift, and follow up with targeted SQL to check whether those features correlate with session length and crash-free stability.`,
          },
        },
      ],
    };
  }
  if (name === "debug_crash_or_freeze") {
    const sig = typeof args.signature === "string" && args.signature ? ` matching "${args.signature}"` : "";
    return {
      description: "Analyze top freezes and crashes and correlate them with workload.",
      messages: [
        {
          role: "user",
          content: {
            type: "text",
            text: `Inspect app_freeze and native crash ($exception) events${sig} in telemetry.otel_logs using clickhouse_query with toDate(Timestamp) bounds. Group by signature, version, arch, and activity, and run clickhouse_correlate to see if freezes correlate with open tabs, uptime, or sync.`,
          },
        },
      ],
    };
  }
  throw new RpcError(-32602, `Unknown prompt: ${name}`);
}

async function dispatchRpc(req: JsonRpcRequest, signal?: AbortSignal) {
  const id = req.id;
  const method = req.method;
  const params = req.params;

  try {
    if (method === "initialize") {
      return {
        jsonrpc: "2.0",
        id,
        result: {
          protocolVersion: negotiateProtocolVersion(params.protocolVersion),
          capabilities: { tools: { listChanged: false }, resources: { listChanged: false }, prompts: { listChanged: false } },
          serverInfo: SERVER_INFO,
          instructions: "Admin read-only MCP server for Ardia's internal ClickHouse telemetry cluster. Prefer telemetry.otel_logs with toDate(Timestamp) bounds.",
        },
      };
    }
    if (method === "ping") {
      return { jsonrpc: "2.0", id, result: {} };
    }
    if (method === "tools/list") {
      return { jsonrpc: "2.0", id, result: { tools: MCP_TOOLS } };
    }
    if (method === "tools/call") {
      const toolName = String(params.name ?? "");
      const toolArgs = (typeof params.arguments === "object" && params.arguments !== null ? params.arguments : {}) as Record<string, unknown>;
      if (!MCP_TOOLS.some((tool) => tool.name === toolName)) throw new RpcError(-32602, `Unknown tool: ${toolName}`);
      try {
        const payload = await callTool(toolName, toolArgs, signal);
        const text = JSON.stringify(payload);
        const structuredBytes = Buffer.byteLength(text, "utf8");
        const escapedTextBytes = Buffer.byteLength(JSON.stringify(text), "utf8");
        if (escapedTextBytes + structuredBytes + RESPONSE_ENVELOPE_BYTES <= MAX_MCP_RESPONSE_BYTES) {
          return { jsonrpc: "2.0", id, result: { content: [{ type: "text", text }], structuredContent: payload, isError: false } };
        }
        if (escapedTextBytes + RESPONSE_ENVELOPE_BYTES > MAX_MCP_RESPONSE_BYTES) {
          return {
            jsonrpc: "2.0",
            id,
            result: {
              content: [{ type: "text", text: `Tool output exceeds the ${Math.round(MAX_MCP_RESPONSE_BYTES / 1_048_576)} MB MCP response limit; add a LIMIT or select fewer columns.` }],
              isError: true,
            },
          };
        }
        return { jsonrpc: "2.0", id, result: { content: [{ type: "text", text }], isError: false } };
      } catch (err) {
        return {
          jsonrpc: "2.0",
          id,
          result: {
            content: [{ type: "text", text: err instanceof Error ? err.message : String(err) }],
            isError: true,
          },
        };
      }
    }
    if (method === "resources/templates/list") {
      return { jsonrpc: "2.0", id, result: { resourceTemplates: [] } };
    }
    if (method === "resources/list") {
      return { jsonrpc: "2.0", id, result: { resources: MCP_RESOURCES } };
    }
    if (method === "resources/read") {
      const contents = await readResource(String(params.uri ?? ""), signal);
      return { jsonrpc: "2.0", id, result: { contents } };
    }
    if (method === "prompts/list") {
      return { jsonrpc: "2.0", id, result: { prompts: MCP_PROMPTS } };
    }
    if (method === "prompts/get") {
      const promptArgs = (typeof params.arguments === "object" && params.arguments !== null ? params.arguments : {}) as Record<string, unknown>;
      return { jsonrpc: "2.0", id, result: getPrompt(String(params.name ?? ""), promptArgs) };
    }
    return { jsonrpc: "2.0", id, error: { code: -32601, message: `Method not found: ${method}` } };
  } catch (err) {
    return {
      jsonrpc: "2.0",
      id,
      error: { code: err instanceof RpcError ? err.code : -32603, message: err instanceof Error ? err.message : String(err) },
    };
  }
}

const JSON_HEADERS = {
  "Content-Type": "application/json; charset=utf-8",
  "Cache-Control": "private, no-store",
};

const EMPTY_HEADERS = { "Cache-Control": "private, no-store" };

function rawJsonResponse(json: string, status = 200, extra: Record<string, string> = {}) {
  return new Response(json, { status, headers: { ...JSON_HEADERS, ...extra } });
}

function jsonResponse(payload: unknown, status = 200, extra: Record<string, string> = {}) {
  return rawJsonResponse(JSON.stringify(payload), status, extra);
}

function rpcError(id: string | number | null, code: number, message: string) {
  return { jsonrpc: "2.0", id, error: { code, message } };
}

async function handleMessage(raw: unknown, signal: AbortSignal) {
  const message = classifyMessage(raw);
  if (message.kind === "notification" || message.kind === "response") return null;
  if (message.kind === "invalid") return rpcError(message.id, -32600, message.message);
  return dispatchRpc(message.request, signal);
}

function allowedOriginsFor(request: Request) {
  return buildAllowedOrigins({
    allowedOrigins: serverEnv("MCP_ALLOWED_ORIGINS"),
    dashboardUrl: serverEnv("DASHBOARD_URL"),
    devRequestUrl: request.url,
    isDev,
  });
}

export async function handleMcpRequest(
  request: Request,
  authenticate: (request: Request) => Promise<McpAuthResult> = authenticateMcpRequest,
): Promise<Response> {
  if (!originAllowed(request, allowedOriginsFor(request))) {
    return jsonResponse(rpcError(null, -32001, "Cross-origin MCP requests are not allowed"), 403);
  }

  const auth = await authenticate(request);
  if (!auth.ok) {
    return jsonResponse(rpcError(null, -32001, auth.error), auth.status, { "WWW-Authenticate": 'Bearer realm="ardia-dashboard-mcp"' });
  }

  const unsupported = unsupportedProtocolHeader(request);
  if (unsupported) return jsonResponse(rpcError(null, -32600, unsupported), 400);

  if (request.method !== "POST") {
    return new Response(null, { status: 405, headers: { ...EMPTY_HEADERS, Allow: "POST" } });
  }

  if (!isJsonContentType(request)) {
    return jsonResponse(rpcError(null, -32600, "Unsupported Media Type: Content-Type must be application/json"), 415);
  }

  const contentLength = Number(request.headers.get("content-length"));
  if (Number.isFinite(contentLength) && contentLength > MAX_MCP_REQUEST_BYTES) {
    return jsonResponse(rpcError(null, -32600, `Request body exceeds the ${Math.round(MAX_MCP_REQUEST_BYTES / 1024)} KB limit`), 413);
  }

  let rawBody: string;
  try {
    rawBody = await readCappedText(request.body, MAX_MCP_REQUEST_BYTES, `Request body exceeds the ${Math.round(MAX_MCP_REQUEST_BYTES / 1024)} KB limit`);
  } catch (err) {
    if (err instanceof BodyTooLargeError) {
      return jsonResponse(rpcError(null, -32600, err.message), 413);
    }
    return jsonResponse(rpcError(null, -32700, "Parse error"), 400);
  }

  let body: unknown;
  try {
    body = JSON.parse(rawBody);
  } catch {
    return jsonResponse(rpcError(null, -32700, "Parse error"), 400);
  }

  if (Array.isArray(body)) {
    if (!allowsBatching(request)) {
      return jsonResponse(rpcError(null, -32600, "Invalid Request: JSON-RPC batching is not supported in protocol version 2025-06-18"), 400);
    }
    if (!body.length) return jsonResponse(rpcError(null, -32600, "Invalid Request: empty batch"), 400);
    if (body.length > MAX_BATCH_MESSAGES) {
      return jsonResponse(rpcError(null, -32600, `Invalid Request: batches are limited to ${MAX_BATCH_MESSAGES} messages`), 400);
    }
    const serializedParts: string[] = [];
    const overflowMessage = `Batch response exceeds the ${Math.round(MAX_MCP_RESPONSE_BYTES / 1_048_576)} MB limit; split the batch or narrow your queries.`;
    const errorReserveBytes = 512 * body.length;
    let totalBytes = 2;
    let overflowed = false;
    for (let idx = 0; idx < body.length; idx++) {
      const item = body[idx];
      if (overflowed) {
        const skipped = classifyMessage(item);
        const errJson =
          skipped.kind === "request"
            ? JSON.stringify(rpcError(skipped.request.id, -32000, overflowMessage))
            : skipped.kind === "invalid"
              ? JSON.stringify(rpcError(skipped.id, -32600, skipped.message))
              : null;
        if (!errJson) continue;
        const sep = serializedParts.length ? 1 : 0;
        const bytes = Buffer.byteLength(errJson, "utf8") + sep;
        if (totalBytes + bytes > MAX_MCP_RESPONSE_BYTES) {
          return jsonResponse(rpcError(null, -32000, overflowMessage));
        }
        serializedParts.push(errJson);
        totalBytes += bytes;
        continue;
      }
      const response = await handleMessage(item, request.signal);
      if (!response) continue;
      const separator = serializedParts.length ? 1 : 0;
      let serialized = JSON.stringify(response);
      const remainingReserve = Math.min(errorReserveBytes, 512 * (body.length - idx - 1));
      if (totalBytes + Buffer.byteLength(serialized, "utf8") + separator + remainingReserve > MAX_MCP_RESPONSE_BYTES) {
        overflowed = true;
        serialized = JSON.stringify(rpcError(response.id ?? null, -32000, overflowMessage));
        if (totalBytes + Buffer.byteLength(serialized, "utf8") + separator > MAX_MCP_RESPONSE_BYTES) {
          return jsonResponse(rpcError(null, -32000, overflowMessage));
        }
      }
      serializedParts.push(serialized);
      totalBytes += Buffer.byteLength(serialized, "utf8") + separator;
    }
    if (!serializedParts.length) return new Response(null, { status: 202, headers: EMPTY_HEADERS });
    return rawJsonResponse(`[${serializedParts.join(",")}]`);
  }

  const response = await handleMessage(body, request.signal);
  if (!response) return new Response(null, { status: 202, headers: EMPTY_HEADERS });
  const serialized = JSON.stringify(response);
  if (Buffer.byteLength(serialized, "utf8") > MAX_MCP_RESPONSE_BYTES) {
    return jsonResponse(rpcError(response.id ?? null, -32000, `Response exceeds the ${Math.round(MAX_MCP_RESPONSE_BYTES / 1_048_576)} MB limit; narrow your query.`));
  }
  return rawJsonResponse(serialized);
}
