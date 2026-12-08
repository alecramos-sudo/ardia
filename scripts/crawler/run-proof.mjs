#!/usr/bin/env node
import { execFile } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { attach, isAlive, launch, session, sleep } from "../lib/instance.mjs";
import { GpuiControl } from "../benchmarks/desktop/gpui-driver.mjs";
import { createCrawlerMatcher } from "../../packages/ardiacore/scripts/crawler-rules.mjs";
import { EXPIRED, FIXTURE_HOSTS, MUST_LOAD, OTHER, SHOP, startFixtureServer } from "./fixture-server.mjs";
import { checkNetLog as readNetLog } from "./netlog-check.mjs";
import { appSwitches } from "./netlog-switches.mjs";

function checkNetLog(path, options) {
  if (!existsSync(path)) {
    return { requests: 0, trackers: [], vendors: {}, verdict: { pass: false, why: `no NetLog at ${path}: Chrome never got --log-net-log` } };
  }
  return readNetLog(path, options);
}

const USAGE = `usage: scripts/crawler/run-proof.mjs <app> [--out DIR]

Runs the crawler-mode proof (spec/crawler-mode.md, Test plan) on hidden scratch instances of a GPUI build:
  T2  the local fixture page (every vendor's embed, first-party beacons, sendBeacon, a service worker, iframes, a popup,
      a tab opened over CDP and never attached) with crawler mode on, and once off as the control; crawler.reset and a
      runtime failure over the control socket
  T3  X-Ardia-Crawler and Shopify signature headers as the fixture server saw them, on a separate signed instance with
      no NetLog (Chrome's NetLog records headers), including redirects to another host and to plain http
  T4  fail closed (ARDIA_TEST crawlerRulesFail=1), and the launcher's refusals
uBlock Origin is told to trust the fixture hosts and google-analytics.com (sites.allowAds) so only the crawler ruleset
blocks, a top-level google-analytics.com page included. Every instance
is quit by its pid. Prints a pass/fail table and the evidence folder; exit 0 only when every check passes.`;

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const launcher = join(repo, "scripts/agent/crawler-launch");
const VENDORS = ["google", "shopify", "meta", "microsoft", "klaviyo", "tiktok", "pinterest", "hotjar"];
const FAKE_SIGNATURE = "sig1=:Y3Jhd2xlci1wcm9vZi1zaWduYXR1cmU=:";
const SIGNATURE_MARK = "Y3Jhd2xlci1wcm9vZi1zaWduYXR1cmU";
const MAIN_FRAME_HIT = "open_main_frame";
const INSTANCE_REFUSAL = "every profile is a crawler profile in this instance";
const EVERYDAY_REFUSAL = "crawler profiles in the everyday browser aren't in this build";

function parseArgs(argv) {
  const out = {};
  const positional = [];
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--out") out.out = argv[++i];
    else positional.push(argv[i]);
  }
  out.app = positional[0];
  return out;
}

const run = (command, args, options = {}) => new Promise((done) => {
  execFile(command, args, { encoding: "utf8", timeout: 240000, maxBuffer: 64 << 20, ...options }, (error, stdout, stderr) => {
    done({ code: error ? (typeof error.code === "number" ? error.code : 1) : 0, stdout, stderr });
  });
});

function signatureInput(expires) {
  return `sig1=("@authority" "signature-agent");created=1763500000;expires=${expires};keyid="crawler-proof";tag="web-bot-auth"`;
}

class Cdp {
  constructor(url) {
    this.url = url;
    this.next = 0;
    this.pending = new Map();
    this.events = [];
  }
  async open() {
    this.ws = new WebSocket(this.url);
    await new Promise((ok, bad) => { this.ws.onopen = ok; this.ws.onerror = () => bad(new Error("DevTools connection failed")); });
    this.ws.onmessage = (m) => {
      const msg = JSON.parse(m.data);
      if (msg.id && this.pending.has(msg.id)) {
        this.pending.get(msg.id)(msg);
        this.pending.delete(msg.id);
      } else if (msg.method) this.events.push(msg);
    };
    return this;
  }
  send(method, params = {}, sessionId, timeout = 20000) {
    const id = ++this.next;
    return new Promise((ok, bad) => {
      this.pending.set(id, (msg) => (msg.error ? bad(new Error(`${method}: ${msg.error.message}`)) : ok(msg.result)));
      this.ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
      setTimeout(() => this.pending.has(id) && (this.pending.delete(id), bad(new Error(`${method}: timed out`))), timeout);
    });
  }
  of(sessionId, method) {
    return this.events.filter((e) => e.sessionId === sessionId && (!method || e.method === method));
  }
  close() {
    try { this.ws.close(); } catch {}
  }
}

async function until(seconds, test) {
  const end = Date.now() + seconds * 1000;
  for (;;) {
    const value = await test();
    if (value) return value;
    if (Date.now() > end) return null;
    await sleep(250);
  }
}

const readJson = (path) => {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return null;
  }
};

const fixtureUrl = (r) => `https://${r.host}${r.path}${r.query}`;
const firstProfile = (status) => Object.values(status?.profiles ?? {})[0] ?? null;

async function startRun(name, root, extra) {
  const dir = join(root, name);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const fixture = await startFixtureServer({ dir: join(dir, "fixture") });
  const netLog = join(dir, "netlog.json");
  const args = [extra.app, "--data-dir", join(dir, "data"), ...(extra.netLog === false ? [] : ["--net-log", netLog]), "--timeout", "120",
    ...fixture.switches.flatMap((s) => ["--switch", s]), ...extra.args];
  const launched = await run(process.execPath, [launcher, ...args]);
  writeFileSync(join(dir, "launcher.out"), `exit ${launched.code}\n--- stdout\n${launched.stdout}--- stderr\n${launched.stderr}`);
  const line = launched.stdout.trim().split("\n").filter(Boolean).at(-1) ?? "";
  let info = null;
  try {
    info = JSON.parse(line);
  } catch {
    info = { unparsed: line };
  }
  return { name, dir, data: join(dir, "data"), fixture, netLog, launched, info };
}

async function control(instance) {
  return GpuiControl.open(instance.data, { timeoutMs: 30000, alive: () => isAlive(instance.pid) });
}

async function trustFixtureHosts(ctl) {
  const answers = [];
  for (const site of [...FIXTURE_HOSTS, "google-analytics.com"]) {
    let answer = null;
    await until(60, async () => {
      answer = await ctl.call("sites.allowAds", { site }, 30000);
      return answer.result?.trusted === true;
    });
    answers.push(answer);
  }
  return answers.every((a) => a?.result?.trusted === true) ? true : answers.map((a) => a?.error?.message ?? a?.result);
}

async function openTab(cdp, url) {
  const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
  for (const domain of ["Network", "Page", "Runtime", "Log"]) await cdp.send(`${domain}.enable`, {}, sessionId);
  await cdp.send("Page.navigate", { url }, sessionId);
  await until(20, () => cdp.of(sessionId, "Page.loadEventFired").length > 0);
  return { targetId, sessionId };
}

async function evaluate(cdp, sessionId, expression, userGesture = false) {
  const r = await cdp.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture }, sessionId);
  return r.result?.value;
}

async function navigate(cdp, sessionId, url) {
  const before = cdp.of(sessionId, "Page.loadEventFired").length;
  const r = await cdp.send("Page.navigate", { url }, sessionId);
  await until(15, () => cdp.of(sessionId, "Page.loadEventFired").length > before || r.errorText);
  return r;
}

function blockedByClient(cdp, sessionIds, matcher) {
  const urls = new Map();
  for (const e of cdp.events) if (e.method === "Network.requestWillBeSent" && sessionIds.includes(e.sessionId)) urls.set(`${e.sessionId}:${e.params.requestId}`, e.params.request.url);
  const blocked = {};
  for (const e of cdp.events) {
    if (e.method !== "Network.loadingFailed" || !sessionIds.includes(e.sessionId) || e.params.errorText !== "net::ERR_BLOCKED_BY_CLIENT") continue;
    const url = urls.get(`${e.sessionId}:${e.params.requestId}`) ?? "";
    const vendor = matcher.blockedBy(url)?.vendor ?? "other";
    blocked[vendor] = (blocked[vendor] ?? 0) + 1;
  }
  return blocked;
}

async function windowsNow(ctl) {
  const answer = await ctl.call("windows");
  return (answer.result ?? []).map((w) => ({ id: w.id, kind: w.kind, profile: w.profile, tabs: (w.tabs ?? []).map((t) => ({ id: t.id, url: t.url })) }));
}

async function webkitAttempt(ctl, port, host) {
  const first = (await windowsNow(ctl)).find((w) => w.kind === "normal")?.tabs[0];
  const navigated = first ? await ctl.call("navigate", { tab: first.id, url: `https://${host}/?tab=window` }, 30000) : { error: "no window tab" };
  const tab = await until(15, async () => (await windowsNow(ctl)).flatMap((w) => w.tabs).find((t) => (t.url ?? "").includes(host)));
  if (!tab) return { found: false, navigated, windows: await windowsNow(ctl) };
  const tried = await ctl.call("run", { command: "togglePageEngine", tab: tab.id }, 30000);
  await sleep(4000);
  const after = (await windowsNow(ctl)).flatMap((w) => w.tabs).find((t) => t.id === tab.id);
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const stillChromium = !!after && targets.some((t) => t.type === "page" && (t.url ?? "") === after.url);
  return { found: true, tab: tab.id, url: tab.url, answer: tried.error ?? tried.result, after: after ?? null, stillChromium, windows: await windowsNow(ctl) };
}

async function drive(launched) {
  const instance = attach(launched.data);
  const ctl = await control(instance);
  const evidence = { fixtureHostsTrusted: await trustFixtureHosts(ctl) };
  const version = await (await fetch(`http://127.0.0.1:${instance.port}/json/version`)).json();
  const cdp = await new Cdp(version.webSocketDebuggerUrl).open();
  const main = await openTab(cdp, `https://${SHOP}/?tab=main`);
  await until(10, async () => (await evaluate(cdp, main.sessionId, "window.__fixture && window.__fixture.serviceWorker")) !== undefined);
  await sleep(3000);
  evidence.fixture = await evaluate(cdp, main.sessionId, "JSON.parse(JSON.stringify(window.__fixture))");
  evidence.popupOpened = await evaluate(cdp, main.sessionId, "window.openPopup()", true);
  await cdp.send("Target.createTarget", { url: `https://${SHOP}/?tab=unattached` });
  await sleep(4000);
  evidence.mainFrameOpened = await evaluate(cdp, main.sessionId, `!!window.open('https://www.google-analytics.com/g/collect?v=2&tid=G-FIXTURE01&en=${MAIN_FRAME_HIT}', '_blank')`, true);
  await sleep(2000);
  await navigate(cdp, main.sessionId, `https://${SHOP}/redirect-other?from=nav`);
  await navigate(cdp, main.sessionId, `https://${SHOP}/redirect-http?from=nav`);
  await navigate(cdp, main.sessionId, `https://${SHOP}/next`);
  await navigate(cdp, main.sessionId, `https://${EXPIRED}/expired`);
  await navigate(cdp, main.sessionId, `https://${OTHER}/other`);
  await sleep(1500);
  evidence.consoleCors = cdp.of(main.sessionId).filter((e) => (e.method === "Log.entryAdded" && /CORS/i.test(e.params.entry.text)) ||
    (e.method === "Runtime.consoleAPICalled" && /CORS/i.test(JSON.stringify(e.params.args)))).length;
  evidence.cdpBlocked = blockedByClient(cdp, [main.sessionId], createCrawlerMatcher());
  evidence.crawlerState = (await ctl.call("crawler.state")).result ?? null;
  evidence.setProfile = (await ctl.call("crawler.setProfile", { profileId: "default", enabled: true })).error ?? null;
  cdp.close();
  return { instance, ctl, evidence };
}

async function waitBlockedCounts(data, seconds) {
  const path = join(data, "crawler/status.json");
  return until(seconds, () => {
    const p = firstProfile(readJson(path));
    return p && Object.keys(p.blocked ?? {}).length ? p : null;
  }) ?? firstProfile(readJson(path));
}

async function quit(instance) {
  try {
    return (await instance.quit()).how;
  } catch (error) {
    return `quit failed: ${error.message}`;
  }
}

function leaksIn(files) {
  return files.filter((f) => existsSync(f) && readFileSync(f, "latin1").includes(SIGNATURE_MARK));
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!args.app || process.argv.includes("--help")) {
    console.log(USAGE);
    process.exit(args.app ? 0 : 64);
  }
  const stamp = Date.now().toString(36);
  const root = resolve(args.out ?? join(homedir(), "ardia-scratch/crawler/runs", `proof-${stamp}`));
  mkdirSync(root, { recursive: true, mode: 0o700 });
  const matcher = createCrawlerMatcher();
  const rows = [];
  const check = (test, name, ok, evidence) => {
    rows.push({ test, name, ok: !!ok, evidence: typeof evidence === "string" ? evidence : JSON.stringify(evidence) });
    console.error(`${ok ? "PASS" : "FAIL"} ${test} ${name}`);
  };
  const signatures = join(root, "signatures.json");
  const now = Math.floor(Date.now() / 1000);
  writeFileSync(signatures, JSON.stringify([
    { domain: SHOP, signatureInput: signatureInput(now + 30 * 86400), signature: FAKE_SIGNATURE },
    { domain: EXPIRED, signatureInput: signatureInput(now - 3600), signature: FAKE_SIGNATURE },
  ]), { mode: 0o600 });
  chmodSync(signatures, 0o600);
  const runId = `proof-${stamp}`;
  const started = [];
  const servers = [];

  try {
    const on = await startRun("on", root, { app: args.app, netLog: true, args: ["--header", `qa; run=${runId}`] });
    servers.push(on.fixture);
    check("T2", "crawler-launch: crawler on gets ready and prints the port", on.launched.code === 0 && on.info?.ready && on.info?.port, on.info ?? on.launched.stderr);
    if (on.launched.code === 0) {
      const onDrive = await drive(on);
      started.push(onDrive.instance);
      const e = onDrive.evidence;
      e.webkit = await webkitAttempt(onDrive.ctl, onDrive.instance.port, SHOP);
      const status = await waitBlockedCounts(on.data, 45);
      copyFileSync(join(on.data, "crawler/status.json"), join(on.dir, "status.json"));
      const profileId = e.crawlerState?.profiles?.[0]?.profileId;
      e.windowsBeforeReset = await windowsNow(onDrive.ctl);
      e.reset = profileId ? await onDrive.ctl.call("crawler.reset", { profile: profileId }, 90000) : { error: "no crawler profile" };
      e.readyAfterReset = await until(30, async () => (await onDrive.ctl.call("crawler.profile", { profile: profileId })).result?.ready === true);
      await sleep(1500);
      e.aliveAfterReset = isAlive(onDrive.instance.pid);
      e.windowsAfterReset = await windowsNow(onDrive.ctl);
      e.pagesAfterReset = (await (await fetch(`http://127.0.0.1:${onDrive.instance.port}/json/list`)).json())
        .filter((t) => t.type === "page").map((t) => t.url);
      const failNext = await onDrive.ctl.call("crawler.test", { action: "failNextBridge" });
      const reconfigure = await onDrive.ctl.call("crawler.test", { action: "reconfigure" });
      e.runtimeFailure = { failNext: failNext.error ?? failNext.result, reconfigure: reconfigure.error ?? reconfigure.result };
      e.quitItself = !!(await until(20, () => !isAlive(onDrive.instance.pid)));
      e.statusAfterFailure = firstProfile(readJson(join(on.data, "crawler/status.json")));
      onDrive.ctl.close();
      const quitHow = await quit(onDrive.instance);
      writeFileSync(join(on.dir, "evidence.json"), JSON.stringify({ ...e, status }, null, 2));
      check("T2", "uBlock Origin trusts the fixture hosts, so only the crawler ruleset blocks", e.fixtureHostsTrusted === true, e.fixtureHostsTrusted);
      const net = checkNetLog(on.netLog, { expect: "blocked", firstParty: FIXTURE_HOSTS });
      writeFileSync(join(on.dir, "netlog-check.json"), JSON.stringify(net, null, 2));
      check("T2", "NetLog: no tracker request left the browser", net.verdict.pass, `${net.requests} requests; ${net.verdict.why}`);
      const reqs = on.fixture.requests();
      const reached = reqs.filter((r) => matcher.blockedBy(fixtureUrl(r)));
      check("T2", "fixture server: no tracker request reached it", reached.length === 0, reached.map(fixtureUrl).slice(0, 10));
      const opened = reqs.filter((r) => r.query.includes(`en=${MAIN_FRAME_HIT}`));
      const openedInNetLog = readFileSync(on.netLog, "utf8").includes(`en=${MAIN_FRAME_HIT}`);
      check("T2", "window.open to google-analytics.com/g/collect from a crawler page is blocked (main_frame)", e.mainFrameOpened !== undefined && opened.length === 0 && !openedInNetLog,
        `opened: ${e.mainFrameOpened}; reached fixture ${opened.length}; in NetLog ${openedInNetLog}`);
      check("T2", "CDP: tracker requests failed with ERR_BLOCKED_BY_CLIENT", Object.keys(e.cdpBlocked).filter((v) => v !== "other").length >= 5, e.cdpBlocked);
      const counted = status?.blocked ?? {};
      const short = Object.entries(e.cdpBlocked).filter(([v, n]) => v !== "other" && (counted[v] ?? 0) < n);
      check("T2", "status blocked counts cover every block CDP saw", Object.keys(counted).length > 0 && short.length === 0 && !("selftest" in counted),
        { status: counted, cdp: e.cdpBlocked });
      const missing = MUST_LOAD.filter((a) => !e.fixture?.assets?.[a]);
      check("T2", "must-not-block assets loaded (theme, cart.js, product.js, klaviyo.js, CORS fetch)", missing.length === 0, missing.length ? { missing } : e.fixture?.assets);
      check("T2", "the never-attached CDP tab loaded the page", reqs.some((r) => r.host === SHOP && r.path === "/" && r.query.includes("tab=unattached")), "tab=unattached");
      check("T2", "the popup and both iframes loaded", ["popup", "frame-same", "frame-other"].every((t) => reqs.some((r) => r.query.includes(`tab=${t}`) && (r.dest === "document" || r.dest === "iframe"))),
        reqs.filter((r) => r.dest === "document" || r.dest === "iframe").map((r) => `${r.host}${r.path}${r.query}`));
      check("T2", "the service worker installed (and its GA fetch was blocked)", e.fixture?.serviceWorker === "ready" && reqs.some((r) => r.path === "/sw.js"), e.fixture?.serviceWorker);
      check("T2", "opening the crawler page in WebKit is refused or stays on Chromium", e.webkit.found && e.webkit.stillChromium, e.webkit);
      check("T2", "crawler.state over the socket: instance mode, every profile ready", e.crawlerState?.instanceMode === true && e.crawlerState.profiles.length > 0 && e.crawlerState.profiles.every((p) => p.ready), e.crawlerState);
      check("T2", "crawler.setProfile is refused in a crawler instance", e.setProfile?.code === "refused" && e.setProfile.message.includes(INSTANCE_REFUSAL), e.setProfile);
      check("T2", "crawler.reset clears the profile and it gets ready again", e.reset?.result?.ok === true && e.readyAfterReset, { reset: e.reset, readyAfterReset: e.readyAfterReset });
      check("T2", "crawler.reset destroys the window's page but keeps the window and the instance", e.aliveAfterReset &&
        e.windowsBeforeReset.some((w) => w.tabs.some((t) => (t.url ?? "").includes(SHOP))) &&
        e.windowsAfterReset.some((w) => w.kind === "normal") && !e.pagesAfterReset.some((url) => url.includes(SHOP)), {
        pagesAfter: e.pagesAfterReset,
        alive: e.aliveAfterReset,
        windowsBefore: e.windowsBeforeReset.map((w) => `${w.kind}:${w.tabs.length} tabs`),
        windowsAfter: e.windowsAfterReset.map((w) => `${w.kind}:${w.tabs.length} tabs`),
      });
      check("T4", "a runtime configure failure quits the instance by itself, status says why", e.quitItself && e.statusAfterFailure?.ready === false && e.statusAfterFailure?.reason === "configure_failed",
        { runtimeFailure: e.runtimeFailure, quitItself: e.quitItself, status: e.statusAfterFailure });
      check("T2", "instance gone", ["quit", "SIGTERM", "SIGKILL", "gone"].includes(quitHow) && !isAlive(onDrive.instance.pid), quitHow);
    }

    const signed = await startRun("signed", root, { app: args.app, netLog: false, args: ["--header", `qa; run=${runId}`, "--shopify-signatures", signatures] });
    servers.push(signed.fixture);
    check("T3", "crawler-launch: the signed instance gets ready, with no NetLog", signed.launched.code === 0 && signed.info?.ready && signed.info.netLog === null && !existsSync(signed.netLog),
      signed.info ?? signed.launched.stderr);
    if (signed.launched.code === 0) {
      const signedDrive = await drive(signed);
      started.push(signedDrive.instance);
      const status = firstProfile(readJson(join(signed.data, "crawler/status.json")));
      copyFileSync(join(signed.data, "crawler/status.json"), join(signed.dir, "status.json"));
      signedDrive.ctl.close();
      const quitHow = await quit(signedDrive.instance);
      const e = signedDrive.evidence;
      writeFileSync(join(signed.dir, "evidence.json"), JSON.stringify({ ...e, status }, null, 2));
      const reqs = signed.fixture.requests();
      const docs = reqs.filter((r) => r.dest === "document" || r.dest === "iframe");
      const subs = reqs.filter((r) => r.dest && r.dest !== "document" && r.dest !== "iframe");
      const want = [["main page", (r) => r.path === "/" && r.query.includes("tab=main")], ["same-site iframe", (r) => r.query.includes("tab=frame-same")],
        ["cross-site iframe", (r) => r.query.includes("tab=frame-other")], ["popup", (r) => r.query.includes("tab=popup")], ["never-attached tab", (r) => r.query.includes("tab=unattached")]];
      check("T3", "X-Ardia-Crawler on top-level, iframe and popup navigations", want.every(([, f]) => docs.some((r) => f(r) && r.crawlerHeader)),
        want.map(([n, f]) => `${n}: ${docs.find(f)?.crawlerHeader ?? "not seen"}`).join("; "));
      const subWith = subs.filter((r) => r.crawlerHeader);
      check("T3", "no X-Ardia-Crawler on subresources (first or third party)", subs.length > 0 && subWith.length === 0, `${subs.length} subresources, ${subWith.length} with it`);
      const onSigned = reqs.filter((r) => r.host === SHOP && r.scheme === "https" && r.method !== "OPTIONS");
      const unsigned = onSigned.filter((r) => !(r.signature && r.signatureInput && r.signatureAgent));
      check("T3", "Shopify signature headers on every https request to the signed domain", onSigned.length >= 5 && unsigned.length === 0,
        `${onSigned.length} requests; unsigned: ${unsigned.map((r) => `${r.dest}:${r.path}`).slice(0, 8).join(", ") || "none"}`);
      const elsewhere = reqs.filter((r) => (r.host !== SHOP || r.scheme !== "https") && (r.signature || r.signatureInput || r.signatureAgent));
      check("T3", "no signature headers anywhere else (other site, CDN, expired domain, plain http)", elsewhere.length === 0 && reqs.some((r) => r.host === EXPIRED) && reqs.some((r) => r.host !== SHOP),
        elsewhere.map((r) => `${r.scheme}://${r.host}${r.path}${r.query}`).slice(0, 8));
      const landed = reqs.filter((r) => r.path === "/landed");
      const signedLanding = (r) => r.signature || r.signatureInput || r.signatureAgent;
      const describeLanding = (via) => landed.filter((r) => r.query.includes(`via=${via}`)).map((r) => `${r.scheme}://${r.host}${r.query} ${r.dest}${signedLanding(r) ? " SIGNED" : ""}`);
      const otherLandings = landed.filter((r) => r.query.includes("via=redirect-other"));
      const httpLandings = landed.filter((r) => r.query.includes("via=redirect-http"));
      check("T3", "redirect to another host: the landing request carries no signature headers", otherLandings.length >= 1 && !otherLandings.some(signedLanding), describeLanding("redirect-other"));
      check("T3", "redirect to plain http on the signed host: the landing request carries no signature headers", httpLandings.length >= 1 && !httpLandings.some(signedLanding), describeLanding("redirect-http"));
      const shopify = status?.shopify ?? [];
      const okSigned = shopify.find((x) => x.domain === SHOP);
      const okExpired = shopify.find((x) => x.domain === EXPIRED);
      check("T3", "expired signature reported and not sent; the live one sent with its expiry",
        okSigned?.sent === true && !!okSigned.expires && okExpired?.sent === false && okExpired?.detail === "expired" && !!okExpired.expires, shopify);
      const preflights = reqs.filter((r) => r.method === "OPTIONS");
      check("T3", "no CORS errors and no preflights", e.consoleCors === 0 && preflights.length === 0 && e.fixture?.assets?.cors === true,
        `console CORS messages ${e.consoleCors}, OPTIONS ${preflights.length}, cors fetch ${e.fixture?.assets?.cors ?? false}`);
      const leaked = leaksIn([join(signed.data, "crawler/status.json"), join(signed.data, "app.out.log"), signed.fixture.log, join(signed.dir, "launcher.out"), join(signed.dir, "evidence.json")]);
      check("T3", "no signature value in the status file, app log, fixture log, launcher output or evidence", leaked.length === 0, leaked);
      check("T3", "instance quit by its pid", ["quit", "SIGTERM", "SIGKILL", "gone"].includes(quitHow), quitHow);
    }

    const off = await startRun("off", root, { app: args.app, netLog: true, args: ["--no-crawler"] });
    servers.push(off.fixture);
    check("T2c", "control instance launched without crawler mode", off.launched.code === 0 && off.info?.ready && off.info.crawler === false && !existsSync(join(off.data, "crawler/status.json")), off.info ?? off.launched.stderr);
    if (off.launched.code === 0) {
      const offDrive = await drive(off);
      started.push(offDrive.instance);
      offDrive.ctl.close();
      const quitHow = await quit(offDrive.instance);
      const e = offDrive.evidence;
      writeFileSync(join(off.dir, "evidence.json"), JSON.stringify(e, null, 2));
      check("T2c", "uBlock Origin trusts the fixture hosts in the control too", e.fixtureHostsTrusted === true, e.fixtureHostsTrusted);
      const net = checkNetLog(off.netLog, { expect: "leaks", vendors: VENDORS, firstParty: FIXTURE_HOSTS });
      writeFileSync(join(off.dir, "netlog-check.json"), JSON.stringify(net, null, 2));
      check("T2c", "NetLog: the control's trackers DID leave (detector works)", net.verdict.pass, `${net.trackers.length} tracker requests; ${net.verdict.why}`);
      const reqs = off.fixture.requests();
      const hits = reqs.filter((r) => matcher.blockedBy(fixtureUrl(r)));
      const paths = [["service worker", (r) => /en=sw_/.test(r.query)], ["sendBeacon on pagehide", (r) => r.query.includes("en=page_hide")],
        ["never-attached tab", (r) => r.query.includes("tab=unattached")], ["popup", (r) => r.query.includes("tab=popup")],
        ["iframe", (r) => r.query.includes("tab=frame")], ["first-party /g/collect", (r) => r.host === SHOP && r.path === "/g/collect"],
        ["monorail", (r) => r.host === SHOP && r.path.startsWith("/.well-known/shopify/monorail/")]];
      check("T2c", "control: tracker hits from every path reached the fixture", paths.every(([, f]) => hits.some(f)), paths.map(([n, f]) => `${n}: ${hits.filter(f).length}`).join("; "));
      check("T2c", "control: the window.open to g/collect reached the fixture (main_frame detector works)", reqs.some((r) => r.query.includes(`en=${MAIN_FRAME_HIT}`) && r.dest === "document"),
        reqs.filter((r) => r.query.includes(`en=${MAIN_FRAME_HIT}`)).map((r) => `${r.host}${r.path} ${r.dest}`));
      check("T2c", "control: no CDP ERR_BLOCKED_BY_CLIENT", Object.keys(e.cdpBlocked).length === 0, e.cdpBlocked);
      check("T2c", "control: crawler.state says no instance mode and crawler.setProfile is refused", e.crawlerState?.instanceMode === false &&
        e.setProfile?.code === "refused" && e.setProfile.message.includes(EVERYDAY_REFUSAL), { state: e.crawlerState, setProfile: e.setProfile });
      check("T2c", "control instance quit by its pid", ["quit", "SIGTERM", "SIGKILL", "gone"].includes(quitHow), quitHow);
    }

    const bareNetLog = await run(process.execPath, [launcher, args.app, "--data-dir", join(root, "bare-netlog", "data"), "--shopify-signatures", signatures,
      "--switch", `log-net-log=${join(root, "bare-netlog", "netlog.json")}`]);
    check("T4", "crawler-launch refuses signatures with a bare log-net-log switch (exit 2, no port, no NetLog)",
      bareNetLog.code === 2 && !/"port"/.test(bareNetLog.stdout) && !existsSync(join(root, "bare-netlog", "netlog.json")), `exit ${bareNetLog.code}: ${bareNetLog.stderr.trim().slice(0, 300)}`);
    const fail = await startRun("fail", root, { app: args.app, args: ["--test", "crawlerRulesFail=1"] });
    servers.push(fail.fixture);
    const printed = fail.launched.stdout;
    check("T4", "crawler-launch exits non-zero with the reason and no port", fail.launched.code !== 0 && !/"port"/.test(printed) && /"reason"/.test(printed), `exit ${fail.launched.code}: ${printed.trim()}`);
    const leftover = readJson(join(fail.data, "instance.json"));
    const gone = leftover?.pid ? await until(5, () => !isAlive(leftover.pid)) : null;
    check("T4", "the failed instance is gone", !!gone, leftover?.pid ? `pid ${leftover.pid} ${gone ? "gone" : "still running"}` : "no instance recorded");
    const direct = join(root, "fail-direct");
    mkdirSync(direct, { recursive: true, mode: 0o700 });
    const directFixture = await startFixtureServer({ dir: join(direct, "fixture") });
    servers.push(directFixture);
    const directNet = join(direct, "netlog.json");
    const directData = join(direct, "data");
    mkdirSync(directData, { recursive: true, mode: 0o700 });
    const held = await launch(args.app, { data: directData, onboarded: true, ready: false, js: "none", instance: { crawler: "on" },
      session: session({ settings: { cliControl: true } }), test: { crawlerRulesFail: true }, env: { ARDIA_STRICT: "0" },
      args: appSwitches([...directFixture.switches, `--log-net-log=${directNet}`]) });
    started.push(held);
    const settled = await until(60, () => {
      const p = firstProfile(readJson(join(directData, "crawler/status.json")));
      return p && (p.ready || p.reason) ? p : null;
    });
    check("T4", "status ready: false with the reason", settled && settled.ready === false && settled.reason === "selftest_failed", settled);
    const exitedItself = await until(20, () => !isAlive(held.pid));
    check("T4", "the not-ready instance quit itself (fail closed)", !!exitedItself, exitedItself ? `pid ${held.pid} exited by itself` : `pid ${held.pid} still running`);
    if (!exitedItself) {
      const version = await (await fetch(`http://127.0.0.1:${held.port}/json/version`)).json();
      const cdp = await new Cdp(version.webSocketDebuggerUrl).open();
      const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
      const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
      await cdp.send("Network.enable", {}, sessionId);
      const nav = await cdp.send("Page.navigate", { url: `https://${SHOP}/?tab=t4` }, sessionId).catch((e) => ({ errorText: e.message }));
      await sleep(3000);
      cdp.close();
      check("T4", "a navigation in the not-ready profile is blocked", /ERR_BLOCKED_BY_CLIENT/.test(nav.errorText ?? ""), nav.errorText ?? "navigated");
    }
    const heldQuit = await quit(held);
    check("T4", "fixture server saw no request at all", directFixture.requests().length === 0, directFixture.requests().map(fixtureUrl).slice(0, 5));
    const netText = existsSync(directNet) ? readFileSync(directNet, "utf8") : "";
    const fixtureInNetLog = FIXTURE_HOSTS.filter((h) => netText.includes(`https://${h}/`));
    const t4Net = netText ? checkNetLog(directNet, { firstParty: FIXTURE_HOSTS }) : { requests: 0, trackers: [] };
    writeFileSync(join(direct, "netlog-check.json"), JSON.stringify(t4Net, null, 2));
    check("T4", "NetLog has no request to the fixture", fixtureInNetLog.length === 0 && t4Net.trackers.length === 0, fixtureInNetLog.length ? fixtureInNetLog : `${t4Net.requests} requests, none to the fixture`);
    check("T4", "instance gone (by itself, or quit by its pid)", ["quit", "SIGTERM", "SIGKILL", "gone"].includes(heldQuit) && !isAlive(held.pid), heldQuit);
  } catch (error) {
    check("run", "harness", false, error.stack);
  } finally {
    for (const instance of started) if (instance.alive) await quit(instance);
    for (const server of servers) await server.close().catch(() => {});
  }

  writeFileSync(join(root, "results.json"), JSON.stringify(rows, null, 2));
  const width = Math.max(...rows.map((r) => r.name.length));
  const table = [`| Test | Check${" ".repeat(width - 5)} | Result |`, `| --- | ${"-".repeat(width)} | --- |`,
    ...rows.map((r) => `| ${r.test} | ${r.name.padEnd(width)} | ${r.ok ? "PASS" : "FAIL"} |`)].join("\n");
  writeFileSync(join(root, "table.md"), `${table}\n`);
  console.log(table);
  console.log(`\n${rows.filter((r) => r.ok).length}/${rows.length} passed. Evidence: ${root}`);
  for (const r of rows.filter((r) => !r.ok)) console.log(`FAIL ${r.test} ${r.name}: ${r.evidence.slice(0, 600)}`);
  process.exit(rows.length && rows.every((r) => r.ok) ? 0 : 1);
}

await main();
