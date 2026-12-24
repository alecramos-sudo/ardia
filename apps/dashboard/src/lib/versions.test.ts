import assert from "node:assert/strict";
import { test } from "node:test";
import { newestVersion } from "./versions.ts";

test("the newest affected version is chosen by version order, not by recency or text order", () => {
  assert.equal(newestVersion(["0.2.9", "0.2.10", "0.2.40"]), "0.2.40");
  assert.equal(newestVersion(["0.2.45", "0.2.40"]), "0.2.45");
  assert.equal(newestVersion(["0.2.45-nightly.3", "0.2.45"]), "0.2.45");
  assert.equal(newestVersion(["", "0.2.1"]), "0.2.1");
  assert.equal(newestVersion([]), "");
  assert.equal(newestVersion(null), "");
  assert.equal(newestVersion(["0.2.45-dev", "0.2.44", "unknown"]), "0.2.44");
});
