import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createPrivateKey, randomBytes, sign } from "node:crypto";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  FORK_BUNDLE_ID, FORK_NAME, applyInfoPlistEdits, enclosureProblem, feedProblem, feedSignature, feedUrlProblem, forkBuild,
  infoPlistEdits, publicKeyOfSeed, readVersionEnv,
} from "./fork-lib.mjs";

const macTest = (name, fn) => test(name, { skip: process.platform !== "darwin" && "plutil is macOS only" }, fn);
const PKCS8 = Buffer.from("302e020100300506032b657004220420", "hex");

function throwawayKey() {
  const seed = randomBytes(32);
  const privateKey = createPrivateKey({ key: Buffer.concat([PKCS8, seed]), format: "der", type: "pkcs8" });
  return { seed: seed.toString("base64"), privateKey, updateKey: publicKeyOfSeed(seed.toString("base64")) };
}

function signedFeed(body, privateKey) {
  const bytes = Buffer.from(body, "utf8");
  const signature = sign(null, bytes, privateKey).toString("base64");
  return Buffer.concat([bytes, Buffer.from(`<!-- sparkle-signatures:\nedSignature: ${signature}\nlength: ${bytes.length}\n-->\n`)]);
}

const feedBody = (build, enclosure) =>
  `<?xml version="1.0" standalone="yes"?><rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0"><channel><item><title>0.2.50</title><sparkle:version>${build}</sparkle:version>${enclosure}</item></channel></rss>`;

test("the update key's public half matches Sparkle's for a known seed", () => {
  assert.equal(publicKeyOfSeed("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="), "O2onvM62pC1io6jQKm8Nc2UyFXcd4kOmOsBIoYtZ2ik=");
  assert.throws(() => publicKeyOfSeed("c2hvcnQ="), /32-byte Ed25519 seed/);
});

test("the feed must be an https folder with a host and no credentials", () => {
  assert.equal(feedUrlProblem("https://updates.example.com/fork/"), null);
  assert.match(feedUrlProblem("http://updates.example.com/fork/"), /https/);
  assert.match(feedUrlProblem("https://user:pw@updates.example.com/fork/"), /credentials/);
  assert.match(feedUrlProblem("https://updates.example.com/fork"), /ends with \//);
  assert.match(feedUrlProblem("https://updates.example.com/fork/?x=1"), /query/);
  assert.match(feedUrlProblem("not a url"), /isn't a URL/);
});

test("the build number is upstream's build and the fork's commit count", () => {
  assert.equal(forkBuild("145", "12"), "145.12");
  assert.throws(() => forkBuild("145", "x"));
  assert.deepEqual(readVersionEnv("ARDIA_VERSION=0.2.50-nightly.4\nARDIA_BUILD=145\nARDIA_MIN_MACOS=14.0\n"), {
    version: "0.2.50-nightly.4",
    build: "145",
    minMacos: "14.0",
  });
});

macTest("the Info.plist edits name the fork, turn on the signed feed and drop the launch environment", () => {
  const dir = mkdtempSync(join(tmpdir(), "fork-plist-"));
  const plist = join(dir, "Info.plist");
  writeFileSync(plist, `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.ardia.browser</string><key>CFBundleName</key><string>Ardia</string>
<key>CFBundleVersion</key><string>145</string><key>SUFeedURL</key><string>https://ardia.dev/appcast.xml</string>
<key>ACReleaseNotesURL</key><string>https://ardia.dev/notes</string>
<key>LSEnvironment</key><dict><key>ARDIA_DATA_DIR</key><string>~/x</string><key>ARDIA_INSTANCE</key><string>updateFeed=http://x/</string></dict>
</dict></plist>`);
  const { updateKey } = throwawayKey();
  const run = (cmd, args) => spawnSync(cmd, args, { encoding: "utf8" });
  applyInfoPlistEdits(plist, infoPlistEdits({ build: "145.3", commit: "abc123", feed: "https://u.example.com/f/", updateKey }), run);
  const doc = JSON.parse(spawnSync("plutil", ["-convert", "json", "-o", "-", plist], { encoding: "utf8" }).stdout);
  assert.equal(doc.CFBundleIdentifier, FORK_BUNDLE_ID);
  assert.equal(doc.CFBundleName, FORK_NAME);
  assert.equal(doc.CFBundleDisplayName, FORK_NAME);
  assert.equal(doc.CFBundleVersion, "145.3");
  assert.equal(doc.ACForkCommit, "abc123");
  assert.equal(doc.SUFeedURL, "https://u.example.com/f/appcast.xml");
  assert.equal(doc.SUPublicEDKey, updateKey);
  assert.equal(doc.SURequireSignedFeed, true);
  assert.equal(doc.SUVerifyUpdateBeforeExtraction, true);
  assert.deepEqual(doc.LSEnvironment, {});
  assert.equal(doc.ACReleaseNotesURL, undefined);
  applyInfoPlistEdits(plist, infoPlistEdits({ build: "145.3", commit: "abc123" }), run);
  const off = JSON.parse(spawnSync("plutil", ["-convert", "json", "-o", "-", plist], { encoding: "utf8" }).stdout);
  assert.equal(off.SUFeedURL, undefined, "without a feed the build has no updates");
  assert.equal(off.SUEnableAutomaticChecks, false);
  rmSync(dir, { recursive: true, force: true });
});

test("a feed verifies only with its own signature over its exact bytes", () => {
  const { privateKey, updateKey } = throwawayKey();
  const feed = signedFeed(feedBody("145.3", ""), privateKey);
  assert.equal(feedProblem(feed, updateKey), null);
  assert.deepEqual(Object.keys(feedSignature(feed)).sort(), ["length", "signature", "start"]);
  const edited = Buffer.from(feed.toString("utf8").replace("0.2.50", "0.2.51"));
  assert.match(feedProblem(edited, updateKey), /doesn't verify/);
  assert.match(feedProblem(Buffer.from(feedBody("145.3", "")), updateKey), /no feed signature/);
  assert.match(feedProblem(feed, throwawayKey().updateKey), /doesn't verify/);
  const appended = Buffer.from(feed.toString("utf8").replace("<!-- sparkle-signatures:", "<!-- x --><!-- sparkle-signatures:"));
  assert.match(feedProblem(appended, updateKey), /covers \d+ bytes/);
});

test("the new item's enclosure is the archive, with its length and a signature from the update key", () => {
  const { privateKey, updateKey } = throwawayKey();
  const zip = randomBytes(300);
  const archive = "Ardia-Fork-0.2.50-145.3.zip";
  const signature = sign(null, zip, privateKey).toString("base64");
  const enclosure = (sig, length = zip.length, name = archive) =>
    `<enclosure url="https://u.example.com/f/${name}" length="${length}" type="application/octet-stream" sparkle:edSignature="${sig}"></enclosure>`;
  const check = (body) => enclosureProblem(Buffer.from(body), { build: "145.3", archive, zip, updateKey });
  assert.equal(check(feedBody("145.3", enclosure(signature))), null);
  assert.match(check(feedBody("145.2", enclosure(signature))), /no item for build 145\.3/);
  assert.match(check(feedBody("145.3", enclosure(signature, 1))), /length/);
  assert.match(check(feedBody("145.3", enclosure(signature, zip.length, "other.zip"))), /not Ardia-Fork/);
  assert.match(check(feedBody("145.3", enclosure(sign(null, randomBytes(9), privateKey).toString("base64")))), /doesn't verify/);
  assert.match(check(feedBody("145.3", `<enclosure url="https://u.example.com/f/${archive}" length="${zip.length}"></enclosure>`)), /no sparkle:edSignature/);
});

test("a Sparkle-written appcast in the shape 2.9.6 signs it verifies", () => {
  const { privateKey, updateKey } = throwawayKey();
  const body = `<?xml version="1.0" standalone="yes"?><!-- sparkle-sign-warning:
IMPORTANT: This file was signed by Sparkle. Any modifications to this file requires re-signing this file with generate_appcast! The signed signature will be embedded at the end of this file.
--><rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0">
    <channel>
        <item>
            <sparkle:version>7</sparkle:version>
        </item>
    </channel>
</rss>`;
  const bytes = Buffer.from(body);
  const feed = Buffer.concat([bytes, Buffer.from(`<!-- sparkle-signatures:\nedSignature: ${sign(null, bytes, privateKey).toString("base64")}\nlength: ${bytes.length}\n-->`)]);
  assert.equal(feedProblem(feed, updateKey), null);
});
