const HARNESS: &str = r#"
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createContext, runInContext } from "node:vm";

const source = readFileSync(process.argv[1], "utf8");
const PAGE = `
globalThis.window = globalThis;
globalThis.self = globalThis;
globalThis.top = {};
globalThis.origin = "https://frame.example";
globalThis.location = { protocol: "about:" };
globalThis.clockMs = 1000;
globalThis.performance = { now() { return clockMs; } };
globalThis.Event = class Event {};
Object.defineProperty(Event.prototype, "timeStamp", { get() { return 0; } });
globalThis.document = {};
const timers = new Map();
let nextTimer = 1;
globalThis.setTimeout = (fn, delay) => {
  const id = nextTimer++;
  timers.set(id, { fn, at: clockMs + (Number(delay) || 0) });
  return id;
};
globalThis.clearTimeout = (id) => {
  timers.delete(id);
};
globalThis.advanceClock = (ms) => {
  clockMs += ms;
  while (true) {
    let due = null;
    for (const [id, timer] of timers) {
      if (timer.at <= clockMs && (!due || timer.at < due.timer.at)) due = { id, timer };
    }
    if (!due) break;
    timers.delete(due.id);
    due.timer.fn();
  }
};
globalThis.pendingTimers = () => timers.size;
globalThis.DOMException = class DOMException extends Error {
  constructor(message, name) { super(message); this.name = name; }
};
globalThis.userMediaAsked = [];
globalThis.userMediaAnswer = (constraints) => Promise.resolve(new MediaStream());
class MediaDevices {
  getDisplayMedia() { return Promise.reject(new Error("native getDisplayMedia")); }
  getUserMedia(constraints) { userMediaAsked.push(constraints); return userMediaAnswer(constraints); }
}
class UserActivation {}
Object.defineProperty(UserActivation.prototype, "isActive", { get() { return true; } });
globalThis.CaptureController = class CaptureController {
  getSupportedZoomLevels() {
    if (!(this instanceof CaptureController)) throw new TypeError("Illegal invocation");
    return [];
  }
};
globalThis.MediaStreamTrack = class MediaStreamTrack {
  getSettings() { return { displaySurface: "monitor" }; }
};
Object.defineProperty(MediaStreamTrack.prototype, "readyState", { get() { return "live"; } });
globalThis.MediaStream = class MediaStream {
  getVideoTracks() { return [new MediaStreamTrack()]; }
};
globalThis.navigator = { mediaDevices: new MediaDevices(), userActivation: new UserActivation() };
globalThis.PageTransitionEvent = class PageTransitionEvent {
  #persisted;
  constructor(type, init) {
    this.type = type;
    this.#persisted = init.persisted === true;
  }
  get persisted() { return this.#persisted; }
};
globalThis.windowListeners = [];
globalThis.addEventListener = (type, listener) => windowListeners.push({ type, listener });
globalThis.hidePage = ({ persisted, isTrusted = true }) => {
  for (const { type, listener } of windowListeners) {
    if (type !== "pagehide") continue;
    const event = new PageTransitionEvent(type, { persisted });
    Object.defineProperty(event, "isTrusted", { value: isTrusted });
    listener(event);
  }
};
`;

const load = () => {
  const context = createContext({});
  runInContext(PAGE, context);
  const posts = [];
  const receive = runInContext(source, context)((kind, json) => posts.push({ kind, json, data: JSON.parse(json) }));
  const run = (code) => runInContext(code, context);
  const shown = () => posts.filter((post) => post.kind === "displayMedia");
  const nativeThen = runInContext("Promise.prototype.then", context);
  const settled = (promise) => {
    const outcome = { state: "pending" };
    nativeThen.call(promise,
      () => (outcome.state = "stream"),
      (error) => {
        outcome.state = error.name === "Error" ? error.message : error.name;
      },
    );
    return outcome;
  };
  const tick = () => new Promise((done) => setImmediate(done));
  return { context, posts, receive, run, shown, settled, tick };
};

{
  const page = load();
  assert.equal(page.posts[0].kind, "displayMediaHello");
  const throwing = Array.from(page.run(`[0, 1, 2, 3].map(() => {
    const options = {};
    Object.defineProperty(options, "windowAudio", { get() { throw new Error("getter"); } });
    return navigator.mediaDevices.getDisplayMedia(options);
  })`), page.settled);
  await page.tick();
  assert.deepEqual(throwing.map((outcome) => outcome.state), ["getter", "getter", "getter", "getter"]);
  assert.equal(page.shown().length, 0, "a throwing getter posts nothing");
  const valid = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(page.shown().length, 1, "a valid call after four throwing ones still reaches the browser");
  assert.equal(valid.state, "pending");
}

{
  const page = load();
  const [outer, inner] = Array.from(page.run(`(() => {
    const controller = new CaptureController();
    let inner;
    const outer = navigator.mediaDevices.getDisplayMedia({
      controller,
      get audio() {
        inner = navigator.mediaDevices.getDisplayMedia({ controller });
        return false;
      },
    });
    return [outer, inner];
  })()`), page.settled);
  await page.tick();
  assert.equal(page.shown().length, 1, "one controller is reserved once");
  assert.equal(page.shown()[0].data.controller, true);
  assert.equal(outer.state, "InvalidStateError", "the outer call finds the controller already used");
  assert.equal(inner.state, "pending");
}

{
  const page = load();
  page.run(`
    navigator.mediaDevices.getDisplayMedia({ windowAudio: "x".repeat(1000000) });
    clockMs += 2000;
    navigator.mediaDevices.getDisplayMedia({ windowAudio: { toString() { throw new Error("toString"); } } });
    clockMs += 2000;
    navigator.mediaDevices.getDisplayMedia({ windowAudio: "window", audio: { valueOf() { throw new Error("valueOf"); } } });
  `);
  await page.tick();
  const asked = page.shown();
  assert.deepEqual(asked.map((post) => post.data.windowAudio), ["system", "system", "window"]);
  assert.ok(asked.every((post) => post.json.length < 160), "only normalised fields are posted");
  assert.deepEqual(Object.keys(asked[0].data).sort(), ["audio", "clicked", "controller", "id", "systemAudio", "windowAudio"]);
}

{
  const page = load();
  const calls = [];
  for (let n = 0; n < 8; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  assert.equal(page.shown().length, 8);
  const ninth = page.settled(page.run(`clockMs += 60000; navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(ninth.state, "NotAllowedError", "the ninth outstanding request is refused at once");
  assert.equal(page.shown().length, 8, "and isn't posted");
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id }));
  await page.tick();
  assert.equal(calls[0].state, "NotAllowedError", "a no-source answer refuses its request");
  const tenth = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(page.shown().length, 9, "an answered request frees its place");
  assert.equal(tenth.state, "pending");
}

{
  const page = load();
  page.run(`clockMs += 0`);
  const rate = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: { get frameRate() { throw new Error("rate"); } } })`));
  await page.tick();
  assert.equal(rate.state, "rate", "a throwing frameRate rejects the call before anything is posted");
  assert.equal(page.shown().length, 0);
  const granted = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: { frameRate: { max: 60 } } })`));
  const broken = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  const refused = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  const [first, second, third] = page.shown().map((post) => post.data.id);
  page.run(`
    Object.defineProperty(Object.prototype, "sourceId", { get() { throw new Error("prototype sourceId"); }, configurable: true });
    Object.defineProperty(Object.prototype, "audio", { get() { throw new Error("prototype audio"); }, configurable: true });
    globalThis.savedThen = Promise.prototype.then;
    Promise.prototype.then = function () { throw new Error("page then"); };
  `);
  page.receive("displayMedia", JSON.stringify({ id: first, sourceId: "screen:1:0", audio: false }));
  page.run(`userMediaAnswer = () => { throw new Error("getUserMedia"); }`);
  page.receive("displayMedia", JSON.stringify({ id: second, sourceId: "screen:1:0" }));
  page.receive("displayMedia", JSON.stringify({ id: third }));
  page.run(`
    Promise.prototype.then = savedThen;
    delete Object.prototype.sourceId;
    delete Object.prototype.audio;
  `);
  await page.tick();
  await page.tick();
  assert.equal(granted.state, "stream", "the picker's answer settles the call even with Promise.prototype.then replaced");
  assert.equal(page.run(`userMediaAsked[0].video.mandatory.maxFrameRate`), 60);
  assert.equal(broken.state, "getUserMedia", "a throwing getUserMedia settles the call");
  assert.equal(refused.state, "NotAllowedError", "a no-source answer settles even with prototype getters on Object");
}

{
  const page = load();
  const outcomes = [];
  for (let n = 0; n < 40; n++) outcomes.push(page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  await page.tick();
  assert.equal(page.shown().length, 4, "a synchronous burst posts four");
  page.run(`clockMs += 2500`);
  for (let n = 0; n < 10; n++) outcomes.push(page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  await page.tick();
  assert.equal(page.shown().length, 6, "two and a half seconds later, two more");
  page.run(`Math.min = () => 99; Math.max = () => 99;`);
  page.run(`clockMs += 500`);
  for (let n = 0; n < 10; n++) outcomes.push(page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  await page.tick();
  assert.equal(page.shown().length, 7, "a page replacing Math.min and Math.max doesn't refill the bucket");
}
{
  const page = load();
  const calls = [];
  for (let n = 0; n < 8; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  page.run(`
    for (const name of ["get", "set", "delete", "has"]) Map.prototype[name] = function () { throw new Error("page Map " + name); };
    Object.defineProperty(Map.prototype, "size", { get() { throw new Error("page Map size"); } });
  `);
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id }));
  await page.tick();
  assert.equal(calls[0].state, "NotAllowedError", "a refusal settles with the page's Map methods replaced");
  const next = page.settled(page.run(`clockMs += 60000; navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(page.shown().length, 9, "and its place is free for the next request");
  assert.equal(next.state, "pending");
}

{
  const page = load();
  page.run(`
    WeakSet.prototype.has = () => false;
    WeakSet.prototype.add = function () { throw new Error("page WeakSet add"); };
  `);
  const [first, again] = Array.from(page.run(`(() => {
    const controller = new CaptureController();
    return [navigator.mediaDevices.getDisplayMedia({ controller }), navigator.mediaDevices.getDisplayMedia({ controller })];
  })()`), page.settled);
  await page.tick();
  assert.equal(first.state, "pending");
  assert.equal(again.state, "InvalidStateError", "a replaced WeakSet.prototype.has doesn't let a controller be used twice");
}

{
  const page = load();
  const calls = [];
  for (let n = 0; n < 8; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  page.run(`
    globalThis.DOMException = class { constructor() { throw new Error("page DOMException"); } };
    globalThis.Promise = class { constructor() { throw new Error("page Promise"); } };
  `);
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id }));
  await page.tick();
  assert.equal(calls[0].state, "NotAllowedError", "a refusal settles with the page's DOMException replaced");
  const next = page.settled(page.run(`clockMs += 60000; navigator.mediaDevices.getDisplayMedia({ video: true })`));
  const refused = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(page.shown().length, 9, "its place is free for the next request");
  assert.equal(next.state, "pending");
  assert.equal(refused.state, "NotAllowedError", "a refusal at the call is built without the page's constructors");
}
{
  const page = load();
  page.run(`Promise.reject = () => new Promise(() => {});`);
  const bad = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ controller: {} })`));
  await page.tick();
  assert.equal(bad.state, "TypeError", "an invalid controller rejects with the page's Promise.reject replaced");
  assert.equal(page.shown().length, 0, "and posts nothing");
}

{
  const page = load();
  page.receive("config", JSON.stringify({ displayMediaPicker: false }));
  page.run(`Promise.prototype.then = function () { return this; };`);
  page.receive("config", JSON.stringify({ displayMediaPicker: true }));
  const granted = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id, sourceId: "screen:1:0", audio: false }));
  await page.tick();
  assert.equal(granted.state, "stream", "a grant settles when the picker came back after the page replaced Promise.prototype.then");
}

{
  const page = load();
  page.receive("config", JSON.stringify({ displayMediaPicker: false }));
  page.run(`MediaDevices.prototype.getUserMedia = () => new Promise(() => {});`);
  page.receive("config", JSON.stringify({ displayMediaPicker: true }));
  const granted = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id, sourceId: "screen:1:0", audio: false }));
  await page.tick();
  assert.equal(granted.state, "stream", "a grant settles when the page replaced getUserMedia before the picker came back");
}

{
  const page = load();
  page.receive("config", JSON.stringify({ displayMediaPicker: false }));
  page.run(`globalThis.siteWrapper = function getDisplayMedia() { return Promise.reject(new Error("site wrapper")); };
    MediaDevices.prototype.getDisplayMedia = siteWrapper;`);
  page.receive("config", JSON.stringify({ displayMediaPicker: true }));
  assert.notEqual(page.run(`MediaDevices.prototype.getDisplayMedia`), page.run(`siteWrapper`), "the picker replaces the site's wrapper while it's on");
  page.receive("config", JSON.stringify({ displayMediaPicker: false }));
  assert.equal(page.run(`MediaDevices.prototype.getDisplayMedia === siteWrapper`), true, "turning the picker off gives the site its own wrapper back");
}

{
  const page = load();
  const calls = [];
  for (let n = 0; n < 8; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  assert.equal(page.shown().length, 8);
  page.run(`hidePage({ persisted: false }); hidePage({ persisted: true, isTrusted: false });`);
  await page.tick();
  assert.ok(calls.every((call) => call.state === "pending"), "an unload or a page's own pagehide leaves requests waiting");
  page.run(`
    Object.defineProperty(PageTransitionEvent.prototype, "persisted", { get() { return true; }, configurable: true });
    hidePage({ persisted: false });
  `);
  await page.tick();
  assert.ok(calls.every((call) => call.state === "pending"), "a page replacing the persisted getter can't make an unload look cached");
  page.run(`
    Map.prototype.forEach = function () { throw new Error("page Map forEach"); };
    Map.prototype.clear = function () { throw new Error("page Map clear"); };
  `);
  page.run(`
    Object.defineProperty(PageTransitionEvent.prototype, "persisted", { get() { return false; }, configurable: true });
    hidePage({ persisted: true });
  `);
  await page.tick();
  assert.deepEqual(
    calls.map((call) => call.state),
    Array(8).fill("NotAllowedError"),
    "a page going into the back/forward cache refuses every request still waiting for the picker",
  );
  page.receive("displayMedia", JSON.stringify({ id: page.shown()[0].data.id, sourceId: "screen:1:0" }));
  await page.tick();
  assert.equal(page.run(`userMediaAsked.length`), 0, "a late answer for a cached request starts no capture");
  const next = page.settled(page.run(`clockMs += 60000; navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(page.shown().length, 9, "the page restored from the cache can ask again");
  assert.equal(next.state, "pending");
  assert.equal(page.run(`pendingTimers()`), 1, "pagehide cleared the cached timers and only the new request holds one");
}

{
  const page = load();
  const calls = [];
  for (let n = 0; n < 8; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  page.run(`
    globalThis.setTimeout = () => 0;
    globalThis.clearTimeout = () => { throw new Error("page clearTimeout"); };
  `);
  const ids = page.shown().map((post) => post.data.id);
  page.receive("displayMediaAck", JSON.stringify({ id: ids[0] }));
  page.run(`advanceClock(15000)`);
  await page.tick();
  assert.equal(calls[0].state, "pending", "an acknowledged request stays pending while the picker is open");
  assert.deepEqual(
    calls.slice(1).map((call) => call.state),
    Array(7).fill("NotAllowedError"),
    "unacknowledged requests expire and free their outstanding slots even with timers tampered",
  );
  page.receive("displayMediaAck", JSON.stringify({ id: ids[1] }));
  const gone = page.posts.filter((post) => post.kind === "displayMediaGone");
  assert.deepEqual(gone.map((post) => post.data.id), [ids[1]], "a late ack for an expired request reports it gone");
  const replacement = page.settled(page.run(`navigator.mediaDevices.getDisplayMedia({ video: true })`));
  await page.tick();
  assert.equal(replacement.state, "pending", "a fresh request fits after the expired ones settle");
  page.receive("displayMedia", JSON.stringify({ id: ids[0], sourceId: "screen:1:0", audio: false }));
  await page.tick();
  assert.equal(calls[0].state, "stream", "the acknowledged request still resolves when the user shares");
}

{
  const page = load();
  const calls = [];
  for (let n = 0; n < 5; n++) {
    calls.push(page.settled(page.run(`clockMs += 1000; navigator.mediaDevices.getDisplayMedia({ video: true })`)));
  }
  await page.tick();
  const ids = page.shown().map((post) => post.data.id);
  page.run(`
    Array.prototype.push = function () { throw new Error("page Array push"); };
    Map.prototype.forEach = function () { throw new Error("page Map forEach"); };
    Map.prototype.delete = function () { throw new Error("page Map delete"); };
  `);
  page.receive("displayMedia", JSON.stringify({ fromId: ids[1], throughId: ids[3], sourceId: null }));
  await page.tick();
  assert.equal(calls[0].state, "pending", "ids before the coalesced range stay pending");
  assert.deepEqual(
    calls.slice(1, 4).map((call) => call.state),
    ["NotAllowedError", "NotAllowedError", "NotAllowedError"],
    "ids inside the coalesced range are refused",
  );
  assert.equal(calls[4].state, "pending", "ids after the coalesced range stay pending");
}

console.log("display media shim checks passed");
"#;

#[test]
fn the_display_media_shim_never_leaves_a_request_behind_and_posts_only_normalised_fields() {
    let script_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/page_script.js");
    let output = std::process::Command::new("node")
        .args(["--input-type=module", "-e", HARNESS])
        .arg(&script_path)
        .output()
        .expect("node runs the display media shim checks");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("display media shim checks passed"));
}
