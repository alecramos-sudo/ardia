import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { checkBundledUbo, phishingListOn } from "./ubo-phishing.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const ubo = join(root, "crates/ardia-app/resources/ubo.sh");
const version = /UBO_VERSION="([^"]+)"/.exec(readFileSync(ubo, "utf8"))[1];

test("the phishing list counts as on only when assets.json lists it without off", () => {
  assert.equal(phishingListOn(JSON.stringify({ "curben-phishing": { group: "malware", off: true } })), false);
  assert.equal(phishingListOn(JSON.stringify({ "curben-phishing": { group: "malware" } })), true);
  assert.equal(phishingListOn(JSON.stringify({ "ublock-filters": {} })), false);
  assert.throws(() => phishingListOn("not json"));
});

test("the uBlock Origin ubo.sh builds turns the phishing list on by default", { timeout: 300_000 }, (t) => {
  const vendor = mkdtempSync(join(tmpdir(), "ubo-phishing-"));
  t.after(() => rmSync(vendor, { recursive: true, force: true }));
  mkdirSync(join(vendor, "ubo"), { recursive: true });
  const zip = `uBlock0_${version}.chromium.zip`;
  const cached = process.env.CARGO_TARGET_DIR && join(process.env.CARGO_TARGET_DIR, "gpui-ubo/ubo", zip);
  if (cached && existsSync(cached)) copyFileSync(cached, join(vendor, "ubo", zip));
  const built = spawnSync("bash", [ubo], { encoding: "utf8", env: { ...process.env, UBO_VENDOR_DIR: vendor, UBO_LOCKED: "1" } });
  assert.equal(built.status, 0, built.stderr);
  assert.equal(checkBundledUbo(join(vendor, "ubo/ext")), null);
});
