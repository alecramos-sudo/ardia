import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import type { McpAuthResult } from "./mcp-auth.ts";
import { handleMcpRequest } from "./mcp-server.ts";
import { MAX_MCP_REQUEST_BYTES } from "./mcp-transport.ts";

const allow = async (): Promise<McpAuthResult> => ({ ok: true, email: "admin@ardia.dev", method: "token" });
const deny = async (): Promise<McpAuthResult> => ({ ok: false, status: 401, error: "Invalid or expired admin MCP token" });

const realFetch = globalThis.fetch;
const clickhouseCalls: { url: URL; body: string }[] = [];

function clickhouseReply(rows: unknown[][]) {
  return new Response(JSON.stringify({ meta: [{ name: "n", type: "UInt64" }], data: rows, statistics: { elapsed: 0.001, rows_read: rows.length, bytes_read: 8 } }), {
    status: 200,
    headers: { "Content-Type": "application/json" },
  });
}

beforeEach(() => {
  process.env.CLICKHOUSE_URL = "http://clickhouse.test:8123/";
  process.env.CLICKHOUSE_USER = "dashboard";
  process.env.CLICKHOUSE_PASSWORD = "secret";
  clickhouseCalls.length = 0;
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = new URL(input instanceof Request ? input.url : String(input));
    clickhouseCalls.push({ url, body: String(init?.body ?? "") });
    const limit = Number(url.searchParams.get("max_result_rows"));
    return clickhouseReply(Array.from({ length: Math.min(limit, 5) }, (_, i) => [i]));
  }) as typeof fetch;
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

function post(body: unknown, headers: Record<string, string> = {}) {
  return new Request("https://dash.ardia.dev/mcp", {
    method: "POST",
    headers: { "Content-Type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

async function rpc(body: unknown, headers: Record<string, string> = {}) {
  const res = await handleMcpRequest(post(body, headers), allow);
  return { res, json: res.status === 202 ? null : await res.json() };
}

test("cross-origin requests are refused before authentication runs", async () => {
  let authenticated = false;
  const res = await handleMcpRequest(post({ jsonrpc: "2.0", id: 1, method: "ping" }, { Origin: "https://evil.example" }), async () => {
    authenticated = true;
    return allow();
  });
  assert.equal(res.status, 403);
  assert.equal(authenticated, false);
});

test("failed authentication returns its status with a Bearer challenge", async () => {
  const res = await handleMcpRequest(post({ jsonrpc: "2.0", id: 1, method: "ping" }), deny);
  assert.equal(res.status, 401);
  assert.match(res.headers.get("www-authenticate") ?? "", /^Bearer /);
  assert.equal((await res.json()).error.code, -32001);
});

test("transport errors map to the right HTTP status", async () => {
  const get = await handleMcpRequest(new Request("https://dash.ardia.dev/mcp"), allow);
  assert.equal(get.status, 405);
  assert.equal(get.headers.get("allow"), "POST");

  const text = await handleMcpRequest(post("{}", { "Content-Type": "text/plain" }), allow);
  assert.equal(text.status, 415);

  const version = await handleMcpRequest(post({ jsonrpc: "2.0", id: 1, method: "ping" }, { "MCP-Protocol-Version": "1999-01-01" }), allow);
  assert.equal(version.status, 400);

  const declared = await handleMcpRequest(post("{}", { "Content-Length": String(MAX_MCP_REQUEST_BYTES + 1) }), allow);
  assert.equal(declared.status, 413);

  const streamed = await handleMcpRequest(post(`{"pad":"${"x".repeat(MAX_MCP_REQUEST_BYTES)}"}`), allow);
  assert.equal(streamed.status, 413);

  const { res, json } = await rpc("{not json");
  assert.equal(res.status, 400);
  assert.equal(json.error.code, -32700);
});

test("notifications and responses are acknowledged with 202 and no body", async () => {
  const { res } = await rpc({ jsonrpc: "2.0", method: "notifications/initialized" });
  assert.equal(res.status, 202);
  assert.equal(await res.text(), "");
});

test("initialize negotiates a supported protocol version and falls back to the latest", async () => {
  const known = await rpc({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-03-26" } });
  assert.equal(known.json.result.protocolVersion, "2025-03-26");
  const unknown = await rpc({ jsonrpc: "2.0", id: 2, method: "initialize", params: { protocolVersion: "2030-01-01" } });
  assert.equal(unknown.json.result.protocolVersion, "2025-06-18");
  assert.ok(unknown.json.result.capabilities.tools);
});

test("unknown tools are protocol errors while tool failures stay in-band", async () => {
  const unknown = await rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "drop_everything", arguments: {} } });
  assert.equal(unknown.json.error.code, -32602);

  const refused = await rpc({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "clickhouse_query", arguments: { sql: "DROP TABLE telemetry.otel_logs" } } });
  assert.equal(refused.json.result.isError, true);
  assert.match(refused.json.result.content[0].text, /Only read-only queries/);
  assert.equal(clickhouseCalls.length, 0);

  const missing = await rpc({ jsonrpc: "2.0", id: 3, method: "nope" });
  assert.equal(missing.json.error.code, -32601);
});

test("clickhouse_query runs read-only with a one-row probe for truncation", async () => {
  const { json } = await rpc({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "clickhouse_query", arguments: { sql: "SELECT number FROM numbers(100)", max_rows: 3 } } });
  assert.equal(json.result.isError, false);
  assert.equal(clickhouseCalls.length, 1);
  const call = clickhouseCalls[0]!;
  assert.equal(call.url.searchParams.get("readonly"), "2");
  assert.equal(call.url.searchParams.get("max_result_rows"), "4");
  assert.equal(call.url.searchParams.get("max_result_bytes"), null);
  assert.equal(call.url.username, "");
  assert.match(call.body, /FORMAT JSONCompact$/);
  assert.equal(json.result.structuredContent.rowCount, 3);
  assert.equal(json.result.structuredContent.truncated, true);
  assert.deepEqual(JSON.parse(json.result.content[0].text).rows, [[0], [1], [2]]);
});

test("batches are refused on 2025-06-18 and answered per message on older versions", async () => {
  const batch = [
    { jsonrpc: "2.0", id: 1, method: "ping" },
    { jsonrpc: "2.0", method: "notifications/initialized" },
    { jsonrpc: "2.0", id: 2, method: "tools/list" },
    "garbage",
  ];
  const refused = await rpc(batch, { "MCP-Protocol-Version": "2025-06-18" });
  assert.equal(refused.res.status, 400);

  const { res, json } = await rpc(batch, { "MCP-Protocol-Version": "2025-03-26" });
  assert.equal(res.status, 200);
  assert.equal(json.length, 3);
  assert.deepEqual(json[0], { jsonrpc: "2.0", id: 1, result: {} });
  assert.equal(json[1].id, 2);
  assert.ok(Array.isArray(json[1].result.tools));
  assert.equal(json[2].error.code, -32600);

  const tooMany = await rpc(Array.from({ length: 17 }, (_, i) => ({ jsonrpc: "2.0", id: i, method: "ping" })), { "MCP-Protocol-Version": "2025-03-26" });
  assert.equal(tooMany.res.status, 400);

  const empty = await rpc([], { "MCP-Protocol-Version": "2025-03-26" });
  assert.equal(empty.res.status, 400);
});
