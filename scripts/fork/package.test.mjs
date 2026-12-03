import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { FORK_BUNDLE_ID } from "./fork-lib.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const pkg = join(here, "package.mjs");
const macTest = (name, fn) => test(name, { skip: process.platform !== "darwin" && "codesign is macOS only" }, fn);
const scratch = mkdtempSync(join(tmpdir(), "fork-package-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));

const packageRun = (...args) => spawnSync(process.execPath, [pkg, ...args], { encoding: "utf8", env: { ...process.env, SPARKLE_BIN: "", NOTARY_PROFILE: "" } });

function keyFile(mode = 0o600) {
  const file = join(scratch, `key-${mode.toString(8)}`);
  writeFileSync(file, Buffer.alloc(32, 7).toString("base64"));
  chmodSync(file, mode);
  return file;
}

function fakeSparkle() {
  const bin = join(scratch, "sparkle-bin");
  mkdirSync(bin, { recursive: true });
  writeFileSync(join(bin, "generate_appcast"), "#!/bin/sh\nexit 1\n");
  chmodSync(join(bin, "generate_appcast"), 0o755);
  return bin;
}

test("--help names every option and the rule that the key comes only from a file", () => {
  const help = packageRun("--help");
  assert.equal(help.status, 0);
  for (const option of ["--out", "--base", "--framework", "--feed", "--ed-key-file", "--sparkle", "--identity", "--profile", "--team", "--notary-profile", "--dry-run"])
    assert.match(help.stdout, new RegExp(`${option}\\b`));
  assert.match(help.stdout, /default upstream\/main/);
  assert.match(help.stdout, /nothing here reads the login keychain/);
  assert.equal(packageRun().status, 64);
});

test("the feed must be https and the key a private file outside the repository", () => {
  const out = join(scratch, "out");
  const sparkle = fakeSparkle();
  assert.match(packageRun("--out", out, "--feed", "http://u.example.com/f/", "--ed-key-file", keyFile(), "--sparkle", sparkle).stderr, /https/);
  assert.match(packageRun("--out", out, "--feed", "https://u.example.com/f/", "--sparkle", sparkle).stderr, /needs --ed-key-file/);
  assert.match(packageRun("--out", out, "--feed", "https://u.example.com/f/", "--ed-key-file", keyFile(0o644), "--sparkle", sparkle).stderr, /chmod 600/);
  const inside = join(root, "version.env");
  assert.match(packageRun("--out", out, "--feed", "https://u.example.com/f/", "--ed-key-file", inside, "--sparkle", sparkle).stderr, /inside the repository/);
  assert.match(packageRun("--out", out, "--feed", "https://u.example.com/f/", "--ed-key-file", keyFile()).stderr, /needs --sparkle/);
  assert.match(packageRun("--out", out, "--identity", "Developer ID Application: X").stderr, /needs --profile, --team and --notary-profile/);
});

test("a dry run builds with gpui-archive, signs ad hoc, verifies and makes a signed feed, without writing anything", () => {
  const out = join(scratch, "dry");
  const run = packageRun("--out", out, "--base", "HEAD", "--dry-run", "--framework", "/nowhere/Chromium Framework.framework",
    "--feed", "https://u.example.com/f/", "--ed-key-file", keyFile(), "--sparkle", fakeSparkle());
  assert.equal(run.status, 0, run.stderr);
  const lines = run.stdout.split("\n");
  const step = (pattern) => lines.findIndex((line) => pattern.test(line));
  const order = [/gpui-archive\.sh .* stable /, /Info\.plist string CFBundleIdentifier = com\.alecramos\.ardiafork/, /Info\.plist remove LSEnvironment\.ARDIA_DATA_DIR/,
    /Info\.plist bool SURequireSignedFeed = true/, /codesign --force --sign - /, /fork\/verify\.sh .* adhoc --signed-feed/, /ditto -c -k --keepParent/,
    /generate_appcast --ed-key-file /, /dry run: nothing/].map(step);
  assert.ok(order.every((at) => at >= 0), `missing a step:\n${run.stdout}`);
  assert.deepEqual([...order].sort((a, b) => a - b), order, "the steps run in order");
  assert.ok(!lines.some((line) => /export-sign|notarize/.test(line)), "an ad hoc build isn't exported or notarized");
  assert.throws(() => readFileSync(join(out, "site/build.json")), "a dry run writes nothing");
});

test("a Developer ID dry run exports with the fork's bundle id and notarizes with the given profile", () => {
  const profile = join(scratch, "fork.provisionprofile");
  writeFileSync(profile, "profile");
  const run = packageRun("--out", join(scratch, "dry-id"), "--base", "HEAD", "--dry-run", "--framework", "/nowhere/F.framework",
    "--identity", "Developer ID Application: Fork (ABCDE12345)", "--profile", profile, "--team", "ABCDE12345", "--notary-profile", "fork-notary");
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, new RegExp(`export-sign\\.sh .* ${FORK_BUNDLE_ID.replaceAll(".", "\\.")}`));
  assert.match(run.stdout, /fork\/verify\.sh .* ABCDE12345\n/);
  assert.match(run.stdout, /notarize\.sh /);
  assert.ok(!/generate_appcast/.test(run.stdout), "no feed without --feed");
});

test("no build script takes a prebuilt engine's SHA-256 from the host that serves the engine", () => {
  for (const script of ["scripts/build-gpui-macos.sh", "packages/ardiacore/scripts/fetch-engine.sh"]) {
    const text = readFileSync(join(root, script), "utf8");
    assert.ok(!/raw\.githubusercontent\.com\/[^\s"]*prebuilt-engines/.test(text) && !/raw\.githubusercontent\.com\/\$prebuilt_repo/.test(text), `${script} reads the expected SHA-256 from GitHub`);
  }
});

const PLIST = (id) => `<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Ardia</string><key>CFBundleIdentifier</key><string>${id}</string><key>ACForkCommit</key><string>abc</string></dict></plist>`;

function fakeForkApp(name, { id = FORK_BUNDLE_ID, phishingOn = true } = {}) {
  const app = join(scratch, name, "Ardia Fork.app");
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  mkdirSync(join(app, "Contents/Resources/Extensions/ublock/assets"), { recursive: true });
  writeFileSync(join(app, "Contents/Info.plist"), PLIST(id));
  copyFileSync("/usr/bin/true", join(app, "Contents/MacOS/Ardia"));
  writeFileSync(join(app, "Contents/Resources/Extensions/ublock/manifest.json"), "{}");
  writeFileSync(join(app, "Contents/Resources/Extensions/ublock/assets/assets.json"), JSON.stringify({ "curben-phishing": phishingOn ? {} : { off: true } }));
  execFileSync("codesign", ["--force", "--sign", "-", app], { stdio: "ignore" });
  return app;
}

macTest("verify.sh takes the bundle id and team as parameters and checks the phishing list", () => {
  const verify = (...args) => spawnSync("bash", [join(here, "verify.sh"), ...args], { encoding: "utf8" });
  const good = verify(fakeForkApp("good"), FORK_BUNDLE_ID, "adhoc");
  assert.equal(good.status, 0, good.stderr);
  assert.match(verify(fakeForkApp("upstream", { id: "com.ardia.browser" }), FORK_BUNDLE_ID, "adhoc").stderr, /bundle id is com\.ardia\.browser/);
  assert.match(verify(fakeForkApp("phish", { phishingOn: false }), FORK_BUNDLE_ID, "adhoc").stderr, /phishing list/);
  assert.match(verify(fakeForkApp("feedless"), FORK_BUNDLE_ID, "adhoc", "--signed-feed").stderr, /SURequireSignedFeed/);
  assert.match(verify(fakeForkApp("team"), FORK_BUNDLE_ID, "ABCDE12345").stderr, /designated requirement/);
  assert.match(verify(fakeForkApp("badteam"), FORK_BUNDLE_ID, "nope").stderr, /ten capitals/);
});
