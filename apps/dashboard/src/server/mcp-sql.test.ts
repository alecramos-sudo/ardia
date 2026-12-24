import assert from "node:assert/strict";
import { test } from "node:test";
import { validateReadOnlySql } from "./mcp-sql.ts";

test("allows clean read-only ClickHouse queries and trims trailing semicolons", () => {
  const res = validateReadOnlySql("SELECT count() FROM telemetry.otel_logs WHERE Event = 'daily_active' AND toDate(Timestamp) >= today() - 7;");
  assert.equal(res.ok, true);
  if (res.ok) {
    assert.equal(res.leadingKeyword, "SELECT");
    assert.ok(!res.sql.endsWith(";"));
    assert.equal(res.hints.length, 0);
  }
});

test("allows WITH, SHOW, DESCRIBE, EXPLAIN queries and reports optimization hints on telemetry.events", () => {
  const res = validateReadOnlySql("WITH x AS (SELECT 1) SELECT * FROM telemetry.events LIMIT 5");
  assert.equal(res.ok, true);
  if (res.ok) {
    assert.equal(res.leadingKeyword, "WITH");
    assert.ok(res.hints.some((h) => h.includes("telemetry.otel_logs")));
  }
  assert.equal(validateReadOnlySql("SHOW TABLES FROM telemetry").ok, true);
  assert.equal(validateReadOnlySql("DESCRIBE TABLE telemetry.otel_logs").ok, true);
  assert.equal(validateReadOnlySql("EXPLAIN indexes = 1 SELECT count() FROM telemetry.otel_logs").ok, true);
});

test("blocks multi-statement smuggling, mutations, comments hiding DDL, and external table functions", () => {
  const blocked = [
    "SELECT 1; DROP TABLE telemetry.otel_logs",
    "DROP TABLE telemetry.otel_logs",
    "INSERT INTO sandbox.x VALUES (1)",
    "ALTER TABLE telemetry.otel_logs DELETE WHERE 1",
    "SYSTEM RELOAD DICTIONARIES",
    "SELECT 1 FROM telemetry.otel_logs UNION ALL SYSTEM FLUSH LOGS",
    "SELECT * FROM url('http://169.254.169.254/latest/meta-data/', 'RawBLOB')",
    "SELECT * FROM remote('internal:9000', telemetry.otel_logs)",
    "SELECT * FROM file('/etc/passwd', 'LineAsString')",
    "SELECT * FROM s3('https://example.com/a.parquet')",
    "SELECT 1 FORMAT TabSeparated",
    "SELECT 1 SETTINGS max_memory_usage = 99999999999",
    "/* comment */ DELETE FROM sandbox.x",
    "SELECT 1 INTO OUTFILE '/tmp/x'",
  ];
  for (const sql of blocked) {
    const res = validateReadOnlySql(sql);
    assert.equal(res.ok, false, `Expected blocked: ${sql}`);
  }
});

test("allows semicolons and keywords inside string literals", () => {
  const res = validateReadOnlySql("SELECT count() FROM telemetry.otel_logs WHERE Event = 'drop;delete' AND toDate(Timestamp) = today()");
  assert.equal(res.ok, true);
});

test("blocks external table functions hidden behind quoted identifiers or cluster and engine variants", () => {
  const blocked = [
    `SELECT * FROM "url"('http://169.254.169.254/', 'RawBLOB')`,
    "SELECT * FROM `remote`('internal:9000', telemetry.otel_logs)",
    "SELECT * FROM remoteSecure('internal:9440', telemetry.otel_logs)",
    "SELECT * FROM urlCluster('default', 'http://example.com/x')",
    "SELECT * FROM s3Cluster('default', 'https://example.com/a.parquet')",
    "SELECT * FROM icebergS3('https://example.com/t')",
    "SELECT * FROM azureBlobStorageCluster('default', 'c', 'p')",
    "SELECT * FROM fileCluster('default', '/etc/passwd')",
    "SELECT * FROM clusterAllReplicas('default', telemetry.otel_logs)",
    "SELECT * FROM postgresql('db:5432', 'x', 'y', 'u', 'p')",
  ];
  for (const sql of blocked) {
    assert.equal(validateReadOnlySql(sql).ok, false, `Expected blocked: ${sql}`);
  }
});

test("keeps everyday analysis functions and quoted column names usable", () => {
  const allowed = [
    "SELECT URLHostName(LogAttributes['url']) AS host, count() FROM telemetry.otel_logs WHERE toDate(Timestamp) = today() GROUP BY host",
    "SELECT formatReadableSize(sum(bytes_on_disk)) FROM system.parts WHERE active",
    'SELECT "Event", count() FROM telemetry.otel_logs WHERE toDate(Timestamp) = today() GROUP BY "Event"',
    "SELECT replaceAll(ServiceName, '-', '_') FROM telemetry.otel_logs WHERE toDate(Timestamp) = today() LIMIT 1",
    "SELECT * FROM numbers(10)",
    "SELECT name, type FROM system.columns WHERE database = 'telemetry'",
  ];
  for (const sql of allowed) {
    assert.equal(validateReadOnlySql(sql).ok, true, `Expected allowed: ${sql}`);
  }
});

test("comment and string syntaxes the stripper cannot see through are refused, so inline SETTINGS cannot hide", () => {
  const blocked = [
    "SELECT 1 # '\nSETTINGS max_memory_usage = 3000000000, max_execution_time = 120 # '",
    "SELECT $$'$$ AS a SETTINGS max_execution_time = 99 -- '",
    "SELECT 1 # '\n, (SELECT count() FROM url($$http://x/$$, $$CSV$$, $$a String$$)) # '",
    "SELECT 1 /* /* */ ' */ SETTINGS max_memory_usage = 3000000000 '",
    "SELECT 1 /* never closed",
    "SELECT 'never closed",
    "SELECT 1 -- note\rSETTINGS max_execution_time = 99",
  ];
  for (const sql of blocked) {
    assert.equal(validateReadOnlySql(sql).ok, false, `Expected blocked: ${sql}`);
  }
});

test("replace() and format() are ordinary functions, not the REPLACE statement or FORMAT clause", () => {
  assert.equal(validateReadOnlySql("SELECT replace(ServiceName, '-', '_') FROM telemetry.otel_logs WHERE toDate(Timestamp) = today() LIMIT 1").ok, true);
  assert.equal(validateReadOnlySql("SELECT format('{} {}', 'a', 'b')").ok, true);
  assert.equal(validateReadOnlySql("SELECT 1 FORMAT JSON").ok, false);
  assert.equal(validateReadOnlySql("SELECT count() FROM telemetry.otel_logs WHERE Event = '$pageview' AND toDate(Timestamp) = today()").ok, true);
});

test("system tables and columns named like keywords stay readable", () => {
  const allowed = [
    "SELECT name, value FROM system.settings WHERE changed",
    "SELECT Settings FROM system.query_log WHERE event_date = today() LIMIT 5",
    'SELECT "Settings" FROM system.processes',
    "SELECT 1 AS format",
    "SELECT 1 AS format ORDER BY format DESC",
    "SELECT 1 AS `a;b`",
    "SELECT query, `Settings` FROM system.query_log LIMIT 1",
    "SHOW CREATE TABLE telemetry.otel_logs",
  ];
  for (const sql of allowed) {
    assert.equal(validateReadOnlySql(sql).ok, true, `Expected allowed: ${sql}`);
  }
  const blocked = [
    'SELECT 1 SETTINGS "max_memory_usage" = 3000000000',
    "SELECT 1 SETTINGS `max_execution_time` = 120",
    "SELECT 1 FROM telemetry.otel_logs UNION ALL SYSTEM FLUSH LOGS",
    "SELECT 1 FORMAT JSON",
    "SELECT 1 INTO OUTFILE '/tmp/x'",
    "SELECT * FROM `\\x75rl`('http://example.com')",
    'SELECT * FROM "\\u0075rl"(\'http://example.com\')',
    "CREATE TABLE x (a Int32)",
  ];
  for (const sql of blocked) {
    assert.equal(validateReadOnlySql(sql).ok, false, `Expected blocked: ${sql}`);
  }
});

test("external-source table functions, including meilisearch, and quoted FORMAT clauses are refused", () => {
  const blocked = [
    "SELECT * FROM meilisearch('http://169.254.169.254:7700', 'index', 'key')",
    "SELECT * FROM `meilisearch`('http://10.0.0.1:7700', 'i', 'k')",
    "SELECT * FROM MeiliSearch('http://10.0.0.1:7700', 'i', 'k')",
    "SELECT 1 FORMAT `TSV`",
    'SELECT 1 FORMAT "CSV"',
  ];
  for (const sql of blocked) {
    assert.equal(validateReadOnlySql(sql).ok, false, `Expected blocked: ${sql}`);
  }
  assert.equal(validateReadOnlySql("SELECT 'FORMAT TSV' AS note").ok, true);
  assert.equal(validateReadOnlySql("SELECT `format`, count() FROM system.query_log GROUP BY `format` ORDER BY `format` DESC").ok, true);
});

test("keyword refusals tell the caller how to use a reserved word as a column name", () => {
  const refused = validateReadOnlySql("SELECT update FROM telemetry.otel_logs");
  assert.equal(refused.ok, false);
  assert.match(refused.ok ? "" : refused.error, /quote it with backticks/);
  assert.equal(validateReadOnlySql("SELECT `update` FROM telemetry.otel_logs").ok, true);
});
