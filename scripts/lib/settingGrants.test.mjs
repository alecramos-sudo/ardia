import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { GRANTS_ACCOUNT, SCRATCH_SECRETS, grantSeededSettings } from "./settingGrants.mjs";

const scratch = mkdtempSync(join(tmpdir(), "setting-grants-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));
const grantsIn = (dir) => JSON.parse(JSON.parse(readFileSync(join(dir, SCRATCH_SECRETS), "utf8"))[GRANTS_ACCOUNT]);

test("a seeded session that turns control on also records the grant a scratch instance reads", () => {
  const dir = mkdtempSync(join(scratch, "on-"));
  assert.equal(grantSeededSettings(dir, { cliControl: true, appearance: "dark" }), true);
  assert.deepEqual(grantsIn(dir), { cliControl: true, allowJavaScriptFromAppleEvents: false });
  assert.equal(statSync(join(dir, SCRATCH_SECRETS)).mode & 0o777, 0o600);
});

test("other connected accounts and earlier grants are kept", () => {
  const dir = mkdtempSync(join(scratch, "merge-"));
  writeFileSync(join(dir, SCRATCH_SECRETS), JSON.stringify({ github: "tok", [GRANTS_ACCOUNT]: JSON.stringify({ allowJavaScriptFromAppleEvents: true }) }));
  grantSeededSettings(dir, { cliControl: true });
  assert.equal(JSON.parse(readFileSync(join(dir, SCRATCH_SECRETS), "utf8")).github, "tok");
  assert.deepEqual(grantsIn(dir), { cliControl: true, allowJavaScriptFromAppleEvents: true });
});

test("a session that turns nothing guarded on writes nothing, and a broken file is reported, not overwritten", () => {
  const dir = mkdtempSync(join(scratch, "none-"));
  assert.equal(grantSeededSettings(dir, { cliControl: false }), false);
  assert.throws(() => readFileSync(join(dir, SCRATCH_SECRETS)));
  writeFileSync(join(dir, SCRATCH_SECRETS), "{not json");
  assert.throws(() => grantSeededSettings(dir, { cliControl: true }), /isn't JSON/);
  assert.equal(readFileSync(join(dir, SCRATCH_SECRETS), "utf8"), "{not json");
});
