import { windowFor, type RangeKey } from "../../lib/range";
import { num, query, str } from "../clickhouse";
import { OTEL_APP_SOURCE, otelDateSpan, otelLogs } from "../sql";
import { PROTECTED_VIDEO_COUNTS, protectedVideoRows } from "./protected-video-rows";

const CDM = "setting_widevine_installed";

export async function healthProtectedVideo(range: RangeKey, signal?: AbortSignal) {
  const w = windowFor(range);
  const span = otelDateSpan(w.start);
  const sums = PROTECTED_VIDEO_COUNTS.map((field) => `sum(toFloat64OrZero(LogAttributes['${field}']))`).join(", ");
  const [usage, cdm] = await Promise.all([
    query(
      `SELECT if(AppVersion = '', 'unknown', toString(AppVersion)) AS v, uniq(DistinctId), ${sums}
       FROM ${otelLogs(w.start)}
       WHERE Event = 'usage_counts' AND ${OTEL_APP_SOURCE} AND ${span}
       GROUP BY GROUPING SETS ((v), ())`,
      signal,
    ),
    query(
      `SELECT countIf(installed = 'true'), count()
       FROM (
         SELECT DistinctId, argMax(LogAttributes['${CDM}'], Timestamp) AS installed
         FROM ${otelLogs(w.start)}
         WHERE Event = 'settings_snapshot' AND ${OTEL_APP_SOURCE} AND ${span} AND LogAttributes['${CDM}'] != ''
         GROUP BY DistinctId
       )`,
      signal,
    ),
  ]);
  return protectedVideoRows(
    usage.map((r) => ({
      version: str(r[0]),
      people: num(r[1]),
      refusals: num(r[2]),
      access: num(r[3]),
      createKeys: num(r[4]),
      licence: num(r[5]),
      keystatus: num(r[6]),
      listedSites: num(r[7]),
      webKitSites: num(r[8]),
      webKitFullscreens: num(r[9]),
      fullscreenFramesKept: num(r[10]),
    })),
    { installed: num(cdm[0]?.[0]), reported: num(cdm[0]?.[1]) },
  );
}
