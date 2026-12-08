# Crawler mode

QA agents crawl a store over the DevTools protocol, and the store's analytics count them: GA4, Shopify, Meta, Clarity,
Klaviyo and the rest. A custom user agent or header doesn't stop that, because most trackers run in the page and send
their own beacons. Crawler mode blocks tracking requests before they leave the browser, and labels the crawl the way
the site wants. It is a browser setting; the existing tools (agent-browser, the QA skills) drive it unchanged.

This build has the scratch-instance entry point only: `ARDIA_INSTANCE crawler=on` on a throwaway data dir makes every
profile of that instance a crawler profile. Crawler profiles in the everyday browser are not in this build (see › Not
in this build).

## Using it

```
scripts/agent/crawler-launch <Ardia.app> [--header VALUE] [--shopify-signatures FILE] [--net-log FILE]
→ {"pid": 123, "port": 9333, "dataDir": "…/runs/…", "netLog": null, "ready": true, "crawler": true}
agent-browser --cdp 9333 open "https://shop.example.com/?utm_campaign=ardia-crawl-<run>"
```

The launcher starts a hidden instance (`open -g -n`, `ARDIA_BACKGROUND=1`) on its own data dir under
`~/ardia-scratch/crawler/runs/` and prints the DevTools port only once `<data dir>/crawler/status.json` was written by
the app it started (its pid and start time) and every crawler profile in it is ready. Otherwise it quits that
instance, prints `{ready: false, reason, detail}` without a port and exits non-zero. A build that ignores
`crawler=on` never writes the file, so it never looks ready. `--no-crawler` starts the same instance without crawler
mode, for a control run. Between runs, `crawler.reset {profile}` over the control socket clears a profile
(`spec/control-socket.md` › Crawler mode); `crawler.state` says what is ready and what was blocked.

The signatures file is `[{"domain", "signatureInput", "signature"}]`, a regular 0600 file owned by you, read once at
launch. `--shopify-signatures` with a NetLog is refused (exit 2): Chrome's NetLog records request headers.

## Limits

- **Navigations only are held by the engine.** ArdiaCore holds a profile's navigations until the crawler extension's
  rulesets are in force (`holdNavigationsUntilRulesetsOf`), and that hold fails open after 10 s. Crawler mode adds its
  own fail-closed layers on top (› Fail closed), so nothing goes out unblocked, but a real engine-level strict hold is
  still a follow-up.
- **Network prediction.** Preloading is turned off per profile (`PreloadPages`), which stops prefetch and prerender;
  DNS prefetch and preconnect stay on (turning them off per profile needs an engine call). A preconnect counts nothing,
  but it can open a connection to a tracker host.
- **Private windows** aren't covered: one opening in a crawler instance quits it (78). A DevTools client that makes its
  own browser context (`Target.createBrowserContext`) gets a context without the crawler extension; the client driving
  a scratch instance is trusted, so that is its own choice.
- **WebKit** is off in a crawler instance: no page can be routed to WebKit, where the rules don't apply.
- **NetLog pages** (`chrome://net-export`, `chrome://net-internals`) aren't refused yet. While one is open, signatures
  are withheld ("NetLog may be recording"), and a `net-log` switch in the launch means none is installed at all.
- **Blocked counts** come from DNR's `getMatchedRules`: a recent window (about 5 minutes on closed pages), not a
  lifetime total. The status file refreshes them every 15 s.
- **Hidden pages.** A ready crawler profile keeps a hidden `chrome-extension://jphbnffonbejilmcbfhnpjfmblejpcgc/bridge.html`
  tab; filter it out of CDP target lists.
- **Sleep and clock.** A signature's expiry timer runs on the app's monotonic timers. Before sleep, signatures aren't
  removed as the fork's everyday mode did (that is part of the everyday-browser work); a scratch instance on a sleeping
  Mac can send one past its expiry by the length of the sleep.
- **Server-side tracking** can't be blocked from the browser (› The per-client check).

## Design

### Blocking: a built-in DNR extension

`crates/ardia-app/resources/extensions/ardia-crawler` is a Manifest V3 component extension (`declarativeNetRequest`,
`declarativeNetRequestFeedback`) with a fixed id from its manifest key, bundled by `scripts/build-gpui-macos.sh` and
loaded only into crawler profiles. Before Chromium starts, the bundled copy is copied into `<data dir>/crawler/extension`
and loaded from there: a component extension is never installed, so Chromium indexes its static rulesets when it
loads and writes the index into `<extension>/_metadata/generated_indexed_rulesets`, and inside the app bundle that
write never completes (the rulesets never load and every `declarativeNetRequest` call waits forever). DNR covers scripts, XHR and fetch, `sendBeacon`, pixels, iframes, WebSockets, and
requests from service workers, popups and new windows, across the whole profile, including targets CDP never attached
to.

Two static rulesets, generated by `packages/ardiacore/scripts/crawler-rules.mjs` from `trackers.source.json`:

- `trackers`: hosts blocked outright (Google GA4/GTM/Ads, Shopify's monorail and error analytics, Meta, Microsoft
  Clarity and Bing, Klaviyo tracking but not its forms, TikTok, Pinterest, Snap, Reddit, X, LinkedIn, Hotjar,
  FullStory, Lucky Orange, Heap, Segment, Mixpanel, Amplitude, PostHog, Triple Whale, Northbeam, Elevar, Attentive,
  Cloudflare Web Analytics, Plausible, Fathom), plus paths on any host that first-party proxies and server-side tagging
  use (`/.well-known/shopify/monorail/`, Web Pixels Manager, trekkie, `/g/collect`, first-party GTM and gtag loaders,
  Meta's `/tr` through a proxy, Matomo, Vercel insights). It also blocks `ardia-crawler-selftest.invalid` as a main
  frame, for the self-test. Each entry has fixture URLs that must match it, and the source lists URLs that must not
  match (theme assets, `/cart.js`, `/cart/add.js`, `/products/<handle>.js`, checkout, `shop.app` login, Klaviyo's form
  script). Blocking GTM also breaks what a site loads through it, so crawler mode can't be used to QA the tags
  themselves.
- `until-ready`: one rule blocking every request of every type except the self-test host. It is in force from the
  moment the extension's rulesets load, which is also what releases the engine's navigation hold, and stays on until
  the profile is proven ready.

`GENERATED_COPIES` in `scripts/agent/guard-git` refuses a push whose rulesets are stale; the T1 test runs in
`pnpm -C packages/ardiacore test:portable`.

### Lifecycle

`crates/ardia-app/src/crawler/` holds the core. When a crawler profile loads (`crawler_profile_loaded`, called next to
the content blocker's hook in `reconcile.rs`):

1. Its navigations are held until the crawler's rulesets are in force (before the extension loads, or the hold would
   be a no-op), and preloading is turned off. The content blocker doesn't hold or release a crawler profile's
   navigations, so it can't end the crawler's hold early.
2. Its site data and cache are cleared (`clear_browsing_data`; an error or no answer within 20 s counts as not
   cleared).
3. The crawler extension loads and must come back with its fixed id.
4. Over the hidden bridge page: `trackers` and `until-ready` go on; the header and signatures are configured and the
   session rules read back (the count must be exactly the header plus the signatures sent, and only domains with a
   `Signature` rule count as sent).
5. A hidden tab opens `https://ardia-crawler-selftest.invalid/`. Only `ERR_BLOCKED_BY_CLIENT` (-20) from the engine
   passes: it proves `trackers` is in force, since `until-ready` lets that host through. A DNS error, a page that
   commits with an HTTP status, a closed tab, a renderer crash or 6 s without an answer fail.
6. `until-ready` comes off, and the answer must show `trackers` still on. Only then is the profile ready and the
   navigation hold released.

Every step goes through one queue per profile (`queue.rs`). Each step carries the lifecycle token it was made for; a
stale token is dropped before every attempt and retry, and a newer configure supersedes an older one, so an obsolete
step can't land after a newer one.

### Fail closed

A profile that isn't ready 8 s after its hold began (before the engine's own 10 s hold ends), or whose step fails, is
marked not ready with the reason in the status file, and the instance quits with exit 78. The launcher reports that
reason. Until a profile is ready, `until-ready` blocks everything but the self-test host, and the navigation hold
holds navigations until the rulesets are in force.

`crawler.reset` contains a ready profile: the block-everything session rule first (if it can't be confirmed within
10 s, nothing is closed or cleared), then every tab of the profile closes, the app waits until they're destroyed (6 s),
clears its site data (20 s) and runs the lifecycle again, with `until-ready` back on. Windows stay open and keep their tab rows; only the pages are destroyed (checked on a debug build: the window's one web page closed, the window and the instance stayed, and the profile was ready again 200 ms later). A page that outlives the deadline
or a clear that fails keeps the profile blocked and not ready; with neither the rule nor the containment in place, the
instance quits (78). An expiring signature is reinstalled without it 60 s before `expires`; if that can't be done on a
profile with no block rule, the instance quits.

### Launch

`ARDIA_INSTANCE crawler=on` without a scratch `ARDIA_DATA_DIR` exits 78 before the data folder is made. With one,
before Chromium starts, every `Default` and `Profile *` folder of `<data dir>/Chromium` loses its site storage
(service workers, cookies, IndexedDB, local and session storage, caches and the like; never the profile folder or its
preferences), so no worker from an earlier run can start. A profile folder that is a link, resolves outside the data
folder, or can't be listed or emptied refuses the launch (78). `instance::claim` already keeps a second Ardia off the
same data folder.

### The signature, the way each site wants it

- **Shopify: Web Bot Auth.** In the store's admin, Online Store › Preferences › Crawler access › Create signature, for
  one connected domain, valid up to 3 months. Crawler mode sends `Signature-Input`, `Signature` and
  `Signature-Agent: "https://shopify.com"` on every https request to that exact domain and nowhere else (not to
  subdomains, plain http or after a redirect elsewhere). The values live in DNR session rules (memory) and never reach
  a log, the status file, the socket or Debug output. An expired one (or one within 60 s of `expires`) is reported and
  not sent. Shopify doesn't say signed traffic leaves analytics: it is for access, not for hiding.
- **Everything else:** `X-Ardia-Crawler: <value>` (default `qa; run=<run id>`) on top-level and iframe navigations
  only, so it can't cause a CORS preflight and doesn't go to third-party CDNs.
- **User agent unchanged.**
- Put the run id in the landing URL as `utm_campaign=ardia-crawl-<run>` to find a run's sessions.

## Contract

**Launch keys** (`ARDIA_INSTANCE`, scratch data dir only): `crawler=on`, `crawlerHeader=<value>`,
`crawlerShopifySignatures=<path>`; `ARDIA_TEST crawlerRulesFail` (test instances) turns `trackers` off so the self-test
fails.

**Extension messages** (the bridge page, `bridge.js`):

- `crawler.configure({navigationHeader, shopify: [{domain, signatureInput, signature}]})` → `{ok, sessionRules}`,
  replacing all session rules.
- `crawler.stats()` → `{blocked: {<vendor>: <n>}, rulesVersion}`.

**Status file** `<data dir>/crawler/status.json` (0600, replaced whole):

```json
{
  "version": 1,
  "pid": 51234,
  "startedAt": "2026-12-02T21:04:04Z",
  "rulesVersion": "2026-12-02.1",
  "profiles": {
    "default": {
      "name": "Personal",
      "source": "instance",
      "ready": true,
      "reason": null,
      "readySince": "2026-12-02T21:04:05Z",
      "navigationHeader": true,
      "shopify": [{"domain": "shop.example.com", "expires": "2027-02-16T00:00:00Z", "sent": true, "detail": null}],
      "blocked": {"google": 12, "shopify": 30}
    }
  }
}
```

- `pid` and `startedAt` are the process that wrote the file and its start time; a file whose pid isn't running, or
  runs with a different start time, is stale.
- `reason` is `selftest_failed`, `configure_failed`, `timeout` or `other`.
- `shopify[].detail` says why a signature isn't sent: `expired`, `its expiry can't be read`, `NetLog is on`, `NetLog may
  be recording`, `not installed`, `crawler mode isn't ready` or `clearing crawler data`; `null` when sent.

**Control socket**: `crawler.state`, `crawler.profile`, `crawler.reset`, `crawler.setProfile` (refused), `crawler.test`
(`spec/control-socket.md` › Crawler mode).

## Test plan

| # | Test | Where |
| --- | --- | --- |
| T1 | Every fixture tracker URL matches a rule, no must-not-block URL does, `until-ready` blocks everything but the self-test host, all regexes compile, within DNR's limits | `packages/ardiacore/scripts/crawler-rules.test.mjs` |
| Core | Ready only after the self-test, `until-ready` released last; a self-test that loads or fails with another code, a short configure and an unreadable signatures file each quit with 78; reset touches nothing when the block rule is refused; WebKit off; refused without a scratch dir | `crates/ardia-app/tests/crawler.rs` (mock engine), unit tests in `crates/ardia-app/src/crawler/` |
| T2 | Local fixture page with every vendor's snippet, first-party beacons, `sendBeacon`, a service worker, iframes, a popup, a tab opened over CDP and never attached: with crawler on, the NetLog has no tracker request and CDP shows `ERR_BLOCKED_BY_CLIENT`; the control (crawler off) sends them all | `scripts/crawler/run-proof.mjs` |
| T3 | The header on top-level, iframe and popup navigations only; signatures to the signed domain on every request and nowhere else; an expired one reported and not sent; no value in any file the run wrote | same |
| T4 | `crawlerRulesFail`: status not ready with the reason, the launcher exits non-zero with no port, the instance quits by itself, the fixture saw nothing; a runtime failure (`crawler.test failNextBridge` + `reconfigure`) quits too | same |
| T5 | Dev store before and after, in ShopifyQL: the crawl's runs have 0 sessions, the control's at least 1 | by hand |

uBlock Origin also runs in crawler profiles; the proof tells it to trust the fixture hosts and google-analytics.com
(`sites.allowAds`) so only the crawler ruleset blocks. Chrome switches (the fixture's `--host-rules`, `--log-net-log`)
go to the GPUI app as arguments: it doesn't read `ARDIA_INSTANCE chromiumSwitches`. `node scripts/crawler/run-proof.mjs <Ardia.app>` prints the table and the evidence folder.
The fork's run (React Native, 2026-11-19) passed 46/46 and a dev-store before/after with no session for the crawler
runs and one for the control; the GPUI port's run is recorded in its PR.

## The per-client check

Blocking in the browser can't stop events a server sends by itself. Before crawling a client store:

1. **Never complete a checkout.** Orders reach GA4, Meta CAPI, Klaviyo and attribution apps server-side.
2. **Cart webhooks.** Some apps send `add_to_cart` server-side from Shopify's cart webhooks. Skip add-to-cart there, or
   use a dev store.
3. **Server-side containers** fed by webhooks rather than the browser. Their browser-fed endpoints are blocked by the
   path rules; their webhook-fed events aren't.
4. **Request-level analytics.** CDN analytics count requests; the signature headers let a client filter those.
5. **Klaviyo profiles.** Submitting a signup form creates a real profile.

## Not in this build

The fork also had crawler profiles in the everyday browser. Porting them is its own piece of work: a per-profile
switch in Settings › Profiles and a Crawler badge, converting a live profile block-first, signatures in the keychain,
removing signatures before sleep and after a clock change (an IOKit hook), refusing private windows, WebKit tabs and
NetLog pages for those profiles, the wipe before a crawler profile loads, deleting a crawler profile, and the decision
whether the everyday browser quits (78) as the last resort. `ardia` CLI commands for crawler mode stay out: the
bundled `ardia` command is kept as it is.

| Decision | Choice | When |
| --- | --- | --- |
| Entry points | Scratch instance only in this build | Owner, 2026-12-02 |
| CLI | No crawler commands; agents use `crawler-launch`, `agent-browser --cdp` and the control socket | Owner, 2026-12-02 |
| Signature | Shopify's Web Bot Auth per domain, plus `X-Ardia-Crawler` on navigations; user agent unchanged | Owner, 2026-11-18 |
| Klaviyo | Block its tracking, keep its forms | Owner, 2026-11-18 |
| Engine | No engine change: crawler mode uses ArdiaCore's existing hold, component extensions and data clearing | 2026-11-18, kept in the port |
| Until-ready ruleset | New in the port: everything but the self-test host stays blocked until the self-test passes | Port, 2026-12-02 |
| Test seams | Control-socket `crawler.test` in place of the fork's `notifyutil` notifications | Port, 2026-12-02 |
