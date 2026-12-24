import assert from "node:assert/strict";
import { test } from "node:test";
import { alignDailySeries, cohortRetentionRule, correlationPValue, fisherExactTwoSided, formatSlope, interpretCorrelation, pearsonWithCount, scoreCohortFactors } from "./correlations.ts";

const pearson = (xs: readonly (number | null)[], ys: readonly (number | null)[]) => pearsonWithCount(xs, ys).r;

const DAY = 86_400_000;

test("a day with no percentile samples stays empty instead of becoming a 0 ms point", () => {
  const days = [0, DAY, 2 * DAY, 3 * DAY];
  const launch = new Map([
    [0, 900],
    [2 * DAY, 950],
  ]);
  assert.deepEqual(alignDailySeries(days, launch, false), [900, null, 950, null]);
});

test("count series use independent coverage days to distinguish zeros from telemetry gaps", () => {
  const days = [0, DAY, 2 * DAY, 3 * DAY];
  const crashes = new Map([
    [DAY, 4],
    [3 * DAY, 1],
  ]);
  assert.deepEqual(alignDailySeries(days, crashes, true), [null, 4, 0, 1]);
  assert.deepEqual(alignDailySeries(days, crashes, true, new Set([0, DAY, 3 * DAY])), [0, 4, null, 1]);
  assert.deepEqual(alignDailySeries(days, new Map(), true, new Set([DAY])), [null, 0, null, null]);
});

test("pearson skips unpaired days and reports paired counts", () => {
  const left = [1, 2, null, 4, 5, 6];
  const right = [2, 4, 0, 8, 10, 12];
  assert.deepEqual(pearsonWithCount(left, right), { r: 1, n: 5 });
  assert.equal(pearson([1, null, 3], [1, 2, null]), null);
  assert.equal(pearson([1, 1, 1, 1], [1, 2, 3, 4]), null);
  assert.equal(pearson([0.1, 0.1, 0.1], [1, 2, 3]), null);
  const offset = 1e8;
  const r = pearson([offset + 1, offset + 2, offset + 3, offset + 4, offset + 5], [2, 4, 6, 8, 11]);
  assert.ok(r !== null && Math.abs(r - 0.99589) < 1e-4, `large offsets keep precision, got ${r}`);
});

test("small slopes keep their signal instead of rounding to +0", () => {
  assert.equal(formatSlope(0.4, "ms"), "+0.4 ms");
  assert.equal(formatSlope(0.0234, "count"), "+0.023");
  assert.equal(formatSlope(-0.5, "mb"), "−0.5 MB");
  assert.equal(formatSlope(42, "mb"), "+42 MB");
  assert.equal(formatSlope(0, "ms"), "+0 ms");
  assert.equal(formatSlope(null, "ms"), "–");
});

test("too few pairs never claim a strength, and constant series report no variance", () => {
  assert.equal(interpretCorrelation(0.95, 9).strength, "Insufficient data");
  assert.equal(interpretCorrelation(null, 14).strength, "No variance");
  assert.equal(interpretCorrelation(0.95, 30).strength, "Strong positive");
  assert.equal(interpretCorrelation(0.95, 30).significant, true);
});

test("Pearson p-values follow Student's t with n - 2 degrees of freedom", () => {
  assert.ok(Math.abs(correlationPValue(0.4, 10) - 0.2522) < 0.001, `got ${correlationPValue(0.4, 10)}`);
  assert.ok(Math.abs(correlationPValue(0.45, 14) - 0.1063) < 0.001, `got ${correlationPValue(0.45, 14)}`);
  assert.ok(Math.abs(correlationPValue(0.3, 100) - 0.00241) < 0.0002, `got ${correlationPValue(0.3, 100)}`);
  assert.equal(correlationPValue(1, 20), 0);
  assert.equal(correlationPValue(0, 20), 1);
  assert.equal(correlationPValue(0.5, 2), 1);
});

test("correlations that are not distinguishable from zero never get a strength label", () => {
  const smallSample = interpretCorrelation(0.4, 10);
  assert.equal(smallSample.strength, "Not significant");
  assert.equal(smallSample.direction, "neutral");
  assert.equal(smallSample.significant, false);
  assert.equal(interpretCorrelation(0.45, 14).strength, "Not significant");
  assert.equal(interpretCorrelation(0.6, 14).strength, "Moderate positive");
  assert.equal(interpretCorrelation(0.6, 14, 3).strength, "Not significant");
  assert.match(interpretCorrelation(0.6, 14, 3).summary, /adjusted for 3 lags/);
  assert.equal(interpretCorrelation(-0.3, 200).strength, "Mild inverse");
  assert.match(interpretCorrelation(0.9, 4, 1, "users").summary, /Need at least 10 users \(currently 4\)/);
  assert.match(interpretCorrelation(0.05, 40, 1, "users").summary, /across 40 users/);
});

test("retention outcomes check calendar day buckets so 7d allows both 2d and 4d retention", () => {
  assert.deepEqual(cohortRetentionRule("retained_2d", 1), { retentionDays: 2, followUpDays: 3, minDays: 5, recommendedRange: "7d", tooShort: true });
  assert.deepEqual(cohortRetentionRule("retained_2d", 7), { retentionDays: 2, followUpDays: 3, minDays: 5, recommendedRange: "7d", tooShort: false });
  assert.deepEqual(cohortRetentionRule("retained_4d", 6), { retentionDays: 4, followUpDays: 5, minDays: 7, recommendedRange: "7d", tooShort: true });
  assert.deepEqual(cohortRetentionRule("retained_4d", 7), { retentionDays: 4, followUpDays: 5, minDays: 7, recommendedRange: "7d", tooShort: false });
  assert.deepEqual(cohortRetentionRule("had_freeze", 1), { retentionDays: undefined, followUpDays: 0, minDays: 0, recommendedRange: "7d", tooShort: false });
});

test("cohort scoring uses Fisher exact for sparse cells, Holm-Bonferroni adjustment, and null lift for empty groups", () => {
  assert.ok(fisherExactTwoSided(1, 14, 0, 15) > 0.4);
  const pLeft = fisherExactTwoSided(8, 4992, 0, 5000);
  const pRight = fisherExactTwoSided(0, 5000, 8, 4992);
  assert.ok(Math.abs(pLeft - pRight) < 1e-12, `expected symmetric Fisher p-values: ${pLeft} vs ${pRight}`);
  assert.ok(pLeft > 0.007 && pLeft < 0.0085, `expected two-sided p ~ 0.0078, got ${pLeft}`);
  const scored = scoreCohortFactors(
    [
      { key: "empty", label: "Empty", group: "G", withCount: 20, withOutcome: 5, withoutCount: 0, withoutOutcome: 0 },
      { key: "sparse", label: "Sparse", group: "G", withCount: 15, withOutcome: 3, withoutCount: 15, withoutOutcome: 0 },
      { key: "borderline", label: "Borderline", group: "G", withCount: 100, withOutcome: 62, withoutCount: 100, withoutOutcome: 48 },
      { key: "strong", label: "Strong", group: "G", withCount: 200, withOutcome: 160, withoutCount: 200, withoutOutcome: 80 },
    ],
    400,
  );
  const byKey = new Map(scored.map((f) => [f.key, f]));
  assert.equal(byKey.get("empty")!.lift, null);
  assert.equal(byKey.get("empty")!.significant, false);
  assert.equal(byKey.get("sparse")!.test, "exact");
  assert.equal(byKey.get("sparse")!.significant, false);
  assert.equal(byKey.get("borderline")!.significant, false);
  assert.equal(byKey.get("strong")!.significant, true);
  assert.ok(byKey.get("strong")!.adjustedP < 0.001);
});
