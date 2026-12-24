import assert from "node:assert/strict";
import { test } from "node:test";
import { DATA_START_MS } from "../lib/range.ts";
import { OTEL_APP_SOURCE, OTEL_SITE, fastEventsFrom, otelDayBucket, otelLogs, POSTHOG_CUTOFF_MS } from "./sql.ts";

test("windows that start on or after the PostHog cutover read deduplicated otel_logs FINAL directly", () => {
  assert.equal(otelLogs(POSTHOG_CUTOFF_MS), "telemetry.otel_logs FINAL");
  assert.equal(otelLogs(Date.UTC(2026, 11, 1)), "telemetry.otel_logs FINAL");
  assert.equal(otelLogs(Date.UTC(2026, 11, 1), { final: false }), "telemetry.otel_logs");
  assert.ok(fastEventsFrom(Date.UTC(2026, 11, 1)).includes("FROM telemetry.otel_logs FINAL WHERE"));
});

test("windows that reach before the cutover also read the Sept 29-30 PostHog history under otel column names", () => {
  for (const start of [0, DATA_START_MS, POSTHOG_CUTOFF_MS - 1]) {
    const from = otelLogs(start);
    assert.match(from, /^\(SELECT .* FROM telemetry\.otel_logs FINAL UNION ALL SELECT .* FROM telemetry\.posthog_events\)$/);
    for (const column of ["Timestamp", "Event", "Uuid", "DistinctId", "SessionId", "ServiceName", "ServiceVersion", "LogAttributes", "AppVersion", "Version", "Country"]) {
      assert.ok(from.includes(` AS ${column}`), `posthog branch maps ${column}`);
    }
    assert.ok(from.includes("CAST('posthog-cloud', 'LowCardinality(String)') AS ServiceName"));
  }
  assert.ok(otelLogs(0, { final: false }).includes("FROM telemetry.otel_logs UNION ALL"));
});

test("app and site filters accept the PostHog history source like the old events view did", () => {
  assert.ok(OTEL_APP_SOURCE.includes("'posthog-cloud'"));
  assert.ok(OTEL_SITE.includes("'posthog-cloud'"));
  assert.ok(OTEL_APP_SOURCE.includes("ServiceVersion != '0.0.0-selftest'"));
});

test("day buckets are pinned to UTC regardless of the server timezone", () => {
  assert.equal(otelDayBucket, "toUnixTimestamp(toStartOfDay(Timestamp, 'UTC')) * 1000");
});

test("an alias sits before FINAL on the bare table and after the parenthesised history union", () => {
  assert.equal(otelLogs(Date.UTC(2026, 11, 1), { alias: "f" }), "telemetry.otel_logs AS f FINAL");
  assert.equal(otelLogs(Date.UTC(2026, 11, 1), { alias: "f", final: false }), "telemetry.otel_logs AS f");
  assert.match(otelLogs(0, { alias: "f" }), /^\(SELECT .* FROM telemetry\.otel_logs FINAL UNION ALL SELECT .* FROM telemetry\.posthog_events\) AS f$/);
  assert.doesNotMatch(otelLogs(Date.UTC(2026, 11, 1), { alias: "f" }), /FINAL AS/);
});
