import assert from "node:assert/strict";
import { test } from "node:test";
import { talkToMeFooter, talkToMeSize, talkToMeSpeedLabel } from "./copy.ts";

test("Talk to Me's footer says what turning it on downloads, with phone where iPhone says iPhone", () => {
  const off = talkToMeFooter(false, { kind: "absent", bytes: 55_915_832 });
  assert.match(off, /hold your phone to your ear to listen/);
  assert.match(off, /speaks it on this phone, and nothing you hear leaves it\./);
  assert.match(off, /Turning it on downloads the voice \(55\.9 MB\)\./);
  assert.match(off, /English only for now: answers in other languages aren’t read aloud\.$/);
  assert.doesNotMatch(off, /iPhone/);
  assert.match(talkToMeFooter(false, { kind: "checking" }), /Turning it on downloads the voice\. English only/);
  assert.match(talkToMeFooter(false, { kind: "failed", message: "x" }), /Turning it on downloads the voice\. English only/);
  assert.doesNotMatch(talkToMeFooter(true, { kind: "absent", bytes: 55_915_832 }), /Turning it on/);
  assert.doesNotMatch(talkToMeFooter(false, { kind: "ready", bytes: 66_331_433 }), /downloads/, "a voice already in needs no download");
});

test("Talk to Me's sizes and speeds read as on iPhone", () => {
  assert.equal(talkToMeSize(66_331_433), "66.3 MB");
  assert.equal(talkToMeSize(4_634), "5 KB");
  assert.deepEqual([0.8, 0.9, 1, 1.1, 1.25, 1.5].map(talkToMeSpeedLabel), ["0.8×", "0.9×", "1×", "1.1×", "1.25×", "1.5×"]);
});
