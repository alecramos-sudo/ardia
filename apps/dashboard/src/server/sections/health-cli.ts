import { windowFor, type RangeKey } from "../../lib/range";
import { compareVersions } from "../../lib/versions";
import { num, query, str } from "../clickhouse";
import { otelDateSpan, otelLogs } from "../sql";

const CLI = `(ServiceName = 'ardia-cli' AND ServiceVersion != '0.0.0-selftest')`;
const FAILED = `LogAttributes['exit_code'] NOT IN ('', '0')`;
const TYPE = `coalesce(nullIf(JSONExtractString(LogAttributes['$exception_types'], 1), ''), nullIf(JSONExtractString(LogAttributes['$exception_list'], 1, 'type'), ''), 'Error')`;

export async function healthCli(range: RangeKey, signal?: AbortSignal) {
  const w = windowFor(range);
  const span = otelDateSpan(w.start);
  const [versions, commands] = await Promise.all([
    query(
      `SELECT if(LogAttributes['cli_version'] = '', 'unknown', LogAttributes['cli_version']) AS v, uniq(DistinctId),
         countIf(Event = 'cli_command'), countIf(Event = 'cli_command' AND ${FAILED}), countIf(Event = '$exception'),
         quantilesIf(0.5, 0.95)(toFloat64OrZero(LogAttributes['total_ms']), Event = 'cli_command' AND LogAttributes['total_ms'] != '')
       FROM ${otelLogs(w.start)}
       WHERE ${CLI} AND Event IN ('cli_command', '$exception') AND ${span}
       GROUP BY v`,
      signal,
    ),
    query(
      `SELECT if(Event = 'cli_command', trimRight(concat(LogAttributes['command'], ' ', LogAttributes['subcommand'])), concat('exception: ', ${TYPE})) AS what,
         count(), countIf(Event = '$exception' OR ${FAILED}), uniq(DistinctId), groupUniqArrayIf(6)(DistinctId, Event = '$exception' OR ${FAILED}),
         max(toUnixTimestamp64Milli(Timestamp))
       FROM ${otelLogs(w.start)}
       WHERE ${CLI} AND Event IN ('cli_command', '$exception') AND ${span}
       GROUP BY what
       ORDER BY 3 DESC, 2 DESC
       LIMIT 60`,
      signal,
    ),
  ]);
  return {
    versions: versions
      .map((r) => {
        const q = (r[5] as number[]) ?? [];
        const runs = num(r[2]);
        const failed = num(r[3]);
        return { version: str(r[0]), people: num(r[1]), commands: runs, failed, failRate: runs ? failed / runs : null, exceptions: num(r[4]), p50: num(q[0]), p95: num(q[1]) };
      })
      .sort((a, b) => compareVersions(b.version, a.version)),
    commands: commands.map((r) => ({ command: str(r[0]), runs: num(r[1]), failed: num(r[2]), people: num(r[3]), who: ((r[4] as string[]) ?? []).map(str), lastSeen: num(r[5]) })),
  };
}
