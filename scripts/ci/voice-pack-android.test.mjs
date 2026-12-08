import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../../apps/phone/scripts/build-voice-android", import.meta.url));
const PACK = fileURLToPath(new URL("../../packages/phone/android/src/main/java/com/ardia/talk/TalkVoicePack.kt", import.meta.url));

function build(lay) {
  const folder = mkdtempSync(join(tmpdir(), "voice-pack-"));
  try {
    const source = join(folder, "source");
    mkdirSync(join(source, "voices"), { recursive: true });
    lay(source);
    const run = spawnSync("bash", [SCRIPT, "--from", source, "--out", join(folder, "out")], { encoding: "utf8" });
    return { status: run.status, error: run.stderr.trim(), output: run.stdout };
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

test("every pinned file is checked before anything is packed", () => {
  const result = build(() => {});
  assert.equal(result.status, 1);
  for (const path of ["config.json", "tokenizer.json", "model.q8.gguf", ...["Harper", "Juniper", "Miles", "Preston", "Maeve", "Hugh"].map((name) => `voices/${name}.safetensors`)]) {
    assert.match(result.error, new RegExp(`${path.replace(/[.]/g, "\\.")}: missing`));
  }
  assert.equal(result.output, "");
});

test("a file of the wrong size or with the wrong hash is refused", () => {
  const result = build((source) => {
    writeFileSync(join(source, "config.json"), "{}");
    writeFileSync(join(source, "tokenizer.json"), "x".repeat(277_967));
  });
  assert.equal(result.status, 1);
  assert.match(result.error, /config\.json: 2 bytes, pinned 4634/);
  assert.match(result.error, /tokenizer\.json: SHA-256 differs from its pin/);
});

test("the download's file name, address, size and hash are pinned together", () => {
  const pack = readFileSync(PACK, "utf8");
  const name = pack.match(/const val FILE_NAME = "([^"]+)"/)?.[1];
  assert.equal(name, "phonon-31m-en-android.zip");
  assert.match(pack, /const val URL = "https:\/\/github\.com\/ardia-browser\/ardia-voices\/releases\/download\/phonon-31m-en-v0\.7\.1\/\$FILE_NAME"/);
  assert.match(pack, /const val BYTES = [0-9_]+L/);
  assert.match(pack, /const val SHA256 = "[0-9a-f]{64}"/);
});

test("every download the script makes has a connect timeout and a total deadline", () => {
  const script = readFileSync(SCRIPT, "utf8");
  const calls = script.split("\n").filter((line) => /\bcurl\b/.test(line));
  assert.ok(calls.length >= 2);
  for (const call of calls) {
    assert.match(call, /--connect-timeout \d+/, call);
    assert.match(call, /--max-time \d+/, call);
  }
});
