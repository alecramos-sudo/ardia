import assert from "node:assert/strict";
import { test } from "node:test";
import {
  allowsBatching,
  buildAllowedOrigins,
  classifyMessage,
  isJsonContentType,
  negotiateProtocolVersion,
  originAllowed,
  unsupportedProtocolHeader,
} from "./mcp-transport.ts";

const request = (headers: Record<string, string>, url = "http://127.0.0.1:3000/mcp") => new Request(url, { method: "POST", headers });

test("origins require exact scheme and host allowlist match without trusting forwarded headers", () => {
  const prodAllowed = buildAllowedOrigins({ dashboardUrl: "https://dash.ardia.dev", isDev: false });
  assert.equal(originAllowed(request({}), prodAllowed), true);
  assert.equal(originAllowed(request({ origin: "https://dash.ardia.dev" }), prodAllowed), true);
  assert.equal(originAllowed(request({ origin: "http://dash.ardia.dev" }), prodAllowed), false);
  assert.equal(originAllowed(request({ "x-forwarded-host": "evil.example", origin: "https://evil.example" }), prodAllowed), false);
  assert.equal(originAllowed(request({ host: "evil.example", origin: "https://evil.example" }), prodAllowed), false);
  assert.equal(originAllowed(request({ origin: "null" }), prodAllowed), false);
  assert.equal(originAllowed(request({ origin: "https://dash.ardia.dev.evil.example" }), prodAllowed), false);
  assert.equal(originAllowed(request({ origin: "https://tools.ardia.dev" }), prodAllowed), false);

  const devAllowed = buildAllowedOrigins({ dashboardUrl: "https://dash.ardia.dev", devRequestUrl: "http://localhost:4410/mcp", isDev: true });
  assert.equal(originAllowed(request({ origin: "http://localhost:4410" }, "http://localhost:4410/mcp"), devAllowed), true);
  assert.equal(originAllowed(request({ origin: "https://evil.example" }, "http://localhost:4410/mcp"), devAllowed), false);
});

test("protocol versions negotiate, reject unknown headers, and disallow batches on 2025-06-18", () => {
  assert.equal(negotiateProtocolVersion("2025-03-26"), "2025-03-26");
  assert.equal(negotiateProtocolVersion("2025-06-18"), "2025-06-18");
  assert.equal(negotiateProtocolVersion("1999-01-01"), "2025-06-18");
  assert.equal(negotiateProtocolVersion(undefined), "2025-06-18");
  assert.equal(unsupportedProtocolHeader(request({ "mcp-protocol-version": "2025-06-18" })), null);
  assert.equal(unsupportedProtocolHeader(request({})), null);
  assert.match(unsupportedProtocolHeader(request({ "mcp-protocol-version": "2030-01-01" })) ?? "", /Unsupported/);
  assert.equal(allowsBatching(request({ "mcp-protocol-version": "2025-06-18" })), false);
  assert.equal(allowsBatching(request({ "mcp-protocol-version": "2025-03-26" })), true);
  assert.equal(allowsBatching(request({})), true);
});

test("content type validation requires application/json", () => {
  assert.equal(isJsonContentType(request({ "content-type": "application/json" })), true);
  assert.equal(isJsonContentType(request({ "content-type": "application/json; charset=utf-8" })), true);
  assert.equal(isJsonContentType(request({ "content-type": "text/plain" })), false);
  assert.equal(isJsonContentType(request({})), false);
});

test("valid notifications and responses are acknowledged; malformed ones get -32600", () => {
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", method: "notifications/initialized" }), { kind: "notification" });
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", method: "notifications/roots/list_changed", params: {} }), { kind: "notification" });
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", id: 4, result: {} }), { kind: "response" });
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", id: 4, error: { code: -32000, message: "boom" } }), { kind: "response" });
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", id: 1, method: "tools/list" }), {
    kind: "request",
    request: { jsonrpc: "2.0", id: 1, method: "tools/list", params: {} },
  });
  assert.equal(classifyMessage(null).kind, "invalid");
  assert.equal(classifyMessage([1]).kind, "invalid");
  assert.equal(classifyMessage({ id: 1, method: "ping" }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: { x: 1 }, method: "ping" }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: 2, method: "ping", params: "x" }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", method: "notifications/initialized", params: "bad" }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: { bad: 1 }, result: {} }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: 4, result: {}, error: { code: -1, message: "both" } }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: 4, error: "not-an-object" }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", id: 4, method: "ping", result: {} }).kind, "invalid");
  assert.equal(classifyMessage({ jsonrpc: "2.0", method: "notifications/initialized", error: { code: -1, message: "bad" } }).kind, "invalid");
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", id: null, method: "ping" }), { kind: "invalid", id: null, message: "Invalid Request: request id must be a string or number" });
  assert.deepEqual(classifyMessage({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "Parse error" } }), { kind: "response" });
});
