import {
  COHORT_OUTCOMES,
  alignDailySeries,
  cohortRetentionRule,
  interpretCorrelation,
  metricDef,
  pearsonWithCount,
  scoreCohortFactors,
  tsMetricDef,
  type CohortCorrelationRequest,
  type CohortOutcomeId,
  type CorrelationMetricId,
  type ScatterCorrelationRequest,
  type SegmentId,
  type TimeSeriesCorrelationRequest,
  type TimeSeriesMetricId,
} from "../../lib/correlations";
import { windowFor } from "../../lib/range";
import { num, query, str } from "../clickhouse";
import { dayBuckets, floorDay } from "../series";
import { OTEL_APP_SOURCE, OTEL_DAILY, OTEL_MAC, OTEL_SITE, at, otelDateSpan, otelDayBucket, otelLogs } from "../sql";

const MIN_SEGMENT_PAIRS = 10;
const MIN_SERIES_DAYS = 14;
const DAY_MS = 86_400_000;

const APP_ACTIVITY_EVENTS = ["app_launched", "perf_launch", "app_session_ended", "perf_memory"] as const;
const APP_ACTIVITY_IN = APP_ACTIVITY_EVENTS.map((e) => `'${e}'`).join(", ");

type MetricSql = {
  events: readonly string[];
  expr: string;
  filter: string;
  agg: "median" | "count" | "uniqDays";
};

const METRIC_SQL: Record<CorrelationMetricId, MetricSql> = {
  tabs: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['tabs'])", filter: "toFloat64OrZero(LogAttributes['tabs']) > 0 AND toFloat64OrZero(LogAttributes['tabs']) <= 500", agg: "median" },
  total_mb: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['total_mb'])", filter: "toFloat64OrZero(LogAttributes['total_mb']) > 0 AND toFloat64OrZero(LogAttributes['total_mb']) <= 65536", agg: "median" },
  gpu_mb: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['gpu_mb'])", filter: "toFloat64OrZero(LogAttributes['gpu_mb']) > 0 AND toFloat64OrZero(LogAttributes['gpu_mb']) <= 16384", agg: "median" },
  browser_cpu_pct: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['browser_cpu_pct'])", filter: "LogAttributes['browser_cpu_pct'] != '' AND toFloat64OrZero(LogAttributes['browser_cpu_pct']) >= 0 AND toFloat64OrZero(LogAttributes['browser_cpu_pct']) <= 400", agg: "median" },
  wakeups_per_s: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['browser_wakeups_per_s'])", filter: "LogAttributes['browser_wakeups_per_s'] != '' AND toFloat64OrZero(LogAttributes['browser_wakeups_per_s']) >= 0 AND toFloat64OrZero(LogAttributes['browser_wakeups_per_s']) <= 10000", agg: "median" },
  uptime_hours: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['uptime_hours'])", filter: "LogAttributes['uptime_hours'] != '' AND toFloat64OrZero(LogAttributes['uptime_hours']) >= 0 AND toFloat64OrZero(LogAttributes['uptime_hours']) <= 720", agg: "median" },
  renderer_processes: { events: ["perf_memory"], expr: "toFloat64OrZero(LogAttributes['renderer_processes'])", filter: "toFloat64OrZero(LogAttributes['renderer_processes']) > 0 AND toFloat64OrZero(LogAttributes['renderer_processes']) <= 200", agg: "median" },
  warm_launch_ms: { events: ["perf_launch"], expr: "toFloat64OrZero(LogAttributes['usable_ms'])", filter: "LogAttributes['first_of_version'] = 'false' AND LogAttributes['cold'] != 'true' AND toFloat64OrZero(LogAttributes['usable_ms']) > 0 AND toFloat64OrZero(LogAttributes['usable_ms']) < 60000", agg: "median" },
  omnibox_p50_ms: { events: ["perf_omnibox"], expr: "toFloat64OrZero(LogAttributes['p50_ms'])", filter: "toFloat64OrZero(LogAttributes['p50_ms']) > 0 AND toFloat64OrZero(LogAttributes['p50_ms']) < 10000", agg: "median" },
  omnibox_p95_ms: { events: ["perf_omnibox"], expr: "toFloat64OrZero(LogAttributes['p95_ms'])", filter: "toFloat64OrZero(LogAttributes['p95_ms']) > 0 AND toFloat64OrZero(LogAttributes['p95_ms']) < 20000", agg: "median" },
  profile_switch_ms: { events: ["profile_switched"], expr: "toFloat64OrZero(LogAttributes['switch_ms'])", filter: "toFloat64OrZero(LogAttributes['switch_ms']) > 0 AND toFloat64OrZero(LogAttributes['switch_ms']) < 30000", agg: "median" },
  tab_switch_p95_ms: { events: ["perf_journeys"], expr: "toFloat64OrZero(LogAttributes['j3_total_p95'])", filter: "toFloat64OrZero(LogAttributes['j3_total_p95']) > 0 AND toFloat64OrZero(LogAttributes['j3_total_p95']) < 10000", agg: "median" },
  new_tab_p95_ms: { events: ["perf_journeys"], expr: "toFloat64OrZero(LogAttributes['j2_typeable_p95'])", filter: "toFloat64OrZero(LogAttributes['j2_typeable_p95']) > 0 AND toFloat64OrZero(LogAttributes['j2_typeable_p95']) < 10000", agg: "median" },
  nav_fcp_p95_ms: { events: ["perf_journeys"], expr: "toFloat64OrZero(LogAttributes['j4_fcp_p95'])", filter: "toFloat64OrZero(LogAttributes['j4_fcp_p95']) > 0 AND toFloat64OrZero(LogAttributes['j4_fcp_p95']) < 30000", agg: "median" },
  session_minutes: { events: ["app_session_ended"], expr: "toFloat64OrZero(LogAttributes['duration_minutes'])", filter: "toFloat64OrZero(LogAttributes['duration_minutes']) > 0 AND toFloat64OrZero(LogAttributes['duration_minutes']) < 4320", agg: "median" },
  freeze_ms: { events: ["app_freeze"], expr: "toFloat64OrZero(LogAttributes['freeze_ms'])", filter: "LogAttributes['freeze_ongoing'] != 'true' AND toFloat64OrZero(LogAttributes['freeze_ms']) > 0 AND toFloat64OrZero(LogAttributes['freeze_ms']) < 120000", agg: "median" },
  active_days: { events: APP_ACTIVITY_EVENTS, expr: "1", filter: "1", agg: "uniqDays" },
  crashes: { events: ["$exception"], expr: "1", filter: "LogAttributes['source'] = 'native_crash'", agg: "count" },
  freezes: { events: ["app_freeze"], expr: "1", filter: "LogAttributes['freeze_ongoing'] != 'true'", agg: "count" },
  command_bar_opens: { events: ["command_bar_opened"], expr: "1", filter: "1", agg: "count" },
  split_views: { events: ["split_view_opened"], expr: "1", filter: "1", agg: "count" },
};

function segmentExpr(segment: SegmentId): string {
  if (segment === "channel") return "if(position(toString(AppVersion), '-nightly') > 0, 'Nightly', 'Stable')";
  if (segment === "arch") return "multiIf(LogAttributes['arch'] = 'arm64', 'Apple Silicon', LogAttributes['arch'] = 'x86_64', 'Intel', 'Unknown')";
  if (segment === "os_major") return "if(LogAttributes['$os_version'] != '', concat('macOS ', splitByChar('.', LogAttributes['$os_version'])[1]), if(Os != '', toString(Os), 'Unknown'))";
  if (segment === "version") return "if(AppVersion != '', toString(AppVersion), 'Unknown')";
  return "'All'";
}

function eventMatch(spec: MetricSql): string {
  return `Event IN (${spec.events.map((e) => `'${e}'`).join(", ")})`;
}

function aggSql(spec: MetricSql, alias: string): string {
  if (spec.agg === "uniqDays") return `toFloat64(uniqIf(toDate(Timestamp), ${eventMatch(spec)} AND (${spec.filter}))) AS ${alias}`;
  if (spec.agg === "count") return `toFloat64(countIf(${eventMatch(spec)} AND (${spec.filter}))) AS ${alias}`;
  return `quantileIf(0.5)(${spec.expr}, ${eventMatch(spec)} AND (${spec.filter})) AS ${alias}`;
}

export async function correlateMetrics(input: ScatterCorrelationRequest, signal?: AbortSignal) {
  const w = windowFor(input.range);
  const xDef = metricDef(input.x);
  const yDef = metricDef(input.y);
  const xSql = METRIC_SQL[xDef.id];
  const ySql = METRIC_SQL[yDef.id];
  const span = otelDateSpan(w.start);
  const logs = otelLogs(w.start);
  const seg = segmentExpr(input.segment);
  const sameSample = eventMatch(xSql) === eventMatch(ySql) && xSql.agg === "median" && ySql.agg === "median";
  const bothCount = xSql.agg === "count" && ySql.agg === "count";
  const scannedEvents = bothCount ? [...new Set([...xSql.events, ...ySql.events, ...APP_ACTIVITY_EVENTS])] : [...new Set([...xSql.events, ...ySql.events])];

  const pairsCte = sameSample
    ? `SELECT
         Uuid AS sample_key,
         DistinctId AS owner,
         ${xSql.expr} AS x,
         ${ySql.expr} AS y,
         ${seg} AS seg
       FROM ${logs}
       WHERE ${eventMatch(xSql)} AND ${OTEL_APP_SOURCE} AND ${span} AND DistinctId != ''
         AND (${xSql.filter}) AND (${ySql.filter})`
    : `SELECT sample_key, sample_key AS owner, x, y, seg
       FROM (
         SELECT
           DistinctId AS sample_key,
           ${aggSql(xSql, "x")},
           ${aggSql(ySql, "y")},
           any(${seg}) AS seg,
           countIf(${eventMatch(xSql)} AND (${xSql.filter})) AS nx,
           countIf(${eventMatch(ySql)} AND (${ySql.filter})) AS ny,
           countIf(Event IN (${APP_ACTIVITY_IN})) AS active
         FROM ${logs}
         WHERE Event IN (${scannedEvents.map((e) => `'${e}'`).join(", ")})
           AND ${OTEL_APP_SOURCE} AND ${span} AND DistinctId != ''
         GROUP BY DistinctId
         HAVING ${bothCount ? "(active > 0 OR nx > 0 OR ny > 0)" : `(${xSql.agg === "count" ? "1" : "nx > 0"}) AND (${ySql.agg === "count" ? "1" : "ny > 0"}) AND (nx > 0 OR ny > 0)`}
       )
       WHERE isFinite(x) AND isFinite(y)`;

  const statsSql = `WITH pairs AS (${pairsCte})
    SELECT
      count(),
      corr(x, y),
      avg(x),
      avg(y),
      quantile(0.5)(x),
      quantile(0.5)(y),
      quantile(0.02)(x),
      quantile(0.98)(x),
      covarPop(x, y),
      varPop(x),
      uniq(owner)
    FROM pairs`;

  const segSql = `WITH pairs AS (${pairsCte})
    SELECT seg, count() AS n, if(count() >= ${MIN_SEGMENT_PAIRS}, corr(x, y), nan) AS r, quantile(0.5)(x) AS mx, quantile(0.5)(y) AS my, quantile(0.9)(y) AS p90y, uniq(owner) AS owners
    FROM pairs
    GROUP BY seg
    ORDER BY n DESC
    LIMIT 8`;

  const sampleSql = `WITH pairs AS (${pairsCte})
    SELECT x, y, seg
    FROM pairs
    ORDER BY cityHash64(sample_key)
    LIMIT 280`;

  const userLevelSql = `WITH pairs AS (${pairsCte})
    SELECT seg, corr(ux, uy), count()
    FROM (SELECT owner, seg, quantile(0.5)(x) AS ux, quantile(0.5)(y) AS uy FROM pairs GROUP BY owner, seg)
    GROUP BY seg`;
  const userOverallSql = `WITH pairs AS (${pairsCte})
    SELECT corr(ux, uy), count()
    FROM (SELECT owner, quantile(0.5)(x) AS ux, quantile(0.5)(y) AS uy FROM pairs GROUP BY owner)`;

  const [[statRow], segRows, sampleRows, userSegRows, [userRow]] = await Promise.all([
    query(statsSql, signal),
    query(segSql, signal),
    query(sampleSql, signal),
    sameSample ? query(userLevelSql, signal) : Promise.resolve([] as unknown[][]),
    sameSample ? query(userOverallSql, signal) : Promise.resolve([[]] as unknown[][]),
  ]);

  const n = num(statRow?.[0]);
  const rawR = statRow?.[1];
  const r = rawR !== null && rawR !== undefined && Number.isFinite(Number(rawR)) ? Number(rawR) : null;
  const meanX = num(statRow?.[2]);
  const meanY = num(statRow?.[3]);
  const medianX = num(statRow?.[4]);
  const medianY = num(statRow?.[5]);
  const minX = num(statRow?.[6]);
  const maxX = num(statRow?.[7]);
  const cov = num(statRow?.[8]);
  const varX = num(statRow?.[9]);
  const people = num(statRow?.[10]);
  const slope = varX > 0 ? cov / varX : null;
  const intercept = slope !== null ? meanY - slope * meanX : null;

  const spanX = Math.max(maxX - minX, 1e-6);
  const binCount = 10;
  const stepX = spanX / binCount;
  const binnedSql = n > 0
    ? `WITH pairs AS (${pairsCte})
       SELECT
         least(${binCount - 1}, greatest(0, toInt32(floor((x - ${minX}) / ${stepX})))) AS b,
         count() AS n,
         avg(x) AS ax,
         quantile(0.25)(y) AS p25,
         quantile(0.5)(y) AS p50,
         quantile(0.9)(y) AS p90
       FROM pairs
       WHERE x >= ${minX} AND x <= ${maxX}
       GROUP BY b
       ORDER BY b`
    : null;

  const binRows = binnedSql ? await query(binnedSql, signal) : [];

  const bins = binRows.map((row) => {
    const idx = num(row[0]);
    return {
      bucket: idx,
      from: minX + idx * stepX,
      to: minX + (idx + 1) * stepX,
      xMid: num(row[2]),
      count: num(row[1]),
      p25: num(row[3]),
      p50: num(row[4]),
      p90: num(row[5]),
    };
  });

  const finiteOrNull = (value: unknown) => (value !== null && value !== undefined && Number.isFinite(Number(value)) ? Number(value) : null);
  const userR = sameSample ? finiteOrNull(userRow?.[0]) : r;
  const userCount = sameSample ? num(userRow?.[1]) : n;
  const userSegments = new Map(userSegRows.map((row) => [str(row[0]) || "Unknown", { r: finiteOrNull(row[1]), n: num(row[2]) }]));

  const segments = segRows.map((row) => {
    const segR = finiteOrNull(row[2]);
    const segment = str(row[0]) || "Unknown";
    const perUser = sameSample ? userSegments.get(segment) : { r: segR, n: num(row[1]) };
    return {
      segment,
      count: num(row[1]),
      people: num(row[6]),
      r: perUser?.r ?? null,
      sampleR: segR,
      significant: interpretCorrelation(perUser?.r ?? null, perUser?.n ?? 0).significant,
      medianX: num(row[3]),
      medianY: num(row[4]),
      p90Y: num(row[5]),
    };
  });

  const points = sampleRows.map((row) => ({
    x: num(row[0]),
    y: num(row[1]),
    segment: str(row[2]) || "All",
  }));

  return {
    range: input.range,
    granularity: sameSample ? ("sample" as const) : ("user" as const),
    x: xDef,
    y: yDef,
    segment: input.segment,
    n,
    r,
    rSquared: r !== null ? r * r : null,
    slope,
    intercept,
    meanX,
    meanY,
    medianX,
    medianY,
    people,
    userR,
    userCount,
    interpretation: sameSample ? interpretCorrelation(userR, userCount, 1, "users (per-user medians)") : interpretCorrelation(r, n, 1, "users"),
    bins,
    segments,
    points,
    sql: statsSql.replace(/\s+\n/g, "\n").trim(),
  };
}

type FeatureSpec = { key: string; label: string; group: string; sql: (cond: string) => string };

export const FEATURES: readonly FeatureSpec[] = [
  { key: "cmd_bar", label: "Used Command Bar", group: "Power workflows", sql: (c) => `maxIf(Event = 'command_bar_opened', ${c})` },
  { key: "split_view", label: "Opened Split View", group: "Power workflows", sql: (c) => `maxIf(Event = 'split_view_opened', ${c})` },
  { key: "pip", label: "Used Picture-in-Picture", group: "Media", sql: (c) => `maxIf(Event = 'pip_shown', ${c})` },
  { key: "profile_switch", label: "Switched profiles", group: "Power workflows", sql: (c) => `maxIf(Event = 'profile_switched', ${c})` },
  { key: "settings", label: "Opened settings", group: "Personalization", sql: (c) => `maxIf(Event = 'settings_section_opened', ${c})` },
  {
    key: "extensions",
    label: "Loaded extensions",
    group: "Ecosystem",
    sql: (c) => `maxIf((Event = 'extensions_loaded' AND toUInt32OrZero(LogAttributes['enabled']) > 0) OR Event = 'extension_installed', ${c})`,
  },
  { key: "sync", label: "Enabled Sync", group: "Ecosystem", sql: (c) => `maxIf(Event = 'sync_toggled' AND LogAttributes['on'] = 'true', ${c})` },
  { key: "translate", label: "Used Translate", group: "Features", sql: (c) => `maxIf(Event = 'translate_used', ${c})` },
  { key: "power_launches", label: "Frequent launches (5+)", group: "Engagement", sql: (c) => `toUInt8(countIf(Event = 'app_launched' AND (${c})) >= 5)` },
  { key: "updated", label: "Updated Ardia", group: "Release", sql: (c) => `maxIf(Event = 'app_updated', ${c})` },
  { key: "nightly", label: "On Nightly channel", group: "Release", sql: (c) => `maxIf(position(toString(AppVersion), '-nightly') > 0, ${c})` },
  { key: "cli", label: "Used Ardia CLI", group: "Developer", sql: (c) => `maxIf(ServiceName = 'ardia-cli', ${c})` },
];

export const OUTCOME_SQL: Record<CohortOutcomeId, string> = {
  retained_2d: `uniqIf(toDate(Timestamp), Event IN (${APP_ACTIVITY_IN})) >= 2`,
  retained_4d: `uniqIf(toDate(Timestamp), Event IN (${APP_ACTIVITY_IN})) >= 4`,
  long_session: "maxIf(toFloat64OrZero(LogAttributes['duration_minutes']), Event = 'app_session_ended') >= 30",
  updated: "max(Event = 'app_updated') = 1",
  had_freeze: "max(Event = 'app_freeze') = 1",
  had_crash: "max(Event = '$exception' AND LogAttributes['source'] = 'native_crash') = 1",
};

const OUTCOME_FEATURE: Partial<Record<CohortOutcomeId, string>> = { updated: "updated" };

export const COHORT_EVENTS = [
  ...APP_ACTIVITY_EVENTS,
  "app_updated",
  "app_freeze",
  "$exception",
  "command_bar_opened",
  "split_view_opened",
  "pip_shown",
  "profile_switched",
  "settings_section_opened",
  "extensions_loaded",
  "extension_installed",
  "sync_toggled",
  "translate_used",
  "cli_command",
];

export async function correlateCohorts(input: CohortCorrelationRequest, signal?: AbortSignal) {
  const w = windowFor(input.range);
  const outcomeDef = COHORT_OUTCOMES.find((o) => o.id === input.outcome) ?? COHORT_OUTCOMES[0]!;
  const span = otelDateSpan(w.start);
  const logs = otelLogs(w.start);
  const eventList = COHORT_EVENTS.map((e) => `'${e}'`).join(", ");

  const calendarDays = w.step === "day" ? w.buckets.length : Math.max(1, Math.floor((w.end - w.start) / DAY_MS));
  const { retentionDays, followUpDays, minDays, recommendedRange, tooShort } = cohortRetentionRule(outcomeDef.id, calendarDays);
  if (retentionDays !== undefined && tooShort) {
    return {
      range: input.range,
      outcome: outcomeDef,
      totalUsers: 0,
      totalOutcome: 0,
      baselineRate: 0,
      factors: [],
      note: `${outcomeDef.label} needs a range of at least ${minDays} calendar days so every user has time to come back. Pick ${recommendedRange} or longer.`,
      sql: "",
    };
  }
  const features = FEATURES.filter((f) => f.key !== OUTCOME_FEATURE[outcomeDef.id] && !(retentionDays !== undefined && f.key === "power_launches"));
  const exposureCond = retentionDays !== undefined ? "toDate(Timestamp) = base.first_day" : "1";
  const featureSelects = features.map((f) => `${f.sql(exposureCond)} AS f_${f.key}`).join(",\n        ");
  const aggSelects = features
    .map((f) => `countIf(f_${f.key} = 1), countIf(f_${f.key} = 1 AND outcome = 1), countIf(f_${f.key} = 0), countIf(f_${f.key} = 0 AND outcome = 1)`)
    .join(",\n      ");

  const sql =
    retentionDays !== undefined
      ? `WITH base AS (
        SELECT DistinctId AS base_id, min(toDate(Timestamp)) AS first_day
        FROM ${logs}
        WHERE Event IN (${APP_ACTIVITY_IN})
          AND ${OTEL_APP_SOURCE}
          AND ${span}
          AND DistinctId != ''
        GROUP BY DistinctId
        HAVING first_day + ${followUpDays} < least(toDate(${at(w.end)}), today())
      )
      SELECT
        count(),
        countIf(outcome = 1),
        ${aggSelects}
      FROM (
        SELECT
          DistinctId,
          toUInt8(uniqIf(toDate(Timestamp), Event IN (${APP_ACTIVITY_IN}) AND ${OTEL_APP_SOURCE} AND toDate(Timestamp) > base.first_day AND toDate(Timestamp) <= base.first_day + ${followUpDays}) >= ${retentionDays - 1}) AS outcome,
          ${featureSelects}
        FROM ${logs}
        INNER JOIN base ON base.base_id = DistinctId
        WHERE Event IN (${eventList})
          AND (${OTEL_APP_SOURCE} OR (ServiceName = 'ardia-cli' AND ServiceVersion != '0.0.0-selftest'))
          AND ${span}
          AND DistinctId != ''
        GROUP BY DistinctId
      )`
      : `SELECT
        count(),
        countIf(outcome = 1),
        ${aggSelects}
      FROM (
        SELECT
          DistinctId,
          toUInt8(${OUTCOME_SQL[outcomeDef.id]}) AS outcome,
          ${featureSelects}
        FROM ${logs}
        WHERE Event IN (${eventList})
          AND (${OTEL_APP_SOURCE} OR (ServiceName = 'ardia-cli' AND ServiceVersion != '0.0.0-selftest'))
          AND ${span}
          AND DistinctId != ''
        GROUP BY DistinctId
        HAVING countIf(Event IN (${APP_ACTIVITY_IN}) AND ${OTEL_APP_SOURCE}) > 0
      )`;

  const [row] = await query(sql, signal);
  const totalUsers = num(row?.[0]);
  const totalOutcome = num(row?.[1]);
  const baselineRate = totalUsers > 0 ? totalOutcome / totalUsers : 0;

  const rawFactors = features.map((f, idx) => {
    const base = 2 + idx * 4;
    return {
      key: f.key,
      label: f.label,
      group: f.group,
      withCount: num(row?.[base]),
      withOutcome: num(row?.[base + 1]),
      withoutCount: num(row?.[base + 2]),
      withoutOutcome: num(row?.[base + 3]),
    };
  });
  const factors = scoreCohortFactors(rawFactors, totalUsers);

  return {
    range: input.range,
    outcome: outcomeDef,
    totalUsers,
    totalOutcome,
    baselineRate,
    factors,
    note:
      retentionDays !== undefined
        ? `Behavior on each user's first active day in the range predicting activity on the ${followUpDays} days after it. Every user gets the same ${followUpDays}-day follow-up, so only users whose follow-up ended before today are counted; p-values are Holm–Bonferroni adjusted.`
        : "Same-window behavioral associations (not causal); p-values are Holm–Bonferroni adjusted.",
    sql: sql.replace(/\s+\n/g, "\n").trim(),
  };
}

async function fetchTimeSeries(metric: TimeSeriesMetricId, startMs: number, signal?: AbortSignal): Promise<Map<number, number>> {
  const span = otelDateSpan(startMs);
  const logs = otelLogs(startMs);
  let sql: string;
  switch (metric) {
    case "dau":
      sql = `SELECT ${otelDayBucket} AS d, count() FROM ${otelLogs(startMs, { final: true })} WHERE ${OTEL_DAILY} AND ${span} GROUP BY d`;
      break;
    case "new_installs":
      sql = `SELECT ${otelDayBucket} AS d, countIf(LogAttributes['first'] = 'true') FROM ${otelLogs(startMs, { final: true })} WHERE ${OTEL_DAILY} AND ${span} GROUP BY d`;
      break;
    case "site_visitors":
      sql = `SELECT ${otelDayBucket} AS d, uniq(DistinctId) FROM ${logs} WHERE Event = '$pageview' AND ${OTEL_SITE} AND ${span} GROUP BY d`;
      break;
    case "site_mac_visitors":
      sql = `SELECT ${otelDayBucket} AS d, uniq(DistinctId) FROM ${logs} WHERE Event = '$pageview' AND ${OTEL_SITE} AND ${OTEL_MAC} AND ${span} GROUP BY d`;
      break;
    case "downloads":
      sql = `SELECT ${otelDayBucket} AS d, uniq(DistinctId) FROM ${logs} WHERE Event = 'download_clicked' AND ${OTEL_SITE} AND ${span} GROUP BY d`;
      break;
    case "crashes":
      sql = `SELECT ${otelDayBucket} AS d, count() FROM ${logs} WHERE Event = '$exception' AND LogAttributes['source'] = 'native_crash' AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "freezes":
      sql = `SELECT ${otelDayBucket} AS d, count() FROM ${logs} WHERE Event = 'app_freeze' AND LogAttributes['freeze_ongoing'] != 'true' AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "unclean_exits":
      sql = `SELECT ${otelDayBucket} AS d, count() FROM ${logs} WHERE Event = 'app_launched' AND LogAttributes['previous_session'] = 'unclean' AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "warm_launch_p50":
      sql = `SELECT ${otelDayBucket} AS d, quantile(0.5)(toFloat64OrZero(LogAttributes['usable_ms'])) FROM ${logs} WHERE Event = 'perf_launch' AND LogAttributes['first_of_version'] = 'false' AND LogAttributes['cold'] != 'true' AND toFloat64OrZero(LogAttributes['usable_ms']) > 0 AND toFloat64OrZero(LogAttributes['usable_ms']) < 60000 AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "memory_p50":
      sql = `SELECT ${otelDayBucket} AS d, quantile(0.5)(toFloat64OrZero(LogAttributes['total_mb'])) FROM ${logs} WHERE Event = 'perf_memory' AND toFloat64OrZero(LogAttributes['total_mb']) > 0 AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "cpu_p50":
      sql = `SELECT ${otelDayBucket} AS d, quantile(0.5)(toFloat64OrZero(LogAttributes['browser_cpu_pct'])) FROM ${logs} WHERE Event = 'perf_memory' AND LogAttributes['browser_cpu_pct'] != '' AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
    case "tab_switch_p95":
      sql = `SELECT ${otelDayBucket} AS d, quantile(0.5)(toFloat64OrZero(LogAttributes['j3_total_p95'])) FROM ${logs} WHERE Event = 'perf_journeys' AND toFloat64OrZero(LogAttributes['j3_total_p95']) > 0 AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
      break;
  }
  const rows = await query(sql, signal);
  return new Map(rows.map((r) => [num(r[0]), num(r[1])]));
}

async function fetchCoverageDays(group: string, startMs: number, signal?: AbortSignal): Promise<Set<number>> {
  const span = otelDateSpan(startMs);
  const sql =
    group === "Site"
      ? `SELECT ${otelDayBucket} AS d FROM ${otelLogs(startMs)} WHERE Event = '$pageview' AND ${OTEL_SITE} AND ${span} GROUP BY d`
      : group === "Growth"
        ? `SELECT ${otelDayBucket} AS d FROM ${otelLogs(startMs, { final: true })} WHERE ${OTEL_DAILY} AND ${span} GROUP BY d`
        : `SELECT ${otelDayBucket} AS d FROM ${otelLogs(startMs)} WHERE Event IN (${APP_ACTIVITY_IN}) AND ${OTEL_APP_SOURCE} AND ${span} GROUP BY d`;
  const rows = await query(sql, signal);
  return new Set(rows.map((r) => num(r[0])));
}

const LAG_COUNT = 3;

function lagSummary({ r, n }: { r: number | null; n: number }) {
  const { pValue, significant } = interpretCorrelation(r, n, LAG_COUNT);
  return { r, n, pValue, significant };
}

export async function correlateTimeSeries(input: TimeSeriesCorrelationRequest, signal?: AbortSignal) {
  const w = windowFor(input.range);
  const start = floorDay(Math.min(w.start, w.end - (MIN_SERIES_DAYS - 1) * DAY_MS));
  const days = dayBuckets(start, w.end);
  const leftDef = tsMetricDef(input.left);
  const rightDef = tsMetricDef(input.right);
  const [leftMap, rightMap, leftCoverage, rightCoverage] = await Promise.all([
    fetchTimeSeries(input.left, start, signal),
    fetchTimeSeries(input.right, start, signal),
    leftDef.unit === "count" ? fetchCoverageDays(leftDef.group, start, signal) : Promise.resolve(undefined),
    rightDef.unit === "count" ? fetchCoverageDays(rightDef.group, start, signal) : Promise.resolve(undefined),
  ]);
  const leftValues = alignDailySeries(days, leftMap, leftDef.unit === "count", leftCoverage);
  const rightValues = alignDailySeries(days, rightMap, rightDef.unit === "count", rightCoverage);
  const todayUtc = floorDay(Date.now());
  const completeLen = days.filter((d) => d < todayUtc).length;
  const lx = leftValues.slice(0, completeLen);
  const rx = rightValues.slice(0, completeLen);
  const lag0 = pearsonWithCount(lx, rx);
  const lagPlus1 = completeLen > 4 ? pearsonWithCount(lx.slice(0, -1), rx.slice(1)) : { r: null, n: 0 };
  const lagMinus1 = completeLen > 4 ? pearsonWithCount(lx.slice(1), rx.slice(0, -1)) : { r: null, n: 0 };

  return {
    range: input.range,
    left: leftDef,
    right: rightDef,
    days,
    extendedToDays: start < floorDay(w.start) ? completeLen : null,
    leftValues,
    rightValues,
    r: lag0.r,
    lags: [
      { lag: -1, label: `${rightDef.label} leads by 1d`, ...lagSummary(lagMinus1) },
      { lag: 0, label: "Same day", ...lagSummary(lag0) },
      { lag: 1, label: `${leftDef.label} leads by 1d`, ...lagSummary(lagPlus1) },
    ],
    interpretation: interpretCorrelation(lag0.r, lag0.n, LAG_COUNT),
  };
}

