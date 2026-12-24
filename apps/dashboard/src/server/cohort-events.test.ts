import assert from "node:assert/strict";
import { test } from "node:test";
import { COHORT_EVENTS, FEATURES, OUTCOME_SQL } from "./sections/correlations.ts";

const eventsNamedIn = (sql: string) => [...sql.matchAll(/Event\s*=\s*'([^']+)'/g)].map((match) => match[1]!);

test("every event a cohort outcome or feature reads is scanned by the cohort query", () => {
  const scanned = new Set<string>(COHORT_EVENTS);
  const needed = [...Object.values(OUTCOME_SQL).flatMap(eventsNamedIn), ...FEATURES.flatMap((feature) => eventsNamedIn(feature.sql("1")))];
  assert.ok(needed.includes("app_session_ended"));
  for (const event of needed) assert.ok(scanned.has(event), `${event} is read but never scanned`);
});
