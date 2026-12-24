import assert from "node:assert/strict";
import { test } from "node:test";
import { createSlots } from "./query-slots.ts";

test("admin queries run one at a time and the next waiter starts when a slot frees", async () => {
  const slots = createSlots(1, 4, "busy");
  const first = await slots.acquire();
  let secondStarted = false;
  const second = slots.acquire().then((release) => {
    secondStarted = true;
    return release;
  });
  await Promise.resolve();
  assert.equal(secondStarted, false);
  assert.equal(slots.running(), 1);
  assert.equal(slots.waiting(), 1);
  first();
  first();
  const releaseSecond = await second;
  assert.equal(secondStarted, true);
  assert.equal(slots.running(), 1);
  releaseSecond();
  assert.equal(slots.running(), 0);
});

test("a full queue rejects instead of piling more load on ClickHouse", async () => {
  const slots = createSlots(1, 1, "busy");
  const release = await slots.acquire();
  const queued = slots.acquire();
  await assert.rejects(slots.acquire(), /busy/);
  release();
  (await queued)();
  assert.equal(slots.running(), 0);
  assert.equal(slots.waiting(), 0);
});

test("an aborted waiter leaves the queue and never takes a slot", async () => {
  const slots = createSlots(1, 4, "busy");
  const release = await slots.acquire();
  const controller = new AbortController();
  const waiting = slots.acquire(controller.signal);
  controller.abort();
  await assert.rejects(waiting, { name: "AbortError" });
  assert.equal(slots.waiting(), 0);
  release();
  assert.equal(slots.running(), 0);
  const aborted = new AbortController();
  aborted.abort();
  await assert.rejects(slots.acquire(aborted.signal), { name: "AbortError" });
});
