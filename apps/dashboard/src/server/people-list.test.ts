import assert from "node:assert/strict";
import { test } from "node:test";
import { mergePersonRows } from "./people-list.ts";

test("the cheap per-person scan and the attribute scan merge into the full person row", () => {
  const core = [
    ["a", 1, 9, "0.2.50-nightly.3", 2, 120, 1, 0, 9],
    ["b", 2, 8, "", 0, 7, 0, 1, 0],
    ["d", 3, 7, "0.2.50", 0, 9, 1, 0, 7],
    ["e", 3, 12, "0.2.51", 0, 9, 1, 0, 12],
  ];
  const details = [
    ["a", "", "M3", "16", 3, "rep_1", "2026-12-10T00:00:00Z", "nightly", 9],
    ["b", "1.4.0", "", "", 0, "", "", "", 0],
    ["d", "", "M4", "24", 0, "", "", "nightly", 7],
    ["e", "", "M4", "24", 0, "", "", "nightly", 5],
  ];
  assert.deepEqual(mergePersonRows(core, details), [
    ["a", 1, 9, "0.2.50-nightly.3", "", "nightly", "M3", "16", 3, 2, 120, 1, 0, "rep_1", "2026-12-10T00:00:00Z"],
    ["b", 2, 8, "", "1.4.0", "", "", "", 0, 0, 7, 0, 1, "", ""],
    ["d", 3, 7, "0.2.50", "", "nightly", "M4", "24", 0, 0, 9, 1, 0, "", ""],
    ["e", 3, 12, "0.2.51", "", "stable", "M4", "24", 0, 0, 9, 1, 0, "", ""],
  ]);
});

test("a person with no attribute events keeps empty details and a stable channel from the version", () => {
  assert.deepEqual(mergePersonRows([["c", 5, 6, "0.2.49", 0, 3, 1, 0]], []), [["c", 5, 6, "0.2.49", "", "stable", "", "", 0, 0, 3, 1, 0, "", ""]]);
});
