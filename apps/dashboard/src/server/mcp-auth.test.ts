import assert from "node:assert/strict";
import { test } from "node:test";
import type { Viewer } from "./admin-gate.ts";
import { authorizeTokenHolder, mintSignedMcpToken, verifySignedMcpToken } from "./mcp-token.ts";

const SECRET = "test-secret-key-for-mcp-signing-32-chars";

test("mints and verifies a valid admin MCP token bound to the admin's user id", () => {
  const now = 1_800_000_000_000;
  const { token, expiresAt } = mintSignedMcpToken("Admin@Ardia.dev", "user_1", 3600, SECRET, now);
  assert.ok(token.startsWith("ardia_mcp_"));
  assert.equal(expiresAt, now + 3_600_000);
  const verified = verifySignedMcpToken(token, SECRET, now + 10_000);
  assert.ok(verified);
  assert.equal(verified?.sub, "admin@ardia.dev");
  assert.equal(verified?.uid, "user_1");
  assert.equal(verified?.scope, "ch:read");
});

test("rejects expired, tampered, wrong-secret, future-issued, and malformed tokens", () => {
  const now = 1_800_000_000_000;
  const { token } = mintSignedMcpToken("admin@ardia.dev", "user_1", 600, SECRET, now);
  assert.equal(verifySignedMcpToken(token, SECRET, now + 601_000), null);
  assert.equal(verifySignedMcpToken(token, "wrong-secret", now + 1000), null);
  assert.equal(verifySignedMcpToken(`${token}x`, SECRET, now + 1000), null);
  assert.equal(verifySignedMcpToken("not-a-token", SECRET, now + 1000), null);
  assert.equal(verifySignedMcpToken(token, SECRET, now - 120_000), null);
  assert.throws(() => mintSignedMcpToken("admin@ardia.dev", " ", 600, SECRET, now));
});

test("a valid token stops working once its holder loses admin access or changes email", async () => {
  const now = 1_800_000_000_000;
  const mint = (uid: string) => verifySignedMcpToken(mintSignedMcpToken("admin@ardia.dev", uid, 3600, SECRET, now).token, SECRET, now)!;
  const lookup = (viewer: Viewer) => async () => viewer;

  const allowed = await authorizeTokenHolder(mint("u_allowed"), lookup({ state: "allowed", email: "admin@ardia.dev" }), now);
  assert.deepEqual(allowed, { ok: true, email: "admin@ardia.dev", method: "token", expiresAt: now + 3_600_000 });

  const demoted = await authorizeTokenHolder(mint("u_demoted"), lookup({ state: "denied", email: "admin@ardia.dev" }), now);
  assert.equal(demoted.ok, false);
  assert.equal(!demoted.ok && demoted.status, 403);

  const deleted = await authorizeTokenHolder(mint("u_deleted"), lookup({ state: "signed-out" }), now);
  assert.equal(deleted.ok, false);

  const renamed = await authorizeTokenHolder(mint("u_renamed"), lookup({ state: "allowed", email: "other@ardia.dev" }), now);
  assert.equal(renamed.ok, false);

  const failing = await authorizeTokenHolder(mint("u_failing"), async () => {
    throw new Error("hexclave down");
  }, now);
  assert.equal(!failing.ok && failing.status, 503);
});

test("admin status is rechecked after the short cache window", async () => {
  const now = 1_800_000_000_000;
  const payload = verifySignedMcpToken(mintSignedMcpToken("admin@ardia.dev", "u_recheck", 3600, SECRET, now).token, SECRET, now)!;
  let viewer: Viewer = { state: "allowed", email: "admin@ardia.dev" };
  let lookups = 0;
  const lookup = async () => {
    lookups++;
    return viewer;
  };
  assert.equal((await authorizeTokenHolder(payload, lookup, now)).ok, true);
  viewer = { state: "denied", email: "admin@ardia.dev" };
  assert.equal((await authorizeTokenHolder(payload, lookup, now + 30_000)).ok, true);
  assert.equal(lookups, 1);
  assert.equal((await authorizeTokenHolder(payload, lookup, now + 61_000)).ok, false);
  assert.equal(lookups, 2);
});
