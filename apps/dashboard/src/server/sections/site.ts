import { windowFor, type RangeKey } from "../../lib/range";
import { UTC } from "../../lib/zone";
import { num, query, str } from "../clickhouse";
import { THRESHOLDS } from "../../lib/thresholds";
import {
  CLICK_SITE_EVENTS,
  OTEL_MAC,
  OTEL_PHONE,
  OTEL_SITE,
  compareStart,
  otelBucket,
  otelDateSpan,
  otelIsCurrent,
  otelIsPrevious,
  otelLogs,
} from "../sql";
import { fill, windowInfo } from "../series";

const COUNTRY = new Intl.DisplayNames(["en"], { type: "region" });
const countryName = (code: string) => {
  if (!code) return "Unknown";
  try {
    return COUNTRY.of(code) ?? code;
  } catch {
    return code;
  }
};

const REFERRERS: Record<string, string> = { $direct: "Direct", "": "Direct", "t.co": "X (t.co)", "www.google.com": "Google" };

const deviceName = (type: string, os: string) => {
  if (type === "Desktop") return os === "Mac OS X" ? "Mac" : os || "Desktop";
  if (os === "iOS") return type === "Tablet" ? "iPad" : "iPhone";
  if (os === "Android") return type === "Tablet" ? "Android tablet" : "Android";
  return os || type || "Other";
};

const CLICK_EVENTS = [
  ["download_clicked", "Download"],
  ["github_clicked", "GitHub"],
  ["screenshot_opened", "Screenshot opened"],
  ["release_notes_viewed", "Release notes"],
  ["notify_clicked", "Notify me"],
  ["discord_clicked", "Discord"],
  ["donate_clicked", "Donate"],
  ["sponsor_clicked", "Sponsor logo"],
  ["send_to_mac_clicked", "Send to my Mac"],
  ["testflight_clicked", "iPhone TestFlight"],
  ["android_apk_clicked", "Android APK"],
  ["demo_customize", "Demo: customize"],
  ["demo_setup_code_copied", "Demo: setup code copied"],
  ["bench_row_switched", "Bench row switched"],
] as const;

export async function siteTraffic(range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const cur = otelIsCurrent(w);
  const prev = otelIsPrevious(w);
  const rows = await query(
    `SELECT ${otelBucket(w)} AS b,
       uniqIf(DistinctId, ${cur}), countIf(${cur}), uniqIf(DistinctId, ${OTEL_MAC} AND ${cur}),
       uniqIf(DistinctId, ${cur}), countIf(${cur}), uniqIf(SessionId, ${cur}), uniqIf(DistinctId, ${OTEL_MAC} AND ${cur}), uniqIf(DistinctId, ${OTEL_PHONE} AND ${cur}),
       uniqIf(DistinctId, ${prev}), countIf(${prev}), uniqIf(SessionId, ${prev}), uniqIf(DistinctId, ${OTEL_MAC} AND ${prev}), uniqIf(DistinctId, ${OTEL_PHONE} AND ${prev})
     FROM ${otelLogs(compareStart(w))}
     WHERE Event = '$pageview' AND ${otelDateSpan(compareStart(w))} AND ${OTEL_SITE}
     GROUP BY GROUPING SETS ((b), ())`,
    signal,
  );
  const total = (rows.find((r) => num(r[0]) === 0) ?? []).map(num);
  const buckets = rows.filter((r) => num(r[0]) !== 0);
  const hasPrev = w.prevStart !== null;
  const pair = (i: number) => ({ value: total[i] ?? 0, previous: hasPrev ? (total[i + 5] ?? 0) : null });
  return {
    window: windowInfo(w),
    kpis: { visitors: pair(4), pageviews: pair(5), sessions: pair(6), mac: pair(7), phones: pair(8) },
    trend: [
      { key: "visitors", label: "Visitors", values: fill(w.buckets, buckets, 1) },
      { key: "mac", label: "Mac visitors", values: fill(w.buckets, buckets, 3) },
    ],
  };
}

export async function siteBreakdowns(range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const rows = await query(
    `SELECT dim, key, uniq(DistinctId) AS visitors, count() AS views
     FROM (
       SELECT DistinctId,
         arrayJoin([
           ('page', toString(Pathname)),
           ('referrer', toString(ReferringDomain)),
           ('utm', concat(coalesce(nullIf(LogAttributes['utm_source'], ''), nullIf(LogAttributes['$session_entry_utm_source'], ''), ''), ' / ',
                          coalesce(nullIf(LogAttributes['utm_medium'], ''), nullIf(LogAttributes['$session_entry_utm_medium'], ''), '–'), ' / ',
                          coalesce(nullIf(LogAttributes['utm_campaign'], ''), nullIf(LogAttributes['$session_entry_utm_campaign'], ''), '–'))),
           ('country', toString(Country)),
           ('device', concat(toString(DeviceType), '|', toString(Os))),
           ('browser', toString(Browser)),
           ('language', LogAttributes['$browser_language_prefix'])
         ]) AS pair,
         pair.1 AS dim, pair.2 AS key
       FROM ${otelLogs(w.start)}
       WHERE Event = '$pageview' AND ${otelDateSpan(w.start)} AND ${OTEL_SITE}
     )
     GROUP BY dim, key
     ORDER BY dim, visitors DESC, views DESC, key
     LIMIT 40 BY dim`,
    signal,
  );
  const of = (dim: string) => rows.filter((r) => str(r[0]) === dim).map((r) => ({ key: str(r[1]), value: num(r[2]), secondary: num(r[3]) }));
  const devices = new Map<string, number>();
  for (const d of of("device")) {
    const [type = "", os = ""] = d.key.split("|");
    const name = deviceName(type, os);
    devices.set(name, (devices.get(name) ?? 0) + d.value);
  }
  return {
    pages: of("page").map((r) => ({ ...r, label: safeDecode(r.key) || "/" })),
    referrers: of("referrer").map((r) => ({ ...r, label: REFERRERS[r.key] ?? r.key })),
    utm: of("utm")
      .filter((r) => !r.key.startsWith(" / ") && !/infracheck|selftest/i.test(r.key))
      .map((r) => ({ ...r, label: r.key.replace(/ \/ –/g, "") })),
    countries: of("country").map((r) => ({ ...r, key: r.key || "unknown", label: countryName(r.key) })),
    devices: [...devices].map(([label, value]) => ({ key: label, label, value })).sort((a, b) => b.value - a.value),
    browsers: of("browser").map((r) => ({ key: r.key || "unknown", label: r.key || "Unknown", value: r.value })),
    languages: of("language").map((r) => ({ key: r.key || "unknown", label: r.key || "Unknown", value: r.value })),
  };
}

function elementLabel(text: string) {
  const styled = /^\.([\w-]+)\s*\{/.exec(text);
  return styled ? `.${styled[1]} (no text)` : text.trim();
}

function safeDecode(text: string) {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

const PLATFORM_LABELS: Record<string, string> = { mac: "Mac", "windows x64": "Windows x64", "windows arm64": "Windows Arm", "linux x64": "Linux" };

export async function siteClicks(range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const cur = otelIsCurrent(w);
  const prev = otelIsPrevious(w);
  const events = CLICK_EVENTS.map(([e]) => `'${e}'`).join(", ");
  const span = otelDateSpan(compareStart(w));
  const rows = await query(
    `SELECT kind, key, countIf(${cur}) AS n, uniqIf(DistinctId, ${cur}) AS people, countIf(${prev}), uniqIf(DistinctId, ${prev})
     FROM (
       SELECT DistinctId, Timestamp, 'event' AS kind, toString(Event) AS key
       FROM ${otelLogs(compareStart(w))}
       WHERE Event IN (${events}) AND ${span} AND ${OTEL_SITE}
       UNION ALL
       SELECT DistinctId, Timestamp, 'location' AS kind, LogAttributes['location'] AS key
       FROM ${otelLogs(compareStart(w))}
       WHERE Event = 'download_clicked' AND ${span} AND ${OTEL_SITE}
       UNION ALL
       SELECT DistinctId, Timestamp, 'platform' AS kind, concat(if(LogAttributes['platform'] = '', 'mac', LogAttributes['platform']), if(LogAttributes['arch'] = '', '', concat(' ', LogAttributes['arch']))) AS key
       FROM ${otelLogs(compareStart(w))}
       WHERE Event = 'download_clicked' AND ${span} AND ${OTEL_SITE}
     )
     GROUP BY kind, key
     ORDER BY kind, n DESC, key
     LIMIT 60 BY kind`,
    signal,
  );
  const hasPrev = w.prevStart !== null;
  const of = (kind: string) => rows.filter((r) => str(r[0]) === kind);
  const byEvent = new Map(of("event").map((r) => [str(r[1]), r.map(num)]));
  return {
    locations: of("location")
      .filter((r) => num(r[2]) > 0)
      .map((r) => ({ key: str(r[1]) || "unknown", label: str(r[1]) || "Unknown", value: num(r[3]), secondary: num(r[2]) })),
    platforms: of("platform")
      .filter((r) => num(r[2]) > 0)
      .map((r) => ({ key: str(r[1]), label: PLATFORM_LABELS[str(r[1])] ?? str(r[1]), value: num(r[3]), secondary: num(r[2]) })),
    clicks: CLICK_EVENTS.map(([event, label]) => {
      const r = byEvent.get(event) ?? [];
      return { key: event, label, count: r[2] ?? 0, people: r[3] ?? 0, previousCount: hasPrev ? (r[4] ?? 0) : null, previousPeople: hasPrev ? (r[5] ?? 0) : null };
    }),
  };
}

const MAX_SPOTS = 80;
const FRICTION_KIND: Record<string, "Rage" | "Dead" | "Swipe"> = { $rageclick: "Rage", $dead_click: "Dead", $dead_swipe: "Swipe" };

export async function siteFriction(range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const cur = otelIsCurrent(w);
  const prev = otelIsPrevious(w);
  const from = otelDateSpan(compareStart(w));
  const ms = "toUnixTimestamp64Milli(Timestamp)";
  const explained = `arrayExists(x -> abs(x - ${ms}) < ${THRESHOLDS.frictionWindowMs}, t.ts)`;
  const real = `NOT ${explained}`;
  const [groups, visitors] = await Promise.all([
    query(
      `WITH tracked AS (
         SELECT SessionId AS session_id, groupArray(toUnixTimestamp64Milli(Timestamp)) AS ts
         FROM ${otelLogs(compareStart(w))}
         WHERE Event IN (${CLICK_SITE_EVENTS}) AND ${from} AND ${OTEL_SITE} AND SessionId != ''
         GROUP BY SessionId
       )
       SELECT toString(Event) AS kind, substring(LogAttributes['$el_text'], 1, 90) AS text, toString(Pathname) AS path, ${otelBucket(w)} AS b,
         countIf(${real} AND ${cur}), uniqIf(DistinctId, ${real} AND ${cur}),
         countIf(${explained} AND ${cur}),
         countIf(${real} AND ${prev}), uniqIf(DistinctId, ${real} AND ${prev}),
         max(${ms}), argMaxIf(f.SessionId, Timestamp, ${real} AND f.SessionId != '')
       FROM ${otelLogs(compareStart(w), { alias: "f" })}
       LEFT JOIN tracked AS t ON t.session_id = f.SessionId
       WHERE Event IN ('$rageclick', '$dead_click', '$dead_swipe') AND ${from} AND ${OTEL_SITE}
       GROUP BY GROUPING SETS ((kind, text, path), (b), ())`,
      signal,
    ),
    query(
      `SELECT toString(Pathname) AS path, ${otelBucket(w)} AS b, uniqIf(DistinctId, ${cur}), uniqIf(DistinctId, ${prev})
       FROM ${otelLogs(compareStart(w))}
       WHERE Event = '$pageview' AND ${from} AND ${OTEL_SITE}
       GROUP BY GROUPING SETS ((path), (b), ())`,
      signal,
    ),
  ]);
  const byPath = new Map(visitors.filter((r) => str(r[0]) !== "" && num(r[1]) === 0).map((r) => [str(r[0]), { cur: num(r[2]), prev: num(r[3]) }]));
  const total = visitors.find((r) => str(r[0]) === "" && num(r[1]) === 0);
  const visitorsByBucket = visitors.filter((r) => str(r[0]) === "" && num(r[1]) !== 0);
  const groupRows = groups.filter((r) => str(r[0]) !== "");
  const bucketRows = groups.filter((r) => str(r[0]) === "" && num(r[3]) !== 0);
  const overall = groups.find((r) => str(r[0]) === "" && num(r[3]) === 0);
  const hasPrev = w.prevStart !== null;
  const series = w.buckets.map((b) => {
    const f = bucketRows.find((r) => num(r[3]) === b);
    const v = visitorsByBucket.find((r) => num(r[1]) === b);
    const people = v ? num(v[2]) : 0;
    return people ? (100 * (f ? num(f[5]) : 0)) / people : 0;
  });
  const spots = groupRows
    .map((r) => {
      const path = str(r[2]);
      const pageVisitors = byPath.get(path);
      const people = num(r[5]);
      const previousPeople = hasPrev ? num(r[8]) : null;
      return {
        kind: FRICTION_KIND[str(r[0])] ?? "Dead",
        text: elementLabel(str(r[1])),
        path,
        count: num(r[4]),
        people,
        explained: num(r[6]),
        previousCount: hasPrev ? num(r[7]) : null,
        previousPeople,
        pageVisitors: pageVisitors?.cur ?? 0,
        previousPageVisitors: hasPrev ? (pageVisitors?.prev ?? 0) : null,
        rate: pageVisitors?.cur ? (100 * people) / pageVisitors.cur : null,
        previousRate: hasPrev && pageVisitors?.prev ? (100 * (previousPeople ?? 0)) / pageVisitors.prev : null,
        lastSeen: num(r[9]),
        session: str(r[10]),
      };
    })
    .filter((s) => s.count > 0 || s.explained > 0)
    .sort((a, b) => b.people - a.people || b.count - a.count);
  const shown = spots.filter((s) => s.count > 0).slice(0, MAX_SPOTS);
  return {
    window: windowInfo(w),
    visitors: total ? num(total[2]) : 0,
    previousVisitors: hasPrev && total ? num(total[3]) : null,
    people: overall ? num(overall[5]) : 0,
    previousPeople: hasPrev && overall ? num(overall[8]) : null,
    explained: spots.reduce((s, x) => s + x.explained, 0),
    events: spots.reduce((s, x) => s + x.count, 0),
    series,
    spots: shown,
    hidden: spots.length - shown.length,
  };
}

function normalCdf(z: number) {
  const t = 1 / (1 + 0.2316419 * Math.abs(z));
  const d = 0.3989423 * Math.exp((-z * z) / 2);
  const p = d * t * (0.3193815 + t * (-0.3565638 + t * (1.781478 + t * (-1.821256 + t * 1.330274))));
  return z > 0 ? 1 - p : p;
}

type ExperimentSpec = { flag: string; control: string; treatment: string; goal: string; secondary: string };

const DOWNLOAD_BAND: ExperimentSpec = {
  flag: "download-band",
  control: "control",
  treatment: "band",
  goal: "Event = 'download_clicked'",
  secondary: "Event = 'download_clicked' AND LogAttributes['location'] = 'office-band'",
};

const DONATE_FLOOR: ExperimentSpec = {
  flag: "donate-floor",
  control: "ten",
  treatment: "five",
  goal: "Event = 'donate_clicked' AND LogAttributes['amount'] != ''",
  secondary: "Event = 'donate_clicked' AND LogAttributes['amount'] IN ('5', '10')",
};

async function flagExperiment(spec: ExperimentSpec, range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const exposure = `Event = '$feature_flag_called' AND LogAttributes['$feature_flag'] = '${spec.flag}'`;
  const rows = await query(
    `SELECT variant, count(), countIf(reached_goal), countIf(reached_secondary)
     FROM (
       SELECT DistinctId,
         argMinIf(LogAttributes['$feature_flag_response'], Timestamp, ${exposure}) AS variant,
         minIf(Timestamp, ${exposure}) AS exposed_at,
         countIf(${spec.goal}) > 0 AND maxIf(Timestamp, ${spec.goal}) >= exposed_at AS reached_goal,
         countIf(${spec.secondary}) > 0 AND maxIf(Timestamp, ${spec.secondary}) >= exposed_at AS reached_secondary
       FROM ${otelLogs(w.start)}
       WHERE (${exposure} OR ${spec.goal}) AND ${otelDateSpan(w.start)} AND ${OTEL_SITE}
       GROUP BY DistinctId
       HAVING countIf(${exposure}) > 0
     )
     GROUP BY variant ORDER BY variant`,
    signal,
  );
  const variants = rows.map((r) => ({ variant: str(r[0]) || "unknown", exposed: num(r[1]), clicked: num(r[2]), secondary: num(r[3]) }));
  const control = variants.find((v) => v.variant === spec.control);
  const treatment = variants.find((v) => v.variant === spec.treatment);
  let pValue: number | null = null;
  if (control && treatment && control.exposed > 0 && treatment.exposed > 0) {
    const pooled = (control.clicked + treatment.clicked) / (control.exposed + treatment.exposed);
    const se = Math.sqrt(pooled * (1 - pooled) * (1 / control.exposed + 1 / treatment.exposed));
    if (se > 0) pValue = 2 * (1 - normalCdf(Math.abs((treatment.clicked / treatment.exposed - control.clicked / control.exposed) / se)));
  }
  return { variants, pValue };
}

export const siteExperiment = (range: RangeKey, signal?: AbortSignal, zone = UTC) => flagExperiment(DOWNLOAD_BAND, range, signal, zone);
export const siteDonateExperiment = (range: RangeKey, signal?: AbortSignal, zone = UTC) => flagExperiment(DONATE_FLOOR, range, signal, zone);

export async function siteVitals(range: RangeKey, signal?: AbortSignal, zone = UTC) {
  const w = windowFor(range, zone);
  const metric = (m: string) =>
    `quantileIf(0.75)(toFloat64OrZero(LogAttributes['$web_vitals_${m}_value']), LogAttributes['$web_vitals_${m}_value'] != ''), countIf(LogAttributes['$web_vitals_${m}_value'] != '')`;
  const rows = await query(
    `SELECT ${["LCP", "INP", "CLS", "FCP"].map(metric).join(", ")}
     FROM ${otelLogs(w.start)} WHERE Event = '$web_vitals' AND ${otelDateSpan(w.start)} AND ${OTEL_SITE}`,
    signal,
  );
  const v = (rows[0] ?? []).map(num);
  return [
    { key: "LCP", label: "Largest contentful paint", p75: v[0] ?? 0, samples: v[1] ?? 0, unit: "ms", good: 2500, poor: 4000 },
    { key: "INP", label: "Interaction to next paint", p75: v[2] ?? 0, samples: v[3] ?? 0, unit: "ms", good: 200, poor: 500 },
    { key: "CLS", label: "Cumulative layout shift", p75: v[4] ?? 0, samples: v[5] ?? 0, unit: "", good: 0.1, poor: 0.25 },
    { key: "FCP", label: "First contentful paint", p75: v[6] ?? 0, samples: v[7] ?? 0, unit: "ms", good: 1800, poor: 3000 },
  ];
}
