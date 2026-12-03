#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { fileURLToPath } from "node:url";
import {
  DEFAULT_BASE, FORK_ARCHIVE_STEM, FORK_BUNDLE_ID, FORK_CHANNEL, FORK_NAME, applyInfoPlistEdits, enclosureProblem,
  feedProblem, feedUrlProblem, forkBuild, infoPlistEdits, publicKeyOfSeed, readVersionEnv, releaseNotes,
} from "./fork-lib.mjs";

const USAGE = `usage: scripts/fork/package.mjs --out <dir> [options]

Builds the GPUI app from this checkout and packages it as ${FORK_NAME} (${FORK_BUNDLE_ID}): a zip, and with --feed a
signed Sparkle appcast for it. The checkout must be clean, so the build names one commit.

  --out <dir>               where the work and the site (zip, appcast.xml, notes, build.json) go; emptied first
  --base <ref>              the upstream the fork's commits are counted from (default ${DEFAULT_BASE}); the build number is
                            ARDIA_BUILD.<commits ahead of it>
  --framework <path>        the Chromium Framework.framework to bundle (default: the prebuilt engine for this checkout's
                            engine key, from scripts/build-gpui-macos.sh --release --print-framework)
  --target-dir <dir>        the cargo target dir for the release build (default: $CARGO_TARGET_DIR, else target/release-gpui)
  --feed <https URL>        the folder the updates are served from, ending in /; turns updates on with a signed feed
  --ed-key-file <file>      the Sparkle EdDSA private key file (base64 seed, outside the repository, mode 600); needed with --feed
  --sparkle <bin dir>       the bin folder of Sparkle 2.9.6 (or SPARKLE_BIN); needed with --feed
  --identity <identity>     sign with this Developer ID Application identity through scripts/release/export-sign.sh
                            (default: ad hoc, no notarization)
  --profile <file>          the Developer ID provisioning profile for ${FORK_BUNDLE_ID}; needed with --identity
  --team <team id>          the team the identity and the profile belong to, checked by scripts/fork/verify.sh
  --notary-profile <name>   the notarytool keychain profile (or NOTARY_PROFILE); needed with --identity
  --dry-run                 check the inputs and print the steps without building, signing or writing anything
  -h, --help                show this help

The update key is only ever read from --ed-key-file: nothing here reads the login keychain. The feed is signed by
generate_appcast (the app asks for a signed feed) and checked here with Node's Ed25519, before anything is published.`;

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const fail = (message) => {
  console.error(`error: ${message}`);
  process.exit(1);
};

let opts;
try {
  opts = parseArgs({
    options: {
      out: { type: "string" },
      base: { type: "string", default: DEFAULT_BASE },
      framework: { type: "string" },
      "target-dir": { type: "string" },
      feed: { type: "string" },
      "ed-key-file": { type: "string" },
      sparkle: { type: "string" },
      identity: { type: "string" },
      profile: { type: "string" },
      team: { type: "string" },
      "notary-profile": { type: "string" },
      "dry-run": { type: "boolean" },
      help: { type: "boolean", short: "h" },
    },
  }).values;
} catch (error) {
  console.error(`${error.message}\n\n${USAGE}`);
  process.exit(64);
}
if (opts.help) {
  console.log(USAGE);
  process.exit(0);
}
if (!opts.out) {
  console.error(USAGE);
  process.exit(64);
}

const dry = !!opts["dry-run"];
const sparkle = opts.sparkle ?? process.env.SPARKLE_BIN ?? null;
const notaryProfile = opts["notary-profile"] ?? process.env.NOTARY_PROFILE ?? null;
const keyFile = opts["ed-key-file"] ? resolve(opts["ed-key-file"]) : null;
const feed = opts.feed ?? null;
if (feed) {
  const problem = feedUrlProblem(feed);
  if (problem) fail(problem);
  if (!keyFile) fail("--feed needs --ed-key-file: the update key is read only from a file");
  if (!sparkle || !existsSync(join(sparkle, "generate_appcast"))) fail("--feed needs --sparkle (or SPARKLE_BIN), the bin folder of Sparkle 2.9.6");
}
if (keyFile && !feed) fail("--ed-key-file goes with --feed");
if (keyFile) {
  if (!existsSync(keyFile)) fail(`${keyFile} doesn't exist`);
  if (keyFile.startsWith(`${repo}/`)) fail(`${keyFile} is inside the repository; keep the update key outside it`);
  if ((statSync(keyFile).mode & 0o077) !== 0) fail(`${keyFile} can be read by others; chmod 600 it`);
}
const identity = opts.identity ?? null;
if (identity && (!opts.profile || !opts.team || !notaryProfile)) fail("--identity needs --profile, --team and --notary-profile (or NOTARY_PROFILE)");
if (!identity && (opts.profile || opts.team || opts["notary-profile"])) fail("--profile, --team and --notary-profile go with --identity");
if (opts.profile && !existsSync(opts.profile)) fail(`no provisioning profile at ${opts.profile}`);

const run = (cmd, args, options = {}) => spawnSync(cmd, args, { encoding: "utf8", maxBuffer: 1 << 26, ...options });
const must = (cmd, args, options = {}) => {
  if (dry) {
    console.log(`+ ${[cmd, ...args].map((a) => (/\s/.test(a) ? JSON.stringify(a) : a)).join(" ")}`);
    return "";
  }
  const result = run(cmd, args, { stdio: ["ignore", "pipe", "inherit"], ...options });
  if (result.status !== 0) fail(`${cmd} ${args.slice(0, 2).join(" ")} exited ${result.status ?? result.signal}`);
  return result.stdout;
};
const git = (...args) => {
  const result = run("git", ["-C", repo, ...args]);
  if (result.status !== 0) fail(`git ${args.join(" ")}: ${result.stderr.trim()}`);
  return result.stdout.trim();
};

if (git("status", "--porcelain")) {
  if (!dry) fail("the checkout has uncommitted changes: commit them so the build names one commit");
  console.log("note: the checkout has uncommitted changes, which a real run refuses");
}
const commit = git("rev-parse", "--short=12", "HEAD");
const ahead = git("rev-list", "--count", `${opts.base}..HEAD`);
const { version, build: upstreamBuild, minMacos } = readVersionEnv(readFileSync(join(repo, "version.env"), "utf8"));
const build = forkBuild(upstreamBuild, ahead);
const updateKey = keyFile ? publicKeyOfSeed(readFileSync(keyFile, "utf8"), keyFile) : null;

const out = resolve(opts.out);
const dist = join(out, "dist");
const site = join(out, "site");
const logs = join(out, "logs");
const archive = join(dist, "Ardia.xcarchive");
const archived = join(archive, "Products/Applications/Ardia.app");
const app = join(out, `${FORK_NAME}.app`);
const zipName = `${FORK_ARCHIVE_STEM}-${version}-${build}.zip`;
const target = resolve(opts["target-dir"] ?? process.env.CARGO_TARGET_DIR ?? join(repo, "target/release-gpui"));
console.log(`${FORK_NAME} ${version} (${build}) from ${commit}, ${ahead} commits ahead of ${opts.base}${dry ? " (dry run)" : ""}`);

if (!dry) {
  rmSync(out, { recursive: true, force: true });
  mkdirSync(dist, { recursive: true });
  mkdirSync(site, { recursive: true });
  mkdirSync(logs, { recursive: true });
}

let framework = opts.framework ? resolve(opts.framework) : null;
if (!framework) framework = must(join(repo, "scripts/build-gpui-macos.sh"), ["--release", "--print-framework"]).trim() || "<prebuilt engine>";
must(join(repo, "scripts/release/gpui-archive.sh"), [dist, framework, target, version, build, FORK_CHANNEL, minMacos], {
  env: { ...process.env, GPUI_TREE: repo },
});

const edits = infoPlistEdits({ build, commit, feed, updateKey });
const plist = join(archived, "Contents/Info.plist");
if (dry) for (const [kind, key, value] of edits) console.log(`+ Info.plist ${kind} ${key}${value === undefined ? "" : ` = ${value}`}`);
else applyInfoPlistEdits(plist, edits, run);
must("plutil", ["-lint", "-s", plist]);

const exported = join(dist, "export/Ardia.app");
if (identity) {
  must(join(repo, "scripts/release/export-sign.sh"), [dist, archive, identity, resolve(opts.profile), FORK_BUNDLE_ID]);
} else {
  must("ditto", [archived, exported]);
  must("codesign", ["--force", "--sign", "-", join(exported, "Contents/Helpers/ArdiaPluginHost")]);
  must("codesign", ["--force", "--sign", "-", exported]);
}
must("ditto", [exported, app]);
must(join(repo, "scripts/fork/verify.sh"), [app, FORK_BUNDLE_ID, identity ? opts.team : "adhoc", ...(feed ? ["--signed-feed"] : [])]);
if (identity) must(join(repo, "scripts/release/notarize.sh"), [app, logs], { env: { ...process.env, NOTARY_PROFILE: notaryProfile } });

const zip = join(site, zipName);
must("ditto", ["-c", "-k", "--keepParent", app, zip]);
if (feed) {
  const notes = releaseNotes({ version, build, changes: git("log", "--no-merges", "--format=- %s", `${opts.base}..HEAD`) || "- No fork changes." });
  if (dry) console.log(`+ write ${zip.replace(/\.zip$/, ".md")}`);
  else writeFileSync(zip.replace(/\.zip$/, ".md"), notes);
  const appcast = join(site, "appcast.xml");
  const generate = join(sparkle, "generate_appcast");
  must(generate, ["--ed-key-file", keyFile, "--download-url-prefix", feed, "--embed-release-notes", "--maximum-deltas", "0", "-o", appcast, site]);
  if (!dry) {
    const xml = readFileSync(appcast);
    const problem = feedProblem(xml, updateKey) ?? enclosureProblem(xml, { build, archive: zipName, zip: readFileSync(zip), updateKey });
    if (problem) fail(`${appcast}: ${problem}`);
  }
}
if (dry) {
  console.log("dry run: nothing was built, signed or written");
  process.exit(0);
}
cpSync(zip, join(site, `${FORK_ARCHIVE_STEM}.zip`));
const sha256 = run("shasum", ["-a", "256", zip]).stdout.split(" ")[0];
const info = {
  name: FORK_NAME,
  bundleId: FORK_BUNDLE_ID,
  dataDir: `~/Library/Application Support/${FORK_BUNDLE_ID}`,
  signed: identity ? `developer-id ${opts.team}` : "ad-hoc",
  notarized: !!identity,
  version,
  build,
  commit,
  base: opts.base,
  feed: feed ? `${feed}appcast.xml` : null,
  archive: zipName,
  sha256,
  bytes: statSync(zip).size,
};
writeFileSync(join(site, "build.json"), `${JSON.stringify(info, null, 2)}\n`);
console.log(JSON.stringify({ ...info, app, site }, null, 2));
