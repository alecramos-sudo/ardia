import { createPrivateKey, createPublicKey, verify } from "node:crypto";

export const FORK_NAME = "Ardia Fork";
export const FORK_BUNDLE_ID = "com.alecramos.ardiafork";
export const FORK_ARCHIVE_STEM = "Ardia-Fork";
export const FORK_CHANNEL = "stable";
export const DEFAULT_BASE = "upstream/main";

const ED25519_PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");
const FEED_SIGNATURE = /<!-- sparkle-signatures:\nedSignature: ([A-Za-z0-9+/]+={0,2})\nlength: (\d+)\n-->\s*$/;

export function publicKeyOfSeed(seedText, source = "the key file") {
  const seed = Buffer.from(String(seedText).trim(), "base64");
  if (seed.length !== 32) throw new Error(`${source} isn't a 32-byte Ed25519 seed in base64`);
  const key = createPublicKey(createPrivateKey({ key: Buffer.concat([ED25519_PKCS8_PREFIX, seed]), format: "der", type: "pkcs8" }));
  return key.export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
}

function publicKey(base64) {
  const raw = Buffer.from(base64, "base64");
  if (raw.length !== 32) throw new Error("the update key isn't a 32-byte Ed25519 public key");
  return createPublicKey({ key: Buffer.concat([ED25519_SPKI_PREFIX, raw]), format: "der", type: "spki" });
}

export function feedUrlProblem(feed) {
  let url;
  try {
    url = new URL(feed);
  } catch {
    return `--feed ${feed} isn't a URL`;
  }
  if (url.protocol !== "https:") return "--feed must be https: a distribution build refuses any other feed";
  if (!url.hostname) return "--feed needs a host";
  if (url.username || url.password) return "--feed can't carry credentials";
  if (url.search || url.hash) return "--feed can't carry a query or a fragment";
  if (!url.pathname.endsWith("/")) return "--feed is the folder the updates are served from, so it ends with /";
  return null;
}

export function forkBuild(baseBuild, ahead) {
  if (!/^\d+$/.test(String(baseBuild))) throw new Error(`ARDIA_BUILD ${baseBuild} isn't a whole number`);
  if (!/^\d+$/.test(String(ahead))) throw new Error(`the count of fork commits (${ahead}) isn't a whole number`);
  return `${baseBuild}.${ahead}`;
}

export function readVersionEnv(text) {
  const value = (name) => new RegExp(`^${name}=(.+)$`, "m").exec(text)?.[1]?.trim() ?? null;
  const version = value("ARDIA_VERSION");
  const build = value("ARDIA_BUILD");
  const minMacos = value("ARDIA_MIN_MACOS");
  if (!version || !build || !minMacos) throw new Error("version.env needs ARDIA_VERSION, ARDIA_BUILD and ARDIA_MIN_MACOS");
  return { version, build, minMacos };
}

export function infoPlistEdits({ bundleId = FORK_BUNDLE_ID, name = FORK_NAME, build, commit, feed = null, updateKey = null }) {
  const edits = [
    ["string", "CFBundleIdentifier", bundleId],
    ["string", "CFBundleName", name],
    ["string", "CFBundleDisplayName", name],
    ["string", "CFBundleVersion", build],
    ["string", "ACForkCommit", commit],
    ["remove", "LSEnvironment.ARDIA_DATA_DIR"],
    ["remove", "LSEnvironment.ARDIA_INSTANCE"],
    ["remove", "ACReleaseNotesURL"],
    ["remove", "ACSwitchesURL"],
  ];
  if (feed) {
    if (!updateKey) throw new Error("a feed needs the update key");
    edits.push(
      ["string", "SUFeedURL", `${feed}appcast.xml`],
      ["string", "SUPublicEDKey", updateKey],
      ["bool", "SURequireSignedFeed", true],
      ["bool", "SUVerifyUpdateBeforeExtraction", true],
      ["bool", "SUEnableAutomaticChecks", true],
    );
  } else {
    edits.push(["remove", "SUFeedURL"], ["bool", "SUEnableAutomaticChecks", false], ["bool", "SUAutomaticallyUpdate", false]);
  }
  return edits;
}

export function plutilArgs(edit, plist) {
  const [kind, key, value] = edit;
  if (kind === "remove") return ["-remove", key, plist];
  if (kind === "bool") return ["-replace", key, "-bool", value ? "YES" : "NO", plist];
  return ["-replace", key, "-string", String(value), plist];
}

export function applyInfoPlistEdits(plist, edits, run) {
  for (const edit of edits) {
    const result = run("plutil", plutilArgs(edit, plist));
    if (result.status !== 0 && edit[0] !== "remove") throw new Error(`couldn't set ${edit[1]} in ${plist}: ${String(result.stderr ?? "").trim()}`);
  }
}

export function feedSignature(xml) {
  const text = Buffer.isBuffer(xml) ? xml.toString("utf8") : String(xml);
  const match = FEED_SIGNATURE.exec(text);
  if (!match) return null;
  return { signature: match[1], length: Number(match[2]), start: Buffer.byteLength(text.slice(0, match.index), "utf8") };
}

export function feedProblem(xml, updateKey) {
  const bytes = Buffer.isBuffer(xml) ? xml : Buffer.from(String(xml), "utf8");
  const found = feedSignature(bytes);
  if (!found) return "the appcast carries no feed signature (Sparkle signs it only for an app that sets SURequireSignedFeed)";
  if (found.length !== found.start) return `the feed signature covers ${found.length} bytes, but the feed before it is ${found.start}`;
  const signed = verify(null, bytes.subarray(0, found.length), publicKey(updateKey), Buffer.from(found.signature, "base64"));
  return signed ? null : "the feed signature doesn't verify with the update key";
}

const attribute = (tag, name) => new RegExp(`\\s${name.replace(":", "\\:")}="([^"]*)"`).exec(tag)?.[1] ?? null;

export function enclosureProblem(xml, { build, archive, zip, updateKey }) {
  const text = Buffer.isBuffer(xml) ? xml.toString("utf8") : String(xml);
  const item = text.split("<item>").slice(1).find((part) => part.includes(`<sparkle:version>${build}</sparkle:version>`));
  if (!item) return `the appcast has no item for build ${build}`;
  const enclosure = /<enclosure\s[^>]*>/.exec(item.split("<sparkle:deltas>")[0])?.[0];
  if (!enclosure) return `build ${build}'s item has no enclosure`;
  const url = attribute(enclosure, "url") ?? "";
  if (!url.endsWith(`/${archive}`)) return `build ${build}'s enclosure is ${url}, not ${archive}`;
  if (Number(attribute(enclosure, "length")) !== zip.length) return `build ${build}'s enclosure length isn't the archive's ${zip.length} bytes`;
  const signature = attribute(enclosure, "sparkle:edSignature");
  if (!signature) return `build ${build}'s enclosure has no sparkle:edSignature`;
  return verify(null, zip, publicKey(updateKey), Buffer.from(signature, "base64")) ? null : `build ${build}'s archive signature doesn't verify with the update key`;
}

export function releaseNotes({ name = FORK_NAME, version, build, changes }) {
  return `**${name} ${version} (${build})**\n\n${changes.trim()}\n`;
}
