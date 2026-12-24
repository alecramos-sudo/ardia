import { createMiddleware, createServerFn } from "@tanstack/react-start";
import { getRequest, setResponseHeader, setResponseStatus } from "@tanstack/react-start/server";
import type { SectionData, SectionName } from "../server/sections";
import {
  COHORT_OUTCOMES,
  CORRELATION_METRICS,
  CORRELATION_SEGMENTS,
  TIMESERIES_METRICS,
  type CohortOutcomeId,
  type CorrelationMetricId,
  type SegmentId,
  type TimeSeriesMetricId,
} from "./correlations";
import { parseRange } from "./range";
import { parseZone } from "./zone";
import { parseConditions, parseMatch, REPLAY_SORTS, type ReplaySort } from "./replay-query";
import { SECTION_NAMES } from "./section-names";

const noStore = createMiddleware({ type: "function" }).server(async ({ next }) => {
  setResponseHeader("Cache-Control", "private, no-store");
  return next();
});

export const requireAllowed = createMiddleware({ type: "function" })
  .middleware([noStore])
  .server(async ({ next }) => {
    const { currentViewer } = await import("../server/auth");
    const viewer = await currentViewer();
    if (viewer.state !== "allowed") {
      setResponseStatus(viewer.state === "signed-out" ? 401 : 403);
      throw new Error(viewer.state === "signed-out" ? "Sign in required" : "Not allowed");
    }
    return next({ context: { email: viewer.email } });
  });

export const getViewer = createServerFn({ method: "POST" })
  .middleware([noStore])
  .handler(async () => {
    const { currentViewer } = await import("../server/auth");
    return currentViewer();
  });

export const getSection = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { section: string; range?: string; zone?: string }) => {
    if (!SECTION_NAMES.includes(input?.section as SectionName)) throw new Error("Unknown section");
    return { section: input.section as SectionName, range: parseRange(input.range), zone: parseZone(input.zone) };
  })
  .handler(async ({ data }) => {
    const { sections } = await import("../server/sections");
    const loader = sections[data.section] as (range: typeof data.range, signal?: AbortSignal, zone?: string) => Promise<unknown>;
    return (await loader(data.range, getRequest().signal, data.zone)) as object;
  });

export async function fetchSection<N extends SectionName>(section: N, range: string, zone: string, signal?: AbortSignal): Promise<SectionData<N>> {
  return (await getSection({ data: { section, range, zone }, signal })) as SectionData<N>;
}

export const getCorrelationMetrics = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { range?: string; x?: string; y?: string; segment?: string }) => ({
    range: parseRange(input?.range),
    x: (CORRELATION_METRICS.some((m) => m.id === input?.x) ? input!.x : "tabs") as CorrelationMetricId,
    y: (CORRELATION_METRICS.some((m) => m.id === input?.y) ? input!.y : "total_mb") as CorrelationMetricId,
    segment: (CORRELATION_SEGMENTS.some((s) => s.id === input?.segment) ? input!.segment : "channel") as SegmentId,
  }))
  .handler(async ({ data }) => {
    const { correlateMetrics } = await import("../server/sections/correlations");
    return correlateMetrics(data, getRequest().signal);
  });

export const getCorrelationCohorts = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { range?: string; outcome?: string }) => ({
    range: parseRange(input?.range),
    outcome: (COHORT_OUTCOMES.some((o) => o.id === input?.outcome) ? input!.outcome : "retained_2d") as CohortOutcomeId,
  }))
  .handler(async ({ data }) => {
    const { correlateCohorts } = await import("../server/sections/correlations");
    return correlateCohorts(data, getRequest().signal);
  });

export const getCorrelationTimeSeries = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { range?: string; left?: string; right?: string }) => ({
    range: parseRange(input?.range),
    left: (TIMESERIES_METRICS.some((m) => m.id === input?.left) ? input!.left : "site_mac_visitors") as TimeSeriesMetricId,
    right: (TIMESERIES_METRICS.some((m) => m.id === input?.right) ? input!.right : "new_installs") as TimeSeriesMetricId,
  }))
  .handler(async ({ data }) => {
    const { correlateTimeSeries } = await import("../server/sections/correlations");
    return correlateTimeSeries(data, getRequest().signal);
  });

export const runWorkbenchQuery = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { sql: string; maxRows?: number }) => ({
    sql: String(input?.sql ?? ""),
    maxRows: Math.max(1, Math.min(2000, Math.floor(Number(input?.maxRows) || 200))),
  }))
  .handler(async ({ data }) => {
    const { runAdminQuery } = await import("../server/mcp-server");
    return runAdminQuery(data.sql, { maxRows: data.maxRows, source: "workbench", signal: getRequest().signal });
  });

export const explainWorkbenchQuery = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { sql: string }) => ({ sql: String(input?.sql ?? "") }))
  .handler(async ({ data }) => {
    const { validateReadOnlySql } = await import("../server/mcp-sql");
    const { queryWithMeta, str } = await import("../server/clickhouse");
    const checked = validateReadOnlySql(data.sql);
    if (!checked.ok) throw new Error(checked.error);
    if (checked.leadingKeyword !== "SELECT" && checked.leadingKeyword !== "WITH") {
      throw new Error("EXPLAIN requires a SELECT or WITH query");
    }
    const res = await queryWithMeta(`EXPLAIN indexes = 1 ${checked.sql}`, { maxResultRows: 500, timeoutSeconds: 15, source: "workbench", signal: getRequest().signal, label: "workbench:EXPLAIN" });
    return { plan: res.rows.map((r) => str(r[0])).join("\n"), hints: checked.hints, serverMs: res.serverMs };
  });

export const getExplorerSchema = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .handler(async () => {
    const { runSchemaInspection, MCP_TOOLS } = await import("../server/mcp-server");
    const schema = await runSchemaInspection(undefined, undefined, getRequest().signal);
    return {
      schema,
      tools: MCP_TOOLS.map((t) => ({ name: t.name, description: t.description })),
    };
  });

export const getExplorerEvents = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .handler(async () => {
    const { runEventsInspection } = await import("../server/mcp-server");
    return runEventsInspection(undefined, 7, 30, getRequest().signal);
  });

export const getEventSchema = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { event: string }) => ({ event: String(input?.event ?? "") }))
  .handler(async ({ data }) => {
    const { runEventsInspection } = await import("../server/mcp-server");
    return runEventsInspection(data.event, 7, 40, getRequest().signal);
  });

export const mintAdminMcpToken = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { ttlDays?: number }) => ({
    ttlDays: Math.max(1, Math.min(90, Math.floor(Number(input?.ttlDays) || 30))),
  }))
  .handler(async ({ data, context }) => {
    const { mintMcpToken } = await import("../server/mcp-auth");
    const { currentUserId } = await import("../server/auth");
    const userId = await currentUserId();
    if (!userId) throw new Error("Sign in required");
    return mintMcpToken(context.email, userId, data.ttlDays * 86_400);
  });

export type ReplayListInput = {
  range?: string;
  page?: number;
  conditions?: unknown;
  match?: string;
  sort?: string;
};

export const getReplays = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: ReplayListInput) => ({
    range: parseRange(input?.range ?? "30d"),
    page: Math.max(1, Math.min(10_000, Math.floor(Number(input?.page) || 1))),
    conditions: parseConditions(input?.conditions),
    match: parseMatch(input?.match),
    sort: (REPLAY_SORTS as readonly string[]).includes(input?.sort ?? "") ? (input!.sort as ReplaySort) : "newest",
  }))
  .handler(async ({ data }) => {
    const { listReplays } = await import("../server/replays");
    return listReplays(data, getRequest().signal);
  });

export const getReplay = createServerFn({ method: "POST" })
  .middleware([requireAllowed])
  .validator((input: { sessionId: string }) => {
    const id = String(input?.sessionId ?? "").toLowerCase();
    if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(id)) throw new Error("Not a session id");
    return { sessionId: id };
  })
  .handler(async ({ data }) => {
    const { getReplay: load } = await import("../server/replays");
    return load(data.sessionId, getRequest().signal);
  });
