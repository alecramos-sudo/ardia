import type { RangeKey } from "./range";

export type MetricUnit = "count" | "ms" | "mb" | "pct" | "hours" | "minutes" | "per_s";

export type CorrelationMetricId =
  | "tabs"
  | "total_mb"
  | "gpu_mb"
  | "browser_cpu_pct"
  | "wakeups_per_s"
  | "uptime_hours"
  | "renderer_processes"
  | "warm_launch_ms"
  | "omnibox_p50_ms"
  | "omnibox_p95_ms"
  | "profile_switch_ms"
  | "tab_switch_p95_ms"
  | "new_tab_p95_ms"
  | "nav_fcp_p95_ms"
  | "session_minutes"
  | "freeze_ms"
  | "active_days"
  | "crashes"
  | "freezes"
  | "command_bar_opens"
  | "split_views";

export type CorrelationMetricDef = {
  id: CorrelationMetricId;
  label: string;
  shortLabel: string;
  group: "Resources" | "Latency" | "Reliability" | "Engagement";
  unit: MetricUnit;
  event: string;
  description: string;
};

export const CORRELATION_METRICS: readonly CorrelationMetricDef[] = [
  { id: "tabs", label: "Open tabs", shortLabel: "Tabs", group: "Resources", unit: "count", event: "perf_memory", description: "Open tabs recorded during memory samples" },
  { id: "total_mb", label: "Total memory (MB)", shortLabel: "Memory", group: "Resources", unit: "mb", event: "perf_memory", description: "Total resident memory across all Ardia processes" },
  { id: "gpu_mb", label: "GPU memory (MB)", shortLabel: "GPU MB", group: "Resources", unit: "mb", event: "perf_memory", description: "GPU process memory footprint" },
  { id: "browser_cpu_pct", label: "Main process CPU (%)", shortLabel: "CPU %", group: "Resources", unit: "pct", event: "perf_memory", description: "Main browser process CPU share over the hour" },
  { id: "wakeups_per_s", label: "Main wakeups / sec", shortLabel: "Wakeups/s", group: "Resources", unit: "per_s", event: "perf_memory", description: "Main process idle wake-ups per second" },
  { id: "uptime_hours", label: "Session uptime (hrs)", shortLabel: "Uptime", group: "Resources", unit: "hours", event: "perf_memory", description: "Hours since browser launch at sample time" },
  { id: "renderer_processes", label: "Renderer processes", shortLabel: "Renderers", group: "Resources", unit: "count", event: "perf_memory", description: "Active Chromium renderer process count" },
  { id: "warm_launch_ms", label: "Warm launch (ms)", shortLabel: "Launch", group: "Latency", unit: "ms", event: "perf_launch", description: "Time to usable window on warm launches" },
  { id: "omnibox_p50_ms", label: "Omnibox p50 (ms)", shortLabel: "Omnibox p50", group: "Latency", unit: "ms", event: "perf_omnibox", description: "Per-session median omnibox latency" },
  { id: "omnibox_p95_ms", label: "Omnibox p95 (ms)", shortLabel: "Omnibox p95", group: "Latency", unit: "ms", event: "perf_omnibox", description: "Per-session p95 omnibox latency" },
  { id: "profile_switch_ms", label: "Profile switch (ms)", shortLabel: "Switch", group: "Latency", unit: "ms", event: "profile_switched", description: "Duration to switch between profiles" },
  { id: "tab_switch_p95_ms", label: "Tab switch p95 (ms)", shortLabel: "Tab switch", group: "Latency", unit: "ms", event: "perf_journeys", description: "Journey J3 tab switch total p95" },
  { id: "new_tab_p95_ms", label: "New tab typeable p95 (ms)", shortLabel: "New tab", group: "Latency", unit: "ms", event: "perf_journeys", description: "Journey J2 new tab to typeable p95" },
  { id: "nav_fcp_p95_ms", label: "Navigation FCP p95 (ms)", shortLabel: "Nav FCP", group: "Latency", unit: "ms", event: "perf_journeys", description: "Journey J4 navigation to first contentful paint p95" },
  { id: "session_minutes", label: "Session length (min)", shortLabel: "Session", group: "Engagement", unit: "minutes", event: "app_session_ended", description: "Duration of completed browser sessions" },
  { id: "freeze_ms", label: "Freeze duration (ms)", shortLabel: "Freeze ms", group: "Reliability", unit: "ms", event: "app_freeze", description: "Median main-thread freeze duration" },
  { id: "active_days", label: "Active days in window", shortLabel: "Active days", group: "Engagement", unit: "count", event: "app_launched", description: "Distinct UTC days a user was active" },
  { id: "crashes", label: "Crashes per user", shortLabel: "Crashes", group: "Reliability", unit: "count", event: "$exception", description: "Native crashes experienced by the user" },
  { id: "freezes", label: "Freezes per user", shortLabel: "Freezes", group: "Reliability", unit: "count", event: "app_freeze", description: "App freezes recorded for the user" },
  { id: "command_bar_opens", label: "Command bar opens", shortLabel: "Cmd bar", group: "Engagement", unit: "count", event: "command_bar_opened", description: "Command bar invocations per user" },
  { id: "split_views", label: "Split views opened", shortLabel: "Split views", group: "Engagement", unit: "count", event: "split_view_opened", description: "Split view sessions opened per user" },
] as const;

export type SegmentId = "none" | "channel" | "arch" | "os_major" | "version";

export const CORRELATION_SEGMENTS: readonly { id: SegmentId; label: string }[] = [
  { id: "none", label: "All users" },
  { id: "channel", label: "Channel (Stable vs Nightly)" },
  { id: "arch", label: "Chip (Apple Silicon vs Intel)" },
  { id: "os_major", label: "OS version" },
  { id: "version", label: "Top app versions" },
] as const;

export type CohortOutcomeId = "retained_2d" | "retained_4d" | "had_crash" | "had_freeze" | "long_session" | "updated";

export const COHORT_OUTCOMES: readonly { id: CohortOutcomeId; label: string; description: string; goodWhenHigh: boolean }[] = [
  { id: "retained_2d", label: "Returned 2+ days", description: "Users active again on at least 1 more day within the same follow-up window after their first active day", goodWhenHigh: true },
  { id: "retained_4d", label: "Habitual (4+ active days)", description: "Users active on at least 3 more days within the same follow-up window after their first active day", goodWhenHigh: true },
  { id: "long_session", label: "Deep session (30m+)", description: "Users with at least one session lasting 30+ minutes", goodWhenHigh: true },
  { id: "updated", label: "Updated version", description: "Users who completed an in-app update during the range", goodWhenHigh: true },
  { id: "had_freeze", label: "Experienced freeze", description: "Users who hit at least one app_freeze event", goodWhenHigh: false },
  { id: "had_crash", label: "Experienced crash", description: "Users who experienced a native crash", goodWhenHigh: false },
] as const;

const RETENTION_DAYS: Partial<Record<CohortOutcomeId, number>> = { retained_2d: 2, retained_4d: 4 };
const RETENTION_SLACK_DAYS = 3;

export function cohortRetentionRule(
  outcome: CohortOutcomeId,
  calendarDays: number,
): { retentionDays: number | undefined; followUpDays: number; minDays: number; recommendedRange: "7d" | "30d"; tooShort: boolean } {
  const retentionDays = RETENTION_DAYS[outcome];
  if (retentionDays === undefined) return { retentionDays, followUpDays: 0, minDays: 0, recommendedRange: "7d", tooShort: false };
  const minDays = retentionDays + RETENTION_SLACK_DAYS;
  return { retentionDays, followUpDays: minDays - 2, minDays, recommendedRange: minDays <= 7 ? "7d" : "30d", tooShort: calendarDays < minDays };
}

export type TimeSeriesMetricId =
  | "dau"
  | "new_installs"
  | "site_visitors"
  | "site_mac_visitors"
  | "downloads"
  | "crashes"
  | "freezes"
  | "unclean_exits"
  | "warm_launch_p50"
  | "memory_p50"
  | "cpu_p50"
  | "tab_switch_p95";

export const TIMESERIES_METRICS: readonly { id: TimeSeriesMetricId; label: string; unit: MetricUnit; group: string }[] = [
  { id: "dau", label: "Daily active copies", unit: "count", group: "Growth" },
  { id: "new_installs", label: "New installs", unit: "count", group: "Growth" },
  { id: "site_visitors", label: "Site visitors", unit: "count", group: "Site" },
  { id: "site_mac_visitors", label: "Mac site visitors", unit: "count", group: "Site" },
  { id: "downloads", label: "Download clickers", unit: "count", group: "Site" },
  { id: "crashes", label: "Native crashes", unit: "count", group: "Reliability" },
  { id: "freezes", label: "App freezes", unit: "count", group: "Reliability" },
  { id: "unclean_exits", label: "Unclean exits", unit: "count", group: "Reliability" },
  { id: "warm_launch_p50", label: "Warm launch p50 (ms)", unit: "ms", group: "Performance" },
  { id: "memory_p50", label: "Memory p50 (MB)", unit: "mb", group: "Performance" },
  { id: "cpu_p50", label: "Main CPU p50 (%)", unit: "pct", group: "Performance" },
  { id: "tab_switch_p95", label: "Tab switch p95 (ms)", unit: "ms", group: "Performance" },
] as const;

export type CorrelationPreset = {
  id: string;
  title: string;
  subtitle: string;
  mode: "scatter" | "cohorts" | "timeseries";
  x?: CorrelationMetricId;
  y?: CorrelationMetricId;
  segment?: SegmentId;
  outcome?: CohortOutcomeId;
  left?: TimeSeriesMetricId;
  right?: TimeSeriesMetricId;
};

export const CORRELATION_PRESETS: readonly CorrelationPreset[] = [
  { id: "tabs-memory", title: "Open tabs × Memory", subtitle: "How resident RAM scales with open tabs across channels", mode: "scatter", x: "tabs", y: "total_mb", segment: "channel" },
  { id: "tabs-cpu", title: "Open tabs × Main CPU", subtitle: "Does tab load drive background CPU usage?", mode: "scatter", x: "tabs", y: "browser_cpu_pct", segment: "arch" },
  { id: "uptime-memory", title: "Uptime × Memory growth", subtitle: "Detect memory leaks across multi-hour sessions", mode: "scatter", x: "uptime_hours", y: "total_mb", segment: "channel" },
  { id: "tabs-freezes", title: "Open tabs × Freezes", subtitle: "Do heavy-tab users hit more UI freezes?", mode: "scatter", x: "tabs", y: "freezes", segment: "channel" },
  { id: "features-retention", title: "Features × Retention lift", subtitle: "Which behaviors predict returning 2+ days?", mode: "cohorts", outcome: "retained_2d" },
  { id: "features-freezes", title: "Behaviors × Freezes", subtitle: "Which workflows correlate with freezes?", mode: "cohorts", outcome: "had_freeze" },
  { id: "visitors-installs", title: "Mac visitors × New installs", subtitle: "Site traffic to install lag correlation", mode: "timeseries", left: "site_mac_visitors", right: "new_installs" },
  { id: "dau-freezes", title: "DAU × App freezes", subtitle: "Compare daily freezes against active usage", mode: "timeseries", left: "dau", right: "freezes" },
] as const;

export function metricDef(id: string): CorrelationMetricDef {
  return CORRELATION_METRICS.find((m) => m.id === id) ?? CORRELATION_METRICS[0]!;
}

export function tsMetricDef(id: string) {
  return TIMESERIES_METRICS.find((m) => m.id === id) ?? TIMESERIES_METRICS[0]!;
}

function logGamma(x: number): number {
  const coefficients = [76.18009172947146, -86.50532032941677, 24.01409824083091, -1.231739572450155, 0.1208650973866179e-2, -0.5395239384953e-5];
  let y = x;
  const tmp = x + 5.5 - (x + 0.5) * Math.log(x + 5.5);
  let series = 1.000000000190015;
  for (const c of coefficients) series += c / ++y;
  return -tmp + Math.log((2.5066282746310005 * series) / x);
}

function betaContinuedFraction(a: number, b: number, x: number): number {
  const tiny = 1e-300;
  let c = 1;
  let d = 1 - ((a + b) * x) / (a + 1);
  if (Math.abs(d) < tiny) d = tiny;
  d = 1 / d;
  let h = d;
  for (let m = 1; m <= 300; m++) {
    const m2 = 2 * m;
    let aa = (m * (b - m) * x) / ((a + m2 - 1) * (a + m2));
    d = 1 + aa * d;
    if (Math.abs(d) < tiny) d = tiny;
    c = 1 + aa / c;
    if (Math.abs(c) < tiny) c = tiny;
    d = 1 / d;
    h *= d * c;
    aa = (-(a + m) * (a + b + m) * x) / ((a + m2) * (a + m2 + 1));
    d = 1 + aa * d;
    if (Math.abs(d) < tiny) d = tiny;
    c = 1 + aa / c;
    if (Math.abs(c) < tiny) c = tiny;
    d = 1 / d;
    const delta = d * c;
    h *= delta;
    if (Math.abs(delta - 1) < 1e-12) break;
  }
  return h;
}

function regularizedBeta(x: number, a: number, b: number): number {
  if (x <= 0) return 0;
  if (x >= 1) return 1;
  const front = Math.exp(logGamma(a + b) - logGamma(a) - logGamma(b) + a * Math.log(x) + b * Math.log(1 - x));
  if (x < (a + 1) / (a + b + 2)) return (front * betaContinuedFraction(a, b, x)) / a;
  return 1 - (front * betaContinuedFraction(b, a, 1 - x)) / b;
}

export function correlationPValue(r: number, n: number): number {
  if (!Number.isFinite(r) || n < 3) return 1;
  if (Math.abs(r) >= 1) return 0;
  const df = n - 2;
  const tSquared = (r * r * df) / (1 - r * r);
  return Math.max(0, Math.min(1, regularizedBeta(df / (df + tSquared), df / 2, 0.5)));
}

const SIGNIFICANCE_LEVEL = 0.05;

function formatPValue(p: number): string {
  return p < 0.001 ? "p < 0.001" : `p = ${p.toFixed(p < 0.01 ? 3 : 2)}`;
}

export type CorrelationInterpretation = {
  strength: string;
  direction: "positive" | "negative" | "neutral";
  summary: string;
  pValue: number | null;
  significant: boolean;
};

export function interpretCorrelation(r: number | null, n: number, comparisons = 1, unit = "paired observations"): CorrelationInterpretation {
  if (n < 10) {
    return { strength: "Insufficient data", direction: "neutral", summary: `Need at least 10 ${unit} (currently ${n}).`, pValue: null, significant: false };
  }
  if (r === null || !Number.isFinite(r)) {
    return {
      strength: "No variance",
      direction: "neutral",
      summary: `One series is constant across all ${n.toLocaleString("en-US")} ${unit}, so Pearson r is undefined.`,
      pValue: null,
      significant: false,
    };
  }
  const pValue = Math.min(1, correlationPValue(r, n) * Math.max(1, comparisons));
  const pText = comparisons > 1 ? `${formatPValue(pValue)}, adjusted for ${comparisons} lags` : formatPValue(pValue);
  if (pValue >= SIGNIFICANCE_LEVEL) {
    return {
      strength: "Not significant",
      direction: "neutral",
      summary: `r = ${r.toFixed(2)} across ${n.toLocaleString("en-US")} ${unit} is not distinguishable from zero (${pText}).`,
      pValue,
      significant: false,
    };
  }
  const abs = Math.abs(r);
  const direction = r > 0.08 ? "positive" : r < -0.08 ? "negative" : "neutral";
  const base = { direction, pValue, significant: true } as const;
  if (abs >= 0.7) return { ...base, strength: direction === "positive" ? "Strong positive" : "Strong inverse", summary: `High linear relationship (r = ${r.toFixed(2)}, R² = ${(r * r * 100).toFixed(0)}%, ${pText}).` };
  if (abs >= 0.4) return { ...base, strength: direction === "positive" ? "Moderate positive" : "Moderate inverse", summary: `Clear directional trend (r = ${r.toFixed(2)}, R² = ${(r * r * 100).toFixed(0)}%, ${pText}).` };
  if (abs >= 0.2) return { ...base, strength: direction === "positive" ? "Mild positive" : "Mild inverse", summary: `Noticeable signal with variance across users (r = ${r.toFixed(2)}, ${pText}).` };
  const weakLabel = direction === "positive" ? "Weak positive" : direction === "negative" ? "Weak inverse" : "Very weak";
  return { ...base, strength: weakLabel, summary: `Small linear correlation across ${n.toLocaleString("en-US")} ${unit} (r = ${r.toFixed(2)}, ${pText}).` };
}

export function pearsonWithCount(xs: readonly (number | null)[], ys: readonly (number | null)[]): { r: number | null; n: number } {
  const len = Math.min(xs.length, ys.length);
  if (len < 3) return { r: null, n: 0 };
  const px: number[] = [];
  const py: number[] = [];
  for (let i = 0; i < len; i++) {
    const x = xs[i];
    const y = ys[i];
    if (x === undefined || y === undefined || x === null || y === null || !Number.isFinite(x) || !Number.isFinite(y)) continue;
    px.push(x);
    py.push(y);
  }
  const count = px.length;
  if (count < 3) return { r: null, n: count };
  if (px.every((v) => v === px[0]) || py.every((v) => v === py[0])) return { r: null, n: count };
  const meanX = px.reduce((s, v) => s + v, 0) / count;
  const meanY = py.reduce((s, v) => s + v, 0) / count;
  let sxx = 0;
  let syy = 0;
  let sxy = 0;
  for (let i = 0; i < count; i++) {
    const dx = px[i]! - meanX;
    const dy = py[i]! - meanY;
    sxx += dx * dx;
    syy += dy * dy;
    sxy += dx * dy;
  }
  const den = Math.sqrt(sxx * syy);
  if (!Number.isFinite(den) || den <= 0) return { r: null, n: count };
  return { r: Math.max(-1, Math.min(1, sxy / den)), n: count };
}

export function alignDailySeries(
  days: readonly number[],
  values: ReadonlyMap<number, number>,
  missingDayIsZero: boolean,
  coveredDays?: ReadonlySet<number>,
): (number | null)[] {
  let first = Infinity;
  for (const day of values.keys()) first = Math.min(first, day);
  return days.map((day) => {
    const value = values.get(day);
    if (value !== undefined) return value;
    if (!missingDayIsZero) return null;
    if (coveredDays) return coveredDays.has(day) ? 0 : null;
    return day >= first ? 0 : null;
  });
}

function normalTwoSidedP(z: number): number {
  const abs = Math.abs(z);
  const t = 1 / (1 + 0.2316419 * abs);
  const d = 0.3989423 * Math.exp((-abs * abs) / 2);
  const tail = d * t * (0.3193815 + t * (-0.3565638 + t * (1.781478 + t * (-1.821256 + t * 1.330274))));
  return Math.max(0, Math.min(1, 2 * tail));
}

function logChoose(n: number, k: number): number {
  if (k < 0 || k > n) return Number.NEGATIVE_INFINITY;
  const m = Math.min(k, n - k);
  let sum = 0;
  for (let i = 0; i < m; i++) sum += Math.log((n - i) / (i + 1));
  return sum;
}

export function fisherExactTwoSided(a: number, b: number, c: number, d: number): number {
  const r1 = a + b;
  const r2 = c + d;
  const c1 = a + c;
  const c2 = b + d;
  const n = r1 + r2;
  if (n <= 0 || r1 <= 0 || r2 <= 0 || c1 <= 0 || c2 <= 0) return 1;
  const logDen = logChoose(n, c1);
  const logProb = (x: number) => logChoose(r1, x) + logChoose(r2, c1 - x) - logDen;
  const lo = Math.max(0, c1 - r2);
  const hi = Math.min(r1, c1);
  const obs = logProb(a);
  const tol = 1e-9;
  let sum = 0;
  for (let x = lo; x <= hi; x++) {
    const lp = logProb(x);
    if (lp <= obs + tol) sum += Math.exp(lp);
  }
  return Math.max(0, Math.min(1, sum));
}

export type RawCohortFactor = {
  key: string;
  label: string;
  group: string;
  withCount: number;
  withOutcome: number;
  withoutCount: number;
  withoutOutcome: number;
};

export type ScoredCohortFactor = RawCohortFactor & {
  adoption: number;
  withRate: number;
  withoutRate: number;
  diff: number;
  lift: number | null;
  zScore: number;
  pValue: number;
  adjustedP: number;
  test: "exact" | "z" | "none";
  significant: boolean;
};

export function scoreCohortFactors(raw: readonly RawCohortFactor[], totalUsers: number): ScoredCohortFactor[] {
  const scored: ScoredCohortFactor[] = raw.map((f) => {
    const withRate = f.withCount > 0 ? f.withOutcome / f.withCount : 0;
    const withoutRate = f.withoutCount > 0 ? f.withoutOutcome / f.withoutCount : 0;
    const diff = withRate - withoutRate;
    const lift = f.withCount === 0 || f.withoutCount === 0 ? null : withoutRate > 0 ? withRate / withoutRate : withRate > 0 ? null : 1;
    let zScore = 0;
    let pValue = 1;
    let test: "exact" | "z" | "none" = "none";
    const total = f.withCount + f.withoutCount;
    if (f.withCount > 0 && f.withoutCount > 0 && total > 0) {
      const a = f.withOutcome;
      const b = f.withCount - f.withOutcome;
      const c = f.withoutOutcome;
      const d = f.withoutCount - f.withoutOutcome;
      const pooled = (a + c) / total;
      const se = Math.sqrt(pooled * (1 - pooled) * (1 / f.withCount + 1 / f.withoutCount));
      if (se > 0) zScore = diff / se;
      const expectedMin = Math.min(
        (f.withCount * (a + c)) / total,
        (f.withCount * (b + d)) / total,
        (f.withoutCount * (a + c)) / total,
        (f.withoutCount * (b + d)) / total,
      );
      if (expectedMin < 5) {
        test = "exact";
        pValue = fisherExactTwoSided(a, b, c, d);
      } else if (se > 0) {
        test = "z";
        pValue = normalTwoSidedP(zScore);
      }
    }
    return {
      ...f,
      adoption: totalUsers > 0 ? f.withCount / totalUsers : 0,
      withRate,
      withoutRate,
      diff,
      lift,
      zScore,
      pValue,
      adjustedP: 1,
      test,
      significant: false,
    };
  });

  const order = scored.map((_, idx) => idx).sort((i, j) => scored[i]!.pValue - scored[j]!.pValue);
  const m = order.length;
  let runningMax = 0;
  for (let rank = 0; rank < m; rank++) {
    const item = scored[order[rank]!]!;
    const adj = Math.min(1, item.pValue * (m - rank));
    runningMax = Math.max(runningMax, adj);
    item.adjustedP = runningMax;
    item.significant = item.test !== "none" && item.adjustedP < 0.05 && item.withCount >= 15 && item.withoutCount >= 15;
  }

  return scored.sort((a, b) => a.adjustedP - b.adjustedP || Math.abs(b.zScore) - Math.abs(a.zScore));
}

const UNIT_SUFFIX: Record<MetricUnit, string> = { count: "", ms: " ms", mb: " MB", pct: "%", hours: " h", minutes: " m", per_s: "/s" };

export function formatSlope(value: number | null | undefined, unit: MetricUnit): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "–";
  const sign = value >= 0 ? "+" : "−";
  const abs = Math.abs(value);
  if (abs >= 10) return `${sign}${formatMetricValue(abs, unit)}`;
  if (abs === 0) return `+0${UNIT_SUFFIX[unit]}`;
  return `${sign}${Number(abs.toPrecision(2))}${UNIT_SUFFIX[unit]}`;
}

export function formatMetricValue(value: number | null | undefined, unit: MetricUnit): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "–";
  if (unit === "ms") return value >= 1000 ? `${(value / 1000).toFixed(2)} s` : `${Math.round(value)} ms`;
  if (unit === "mb") return value >= 1024 ? `${(value / 1024).toFixed(1)} GB` : `${Math.round(value)} MB`;
  if (unit === "pct") return `${value.toFixed(1)}%`;
  if (unit === "hours") return `${value.toFixed(1)} h`;
  if (unit === "minutes") return value >= 60 ? `${(value / 60).toFixed(1)} h` : `${Math.round(value)} m`;
  if (unit === "per_s") return `${value.toFixed(1)}/s`;
  return value >= 100 ? Math.round(value).toLocaleString("en-US") : Number(value.toFixed(1)).toLocaleString("en-US");
}

export type ScatterCorrelationRequest = { range: RangeKey; x: CorrelationMetricId; y: CorrelationMetricId; segment: SegmentId };
export type CohortCorrelationRequest = { range: RangeKey; outcome: CohortOutcomeId };
export type TimeSeriesCorrelationRequest = { range: RangeKey; left: TimeSeriesMetricId; right: TimeSeriesMetricId };
