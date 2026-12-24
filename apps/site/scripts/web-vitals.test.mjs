import assert from "node:assert/strict";
import { test } from "node:test";

test("LCP attribution finds the last matching resource in either buffer without findLast", async () => {
  const observers = new Map();
  const resources = [{ name: "fallback" }, { name: "fallback" }, { name: "other" }];
  const target = new EventTarget();
  globalThis.document = { visibilityState: "visible" };
  globalThis.addEventListener = target.addEventListener.bind(target);
  globalThis.PerformanceObserver = class {
    static supportedEntryTypes = ["resource", "largest-contentful-paint"];
    constructor(callback) {
      this.callback = callback;
    }
    observe({ type }) {
      observers.set(type, (entries) => this.callback({ getEntries: () => entries }));
    }
  };
  performance.getEntriesByType = (type) => type === "resource" ? resources : [];
  const { onLCP } = await import("web-vitals/attribution");
  const reports = [];
  onLCP((metric) => reports.push(metric.attribution.lcpResourceEntry), { reportAllChanges: true });
  const buffered = [{ name: "image" }, { name: "image" }, { name: "other" }];
  observers.get("resource")(buffered);
  const original = Object.getOwnPropertyDescriptor(Array.prototype, "findLast");
  const at = Object.getOwnPropertyDescriptor(Array.prototype, "at");
  try {
    delete Array.prototype.findLast;
    delete Array.prototype.at;
    observers.get("largest-contentful-paint")(["image", "fallback", "missing"].map((url, i) => ({
      url, entryType: "largest-contentful-paint", startTime: 100 + i,
    })));
    await Promise.resolve();
  } finally {
    Object.defineProperty(Array.prototype, "findLast", original);
    Object.defineProperty(Array.prototype, "at", at);
  }
  assert.equal(reports.length, 3);
  assert.equal(reports[0], buffered[1]);
  assert.equal(reports[1], resources[1]);
  assert.equal(reports[2], undefined);
});
