import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { DOWNLOAD_FAILURE_WHY, downloadFailedTitle, downloadFailureWhy, downloadRetries } from "./pagePrompts.ts";
import { webHost } from "../../lib/url.ts";
import { clearChoice, clearedDetail } from "../settings/settingsRules.ts";
import { COULD_NOT_SEND_DETAIL, sentDetail } from "../sync/syncRules.ts";

test("a web link's host drops the www, the port and any credentials, and a blob or data link has none", () => {
  assert.equal(webHost("https://www.Files.example:8443/a/otter.pdf?x=1"), "files.example");
  assert.equal(webHost("http://user:pw@127.0.0.1/x"), "127.0.0.1");
  assert.equal(webHost("blob:https://files.example/7b0c"), null);
  assert.equal(webHost("data:application/pdf;base64,AAA"), null);
});

test("a failed download is named in sentence case and gives the engine's reason as its own line, worded as #4536 words it", () => {
  assert.equal(downloadFailedTitle("quarterly-report.pdf"), "Couldn’t download quarterly-report.pdf");
  assert.equal(downloadFailedTitle(""), "Couldn’t download the file");
  assert.equal(downloadFailureWhy("server"), "The site didn’t send the file.");
  assert.equal(downloadFailureWhy("privateSessionEnded"), null);
  assert.equal(downloadFailureWhy(null), null);
  assert.deepEqual(Object.keys(DOWNLOAD_FAILURE_WHY).sort(), ["insecureRedirect", "network", "noSpace", "server", "storage", "tooManyRedirects", "unsupported"]);
});

test("Retry is offered only where trying again can help, on a web link, and never for a private page", () => {
  assert.equal(downloadRetries("network", "https://files.example/a.pdf", false), true);
  assert.equal(downloadRetries("server", "http://files.example/a.pdf", false), true);
  assert.equal(downloadRetries("network", "https://files.example/a.pdf", true), false);
  assert.equal(downloadRetries("noSpace", "https://files.example/a.pdf", false), false);
  assert.equal(downloadRetries("unsupported", "https://files.example/a.pdf", false), false);
  assert.equal(downloadRetries("network", "blob:https://files.example/1", false), false);
  assert.equal(downloadRetries(null, "https://files.example/a.pdf", false), false);
});

test("Clear Browsing Data says what it cleared and from when, and which kinds a phone can only clear entirely", () => {
  assert.equal(clearedDetail(clearChoice(true, true, true, false, "lastHour"), "lastHour"), "History, Cache, and Cookies · Last Hour");
  assert.equal(clearedDetail(clearChoice(true, false, false, true, "allTime"), "allTime"), "History and Archived Tabs · All Time");
  assert.equal(clearedDetail(clearChoice(true, true, false, false, "today"), "today", false), "History · Today, Cache · All Time");
  assert.equal(clearedDetail(clearChoice(false, false, true, false, "today"), "today", false), "Cookies · All Time");
});

test("a sent tab names its site unless it came from a private tab, and a failed send says what to check", () => {
  assert.equal(sentDetail("example.com", false), "example.com");
  assert.equal(sentDetail("example.com", true), null);
  assert.equal(sentDetail(null, false), null);
  assert.equal(COULD_NOT_SEND_DETAIL, "Check your connection and try again.");
});

test("Android's download notifications give the same reasons as the Downloads list, word for word", () => {
  const kotlin = readFileSync(fileURLToPath(new URL("../../../../../packages/phone/android/src/main/java/com/ardia/phone/DownloadNotices.kt", import.meta.url)), "utf8");
  const native = Object.fromEntries([...kotlin.matchAll(/DownloadFailure\.(\w+) to "([^"]+)"/g)].map(([, name, text]) => [name!.charAt(0).toLowerCase() + name!.slice(1), text]));
  assert.deepEqual(native, DOWNLOAD_FAILURE_WHY);
  assert.match(kotlin, new RegExp(`"${downloadFailedTitle("").replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"`));
});

test("iPhone's download notifications give the same reasons as the Downloads list, word for word", () => {
  const swift = readFileSync(fileURLToPath(new URL("../../../../../packages/phone/ios/ArdiaKit/Sources/ArdiaBrowser/Web/DownloadNotices.swift", import.meta.url)), "utf8");
  const native = Object.fromEntries([...swift.matchAll(/^\s+\.(\w+): "([^"]+)",$/gm)].map(([, name, text]) => [name!, text]));
  assert.deepEqual(Object.keys(native).sort(), ["network", "noSpace", "server", "storage", "tooManyRedirects", "unsupported"]);
  for (const [name, text] of Object.entries(native)) assert.equal(text, DOWNLOAD_FAILURE_WHY[name as keyof typeof DOWNLOAD_FAILURE_WHY]);
  assert.match(swift, new RegExp(`"${downloadFailedTitle("").replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"`));
});
