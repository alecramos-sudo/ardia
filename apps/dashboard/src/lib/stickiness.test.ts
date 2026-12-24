import assert from "node:assert/strict";
import { test } from "node:test";
import { lastWeekStickiness } from "./stickiness.ts";

const DAY = 86_400_000;
const MONDAY = Date.UTC(2026, 11, 7);

const week = (start: number, dau: number[], weekly: number[]) => dau.map((d, i) => ({ day: start + i * DAY, dau: d, weekly: weekly[i] ?? 0 }));

test("stickiness compares a complete week's average DAU with that week's WAU, not a week-to-date count", () => {
  const previous = week(MONDAY - 7 * DAY, [300, 310, 290, 305, 295, 200, 210], [400, 60, 30, 20, 15, 10, 5]);
  const current = week(MONDAY, [300, 20], [10, 5]);
  const result = lastWeekStickiness([...previous, ...current], MONDAY);
  assert.ok(result);
  assert.equal(result.wau, 540);
  assert.equal(Math.round(result.averageDau), 273);
  assert.ok(result.value > 0.5 && result.value < 0.51);
});

test("an incomplete or empty week reports no stickiness instead of a wild ratio", () => {
  assert.equal(lastWeekStickiness(week(MONDAY - 7 * DAY, [300, 310], [400, 60]), MONDAY), null);
  assert.equal(lastWeekStickiness(week(MONDAY - 7 * DAY, [300, 310, 0, 305, 295, 200, 210], [400, 60, 0, 20, 15, 10, 5]), MONDAY), null);
  assert.equal(lastWeekStickiness(week(MONDAY - 7 * DAY, [1, 1, 1, 1, 1, 1, 1], [0, 0, 0, 0, 0, 0, 0]), MONDAY), null);
});
