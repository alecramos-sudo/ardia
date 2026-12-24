import assert from "node:assert/strict";
import { test } from "node:test";
import { BodyTooLargeError, readCappedText } from "./capped-body.ts";

function streamOf(chunks: string[], onCancel: () => void = () => undefined) {
  const encoder = new TextEncoder();
  let index = 0;
  return new ReadableStream<Uint8Array>({
    pull(controller) {
      if (index < chunks.length) controller.enqueue(encoder.encode(chunks[index++]!));
      else controller.close();
    },
    cancel: onCancel,
  });
}

test("a response within the cap is read whole, multi-byte characters intact", async () => {
  const text = await readCappedText(streamOf(['{"data":["é', '漢"]}']), 1024, "too large");
  assert.equal(text, '{"data":["é漢"]}');
});

test("a response past the cap stops streaming, cancels the source and fails instead of buffering it", async () => {
  let cancelled = false;
  let pulled = 0;
  const chunks = Array.from({ length: 100 }, () => "x".repeat(1000));
  const stream = streamOf(chunks, () => {
    cancelled = true;
  });
  const counting = stream.pipeThrough(
    new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, controller) {
        pulled++;
        controller.enqueue(chunk);
      },
    }),
  );
  await assert.rejects(readCappedText(counting, 5_000, "too large"), (err: unknown) => err instanceof BodyTooLargeError && /too large/.test(err.message));
  assert.ok(pulled <= 7, `read ${pulled} chunks`);
  assert.equal(cancelled, true);
});

test("an empty body reads as empty text", async () => {
  assert.equal(await readCappedText(null, 10, "too large"), "");
});
