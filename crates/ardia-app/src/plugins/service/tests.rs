use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::atomic::AtomicUsize;

use ardia_engine::EngineEvent::{DocumentCommitted, TitleChanged, UrlChanged};
use ardia_engine::mock::MockCall;
use ardia_engine::{BrowserEngine, MockBrowserEngine, TabCommand};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_ui::host::{OfficialInstallPhase, OfficialPluginState as OffState};
use ardia_ui::plugins::model::{PluginHost as Host, ProgramsStatus, SettingKind, SettingValue};
use parking_lot::MutexGuard;

use super::*;
use crate::plugins::official::tests::{
    Entry, file, good_archive, gz, manifest, pin_entry, sha, tar,
};
use crate::plugins::{official, programs, records};

#[derive(Default)]
struct FakeEnv {
    notified: Mutex<usize>,
    opened: Mutex<Vec<(WindowId, String)>>,
    opened_after: Mutex<Vec<(WindowId, String, Option<TabId>)>>,
    toasts: Mutex<Vec<String>>,
    urls: Mutex<HashMap<TabId, String>>,
    browser: Mutex<Option<Arc<ardia_state::BrowserState>>>,
    page_text: Mutex<Option<Value>>,
    navigate_while_reading: Mutex<Option<String>>,
    documents: Mutex<HashMap<TabId, i32>>,
    commit_while_reading: Mutex<Option<i32>>,
    engine_thread: Mutex<Option<std::thread::ThreadId>>,
    evaluations: Mutex<usize>,
    on_document_reads: Mutex<std::collections::VecDeque<DocumentReadHook>>,
}

type DocumentReadHook = Option<Box<dyn FnOnce() + Send>>;
type OfficialRx = futures::channel::oneshot::Receiver<Result<(), String>>;

thread_local! {
    static RUNNING_ON_MAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl FakeEnv {
    fn navigate(&self, url: &str) {
        let mut browser = self.browser.lock();
        let Some(current) = browser.as_ref() else {
            return;
        };
        let mut next = (**current).clone();
        for tab in Arc::make_mut(&mut next.tabs).values_mut() {
            Arc::make_mut(tab).url = url.to_owned();
        }
        *browser = Some(Arc::new(next));
    }

    fn set_download(&self, id: &str, url: &str, filename: &str) {
        let mut browser = self.browser.lock();
        let mut next = (**browser.as_ref().unwrap()).clone();
        let v = json!({"id": id, "state": "finished", "url": url, "filename": filename, "received": 5, "total": 5});
        let dl: ardia_state::downloads::Download = serde_json::from_value(v).unwrap();
        next.downloads = Arc::new(ardia_state::downloads::DownloadList::from_saved(vec![dl]));
        *browser = Some(Arc::new(next));
    }
}

impl PluginEnv for FakeEnv {
    fn notify(&self) {
        *self.notified.lock() += 1;
    }
    fn window_eligible(&self, window: &WindowId) -> bool {
        window.as_str() != "private"
    }
    fn focused_window(&self) -> Option<WindowId> {
        Some(WindowId::new("w1"))
    }
    fn open_url(&self, window: &WindowId, url: &str, _: bool) -> Option<TabId> {
        self.opened.lock().push((window.clone(), url.to_owned()));
        Some(TabId::new("new-tab"))
    }
    fn open_url_after(
        &self,
        w: &WindowId,
        u: &str,
        a: bool,
        after: Option<&TabId>,
    ) -> Option<TabId> {
        let mut list = self.opened_after.lock();
        let id = TabId::new(format!("new-tab-{}", list.len() + 1));
        list.push((w.clone(), u.to_owned(), after.cloned()));
        drop(list);
        let _ = self.open_url(w, u, a);
        Some(id)
    }
    fn toast(&self, _: &WindowId, title: &str, _: Option<&str>) {
        self.toasts.lock().push(title.to_owned());
    }
    fn host_action(&self, _: HostAction, _: &WindowId, _: &TabId) {}
    fn tab_url(&self, tab: &TabId) -> Option<String> {
        self.urls.lock().get(tab).cloned()
    }
    fn tab_window(&self, _: &TabId) -> Option<WindowId> {
        Some(WindowId::new("w1"))
    }
    fn app_version(&self) -> String {
        "9.9.9".into()
    }
    fn control_on(&self) -> bool {
        false
    }
    fn open_plugin_settings(&self, _: &str) {}
    fn confirm(
        &self,
        _: &WindowId,
        _: String,
        _: String,
        _: String,
        _: bool,
        done: Box<dyn FnOnce(Option<bool>) + Send>,
    ) {
        done(Some(true));
    }
    fn state(&self) -> Option<Arc<ardia_state::BrowserState>> {
        self.browser.lock().clone()
    }
    fn dispatch(&self, _: ardia_state::Action) -> Result<Option<TabId>, String> {
        Ok(None)
    }
    fn watch_state(&self, _: Box<dyn Fn(Arc<ardia_state::BrowserState>) + Send + Sync>) {}
    fn control(&self, method: &str, _: Value, done: ControlDone) {
        done(Ok(json!({ "ran": method })));
    }
    fn evaluate(&self, tab: &TabId, _: &str, done: Box<dyn FnOnce(Option<Value>) + Send>) {
        *self.evaluations.lock() += 1;
        if let Some(url) = self.navigate_while_reading.lock().take() {
            self.navigate(&url);
        }
        if let Some(doc) = self.commit_while_reading.lock().take() {
            self.documents.lock().insert(tab.clone(), doc);
        }
        done(self.page_text.lock().clone());
    }
    fn document_of(&self, tab: &TabId) -> Option<i32> {
        if let Some(hook) = self.on_document_reads.lock().pop_front().flatten() {
            hook();
        }
        let main = *self.engine_thread.lock();
        let ok = RUNNING_ON_MAIN.get() || main.is_none_or(|id| id == std::thread::current().id());
        ok.then(|| self.documents.lock().get(tab).copied())
            .flatten()
    }
    fn on_main(&self, job: Box<dyn FnOnce() + Send>) {
        let was = RUNNING_ON_MAIN.replace(true);
        job();
        RUNNING_ON_MAIN.set(was);
    }
}

const SLEEP_SH: &str = "while read -r l <&3; do :; done\n";
const LOG_SH: &str = "while read -r l <&3; do echo \"$l\" >> \"$HOME/got.txt\"; done\n";
const STORAGE_EXTRA: &str = r#","permissions":{"storage":true}"#;
const DEV: &str = r#"{"manifest":2,"name":"dev","title":"Dev","icon":"hammer","sidecar":{"run":["/bin/sh","helper.sh"]},"contributes":{"siteSwitches":[{"key":"on","title":"Dev Mode","icon":"hammer"}],"pageBar":{"look":"stripes","when":{"siteSwitch":"on"},"buttons":["siteControls","address","console"]},"commands":[{"name":"go","title":"Go","tool":"go"}],"tools":[{"name":"go","title":"Go"}],"toolbar":[{"id":"run","title":"Run","icon":"play","command":"go"}]}}"#;
const HELPER: &str = "echo '{\"id\":1,\"method\":\"hello\"}' >&3\necho '{\"id\":2,\"method\":\"ui.showQuickPick\",\"params\":{\"items\":[{\"id\":\"a\",\"title\":\"Alpha\"},{\"id\":\"b\",\"title\":\"Beta\"}],\"options\":{\"title\":\"Pick\"}}}' >&3\necho '{\"id\":3,\"method\":\"toolbar.update\",\"params\":{\"itemId\":\"run\",\"update\":{\"label\":\"Busy\",\"badge\":3}}}' >&3\nwhile read -r line <&3; do echo \"$line\" >> \"$HOME/got.txt\"; done\n";
const KNOBS: &str = r#"{"manifest":2,"name":"knobs","title":"Knobs","permissions":{"secrets":true},"sidecar":{"run":["/bin/sh","h.sh"]},"contributes":{"panels":[{"id":"page","mode":"tab","title":"Knobs Home","icon":"dial.low","file":"index.html"}],"settings":{"rows":[{"key":"loud","title":"Loud","type":"toggle","default":false},{"key":"side","title":"Side","type":"choice","default":"left","choices":[{"value":"left","title":"Left"},{"value":"right","title":"Right"}]},{"key":"count","title":"Count","type":"number","default":3,"min":1,"max":10,"step":1},{"key":"name","title":"Name","type":"text","default":"Ada"},{"key":"token","title":"Token","type":"secret","placeholder":"sk-…"}]},"commands":[{"name":"go","title":"Go","keywords":["run"],"when":"urlHost == 'example.com'","tool":"go"}],"tools":[{"name":"go","title":"Go"}]}}"#;
const OMNIBOX_PLUGIN: &str = r#"{"manifest":2,"name":"finder","title":"Finder","main":"dist/index.js","permissions":{"storage":true},"contributes":{"omnibox":[{"id":"docs","title":"Docs","keyword":"d"},{"id":"all","title":"All","global":true}]}}"#;
const OMNIBOX_MAIN: &str = r#"let n = 10;
const seen = (t) => __ardiaBridge.send(JSON.stringify({ id: n++, method: "storage.set", params: { key: "seen" + n, value: t } }));
__ardiaBridge.onLine((line) => {
  const m = JSON.parse(line);
  if (m.cancel) { seen("cancel:" + m.call); return; }
  if (m.kind !== "omnibox") return;
  seen([m.name, m.input.length, m.caller.kind, m.deadline > 0].join("|"));
  if (m.input.startsWith("slow")) return;
  __ardiaBridge.send(JSON.stringify({ id: n++, method: "result", params: { call: m.call, result: { suggestions: [{ title: "Hit " + m.input.slice(0, 5), url: "https://example.com/?q=1", badge: "B" }, { title: "Dropped", url: "file:///etc/passwd" }] } } }));
});
__ardiaBridge.send(JSON.stringify({ id: 1, method: "ready" }));
"#;
const TOOLS: &str = r#"{"manifest":2,"name":"tools","title":"Tools","version":"1.0.0","contributes":{"programs":[{"name":"tool","path":"bin/tool"}]}}"#;
const PAGER: &str = r#"{"manifest":2,"name":"pager","title":"Pager","permissions":{"tabs":"read"},"contributes":{"panels":[{"id":"default","mode":"tab","title":"Pager","icon":"doc","file":"index.html"}],"commands":[{"name":"open","title":"Open Pager","open":"tab","context":true}]}}"#;

fn min_manifest(name: &str, title: &str) -> String {
    format!(r#"{{"manifest":2,"name":"{name}","title":"{title}"}}"#)
}

fn sidecar_manifest(name: &str, perms: &str) -> String {
    format!(
        r#"{{"manifest":2,"name":"{name}","title":"{name}","permissions":{perms},"sidecar":{{"run":["/bin/sh","h.sh"]}}}}"#
    )
}

fn write_at(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn write_plugin(root: &Path, name: &str, manifest: &str, files: &[(&str, &str)]) {
    let folder = root.join("config/plugins").join(name);
    write_at(&folder, "plugin.json", manifest);
    for (file, text) in files {
        write_at(&folder, file, text);
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn with_save_blocker<R>(data_dir: &Path, f: impl FnOnce() -> R) -> R {
    let blocker = data_dir.join("plugins.json.saving");
    fs::create_dir(&blocker).unwrap();
    let out = f();
    fs::remove_dir(&blocker).unwrap();
    out
}

fn tamper_sealed_file(copy: &Path, rel: &str, bytes: &[u8]) {
    let file = copy.join(rel);
    let before = fs::metadata(&file).unwrap();
    if let Some(p) = file.parent() {
        chmod(p, 0o755);
    }
    chmod(&file, 0o755);
    fs::write(&file, bytes).unwrap();
    let times = fs::FileTimes::new()
        .set_accessed(before.accessed().unwrap())
        .set_modified(before.modified().unwrap());
    let f = fs::File::options().write(true).open(&file).unwrap();
    f.set_times(times).unwrap();
    assert!(official::seal(copy));
}

fn wait_for(what: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !what() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn recv<T>(mut rx: futures::channel::oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match rx.try_recv() {
            Ok(Some(v)) => return v,
            Ok(None) => {}
            Err(_) => panic!("dropped"),
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn new_service(
    data: PathBuf,
    pin: Vec<crate::plugins::folders::PinEntry>,
    env: Arc<dyn PluginEnv>,
) -> Arc<PluginService> {
    let folders = PluginFolders {
        config_dir: data.join("config"),
        data_dir: data,
        pin,
    };
    PluginService::new(folders, env)
}

fn approve(s: &PluginService, name: &str) {
    assert!(s.request_consent(name, ConsentOwner::Settings));
    let req = Host::consent(s).unwrap();
    assert!(s.answer_consent(ConsentOwner::Settings, req.id, true));
}

fn answer(s: &PluginService, id: u64, allow: bool) -> bool {
    Host::answer_consent(s, ConsentOwner::Settings, id, allow)
}

fn asked(s: &PluginService) -> ConsentRequest {
    wait_for(|| Host::consent(s).is_some());
    Host::consent(s).unwrap()
}

fn running(s: &PluginService, name: &str) -> u64 {
    wait_for(|| matches!(s.process_state(name), Some(ProcessState::Running { .. })));
    match s.process_state(name) {
        Some(ProcessState::Running { run }) => run,
        _ => unreachable!(),
    }
}

fn take_counts() -> Map<String, Value> {
    ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
}

fn count_in(consent: Option<&ardia_telemetry::Consent>, key: &str) -> u64 {
    ardia_telemetry::counts::take(consent)
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn count_now(key: &str) -> u64 {
    count_in(ardia_telemetry::consent_now().as_ref(), key)
}

fn set_sharing(started: &crate::telemetry::test_client::Started, on: bool) {
    started
        .client
        .set_sharing(on, ardia_telemetry::SharingSource::Settings, None);
}

fn err_code(v: Option<Value>) -> Option<String> {
    v?.pointer("/error/code")?.as_str().map(str::to_owned)
}

fn has_all(text: &str, needles: &[&str]) {
    for needle in needles {
        assert!(text.contains(needle), "missing {needle:?} in {text}");
    }
}

fn fresh_state() -> Arc<ardia_state::BrowserState> {
    let s = SessionData::fresh(LoadOptions::default());
    Arc::new(ardia_state::BrowserState::from_session(
        s,
        1_795_000_000_000,
    ))
}

fn one_window_store(launch: &str) -> (ardia_state::BrowserStore, WindowId, TabId) {
    let store =
        ardia_state::BrowserStore::in_memory((*fresh_state()).clone(), IdGen::with_launch(launch));
    let open = ardia_state::Action::OpenWindow {
        kind: ardia_state::windows::WindowKind::Main,
        profile: None,
        url: Some("https://a.example/".into()),
        frame: None,
    };
    let win = store.dispatch(open).unwrap().window.unwrap();
    let snap = store.snapshot();
    let tab = snap.active_tab(win.as_str()).unwrap().id.clone();
    (store, win, tab)
}

fn new_tab(window: WindowId, url: &str, background: bool) -> ardia_state::Action {
    let tab = ardia_state::NewTab {
        url: Some(url.into()),
        background,
        ..ardia_state::NewTab::default()
    };
    ardia_state::Action::NewTab { window, tab }
}

fn sidebar_mount(plugin: &str, instance: &str, view: &str, window: WindowId) -> SurfaceMount {
    SurfaceMount {
        plugin: plugin.into(),
        instance: instance.into(),
        view: view.into(),
        kind: SurfaceKind::Sidebar,
        window,
        context: Map::new(),
    }
}

fn nav_frames(text: &str) -> Vec<(usize, Vec<String>)> {
    text.lines()
        .filter(|l| l.contains("state.navigation"))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok().map(|e| (l, e)))
        .map(|(l, e)| {
            let cs = e["data"]["commits"].as_array().unwrap();
            let urls = cs
                .iter()
                .map(|c| c["url"].as_str().unwrap_or_default().to_owned())
                .collect();
            (l.len() + 1, urls)
        })
        .collect()
}

fn nav_commits(text: &str) -> Vec<String> {
    nav_frames(text).into_iter().flat_map(|(_, u)| u).collect()
}

fn http_server(answer: String) -> (u16, Arc<AtomicUsize>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                return;
            };
            counted.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 && line != "\r\n" {
                line.clear();
            }
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (port, hits)
}

fn auto_update() -> records::AutoUpdate {
    records::AutoUpdate {
        from: Some("1.0.0".into()),
        to: Some("1.1.0".into()),
        added: Vec::new(),
        runtime: false,
    }
}

fn kit_hash(sha_hex: &str, ver: &str, extra: &str) -> String {
    records::approval_hash(&manifest("kit", ver, extra), &official::folder_id(sha_hex))
}

fn wait_kit_switch(s: &PluginService, sha_hex: &str) {
    let expected = official::folder_id(sha_hex);
    let ready = || {
        let st = s.state.lock();
        st.listings
            .get("kit")
            .is_some_and(|l| l.folder_id == expected)
            && st.active("kit").is_some()
    };
    wait_for(ready);
}

fn settled_programs(s: &PluginService) -> Vec<ardia_ui::plugins::model::PluginPrograms> {
    let done = || {
        let shown = Host::plugin_programs(s);
        !shown.is_empty() && shown.iter().all(|p| p.status != ProgramsStatus::Linking)
    };
    wait_for(done);
    Host::plugin_programs(s)
}

fn reader_setup(
    launch: &str,
    script: &str,
    doc: Option<i32>,
) -> (Harness, ardia_state::BrowserStore, WindowId, TabId) {
    let (h, _) = Harness::sidecar("reader", r#"{"activePage":true}"#, script, false);
    let (store, win, tab) = one_window_store(launch);
    *h.e.browser.lock() = Some(store.snapshot());
    *h.e.page_text.lock() = Some(json!({"text": "words", "selection": "", "lang": "en"}));
    if let Some(d) = doc {
        h.e.documents.lock().insert(tab.clone(), d);
    }
    (h, store, win, tab)
}

fn check_rpc(
    name: &str,
    perms: &str,
    lines: &[&str],
    needles: &[&str],
    rel: &str,
    file_has: &str,
) -> Harness {
    let (h, run) = Harness::sidecar(name, perms, LOG_SH, false);
    for line in lines {
        h.s.handle_line(name, run, line);
    }
    wait_for(|| h.got(name).lines().count() >= lines.len());
    has_all(&h.got(name), needles);
    let body = fs::read_to_string(h.data().join(rel)).unwrap();
    assert!(body.contains(file_has), "{body}");
    h
}

struct Harness {
    dir: tempfile::TempDir,
    s: Arc<PluginService>,
    e: Arc<FakeEnv>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.s.stop_all();
    }
}

impl Harness {
    fn with_pin(pin: Vec<crate::plugins::folders::PinEntry>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let e = Arc::new(FakeEnv::default());
        let data = fs::canonicalize(dir.path()).unwrap();
        Self {
            dir,
            s: new_service(data, pin, e.clone()),
            e,
        }
    }

    fn new() -> Self {
        Self::with_pin(Vec::new())
    }

    fn minimal(name: &str) -> Self {
        let h = Self::new();
        h.put(name, &min_manifest(name, name), &[]);
        h.s.set_isolated(true);
        h.s.start();
        approve(&h.s, name);
        h
    }

    fn sidecar(name: &str, perms: &str, script: &str, isolated: bool) -> (Self, u64) {
        let h = Self::new();
        h.put(name, &sidecar_manifest(name, perms), &[("h.sh", script)]);
        if isolated {
            h.s.set_isolated(true);
        }
        h.s.start();
        approve(&h.s, name);
        let run = running(&h.s, name);
        (h, run)
    }

    fn linked(name: &str, m: &str, bin: &str, places: bool) -> Self {
        let mut cli = pin_entry("cli", b"x");
        cli.reserved_programs = vec!["ardia".into()];
        let h = Self::with_pin(vec![cli]);
        let data = h.data().to_path_buf();
        write_plugin(&data, name, m, &[(bin, "#!/bin/sh\necho tool\n")]);
        chmod(&data.join(format!("config/plugins/{name}/{bin}")), 0o755);
        if places {
            let mut found = programs::Places::new(data.join("Programs"), data.join("bin"));
            found.shadowable = Vec::new();
            found.confined = Some(data);
            h.s.set_program_places(Ok(found));
        }
        h.s.start();
        h
    }

    fn official(archive: &[u8]) -> (Self, String) {
        let entry = pin_entry("kit", archive);
        let file_name = entry.file.clone().unwrap();
        let h = Self::with_pin(vec![entry]);
        let src = h.data().join("source");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join(file_name), archive).unwrap();
        h.s.set_official_source(Some(src));
        h.s.start();
        (h, sha(archive))
    }

    fn update_raw(next: &[u8]) -> (Self, String) {
        let first = gz(&tar(&[file(
            "kit/plugin.json",
            manifest("kit", "1.0.0", "").as_bytes(),
        )]));
        let (mut h, _) = Self::official(&first);
        h.install_kit();
        h.s.stop_all();
        let data = h.data().to_path_buf();
        let src = data.join("source");
        let mut entry = pin_entry("kit", next);
        entry.version = "1.1.0".into();
        entry.trusted = vec![sha(&first)];
        fs::write(src.join(entry.file.as_deref().unwrap()), next).unwrap();
        let e = Arc::new(FakeEnv::default());
        let s = new_service(data, vec![entry], e.clone());
        s.set_official_source(Some(src));
        h.s = s;
        h.e = e;
        (h, sha(next))
    }

    fn update(version: &str, extra: &str) -> (Self, String) {
        let body = manifest("kit", version, extra);
        Self::update_raw(&gz(&tar(&[file("kit/plugin.json", body.as_bytes())])))
    }

    fn activated(extra: &str) -> (Self, String) {
        let (h, next_sha) = Self::update("1.1.0", extra);
        let pin = &h.s.folders().pin;
        let src = h.data().join("source");
        let cancel = Arc::new(AtomicBool::new(false));
        let store = h.s.official_store();
        let dl = official::HttpDownload;
        official::fetch(
            &pin[0],
            pin,
            &store,
            Some(&src),
            &dl,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(store.activate("kit", &next_sha));
        (h, next_sha)
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.s.state.lock()
    }

    fn put(&self, name: &str, manifest: &str, files: &[(&str, &str)]) {
        write_plugin(self.dir.path(), name, manifest, files);
    }

    fn data(&self) -> &Path {
        &self.s.folders().data_dir
    }

    fn user(&self, name: &str) -> PathBuf {
        self.s.folders().user_root().join(name)
    }

    fn active(&self, name: &str) -> PluginManifest {
        self.st().active(name).cloned().unwrap()
    }

    fn set_url(&self, tab: &TabId, url: &str) {
        self.e.urls.lock().insert(tab.clone(), url.into());
    }

    fn got(&self, name: &str) -> String {
        let p = self.data().join(format!("PluginData/{name}/home/got.txt"));
        fs::read_to_string(p).unwrap_or_default()
    }

    fn wait_got(&self, name: &str, needle: &str) -> String {
        wait_for(|| self.got(name).contains(needle));
        self.got(name)
    }

    fn storage(&self, name: &str, method: &str, params: Value) -> Value {
        let (run, m) = (running(&self.s, name), self.active(name));
        self.s
            .storage(name, run, &m, method, params.as_object().unwrap())
    }

    fn fetch(
        &self,
        run: u64,
        m: &PluginManifest,
        id: i64,
        p: u16,
        ms: Option<u64>,
    ) -> Option<Value> {
        let mut map = Map::new();
        map.insert("url".into(), json!(format!("http://127.0.0.1:{p}/")));
        if let Some(ms) = ms {
            map.insert("timeoutMs".into(), json!(ms));
        }
        self.s.net_fetch(&m.name, run, m, &json!(id), &map)
    }

    fn kit_record(&self) -> PluginRecord {
        read_records(self.data())["kit"].clone()
    }

    fn kit_approved(&self) -> Option<String> {
        self.kit_record().approved
    }

    fn kit_active(&self) -> bool {
        self.s.settings_detail("kit").is_some_and(|d| d.active)
    }

    fn kit_switched(&self, sha_hex: &str) -> bool {
        self.s.official_store().active_sha("kit").as_deref() == Some(sha_hex)
    }

    fn kit_listing(&self) -> Listing {
        let list = self.s.folders().list();
        list.into_iter().find(|l| l.name == "kit").unwrap()
    }

    fn install_kit(&self) {
        let rx = self.s.install_official("kit");
        assert!(answer(&self.s, asked(&self.s).id, true));
        assert_eq!(recv(rx), Ok(()));
    }

    fn start_review(&self) -> (OfficialRx, ConsentRequest) {
        self.s.start();
        wait_for(|| self.s.official_plugins()[0].update.is_some());
        let rx = self.s.install_official("kit");
        (rx, asked(&self.s))
    }

    fn approve_bundled(&self, text: &str) -> String {
        let mut recs = read_records(self.data());
        let bundled = records::approval_hash(text, crate::plugins::folders::BUNDLED_FOLDER_ID);
        let rec = recs.get_mut("kit").unwrap();
        rec.approved = Some(bundled.clone());
        rec.previous = None;
        write_records(self.data(), &recs).unwrap();
        bundled
    }
}

struct CoordinatorHarness {
    _dir: tempfile::TempDir,
    app: Arc<crate::coordinator::AppCoordinator>,
    mock: Arc<MockBrowserEngine>,
    s: Arc<PluginService>,
}

impl Drop for CoordinatorHarness {
    fn drop(&mut self) {
        self.s.stop_all();
    }
}

impl CoordinatorHarness {
    fn new(launch: &str, name: &str, manifest: &str, files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        write_plugin(dir.path(), name, manifest, files);
        let store = ardia_state::BrowserStore::in_memory(
            (*fresh_state()).clone(),
            IdGen::with_launch(launch),
        );
        let mock = Arc::new(MockBrowserEngine::started());
        let engine: Arc<dyn BrowserEngine> = mock.clone();
        let cfg = crate::coordinator::CoordinatorConfig::default();
        let app = crate::coordinator::AppCoordinator::new(Arc::new(store), engine, cfg);
        app.set_waker(|| {});
        app.start();
        let data = fs::canonicalize(dir.path()).unwrap();
        let env = Arc::new(crate::plugins::CoordinatorEnv::new(app.weak()));
        let s = new_service(data, Vec::new(), env);
        let ch = Self {
            _dir: dir,
            app,
            mock,
            s,
        };
        ch.pump();
        *ch.app.plugins.lock() = Some(ch.s.clone());
        ch.s.set_isolated(true);
        ch.s.start();
        approve(&ch.s, name);
        ch
    }

    fn pump(&self) {
        for _ in 0..12 {
            if self.app.pump().rounds == 0 && self.app.poll_parked() == 0 {
                break;
            }
        }
    }

    fn open_tab(&self, win: WindowId, url: &str, bg: bool) -> TabId {
        let act = new_tab(win, url, bg);
        let tab = self.app.dispatch_action(act).unwrap().tab.unwrap();
        self.pump();
        tab
    }
}

#[test]
fn consent_enables_a_sidecar_quick_picks_toolbar_and_page_bars() {
    let h = Harness::new();
    let host = h.s.as_ref();
    h.put("dev", DEV, &[("helper.sh", HELPER)]);
    h.s.start();
    assert!(Host::toolbar_items(host).is_empty());
    assert!(h.s.request_consent("dev", ConsentOwner::Settings));
    let req = Host::consent(host).unwrap();
    assert_eq!(req.verb, ConsentVerb::TurnOn);
    let bg = "Runs a program in the background: /bin/sh helper.sh";
    assert!(req.lines.iter().any(|l| l.text == bg));
    assert!(!h.s.answer_consent(ConsentOwner::Window, req.id, true));
    assert!(answer(&h.s, req.id, true));
    assert!(read_records(h.data())["dev"].enabled);
    wait_for(|| Host::quick_pick(host).is_some());
    let pick = Host::quick_pick(host).unwrap();
    assert_eq!(pick.options.title.as_deref(), Some("Pick"));
    assert_eq!(pick.plugin_title.as_deref(), Some("Dev"));
    let has_label = || {
        Host::toolbar_items(host)
            .first()
            .is_some_and(|i| i.state.label.is_some())
    };
    wait_for(has_label);
    let label = Host::toolbar_items(host)[0].state.label.clone();
    assert_eq!(label, Some(Some("Busy".into())));
    h.s.resolve_quick_pick(pick.id, Some(vec!["b".into(), "zzz".into()]));
    let text = h.wait_got("dev", "\"picked\"");
    let want = [
        r#"{"id":1,"result":{"app":"Ardia""#,
        r#"{"id":2,"result":{"picked":["b"]}}"#,
    ];
    has_all(&text, &want);
    assert!(*h.e.notified.lock() > 0);

    let (tab, w1, priv_w) = (
        TabId::new("t1"),
        WindowId::new("w1"),
        WindowId::new("private"),
    );
    h.set_url(&tab, "http://localhost:3000/app");
    let rows = Host::site_switch_rows(host, &tab);
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].on && Host::page_bar(host, &w1, &tab).is_none());
    Host::set_site_switch(host, "dev", "on", "http://localhost:3000/app", true);
    assert!(Host::site_switch_rows(host, &tab)[0].on);
    assert_eq!(Host::page_bar(host, &w1, &tab).unwrap().buttons.len(), 3);
    assert!(Host::page_bar(host, &priv_w, &tab).is_none());
    assert!(read_records(h.data())["dev"].site_switch("on", "http://localhost:3000"));
}

#[test]
fn surfaces_mount_when_a_main_plugin_is_ready_and_render_its_trees() {
    let h = Harness::new();
    let host = h.s.as_ref();
    let m = r#"{"manifest":2,"name":"views","title":"Views","sidecar":{"run":["/bin/sh","helper.sh"]},"contributes":{"panels":[{"id":"side","title":"Side","mode":"sidecar","file":"page/index.html"}]}}"#;
    let files = [("helper.sh", LOG_SH), ("page/index.html", "<p>hi</p>")];
    h.put("views", m, &files);
    h.s.start();
    approve(&h.s, "views");
    let (win, priv_w) = (WindowId::new("w1"), WindowId::new("private"));
    assert!(h.s.open_panel(&win, "views", "side").is_ok());
    let card = Host::side_panel(host, &win).shown.unwrap();
    let expected = PanelContent::File("ardia-plugin://views/page/index.html".into());
    assert_eq!(card.title, "Side");
    assert_eq!(card.content, expected);
    Host::close_side_panel(host, &win, "views");
    assert!(Host::side_panel(host, &win).shown.is_none());
    assert!(h.s.open_panel(&priv_w, "views", "side").is_err());
    let run = running(&h.s, "views");
    Host::mount_surface(host, sidebar_mount("views", "list#1", "list", win.clone()));
    h.wait_got("views", "\"surface\":\"mount\"");
    let fired = Host::fire(host, "views", "list#1", &win, "h1", vec![json!(1)], true);
    assert!(fired);
    h.wait_got("views", "\"handlerId\":\"h1\"");
    let render = r#"{"id":5,"method":"surface.render","params":{"surfaceId":"list#1","tree":{"type":"List","children":[]}}}"#;
    h.s.handle_line("views", run, render);
    let tree = Host::surface_tree(host, "views", "list#1").unwrap();
    assert_eq!(tree.kind, "List");
}

#[test]
fn storage_toasts_secrets_and_run_follow_permissions_and_limits() {
    let keep_lines = [
        r#"{"id":1,"method":"storage.set","params":{"key":"k","value":{"n":1}}}"#,
        r#"{"id":2,"method":"storage.get","params":{"key":"k"}}"#,
        r#"{"id":3,"method":"ui.showToast","params":{"title":"Saved"}}"#,
        r#"{"id":4,"method":"ui.showToast","params":{"title":"Again"}}"#,
        r#"{"id":5,"method":"nope"}"#,
        "not json",
    ];
    let keep_want = [
        r#"{"id":2,"result":{"found":true,"value":{"n":1}}}"#,
        "at most every 1.5 s",
        "unknown_method",
        "The line isn't JSON.",
    ];
    let h = check_rpc(
        "keep",
        r#"{"storage":true}"#,
        &keep_lines,
        &keep_want,
        "PluginData/keep/storage.json",
        r#"{"k":{"n":1}}"#,
    );
    assert_eq!(*h.e.toasts.lock(), vec!["Saved".to_owned()]);

    let vault_lines = [
        r#"{"id":1,"method":"secrets.set","params":{"key":"token","value":"s3"}}"#,
        r#"{"id":2,"method":"secrets.get","params":{"key":"token"}}"#,
        r#"{"id":3,"method":"run","params":{"command":"newTab"}}"#,
        r#"{"id":4,"method":"workspace"}"#,
        r#"{"id":5,"method":"tabs.readActivePage"}"#,
    ];
    let vault_want = [
        r#"{"id":2,"result":"s3"}"#,
        r#"{"id":3,"result":{"ran":"run"}}"#,
        "workspace needs the workspace permission",
        "activePage permission",
    ];
    check_rpc(
        "vault",
        r#"{"secrets":true,"commands":true}"#,
        &vault_lines,
        &vault_want,
        "Plugin Secrets.json",
        "ardia.plugin.vault.token",
    );
}

#[test]
fn storage_safety_limits_sdk_found_semantics_and_reinstall_reset() {
    let (h, _) = Harness::sidecar("keep", r#"{"storage":true}"#, SLEEP_SH, true);
    let keys = || h.storage("keep", "storage.keys", json!({}));
    let set = |k: &str, v: Value| h.storage("keep", "storage.set", json!({"key": k, "value": v}));
    let get = |k: &str| h.storage("keep", "storage.get", json!({"key": k}));
    let folder = h.s.folders().data_folder("keep").unwrap();
    let storage = folder.join("storage.json");
    let outside = h.dir.path().join("outside.json");
    fs::write(&outside, r#"{"secret":1}"#).unwrap();

    symlink(&outside, &storage).unwrap();
    assert!(keys().get("error").is_some());
    fs::remove_file(&storage).unwrap();
    assert_eq!(keys(), ok(json!([])));

    symlink(&outside, folder.join("storage.json.saving")).unwrap();
    assert_eq!(set("k", json!(1)), ok(json!({"ok": true})));
    assert_eq!(fs::read_to_string(&outside).unwrap(), r#"{"secret":1}"#);
    assert_eq!(fs::read_to_string(&storage).unwrap(), r#"{"k":1}"#);

    fs::remove_file(&storage).unwrap();
    symlink(&outside, &storage).unwrap();
    assert!(set("k", json!(2)).get("error").is_some());
    assert_eq!(fs::read_to_string(&outside).unwrap(), r#"{"secret":1}"#);

    fs::remove_file(&storage).unwrap();
    h.st().storage.clear();
    let big = format!(r#"{{"k":"{}"}}"#, "x".repeat(MAX_STORAGE_BYTES));
    fs::write(&storage, big).unwrap();
    assert!(keys().get("error").is_some());
    let leftovers: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with(".storage.json."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    fs::remove_file(&storage).unwrap();
    h.st().storage.clear();
    set("k", json!({"v": 1}));
    set("empty", Value::Null);
    let rows = [
        ("k", json!({"found": true, "value": {"v": 1}})),
        ("empty", json!({"found": true, "value": null})),
        ("missing", json!({"found": false})),
    ];
    for (k, want) in rows {
        assert_eq!(get(k), ok(want));
    }

    assert!(h.s.remove_plugin("keep"));
    let m = sidecar_manifest("keep", r#"{"storage":true}"#);
    h.put("keep", &m, &[("h.sh", SLEEP_SH)]);
    h.s.rescan();
    approve(&h.s, "keep");
    assert_eq!(get("k"), ok(json!({"found": false})));
}

#[test]
fn removing_linked_plugins_and_refusing_late_secret_writes() {
    let h = Harness::new();
    let real = h.data().join("elsewhere/linked");
    write_at(&real, "plugin.json", &min_manifest("linked", "Linked"));
    let root = h.s.folders().user_root();
    fs::create_dir_all(&root).unwrap();
    let link = root.join("linked");
    symlink(&real, &link).unwrap();
    h.s.set_isolated(true);
    h.s.start();
    approve(&h.s, "linked");
    h.s.secrets.set("linked", "token", "abc").unwrap();
    assert!(h.s.remove_plugin("linked"));
    assert!(real.join("plugin.json").is_file());
    assert!(fs::symlink_metadata(&link).is_err());
    assert_eq!(h.s.secrets.get("linked", "token").unwrap(), None);
    assert!(h.s.secrets.keys("linked").unwrap().is_empty());
    assert!(!read_records(h.data()).contains_key("linked"));
    symlink(&real, &link).unwrap();
    h.s.rescan();
    assert!(h.s.request_consent("linked", ConsentOwner::Settings));
    assert_eq!(h.s.secrets.get("linked", "token").unwrap(), None);

    let (vh, run) = Harness::sidecar("vault", r#"{"secrets":true}"#, SLEEP_SH, true);
    let m = vh.active("vault");
    assert!(vh.s.remove_plugin("vault"));
    let p = json!({"key": "token", "value": "late"});
    let obj = p.as_object().unwrap();
    let ans = vh.s.answer("vault", run, &m, &json!(9), "secrets.set", obj);
    assert_eq!(err_code(ans).as_deref(), Some("refused"));
    assert_eq!(vh.s.secrets.get("vault", "token").unwrap(), None);
    assert!(vh.s.secrets.keys("vault").unwrap().is_empty());
}

#[test]
fn removal_handles_swapped_unreadable_unsavable_and_locked_state() {
    let h = Harness::minimal("swap");
    let entry = h.user("swap");
    fs::remove_dir_all(&entry).unwrap();
    h.put("swap", &min_manifest("swap", "Other"), &[]);
    assert!(!h.s.remove_plugin("swap"));
    assert!(entry.join("plugin.json").is_file());

    let h = Harness::minimal("swap");
    let id = h.s.removal_identity("swap").unwrap();
    let entry = h.user("swap");
    fs::remove_dir_all(&entry).unwrap();
    h.put("swap", &min_manifest("swap", "Other"), &[]);
    h.s.rescan();
    let rem = h.s.remove_confirmed("swap", &id);
    assert!(!rem.removed);
    let changed = "It changed while you were deciding. Try again.";
    assert_eq!(rem.reason.as_deref(), Some(changed));
    assert!(entry.join("plugin.json").is_file());

    let h = Harness::minimal("gone");
    let id = h.s.removal_identity("gone").unwrap();
    let entry = h.user("gone");
    fs::remove_dir_all(&entry).unwrap();
    symlink(h.dir.path().join("nowhere"), &entry).unwrap();
    assert!(!h.s.remove_confirmed("gone", &id).removed);
    assert!(fs::symlink_metadata(&entry).is_ok());

    let blocked = "It couldn't be turned off, because plugins.json couldn't be saved.";
    let cases = [
        ("stuck", true, true, "plugins.json couldn't be updated"),
        ("held", false, false, blocked),
    ];
    for (name, off, ok, msg) in cases {
        let h = Harness::minimal(name);
        if off {
            assert!(h.s.turn_plugin_off(name));
        } else {
            assert!(h.st().records[name].enabled);
        }
        let id = h.s.removal_identity(name).unwrap();
        let rem = with_save_blocker(h.data(), || h.s.remove_confirmed(name, &id));
        assert_eq!(rem.removed, ok);
        assert!(rem.reason.as_deref().is_some_and(|r| r.contains(msg)));
        if off {
            assert!(!h.st().records.contains_key(name));
        } else {
            assert!(h.user(name).join("plugin.json").is_file());
            assert!(read_records(h.data())[name].enabled);
        }
    }

    let h = Harness::minimal("messy");
    h.s.secrets.set("messy", "token", "abc").unwrap();
    let data = h.data().join("PluginData/messy");
    let locked = data.join("locked");
    write_at(&locked, "kept.txt", "old");
    chmod(&locked, 0o500);
    let id = h.s.removal_identity("messy").unwrap();
    let rem = h.s.remove_confirmed("messy", &id);
    chmod(&locked, 0o700);
    assert!(rem.removed);
    assert!(rem.reason.unwrap().contains("its data couldn't be deleted"));
    assert!(!h.user("messy").exists());
    assert!(!read_records(h.data()).contains_key("messy"));
    assert_eq!(h.s.secrets.get("messy", "token").unwrap(), None);
    assert!(locked.join("kept.txt").is_file());
    h.put("messy", &min_manifest("messy", "Messy"), &[]);
    h.s.rescan();
    assert!(fs::symlink_metadata(&data).is_err());
    assert!(h.s.removal_identity("messy").is_some());
}

#[test]
fn sidecar_paths_and_official_entry_digests_reach_the_launcher() {
    let h = Harness::new();
    let tool = r#"{"manifest":2,"name":"tool","title":"Tool","icon":"hammer","sidecar":{"run":["bin/tool","--flag"]}}"#;
    let out = r#"{"manifest":2,"name":"outside","title":"Outside","icon":"hammer","sidecar":{"run":["/bin/sh","helper.sh"]}}"#;
    h.put("tool", tool, &[("bin/tool", "#!/bin/sh\n")]);
    chmod(&h.dir.path().join("config/plugins/tool/bin/tool"), 0o755);
    h.put("outside", out, &[("helper.sh", "exit 0\n")]);
    h.s.start();
    let spec = |name: &str| {
        let l = h.st().listings[name].clone();
        let m = l.read.manifest.clone().unwrap();
        h.s.launch_spec(&l, &m, l.hash.as_deref().unwrap()).unwrap()
    };
    let inside = spec("tool");
    let rel = inside.sidecar_in_plugin.as_deref();
    assert_eq!(rel, Some(Path::new("bin/tool")));
    assert_eq!(inside.arguments, vec!["--flag".to_owned()]);
    assert_eq!(spec("outside").sidecar_in_plugin, None);

    let d = "ab".repeat(32);
    let args = host_arguments("dist/index.js", 256, Some(d.clone()));
    let want = [
        "host",
        "--entry",
        "dist/index.js",
        "--memory-mb",
        "256",
        "--entry-sha256",
        &d,
    ];
    assert_eq!(args, want);
    let plain = host_arguments("dist/index.js", 256, None);
    assert!(!plain.iter().any(|a| a == "--entry-sha256"));
}

#[test]
fn failed_exit_watcher_or_reader_startup_fails_without_a_crash_retry() {
    let dev = || {
        let h = Harness::new();
        h.put("dev", DEV, &[("helper.sh", SLEEP_SH)]);
        h.s.start();
        h
    };
    let h = dev();
    let answered: Arc<Mutex<Option<Result<Value, String>>>> = Arc::new(Mutex::new(None));
    let (caller, ans) = (h.s.clone(), answered.clone());
    process::BEFORE_REFUSED_WATCHER.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            let done = Box::new(move |out| *ans.lock() = Some(out));
            caller.call_plugin("dev", Map::new(), Duration::from_secs(60), done);
        }));
    });
    approve(&h.s, "dev");
    assert!(process::BEFORE_REFUSED_WATCHER.with(|h| h.borrow().is_none()));
    assert_eq!(answered.lock().take(), Some(Err("dev stopped.".to_owned())));
    let is_failed = || matches!(h.s.process_state("dev"), Some(ProcessState::Failed(_)));
    assert!(is_failed());
    std::thread::sleep(Duration::from_millis(RESTART_DELAYS_MS[0] + 500));
    assert!(is_failed());

    let h = dev();
    process::REFUSE_READER.with(|r| r.set(true));
    approve(&h.s, "dev");
    assert!(!process::REFUSE_READER.with(std::cell::Cell::get));
    let failed = || matches!(h.s.process_state("dev"), Some(ProcessState::Failed(r)) if r.contains("no reader"));
    assert!(failed());
    std::thread::sleep(Duration::from_millis(RESTART_DELAYS_MS[0] + 1500));
    assert!(failed());
}

#[test]
fn a_fetch_that_times_out_after_sharing_restarts_is_not_counted_in_the_new_period() {
    let started = crate::telemetry::test_client::start_shared(true);
    let (h, run) = Harness::sidecar("slow", r#"{"network":"*"}"#, LOG_SH, true);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let holding = Arc::new(Mutex::new(Vec::new()));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            holding.lock().push(stream);
        }
    });
    let mut m = h.active("slow");
    m.permissions.network = Network::Hosts(vec!["127.0.0.1".into()]);
    assert!(h.fetch(run, &m, 1, port, Some(1000)).is_none());
    set_sharing(&started, false);
    set_sharing(&started, true);
    let next = ardia_telemetry::consent_now();
    let timeouts = || count_in(next.as_ref(), "plugin_net_fetch_timeouts");
    timeouts();
    assert!(h.wait_got("slow", r#""id":1"#).contains("it timed out"));
    assert_eq!(timeouts(), 0);
    assert!(h.fetch(run, &m, 2, port, Some(1000)).is_none());
    h.wait_got("slow", r#""id":2"#);
    assert_eq!(timeouts(), 1);
}

#[test]
fn page_read_grants_end_on_navigation_reload_or_tab_switch() {
    let (h, store, win, tab) = reader_setup("reads", LOG_SH, None);
    let (run, m) = (running(&h.s, "reader"), h.active("reader"));
    let read = |id: i64| h.s.read_active_page("reader", run, &m, &json!(id));

    h.s.note_gesture("reader", &win);
    h.e.navigate("https://b.example/");
    assert_eq!(err_code(read(1)).as_deref(), Some("refused"));

    h.s.note_gesture("reader", &win);
    *h.e.navigate_while_reading.lock() = Some("https://c.example/".into());
    assert!(read(2).is_none());
    let text = h.wait_got("reader", r#""id":2"#);
    assert!(text.contains("The page changed since you used the plugin."));
    assert!(!text.contains("words"));

    h.s.note_gesture("reader", &win);
    *h.e.navigate_while_reading.lock() = Some("https://c.example/#part".into());
    assert!(read(3).is_none());
    assert!(h.wait_got("reader", r#""id":3"#).contains("words"));

    *h.e.browser.lock() = Some(store.snapshot());
    let refused = |id: i64| err_code(read(id)).as_deref() == Some("refused");
    h.s.note_page_commit(&tab, "https://a.example/", 1, true);
    h.s.note_gesture("reader", &win);
    h.s.note_page_commit(&tab, "https://a.example/", 2, true);
    assert!(refused(4));

    h.s.note_gesture("reader", &win);
    h.s.note_page_commit(&tab, "https://a.example/#part", 2, false);
    assert!(!refused(5));

    h.s.note_gesture("reader", &win);
    store
        .dispatch(new_tab(win, "https://b.example/", false))
        .unwrap();
    *h.e.browser.lock() = Some(store.snapshot());
    h.s.state_changed();
    store
        .dispatch(ardia_state::Action::ActivateTab { tab })
        .unwrap();
    *h.e.browser.lock() = Some(store.snapshot());
    h.s.state_changed();
    assert!(refused(6));
}

#[test]
fn the_page_read_script_answers_through_the_engines_post() {
    let jsc =
        Path::new("/System/Library/Frameworks/JavaScriptCore.framework/Versions/A/Helpers/jsc");
    if !jsc.exists() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let head = "var document={body:{innerText:\"words\"},documentElement:{lang:\"en\"}};var window={getSelection:function(){return \"picked\";}};var answered=[];";
    let body = super::PAGE_READ_SCRIPT;
    let page = format!(
        "{head}\n(function(post){{'use strict';\n{body}\n}})(function(k,j){{answered.push([k,j]);}});\nprint(JSON.stringify(answered));\n"
    );
    let file = dir.path().join("page.js");
    fs::write(&file, page).unwrap();
    let out = std::process::Command::new(jsc).arg(&file).output().unwrap();
    let printed = String::from_utf8_lossy(&out.stdout);
    let answered: Value = serde_json::from_str(printed.trim()).unwrap_or(Value::Null);
    let first = answered.get(0).cloned().unwrap_or(Value::Null);
    assert_eq!(first[0], "result", "{printed}");
    let read: Value = serde_json::from_str(first[1].as_str().unwrap_or("null")).unwrap();
    let want = json!({"text": "words", "selection": "picked", "lang": "en"});
    assert_eq!(read, want);
}

#[test]
fn page_read_grants_follow_engine_document_and_plugin_approval() {
    let (h, _store, win, tab) = reader_setup("plugin-tests", LOG_SH, Some(1));
    let (run, m) = (running(&h.s, "reader"), h.active("reader"));
    let read = |id: i64| h.s.read_active_page("reader", run, &m, &json!(id));
    let replied = |id: i64, says: &str| {
        let tag = format!(r#""id":{id},"#);
        h.got("reader")
            .lines()
            .any(|l| l.contains(&tag) && l.contains(says))
    };

    *h.e.engine_thread.lock() = Some(std::thread::current().id());
    h.s.note_gesture("reader", &win);
    assert!(std::thread::scope(|s| s.spawn(|| read(5)).join().unwrap()).is_none());
    h.wait_got("reader", r#""id":5"#);
    assert!(replied(5, r#""text":"words""#));

    h.s.note_gesture("reader", &win);
    h.e.documents.lock().insert(tab, 2);
    let evaluated = *h.e.evaluations.lock();
    assert!(read(1).is_none());
    h.wait_got("reader", r#""id":1"#);
    assert!(replied(1, "The page changed since you used the plugin."));
    assert_eq!(*h.e.evaluations.lock(), evaluated);

    h.s.note_gesture("reader", &win);
    *h.e.commit_while_reading.lock() = Some(3);
    assert!(read(2).is_none());
    h.wait_got("reader", r#""id":2"#);
    assert!(replied(2, "The page changed since you used the plugin."));
    assert!(!replied(2, "words"));

    h.s.note_gesture("reader", &win);
    let withdrawing = h.s.clone();
    let hook: DocumentReadHook = Some(Box::new(move || {
        if let Some(l) = withdrawing.state.lock().listings.get_mut("reader") {
            l.hash = Some("withdrawn".into());
        }
    }));
    h.e.on_document_reads.lock().extend([None, hook]);
    assert!(read(7).is_none());
    h.wait_got("reader", r#""id":7"#);
    let stopped = "The plugin stopped while the page was being read.";
    assert!(replied(7, stopped));
    assert!(!replied(7, "words"));

    let (h, _store, win, _) = reader_setup("plugin-tests-off", SLEEP_SH, Some(1));
    h.s.note_gesture("reader", &win);
    assert!(h.s.turn_plugin_off("reader"));
    assert!(h.s.turn_on_approved_plugin("reader"));
    let (run, m) = (running(&h.s, "reader"), h.active("reader"));
    let after = h.s.read_active_page("reader", run, &m, &json!(4));
    assert_eq!(err_code(after).as_deref(), Some("refused"));
}

#[test]
fn navigation_and_download_subscribers_get_their_events_and_end_with_their_run() {
    let _serial = crate::telemetry::test_client::serial();
    let perms = r#"{"tabs":"read","state":{"events":["navigation","downloads","tabs"]}}"#;
    let (h, run) = Harness::sidecar("watch", perms, LOG_SH, false);
    let (store, _, tab) = one_window_store("plugin-tests");
    *h.e.browser.lock() = Some(store.snapshot());
    let sub =
        r#"{"id":1,"method":"state.subscribe","params":{"topics":["navigation","downloads"]}}"#;
    h.s.handle_line("watch", run, sub);
    let initial = h.wait_got("watch", "state.downloads");
    assert!(!initial.contains("state.navigation"));
    h.e.navigate("https://b.example/page?token=1#top");
    h.s.note_page_commit(&tab, "https://b.example/page?token=1#top", 3, true);
    let dl_url = "https://d.example/f.zip?k=1";
    h.e.set_download("d1", dl_url, "/Users/me/Downloads/f.zip");
    h.s.state_changed();
    let both = || {
        let t = h.got("watch");
        t.contains("state.navigation") && t.contains("f.zip")
    };
    wait_for(both);
    let text = h.got("watch");
    let want = [
        r#""url":"https://b.example/page""#,
        r#""sameDocument":false"#,
        r#""filename":"f.zip""#,
    ];
    has_all(&text, &want);
    assert!(!text.contains("/Users/me"));

    assert!(h.st().subscriptions.contains_key(&("watch".into(), run)));
    h.s.restart_plugin("watch");
    let next = running(&h.s, "watch");
    assert_ne!(next, run);
    assert!(h.st().subscriptions.is_empty());
    let tabs_sub = r#"{"id":2,"method":"state.subscribe","params":{"topics":["tabs"]}}"#;
    h.s.handle_line("watch", next, tabs_sub);
    h.st()
        .subscriptions
        .insert(("watch".into(), run), Subscription::default());
    h.s.flush_state();
    let keys: Vec<_> = h.st().subscriptions.keys().cloned().collect();
    assert_eq!(keys, vec![("watch".to_owned(), next)]);
}

#[test]
fn a_state_event_that_cant_be_sent_is_counted_as_dropped() {
    let _started = crate::telemetry::test_client::start(true);
    let script = format!("{LOG_SH}exec sleep 30\n");
    let perms = r#"{"tabs":"read","state":{"events":["downloads"]}}"#;
    let (h, run) = Harness::sidecar("watch", perms, &script, false);
    *h.e.browser.lock() = Some(one_window_store("plugin-tests").0.snapshot());
    let sub = r#"{"id":1,"method":"state.subscribe","params":{"topics":["downloads"]}}"#;
    h.s.handle_line("watch", run, sub);
    wait_for(|| h.got("watch").contains("state.downloads") && !h.st().flushing);
    assert_eq!(count_now("plugin_state_events_dropped"), 0);
    h.st().running_of("watch", run).unwrap().close();
    h.st().flushing = true;
    h.e.set_download("d1", "https://d.example/f.zip", "/tmp/f.zip");
    h.s.state_changed();
    h.s.flush_state();
    let state = h.s.process_state("watch");
    assert_eq!(state, Some(ProcessState::Running { run }));
    assert_eq!(count_now("plugin_state_events_dropped"), 1);
}

#[test]
fn a_navigation_burst_goes_out_in_bounded_frames_counted_by_each_commits_consent() {
    let started = crate::telemetry::test_client::start(true);
    let (store, win, _) = one_window_store("bursts");
    let open = |i| {
        let a = new_tab(win.clone(), &format!("https://t{i}.example/"), false);
        store.dispatch(a).unwrap().tab.unwrap()
    };
    let tabs: Vec<TabId> = (0..41).map(open).collect();
    let perms = r#"{"tabs":"read","fullUrls":true,"state":{"events":["navigation"]}}"#;
    let (h, run) = Harness::sidecar("watch", perms, LOG_SH, false);
    *h.e.browser.lock() = Some(store.snapshot());
    let sub = r#"{"id":1,"method":"state.subscribe","params":{"topics":["navigation"]}}"#;
    h.s.handle_line("watch", run, sub);
    wait_for(|| h.got("watch").contains(r#""id":1"#) && !h.st().flushing);
    let flush_until = |want: usize| {
        let check = || {
            h.s.flush_state();
            nav_commits(&h.got("watch")).len() >= want
        };
        wait_for(check);
    };
    let long = "p".repeat(8000);
    h.st().flushing = true;
    set_sharing(&started, false);
    for (i, tab) in tabs.iter().take(40).enumerate() {
        h.s.note_page_commit(tab, &format!("https://t{i}.example/{long}"), 2, true);
    }
    set_sharing(&started, true);
    let next = ardia_telemetry::consent_now();
    let ev = "plugin_state_events";
    count_in(next.as_ref(), ev);
    h.s.note_page_commit(&tabs[40], "https://t40.example/on", 2, true);
    flush_until(41);
    let sent = nav_frames(&h.got("watch"));
    assert!(sent.len() >= 2 && sent.iter().all(|(b, _)| *b <= 256 * 1024));
    assert_eq!(sent.iter().flat_map(|(_, u)| u).count(), 41);
    let with_on = sent
        .iter()
        .filter(|(_, u)| u.iter().any(|x| x == "https://t40.example/on"))
        .count();
    assert_eq!(count_in(next.as_ref(), ev), with_on as u64);

    h.st().flushing = true;
    set_sharing(&started, false);
    h.s.note_page_commit(&tabs[0], "https://t0.example/off-again", 3, true);
    set_sharing(&started, true);
    let later = ardia_telemetry::consent_now();
    count_in(later.as_ref(), ev);
    flush_until(42);
    assert_eq!(count_in(later.as_ref(), ev), 0);
}

#[test]
fn plugins_hear_commits_from_link_tabs_webkit_reloads_and_never_a_pending_address() {
    let _serial = crate::telemetry::test_client::serial();
    let perms = r#"{"tabs":"read","fullUrls":true,"state":{"events":["navigation"]}}"#;
    let m = sidecar_manifest("watch", perms);
    let ch = CoordinatorHarness::new("plugin-commits", "watch", &m, &[("h.sh", LOG_SH)]);
    let run = running(&ch.s, "watch");
    let got =
        ch.s.folders()
            .data_dir
            .join("PluginData/watch/home/got.txt");
    let commits = || nav_commits(&fs::read_to_string(&got).unwrap_or_default());
    let sub = r#"{"id":1,"method":"state.subscribe","params":{"topics":["navigation"]}}"#;
    ch.s.handle_line("watch", run, sub);
    wait_for(|| fs::read_to_string(&got).is_ok_and(|t| t.contains(r#""id":1"#)));
    let settle = |want: &dyn Fn(&[String]) -> bool| {
        let check = || {
            ch.pump();
            want(&commits())
        };
        wait_for(check);
    };

    let state = ch.app.store().snapshot();
    let win = state.window_order[0].clone();
    let opener = state.active_tab(win.as_str()).unwrap().id.clone();
    let e_win = ch.app.engine_window(&win).unwrap();
    let e_opener = ch.app.engine_tab(&opener).unwrap();
    let link = ch
        .mock
        .simulate_link_tab(e_win, e_opener, "background_tab")
        .unwrap();
    ch.pump();
    assert!(ch.app.state_tab(link).is_none());
    ch.mock
        .set_page(link, "https://link.example/first", false)
        .unwrap();
    ch.mock.emit(DocumentCommitted { tab: link });
    settle(&|c| c.iter().any(|u| u == "https://link.example/first"));

    let page = ch.open_tab(win, "https://committed.example/", true);
    let e_page = ch.app.engine_tab(&page).unwrap();
    settle(&|c| c.iter().any(|u| u == "https://committed.example/"));
    ch.mock
        .set_page(e_page, "https://pending.example/", true)
        .unwrap();
    ch.mock.emit(DocumentCommitted { tab: e_page });
    ch.pump();
    ch.s.flush_state();
    assert!(!commits().iter().any(|u| u == "https://pending.example/"));

    let before = commits()
        .iter()
        .filter(|u| *u == "https://webkit.example/")
        .count();
    for _ in 0..2 {
        ch.app.note_plugin_webkit_commit(&opener);
        ch.app
            .note_plugin_webkit_navigation(&opener, "https://webkit.example/");
        ch.s.flush_state();
    }
    settle(&|c| c.iter().filter(|u| *u == "https://webkit.example/").count() >= before + 2);
}

#[test]
fn net_fetch_keeps_loopback_for_isolated_instances_and_checks_redirects() {
    let (h, run) = Harness::sidecar("net", r#"{"network":"*"}"#, LOG_SH, false);
    let ok_resp = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";
    let (landing, landed) = http_server(ok_resp.into());
    let redir = format!(
        "HTTP/1.1 302 Found\r\nlocation: http://localhost:{landing}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
    let (start, started) = http_server(redir);
    let mut m = h.active("net");
    m.permissions.network = Network::Hosts(vec!["127.0.0.1".into()]);

    let f = |id, p, ms| h.fetch(run, &m, id, p, ms);
    assert_eq!(err_code(f(1, start, None)).as_deref(), Some("refused"));
    h.s.set_isolated(true);
    assert!(f(2, start, None).is_none());
    let r2 = h.wait_got("net", r#""id":2"#);
    assert!(r2.contains("it redirected to an address it may not reach"));
    assert_eq!(started.load(Ordering::SeqCst), 1);
    assert_eq!(landed.load(Ordering::SeqCst), 0);

    assert!(f(3, landing, None).is_none());
    let r3 = h.wait_got("net", r#""id":3"#);
    has_all(&r3, &[r#""status":200"#, r#""statusText":"no error""#]);
    assert_eq!(
        err_code(f(4, landing, Some(10))).as_deref(),
        Some("bad_request")
    );
}

#[test]
fn a_main_plugin_renders_through_the_quickjs_host() {
    if std::env::var_os(process::HOST_ENV).is_none() {
        return;
    }
    let h = Harness::new();
    let host = h.s.as_ref();
    let m = r#"{"manifest":2,"name":"js","title":"JS","main":"dist/index.js","contributes":{"sidebarViews":[{"id":"list","title":"List"}]}}"#;
    let js = r#"__ardiaBridge.onLine((line) => { const m = JSON.parse(line); if (m.surface === "mount") __ardiaBridge.send(JSON.stringify({ id: 2, method: "surface.render", params: { surfaceId: m.surfaceId, tree: { type: "List", children: [{ type: "ListItem", props: { title: "From JS" }, children: [] }] } } })); }); __ardiaBridge.send(JSON.stringify({ id: 1, method: "ready" }));"#;
    h.put("js", m, &[("dist/index.js", js)]);
    h.s.start();
    approve(&h.s, "js");
    let mount = sidebar_mount("js", "list#9", "list", WindowId::new("w1"));
    Host::mount_surface(host, mount);
    wait_for(|| Host::surface_tree(host, "js", "list#9").is_some());
    let tree = Host::surface_tree(host, "js", "list#9").unwrap();
    let title = &tree.nodes().next().unwrap().props["title"];
    assert_eq!(title, &json!("From JS"));
}

#[test]
fn omnibox_rows_are_cleaned_capped_checked_and_unknown_providers_answer_empty() {
    let rows = sanitized_rows(&json!({ "suggestions": [
        { "title": "  Docs\u{202e}  ", "url": "https://example.com/a", "subtitle": "Sub", "icon": "book.fill", "badge": "New" },
        { "title": "No url" },
        { "title": "Bad url", "url": "javascript:alert(1)" },
        { "title": "   ", "url": "https://example.com/b" },
        { "title": "Bad icon", "url": "https://example.com/c", "icon": "Not An Icon!" },
        "not a row"
    ] }));
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "Docs");
    assert_eq!(rows[0].url, "https://example.com/a");
    assert_eq!(rows[0].subtitle.as_deref(), Some("Sub"));
    assert_eq!(rows[0].icon.as_deref(), Some("book.fill"));
    assert_eq!(rows[1].icon, None);
    let many: Vec<Value> = (0..20)
        .map(|i| json!({"title": format!("R{i}"), "url": format!("https://example.com/{i}")}))
        .collect();
    assert_eq!(sanitized_rows(&Value::Array(many)).len(), OMNIBOX_ROWS);
    assert_eq!(sanitized_rows(&json!("nope")), Vec::new());
    let long = json!([{"title": "T".repeat(300), "url": "https://example.com"}]);
    assert_eq!(sanitized_rows(&long)[0].title.chars().count(), 120);

    let h = Harness::new();
    let host = h.s.as_ref();
    h.s.start();
    assert!(Host::omnibox_providers(host, &WindowId::new("w1")).is_empty());
    for id in ["plugin:none:docs", "docs"] {
        let mut rx = Host::query_omnibox_provider(host, id, "q");
        assert_eq!(rx.try_recv().unwrap(), Some(Vec::new()));
    }
}

#[test]
fn omnibox_providers_query_time_out_and_cancel_through_the_quickjs_host() {
    if std::env::var_os(process::HOST_ENV).is_none() {
        return;
    }
    let h = Harness::new();
    let host = h.s.as_ref();
    h.put("finder", OMNIBOX_PLUGIN, &[("dist/index.js", OMNIBOX_MAIN)]);
    h.s.start();
    approve(&h.s, "finder");
    let seen = || {
        let p = h.s.folders().data_folder("finder");
        p.and_then(|d| fs::read_to_string(d.join("storage.json")).ok())
            .unwrap_or_default()
    };
    let prov = |id: &str, title: &str, kw: Option<&str>, global| {
        ardia_state::omnibox::providers::PluginProvider {
            id: id.into(),
            title: title.into(),
            keyword: kw.map(str::to_owned),
            global,
        }
    };
    let want = vec![
        prov("plugin:finder:docs", "Docs", Some("d"), false),
        prov("plugin:finder:all", "All", None, true),
    ];
    assert_eq!(Host::omnibox_providers(host, &WindowId::new("w1")), want);
    assert!(Host::omnibox_providers(host, &WindowId::new("private")).is_empty());

    let query = |id, q| Host::query_omnibox_provider(host, id, q);
    let long = "x".repeat(900);
    let got = recv(query("plugin:finder:docs", &long));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].title, "Hit xxxxx");
    assert_eq!(got[0].url, "https://example.com/?q=1");
    wait_for(|| seen().contains("docs|500|host|true"));

    let started = Instant::now();
    assert!(recv(query("plugin:finder:all", "slow")).is_empty());
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(1400) && waited < Duration::from_secs(4));
    wait_for(|| seen().matches("cancel:").count() == 1);

    let rows = query("plugin:finder:all", "slow again");
    wait_for(|| !h.st().calls.is_empty());
    let dropped = Instant::now();
    drop(rows);
    wait_for(|| h.st().calls.is_empty());
    assert!(dropped.elapsed() < Duration::from_millis(1000));
    wait_for(|| seen().matches("cancel:").count() == 2);
}

#[test]
fn official_install_lifecycle_decline_cancel_approve_and_remove() {
    let archive = good_archive("kit");
    let (h, expected_sha) = Harness::official(&archive);
    let host = h.s.as_ref();
    let store = h.s.official_store();
    let state = || h.s.official_plugins()[0].state;

    for cancel in [false, true] {
        let rx = h.s.install_official("kit");
        let req = asked(&h.s);
        if cancel {
            h.s.cancel_official_install("kit");
        } else {
            assert!(answer(&h.s, req.id, false));
        }
        assert_eq!(recv(rx), Err("Cancelled.".into()));
        assert!(Host::consent(host).is_none() && h.st().candidates.is_empty());
        assert_eq!(state(), OffState::Available);
        assert_eq!(store.active_sha("kit"), None);
    }
    h.s.cancel_official_install("kit");

    let shown = h.s.official_plugins();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].state, OffState::Available);
    assert_eq!(shown[0].title, "Kit");
    assert_eq!(shown[0].blurb, "Tools.");
    assert_eq!(shown[0].icon, "shippingbox");
    assert_eq!(shown[0].version.as_deref(), Some("1.0.0"));

    let (rx, joined) = (h.s.install_official("kit"), h.s.install_official("kit"));
    let req = asked(&h.s);
    assert!(!req.changed);
    let prog = h.s.official_install_progress("kit");
    assert_eq!(prog, Some(OfficialInstallPhase::Asking));
    assert_eq!(req.name, "kit");
    assert_eq!(req.owner, ConsentOwner::Settings);
    assert_eq!(req.verb, ConsentVerb::Install);
    assert_eq!(h.s.official_plugins()[0].blurb, "A kit.");
    assert_eq!(state(), OffState::Available);
    assert!(answer(&h.s, req.id, true));
    assert_eq!(recv(rx), Ok(()));
    assert_eq!(recv(joined), Ok(()));
    assert_eq!(h.s.official_install_progress("kit"), None);
    assert_eq!(state(), OffState::Installed);
    assert!(Host::consent(host).is_none());
    assert_eq!(store.active_sha("kit"), Some(expected_sha.clone()));
    let rec = h.kit_record();
    assert_eq!(rec.approved, Some(req.hash));
    assert!(rec.enabled);
    assert_eq!(recv(h.s.install_official("kit")), Ok(()));
    assert!(Host::consent(host).is_none());

    let folder = store.plugin_folder("kit");
    assert!(official::is_sealed(&folder.join(&expected_sha)));
    let id = h.s.removal_identity("kit").unwrap();
    assert!(id.official);
    let rem = h.s.remove_confirmed("kit", &id);
    assert!(rem.removed && rem.reason.is_none());
    assert!(fs::symlink_metadata(&folder).is_err());
    assert_eq!(state(), OffState::Available);
}

#[test]
fn official_theme_and_sidecar_refuse_tampered_sealed_files() {
    let _started = crate::telemetry::test_client::start_shared(true);
    let extra = r#","contributes":{"themes":[{"id":"t","title":"T","file":"themes/t.json"}]}"#;
    let text = manifest("kit", "1.0.0", extra);
    let dir = |path| Entry {
        path,
        body: b"",
        mode: 0o755,
        kind: b'5',
    };
    let t_file = file("kit/themes/t.json", br##"{"dark":{"accent":"#010203"}}"##);
    let entries = [
        dir("kit/"),
        file("kit/plugin.json", text.as_bytes()),
        dir("kit/themes/"),
        t_file,
    ];
    let (h, digest) = Harness::official(&gz(&tar(&entries)));
    h.install_kit();
    wait_for(|| h.s.theme_mark("kit", "t").is_some());
    assert!(h.s.theme_text("kit", "t").unwrap().1.contains("#010203"));
    let copy = h.s.official_store().copy_path("kit", &digest);
    let bad_theme = br##"{"dark":{"accent":"#FFFFFF"}}"##;
    tamper_sealed_file(&copy, "themes/t.json", bad_theme);
    let consent = ardia_telemetry::consent_now();
    let _ = ardia_telemetry::counts::take(consent.as_ref());
    let want = "kit/themes/t.json doesn't match the download this Ardia trusts";
    assert_eq!(h.s.theme_text("kit", "t"), Err(want.to_owned()));
    let mismatched = count_in(consent.as_ref(), "plugin_theme_files_mismatched");
    assert_eq!(mismatched, 1);

    let text = manifest("kit", "1.0.0", r#","sidecar":{"run":["bin/tool"]}"#);
    let bin = Entry {
        path: "kit/bin/tool",
        body: b"#!/bin/sh\necho hi\n",
        mode: 0o755,
        kind: b'0',
    };
    let (h, _) = Harness::official(&gz(&tar(&[file("kit/plugin.json", text.as_bytes()), bin])));
    h.install_kit();
    let l = h.st().listings["kit"].clone();
    let m = h.active("kit");
    let hash = l.hash.clone().unwrap();
    let copy = fs::canonicalize(&l.folder).unwrap();
    let launch = h.s.launch_spec(&l, &m, &hash).unwrap();
    let tool = copy.join("bin/tool").to_string_lossy().into_owned();
    assert_eq!(launch.launched, tool);
    assert_eq!(launch.sandbox.program, tool);
    assert_eq!(launch.sandbox.plugin, copy.to_string_lossy());
    assert_eq!(launch.cwd, copy);
    tamper_sealed_file(&copy, "bin/tool", b"#!/bin/sh\necho no\n");
    assert!(h.s.launch_spec(&l, &m, &hash).is_err());
}

#[test]
fn bad_downloads_count_causes_and_pending_questions_fail_cleanly() {
    let _started = crate::telemetry::test_client::start_shared(true);
    let archive = good_archive("kit");
    let (h, _) = Harness::official(&archive);
    let tarball = h.data().join("source/kit.tar.gz");

    fs::write(&tarball, good_archive("kit2")).unwrap();
    let _ = take_counts();
    let mismatch =
        "The download didn't match the copy this version of Ardia trusts, so it wasn't installed.";
    assert_eq!(recv(h.s.install_official("kit")), Err(mismatch.into()));
    let counts = take_counts();
    assert_eq!(counts.get("official_verify_failures"), Some(&json!(1)));
    assert_eq!(counts.get("official_fetch_cause_mismatch"), Some(&json!(1)));
    let n = counts
        .keys()
        .filter(|k| k.starts_with("official_fetch_cause_"))
        .count();
    assert_eq!(n, 1);

    fs::remove_file(&tarball).unwrap();
    let net_err = "Couldn't download it. Check your internet connection, then try again.";
    assert_eq!(recv(h.s.install_official("kit")), Err(net_err.into()));
    let not_off = "Not an official plugin.";
    assert_eq!(recv(h.s.install_official("nope")), Err(not_off.into()));

    fs::write(&tarball, &archive).unwrap();
    h.put("other", &min_manifest("other", "Other"), &[]);
    h.s.rescan();
    assert!(h.s.request_consent("other", ConsentOwner::Window));
    let busy = "Ardia is already asking about a plugin. Answer that first, then try again.";
    assert_eq!(recv(h.s.install_official("kit")), Err(busy.into()));
    assert!(h.st().installs.is_empty());
}

#[test]
fn cosmetic_incompatible_and_corrupt_updates() {
    let _started = crate::telemetry::test_client::start_shared(true);

    let (u, next_sha) = Harness::update("1.1.0", "");
    u.s.start();
    let auto_done = || {
        u.s.settings_detail("kit")
            .is_some_and(|d| d.auto_update.is_some())
    };
    wait_for(auto_done);
    assert!(u.kit_switched(&next_sha));
    let upd = u.kit_record().updated.unwrap();
    assert_eq!(upd.from.as_deref(), Some("1.0.0"));
    assert_eq!(upd.to.as_deref(), Some("1.1.0"));
    let d = u.s.settings_detail("kit").unwrap();
    let title = d.auto_update.map(|(t, _)| t);
    assert_eq!(title.as_deref(), Some("Updated by itself to 1.1.0"));
    assert!(d.active && u.s.official_plugins()[0].update.is_none());

    let (u, next_sha) = Harness::update("1.1.0", r#","requires":"999.0.0""#);
    u.s.start();
    let blocked = || u.kit_switched(&next_sha) || u.st().update_retries.fetch.contains_key("kit");
    wait_for(blocked);
    assert!(!u.kit_switched(&next_sha) && u.st().candidates.is_empty());

    let (u, _) = Harness::update_raw(b"not a gzip file at all");
    let _ = take_counts();
    u.s.start();
    wait_for(|| u.st().update_retries.fetch.contains_key("kit"));
    let counts = take_counts();
    assert_eq!(counts.get("official_verify_failures"), Some(&json!(1)));
    assert_eq!(counts.get("official_fetch_cause_unpack"), Some(&json!(1)));
}

#[test]
fn permission_expanding_updates_review_and_recover_from_failures() {
    let (u, next_sha) = Harness::update("1.1.0", STORAGE_EXTRA);
    let (old_sha, approved) = (u.s.official_store().active_sha("kit"), u.kit_approved());
    let (rx, req) = u.start_review();
    let saved = with_save_blocker(u.data(), || answer(&u.s, req.id, true));
    drop(rx);
    assert!(!saved && !u.kit_switched(&next_sha) && u.kit_active());
    assert_eq!(u.s.official_store().active_sha("kit"), old_sha);
    assert_eq!(u.kit_approved(), approved);

    for discard_copy in [false, true] {
        let (u, next_sha) = Harness::update("1.1.0", STORAGE_EXTRA);
        let (rx, req) = u.start_review();
        let store = u.s.official_store();
        let ok = if discard_copy {
            let copy = store.copy_path("kit", &next_sha);
            official::discard(&copy);
            assert!(!copy.exists());
            answer(&u.s, req.id, true)
        } else {
            let folder = store.plugin_folder("kit");
            chmod(&folder, 0o555);
            let ok = answer(&u.s, req.id, true);
            chmod(&folder, 0o755);
            ok
        };
        drop(rx);
        assert!(!ok && !u.kit_switched(&next_sha));
        assert_eq!(u.st().candidates.contains_key("kit"), !discard_copy);
        let has_prom = u.st().update_retries.promote.contains_key("kit");
        assert_eq!(has_prom, !discard_copy);
        u.st().update_retries.promote.clear();
        u.s.reconcile_official();
        wait_for(|| u.kit_switched(&next_sha));
    }

    let (u, next_sha) = Harness::update("1.1.0", STORAGE_EXTRA);
    let (rx, req) = u.start_review();
    assert_eq!(u.s.official_plugins()[0].update.as_deref(), Some("1.1.0"));
    assert_eq!(req.verb, ConsentVerb::Update);
    assert!(!u.kit_switched(&next_sha) && answer(&u.s, req.id, true));
    drop(rx);
    wait_kit_switch(&u.s, &next_sha);
    assert!(u.s.official_plugins()[0].update.is_none() && u.kit_record().updated.is_none());
}

#[test]
fn bundled_approvals_migrate_matching_or_older_trusted_copies() {
    let _started = crate::telemetry::test_client::start_shared(true);
    let migrations = || count_now("official_migrations_kept");

    let (u, next_sha) = Harness::update("1.1.0", STORAGE_EXTRA);
    let bundled = u.approve_bundled(&manifest("kit", "1.1.0", STORAGE_EXTRA));
    migrations();
    u.s.start();
    wait_kit_switch(&u.s, &next_sha);
    assert!(Host::consent(u.s.as_ref()).is_none() && u.kit_active());
    let rec = u.kit_record();
    let expected = kit_hash(&next_sha, "1.1.0", STORAGE_EXTRA);
    assert_eq!(rec.approved, Some(expected));
    assert_eq!(rec.previous, Some(bundled));
    assert_eq!(migrations(), 1);

    let (u, _) = Harness::update("1.0.0", "");
    u.approve_bundled(&manifest("kit", "1.0.0", ""));
    migrations();
    u.s.start();
    wait_for(|| u.kit_active());
    assert_eq!(migrations(), 1);
    let other = u.approve_bundled(&manifest("kit", "0.9.0", ""));
    u.s.stop_all();
    let again = PluginService::new(u.s.folders().clone(), Arc::new(FakeEnv::default()));
    migrations();
    again.start();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!again.settings_detail("kit").unwrap().active);
    let got = read_records(&again.folders().data_dir)["kit"]
        .approved
        .clone();
    assert_eq!(got, Some(other));
    assert_eq!(migrations(), 0);
    again.stop_all();

    let (u, next_sha) = Harness::update("1.1.0", "");
    u.approve_bundled(&manifest("kit", "1.0.0", ""));
    u.s.start();
    wait_kit_switch(&u.s, &next_sha);
    assert_eq!(u.kit_approved(), Some(kit_hash(&next_sha, "1.1.0", "")));
    assert!(u.kit_active());
}

#[test]
fn already_activated_updates_sync_hold_or_retry_with_fresh_evidence() {
    let (u, next_sha) = Harness::activated("");
    let old = u.kit_approved().unwrap();
    u.s.start();
    wait_for(|| u.kit_active());
    let rec = u.kit_record();
    assert_eq!(rec.approved, Some(kit_hash(&next_sha, "1.1.0", "")));
    assert_eq!(rec.previous, Some(old));
    let to = rec.updated.as_ref().and_then(|u| u.to.as_deref());
    assert_eq!(to, Some("1.1.0"));

    let (u, next_sha) = Harness::activated(STORAGE_EXTRA);
    let old = u.kit_approved().unwrap();
    u.s.start();
    let held = official::folder_id(&next_sha);
    let has_held = || {
        u.st()
            .candidates
            .get("kit")
            .is_some_and(|c| c.folder_id == held)
    };
    wait_for(|| u.kit_active() && has_held());
    assert!(!u.kit_switched(&next_sha) && u.kit_approved() == Some(old));

    let (u, next_sha) = Harness::activated("");
    let blocker = records::records_path(u.data()).with_extension("json.saving");
    fs::create_dir_all(&blocker).unwrap();
    u.s.start();
    let unsaved = || {
        u.st()
            .update_retries
            .unsaved
            .get("kit")
            .is_some_and(|(_, n)| *n >= 1)
    };
    wait_for(unsaved);
    let old = u.kit_approved();
    u.st().records.get_mut("kit").unwrap().enabled = false;
    fs::remove_dir_all(&blocker).unwrap();
    u.s.reconcile_official();
    assert_eq!(u.kit_approved(), old);
    u.st().records.get_mut("kit").unwrap().enabled = true;
    u.s.reconcile_official();
    let want = kit_hash(&next_sha, "1.1.0", "");
    wait_for(|| u.kit_approved().as_deref() == Some(want.as_str()));
    assert!(!u.st().update_retries.unsaved.contains_key("kit"));
}

#[test]
fn approval_evidence_save_budget_and_reconcile_queueing() {
    use super::official_updates::{Basis, RECONCILE_CHECKPOINT, Source};

    let (u, _) = Harness::activated(STORAGE_EXTRA);
    let old = u.kit_approved().unwrap();
    let listing = u.kit_listing();
    assert!(listing.hash.is_some() && listing.hash.as_deref() != Some(old.as_str()));
    u.st().records = read_records(u.data());
    u.st().listings.insert("kit".into(), listing.clone());
    let try_ok = |item: &Listing, b: &Basis| u.s.approve_update("kit", item, auto_update(), b);
    let reject = |item: &Listing, base: &str, src: Source| {
        assert!(!try_ok(item, &Basis::of(base, src, item).unwrap()));
        assert_eq!(u.kit_approved(), Some(old.clone()));
    };

    reject(&listing, "an-approval-replaced-meanwhile", Source::Listing);
    let mut rescanned = listing.clone();
    rescanned.hash = Some("a-copy-seen-before-a-rescan".into());
    reject(&rescanned, &old, Source::Listing);

    let basis = Basis::of(&old, Source::Listing, &listing).unwrap();
    u.st().records.get_mut("kit").unwrap().enabled = false;
    assert!(!try_ok(&listing, &basis) && u.kit_approved().as_deref() == Some(old.as_str()));
    u.st().records.get_mut("kit").unwrap().enabled = true;
    reject(&listing, &old, Source::Candidate);

    let mut cand = listing.clone();
    cand.folder_id = "a-candidate-copy".into();
    u.st().candidates.insert("kit".into(), cand.clone());
    let decided = Basis::of(&old, Source::Candidate, &cand)
        .unwrap()
        .with_listed(Some(&listing));
    let swapped = Some("a-baseline-replaced-meanwhile".into());
    u.st().listings.get_mut("kit").unwrap().hash = swapped;
    assert!(!try_ok(&cand, &decided) && u.kit_approved().as_deref() == Some(old.as_str()));
    u.st().listings.get_mut("kit").unwrap().hash = listing.hash.clone();
    u.st().candidates.remove("kit");

    u.st().stopped = true;
    assert!(!try_ok(&listing, &basis));
    u.st().stopped = false;
    assert!(try_ok(&listing, &basis));
    assert_eq!(u.kit_approved(), listing.hash);

    let (u, _) = Harness::update("1.1.0", "");
    let asked = Arc::new(AtomicUsize::new(0));
    let weak = Arc::downgrade(&u.s);
    RECONCILE_CHECKPOINT.with(|cp| {
        *cp.borrow_mut() = Some(Box::new(move || {
            if asked.fetch_add(1, Ordering::SeqCst) == 0
                && let Some(s) = weak.upgrade()
            {
                s.reconcile_official();
            }
        }));
    });
    let before = u.st().update_retries.passes;
    u.s.reconcile_official();
    RECONCILE_CHECKPOINT.with(|cp| cp.borrow_mut().take());
    let r = u.st().update_retries.clone();
    assert_eq!(r.passes - before, 2);
    assert!(!r.reconciling && !r.reconcile_again);

    u.st().records = read_records(u.data());
    let listing = u.kit_listing();
    let approved = u.kit_approved().unwrap();
    with_save_blocker(u.data(), || {
        for (tag, tries, cap) in [("first-decision", 6, 4), ("second-decision", 1, 1)] {
            let mut item = listing.clone();
            item.hash = Some(tag.into());
            u.st().listings.insert("kit".into(), item.clone());
            let b = Basis::of(&approved, Source::Listing, &item).unwrap();
            for _ in 0..tries {
                assert!(!u.s.approve_update("kit", &item, auto_update(), &b));
            }
            assert_eq!(u.st().update_retries.unsaved["kit"].1, cap);
        }
    });
}

#[test]
fn program_linking_lifecycle_conflicts_and_refusals() {
    let _started = crate::telemetry::test_client::start_shared(true);

    let h = Harness::linked("tools", TOOLS, "bin/tool", true);
    let host = h.s.as_ref();
    let bin = h.data().join("bin/tool");
    assert!(Host::plugin_programs(host).is_empty());
    approve(&h.s, "tools");
    let shown = settled_programs(&h.s);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].plugin, "tools");
    assert_eq!(shown[0].title, "Tools");
    assert_eq!(shown[0].programs, vec!["tool".to_owned()]);
    let status = ProgramsStatus::Linked {
        linked: vec!["tool".into()],
        refused: Vec::new(),
        bin_dir: h.data().join("bin").display().to_string(),
    };
    assert_eq!(shown[0].status, status);
    assert_eq!(shown[0].line(), "On your PATH: tool");
    assert!(!shown[0].can_relink());
    let linked = ardia_ui::host::LinkedProgram {
        program: "tool".into(),
        version: Some("1.0.0".into()),
    };
    assert_eq!(h.s.linked_programs("tools"), vec![linked]);
    assert!(h.s.linked_programs("nope").is_empty() && programs::link_target(&bin).is_some());
    let no_prog = Err("This plugin has no programs.".into());
    assert_eq!(Host::relink_programs(host, "nope"), no_prog);
    assert_eq!(Host::relink_programs(host, "tools"), Ok(()));
    settled_programs(&h.s);
    assert!(h.s.turn_plugin_off("tools"));
    assert!(Host::plugin_programs(host).is_empty() && h.s.linked_programs("tools").is_empty());
    wait_for(|| programs::link_target(&bin).is_none());
    assert!(h.s.remove_plugin_programs("tools"));

    let h = Harness::linked("tools", TOOLS, "bin/tool", true);
    let bin = h.data().join("bin/tool");
    write_at(h.data(), "bin/tool", "mine");
    let _ = take_counts();
    approve(&h.s, "tools");
    let shown = settled_programs(&h.s);
    assert_eq!(count_now("program_link_cause_taken"), 1);
    let path = bin.display();
    let want = format!("tool: {path} is someone else's; remove it to use this one");
    assert_eq!(shown[0].line(), want);
    assert!(h.s.linked_programs("tools").is_empty() && shown[0].can_relink());
    fs::remove_file(&bin).unwrap();
    assert_eq!(Host::relink_programs(h.s.as_ref(), "tools"), Ok(()));
    assert_eq!(settled_programs(&h.s)[0].line(), "On your PATH: tool");

    let fake = r#"{"manifest":2,"name":"fake","title":"Fake","contributes":{"programs":[{"name":"ardia","path":"bin/ardia"}]}}"#;
    let no_path = "Not on your PATH: this copy of Ardia doesn't put programs on PATH";
    let reserved = "Not on your PATH: ardia belongs to Ardia's official cli plugin";
    let refusals = [
        ("tools", TOOLS, "bin/tool", false, no_path),
        ("fake", fake, "bin/ardia", true, reserved),
    ];
    for (name, m, bin, places, line) in refusals {
        let h = Harness::linked(name, m, bin, places);
        approve(&h.s, name);
        let shown = settled_programs(&h.s);
        assert_eq!(shown[0].line(), line);
        assert!(!h.data().join(bin).exists());
        if !places {
            assert!(shown[0].can_relink() && !h.data().join("Programs").exists());
        }
    }
}

#[cfg(unix)]
mod program_files_pinning {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::plugins::programs::Places;

    fn linked_service(root: &Path, places: bool) -> (Arc<PluginService>, PathBuf) {
        let data = std::fs::canonicalize(root).unwrap();
        write_plugin(
            &data,
            "tools",
            TOOLS,
            &[("bin/tool", "#!/bin/sh\necho tool\n")],
        );
        let tool = data.join("config/plugins/tools/bin/tool");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut cli = pin_entry("cli", b"x");
        cli.reserved_programs = vec!["ardia".into()];
        let folders = PluginFolders {
            data_dir: data.clone(),
            config_dir: data.join("config"),
            pin: vec![cli],
        };
        let service = PluginService::new(folders, Arc::new(FakeEnv::default()));
        if places {
            let mut found = Places::new(data.join("Programs"), data.join("bin"));
            found.shadowable = Vec::new();
            found.confined = Some(data.clone());
            service.set_program_places(Ok(found));
        }
        service.start();
        (service, data)
    }

    fn settled(service: &PluginService) -> Vec<ardia_ui::plugins::model::PluginPrograms> {
        settled_programs(service)
    }

    fn listed_files(service: &PluginService, name: &str) -> Option<String> {
        service
            .state
            .lock()
            .listings
            .get(name)
            .and_then(|l| l.files.clone())
    }

    fn saved_files(data: &Path, name: &str) -> Option<String> {
        read_records(data).get(name).and_then(|r| r.files.clone())
    }

    fn active(service: &PluginService, name: &str) -> bool {
        service.state.lock().active(name).is_some()
    }

    fn edit_tool(data: &Path, text: &str) {
        std::fs::write(data.join("config/plugins/tools/bin/tool"), text).unwrap();
    }

    fn reviewed(service: &PluginService) -> ardia_ui::host::PluginReview {
        service.settings_detail("tools").unwrap().review
    }

    #[test]
    fn turning_one_on_approves_its_files_as_the_scan_read_them_and_pins_them_on_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        let files =
            listed_files(&service, "tools").expect("a plugin with programs has its files read");
        assert!(crate::plugins::payload::is_digest(&files));
        assert_eq!(
            crate::plugins::payload::path_digest(&data.join("config/plugins/tools")).unwrap(),
            files
        );
        assert!(service.request_consent("tools", ConsentOwner::Settings));
        let request = PluginHost::consent(service.as_ref()).unwrap();
        assert_eq!(request.files.as_deref(), Some(files.as_str()));
        assert!(
            request
                .lines
                .iter()
                .any(|l| l.text == crate::plugins::consent::FILES_PINNED_LINE)
        );
        assert!(service.answer_consent(ConsentOwner::Settings, request.id, true));
        assert_eq!(saved_files(&data, "tools").as_deref(), Some(files.as_str()));
        settled(&service);
        let current = programs::link_target(&data.join("Programs/tools/current")).unwrap();
        assert_eq!(
            current,
            format!("1.0.0-{files}"),
            "the store copy is named by the whole digest"
        );
    }

    #[test]
    fn an_unchanged_plugin_relaunches_without_a_prompt_and_links_with_its_approved_files() {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        approve(&service, "tools");
        settled(&service);
        let first = programs::link_target(&data.join("Programs/tools/current")).unwrap();
        service.stop_all();
        drop(service);
        let (again, _) = linked_service(dir.path(), true);
        assert!(active(&again, "tools"));
        assert!(PluginHost::consent(again.as_ref()).is_none());
        let shown = settled(&again);
        assert_eq!(shown[0].line(), "On your PATH: tool");
        assert_eq!(
            programs::link_target(&data.join("Programs/tools/current")).unwrap(),
            first,
            "the copy approved before is reused"
        );
    }

    #[test]
    fn a_plugin_approved_before_its_files_were_pinned_asks_once_before_its_commands_go_back_on_path()
     {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        approve(&service, "tools");
        settled(&service);
        let mut records = read_records(&data);
        records.get_mut("tools").unwrap().files = None;
        crate::plugins::records::write_records(&data, &records).unwrap();
        service.stop_all();
        drop(service);
        let (again, _) = linked_service(dir.path(), true);
        assert!(!active(&again, "tools"));
        assert!(again.settings_detail("tools").unwrap().needs_review);
        assert_eq!(
            reviewed(&again),
            ardia_ui::host::PluginReview::FilesNeverApproved
        );
        wait_for(|| programs::link_target(&data.join("bin/tool")).is_none());
        approve(&again, "tools");
        assert!(active(&again, "tools"));
        assert_eq!(settled(&again)[0].line(), "On your PATH: tool");
        assert_eq!(saved_files(&data, "tools"), listed_files(&again, "tools"));
    }

    #[test]
    fn an_edited_program_file_stops_the_plugin_and_takes_its_commands_off_path_until_approved_again()
     {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        approve(&service, "tools");
        settled(&service);
        let approved = saved_files(&data, "tools").unwrap();
        assert!(programs::link_target(&data.join("bin/tool")).is_some());
        edit_tool(&data, "#!/bin/sh\necho changed\n");
        service.rescan();
        assert!(!active(&service, "tools"));
        assert!(PluginHost::plugin_programs(service.as_ref()).is_empty());
        wait_for(|| programs::link_target(&data.join("bin/tool")).is_none());
        let detail = service.settings_detail("tools").unwrap();
        assert!(detail.needs_review && !detail.active);
        assert_eq!(detail.review, ardia_ui::host::PluginReview::FilesChanged);
        assert_eq!(
            ardia_ui::settings::extras::status_of(&detail, false),
            "Its files changed. Review it to turn it back on."
        );
        assert_eq!(
            saved_files(&data, "tools").as_deref(),
            Some(approved.as_str())
        );
        approve(&service, "tools");
        let renewed = saved_files(&data, "tools").unwrap();
        assert_ne!(renewed, approved);
        assert_eq!(settled(&service)[0].line(), "On your PATH: tool");
        let via_path = std::fs::read_to_string(data.join("bin/tool")).unwrap();
        assert!(
            via_path.contains("changed"),
            "PATH runs the files approved now"
        );
    }

    #[test]
    fn a_sheet_cant_approve_files_other_than_the_ones_it_was_opened_for() {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        assert!(service.request_consent("tools", ConsentOwner::Settings));
        let request = PluginHost::consent(service.as_ref()).unwrap();
        assert!(!request.changed);
        edit_tool(&data, "#!/bin/sh\necho swapped\n");
        service.rescan();
        assert!(PluginHost::consent(service.as_ref()).unwrap().changed);
        assert!(!service.answer_consent(ConsentOwner::Settings, request.id, true));
        assert!(!active(&service, "tools"));
        assert_eq!(saved_files(&data, "tools"), None);
    }

    #[test]
    fn a_plugin_with_programs_whose_files_cant_be_read_cant_be_turned_on_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        write_plugin(
            &data,
            "tools",
            TOOLS,
            &[("bin/tool", "#!/bin/sh\necho tool\n")],
        );
        std::os::unix::fs::symlink("/etc/hosts", data.join("config/plugins/tools/hosts")).unwrap();
        let (service, _) = linked_service_without_writing(&data);
        let detail = service.settings_detail("tools").unwrap();
        assert!(!detail.loads);
        assert_eq!(
            detail.problems,
            vec!["Its files can't be approved: hosts is a link; a plugin's programs may not contain links".to_owned()]
        );
        assert!(!service.request_consent("tools", ConsentOwner::Settings));
    }

    #[test]
    fn only_a_plugin_you_installed_that_puts_programs_on_path_pins_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let data = std::fs::canonicalize(dir.path()).unwrap();
        write_plugin(
            &data,
            "pages",
            r#"{"manifest":2,"name":"pages","title":"Pages"}"#,
            &[("index.html", "<p>hi</p>")],
        );
        let (service, _) = linked_service_without_writing(&data);
        assert_eq!(listed_files(&service, "pages"), None);
        assert!(service.request_consent("pages", ConsentOwner::Settings));
        let request = PluginHost::consent(service.as_ref()).unwrap();
        assert_eq!(request.files, None);
        assert!(
            !request
                .lines
                .iter()
                .any(|l| l.text == crate::plugins::consent::FILES_PINNED_LINE)
        );
        assert!(service.answer_consent(ConsentOwner::Settings, request.id, true));
        assert_eq!(saved_files(&data, "pages"), None);
        std::fs::write(
            data.join("config/plugins/pages/index.html"),
            "<p>edited</p>",
        )
        .unwrap();
        service.rescan();
        assert!(
            active(&service, "pages"),
            "a page-only plugin isn't pinned by its files"
        );
    }

    #[test]
    fn browsing_a_plugin_in_finder_leaves_it_on() {
        let dir = tempfile::tempdir().unwrap();
        let (service, data) = linked_service(dir.path(), true);
        approve(&service, "tools");
        settled(&service);
        std::fs::write(data.join("config/plugins/tools/.DS_Store"), b"finder").unwrap();
        std::fs::write(data.join("config/plugins/tools/bin/.DS_Store"), b"finder").unwrap();
        service.rescan();
        assert!(active(&service, "tools"));
        let current = programs::link_target(&data.join("Programs/tools/current")).unwrap();
        assert!(
            !data
                .join("Programs/tools")
                .join(current)
                .join(".DS_Store")
                .exists()
        );
    }

    fn linked_service_without_writing(data: &Path) -> (Arc<PluginService>, PathBuf) {
        let service = PluginService::new(
            PluginFolders {
                data_dir: data.to_path_buf(),
                config_dir: data.join("config"),
                pin: Vec::new(),
            },
            Arc::new(FakeEnv::default()),
        );
        let mut found = Places::new(data.join("Programs"), data.join("bin"));
        found.shadowable = Vec::new();
        found.confined = Some(data.to_path_buf());
        service.set_program_places(Ok(found));
        service.start();
        (service, data.to_path_buf())
    }
}

#[test]
fn install_phases_read_as_the_old_card() {
    use OfficialInstallPhase::{Asking, Downloading, Installing};
    let dl = |received, total| Downloading { received, total };
    let cases = [
        (dl(0, 0), Some("Downloading\u{2026}")),
        (dl(512, 2048), Some("Downloading\u{2026} 25%")),
        (dl(9, 4), Some("Downloading\u{2026} 100%")),
        (Asking, None),
        (Installing, Some("Installing\u{2026}")),
    ];
    for (phase, expected) in cases {
        assert_eq!(phase.status().as_deref(), expected);
    }
}

#[test]
fn scratch_instances_never_touch_the_home_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let (data, home) = (root.join("data"), root.join("home"));
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&home).unwrap();
    let home_bin = format!("cliBinDir={}", home.join(".local/bin").display());
    let err = |opt| programs::places_for(&data, true, Some(&home), opt).err();
    let out_err = err(Some(&home_bin));
    assert_eq!(out_err.as_deref(), Some(programs::SCRATCH_OUTSIDE));
    assert_eq!(err(None).as_deref(), Some(programs::SCRATCH_NEEDS_BIN));
    let inside = format!("cliBinDir={}", data.join("bin").display());
    let mut places = programs::places_for(&data, true, Some(&home), Some(&inside)).unwrap();
    places.shadowable = Vec::new();
    let m = r#"{"manifest":2,"name":"tools","title":"Tools","contributes":{"programs":[{"name":"tool","path":"bin/tool"}]}}"#;
    write_plugin(&data, "tools", m, &[("bin/tool", "#!/bin/sh\n")]);
    chmod(&data.join("config/plugins/tools/bin/tool"), 0o755);
    let s = new_service(data.clone(), Vec::new(), Arc::new(FakeEnv::default()));
    s.set_program_places(Ok(places));
    s.start();
    assert!(s.request_consent("tools", ConsentOwner::Settings));
    let req = Host::consent(s.as_ref()).unwrap();
    let bin_dir = data.join("bin");
    let bin_line = format!(
        "Puts its programs in {}. Your shell's login file isn't changed",
        bin_dir.display()
    );
    assert!(!req.lines.iter().any(|l| l.text == LOGIN_PATH_LINE));
    assert!(req.lines.iter().any(|l| l.text == bin_line));
    assert!(answer(&s, req.id, true));
    wait_for(|| programs::link_target(&data.join("bin/tool")).is_some());
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);

    let bare = new_service(data, Vec::new(), Arc::new(FakeEnv::default()));
    bare.start();
    assert!(bare.request_consent("tools", ConsentOwner::Settings));
    let no_path =
        "Its programs don't go on PATH here: this copy of Ardia doesn't put programs on PATH";
    let lines = Host::consent(bare.as_ref()).unwrap().lines;
    assert!(lines.iter().any(|l| l.text == no_path));
}

#[test]
fn settings_rows_validate_save_reach_plugin_and_toggle_without_reasking() {
    use SettingValue::{Bool, Number, Text};
    let h = Harness::new();
    let host = h.s.as_ref();
    let files = [("h.sh", LOG_SH), ("index.html", "<p>hi</p>")];
    h.put("knobs", KNOBS, &files);
    h.s.start();
    assert!(Host::setting_rows(host, "knobs").is_empty());
    assert!(!Host::turn_on_approved(host, "knobs"));
    approve(&h.s, "knobs");
    assert!(!Host::turn_on_approved(host, "knobs"));
    let rows = Host::setting_rows(host, "knobs");
    let keys: Vec<_> = rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys, vec!["loud", "side", "count", "name", "token"]);
    assert_eq!(rows[2].value, Number(3.0));
    assert!(matches!(rows[4].kind, SettingKind::Secret { .. }));
    running(&h.s, "knobs");
    let set = |k: &str, v: SettingValue| Host::set_setting(host, "knobs", k, v);
    let good = [
        ("side", Text("right".into())),
        ("count", Number(7.0)),
        ("loud", Bool(true)),
    ];
    for (k, v) in good {
        assert!(set(k, v));
    }
    let hostile = [
        ("side", Text("up".into())),
        ("side", Bool(true)),
        ("count", Number(11.0)),
        ("count", Number(f64::NAN)),
        ("count", Number(1e300)),
        ("loud", Text("yes".into())),
        ("name", Text("a\u{202e}b".into())),
        ("name", Text("x".repeat(100_000))),
        ("token", Text("leak".into())),
        ("nope", Bool(true)),
        ("__proto__", Bool(true)),
    ];
    for (k, bad) in hostile {
        assert!(!set(k, bad.clone()), "{k} took {bad:?}");
    }
    assert!(!Host::set_setting(host, "ghost", "loud", Bool(true)));
    let vals = &read_records(h.data())["knobs"].values;
    assert_eq!(vals["side"], json!("right"));
    assert_eq!(vals["count"], json!(7));
    assert!(!vals.contains_key("token"));
    let pushed = || {
        let t = h.got("knobs");
        t.contains("plugin.values") && t.contains("\"loud\":true")
    };
    wait_for(pushed);
    assert!(!h.got("knobs").contains("token"));
    let has_sec = || Host::secret_row_is_set(host, "knobs", "token");
    let set_sec = |k, v| Host::set_secret_row(host, "knobs", k, v);
    assert!(!has_sec() && set_sec("token", Some("s3")).is_ok() && has_sec());
    let huge = "x".repeat(17 * 1024);
    for (k, v) in [("name", "s3"), ("../x", "s3"), ("token", huge.as_str())] {
        assert!(set_sec(k, Some(v)).is_err());
    }
    assert!(set_sec("token", None).is_ok() && !has_sec());
    let actions = Host::bar_actions(host);
    let shown: Vec<_> = actions
        .iter()
        .map(|a| (a.action.as_str(), a.title.as_str()))
        .collect();
    assert_eq!(shown, vec![(":page", "Open Knobs Home"), ("go", "Go")]);
    let kw = vec!["run".to_owned(), "Knobs".to_owned()];
    assert_eq!(actions[1].keywords, kw);
    assert_eq!(actions[1].when.as_deref(), Some("urlHost == 'example.com'"));
    Host::open_plugin_page(host, &WindowId::new("private"), "knobs");
    Host::open_plugin_page(host, &WindowId::new("w1"), "knobs");
    let want_open = vec![(WindowId::new("w1"), "ardia://knobs".to_owned())];
    assert_eq!(*h.e.opened.lock(), want_open);

    assert!(h.s.turn_plugin_off("knobs") && Host::setting_rows(host, "knobs").is_empty());
    assert!(Host::turn_on_approved(host, "knobs"));
    assert_eq!(Host::setting_rows(host, "knobs").len(), 5);
    assert!(read_records(h.data())["knobs"].enabled);
    h.s.stop_all();
    let v2 = KNOBS.replace("\"title\":\"Knobs\"", "\"title\":\"Knobs 2\"");
    h.put("knobs", &v2, &files);
    assert!(h.s.turn_plugin_off("knobs"));
    h.s.rescan();
    assert!(!Host::turn_on_approved(host, "knobs"));
}

#[test]
fn a_handed_tab_lives_only_while_the_page_and_approval_last() {
    let h = Harness::new();
    h.put("pager", PAGER, &[("index.html", "<p>hi</p>")]);
    h.s.start();
    approve(&h.s, "pager");
    let page = TabId::new("page");
    let hand = |url: &str| {
        let ctx = super::page_contexts::PageContext {
            tab_id: TabId::new("source"),
            url: url.into(),
            title: "Example".into(),
        };
        h.s.hand_context(&page, "pager", "ardia://pager", Some(ctx));
    };
    h.set_url(&page, "ardia://pager");
    hand("https://example.com/a/b?secret=1");
    let raw = h.s.shown_page_context(&page, "pager").unwrap();
    let shown: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(shown["tabId"], "source");
    assert!(!shown["url"].as_str().unwrap().contains("secret"));
    assert!(h.s.shown_page_context(&page, "other").is_none());
    match Host::page(h.s.as_ref(), &page, "pager") {
        Some(PluginPageState::File { context, .. }) => assert!(context.is_some()),
        other => panic!("{other:?}"),
    }
    h.set_url(&page, "https://elsewhere.com");
    assert!(h.s.shown_page_context(&page, "pager").is_none());
    h.set_url(&page, "ardia://pager");
    assert!(h.s.shown_page_context(&page, "pager").is_none());
    hand("https://example.com");
    assert!(h.s.turn_plugin_off("pager") && h.st().page_contexts.is_empty());
}

#[test]
fn a_state_flush_diffs_what_was_delivered_and_counts_under_the_most_restrictive_stamp() {
    let _started = crate::telemetry::test_client::start(true);
    let h = Harness::new();
    *h.e.browser.lock() = Some(fresh_state());
    h.st()
        .subscriptions
        .insert(("watcher".into(), 1), Subscription::default());
    let sharing = crate::counted::token();
    assert!(sharing.is_some());
    let (downloads, rename) = (fresh_state(), fresh_state());
    let deliver =
        |tok, st| ardia_telemetry::counts::counting_under(tok, || h.s.state_delivered(st));
    deliver(sharing.clone(), downloads.clone());
    deliver(None, rename.clone());
    let (snap, counted) = h.s.take_flush();
    assert!(snap.is_some_and(|s| Arc::ptr_eq(&s, &rename)) && counted.is_none());
    deliver(sharing.clone(), downloads.clone());
    deliver(sharing.clone(), downloads.clone());
    assert_eq!(h.s.take_flush().1, sharing);
    deliver(None, rename);
    deliver(sharing, downloads);
    assert_eq!(h.s.take_flush().1, None);
}

#[test]
fn a_plugin_page_tab_keeps_its_address_and_never_reaches_the_engine() {
    let m = r#"{"manifest":2,"name":"pg","title":"Pg","contributes":{"panels":[{"id":"default","title":"Pg Page","icon":"doc","mode":"tab","file":"page/index.html"}]}}"#;
    let files = [("page/index.html", "<p>hi</p>")];
    let ch = CoordinatorHarness::new("plugin-page-tab", "pg", m, &files);
    let win = ch.app.store().snapshot().window_order[0].clone();
    ch.mock.take_calls();
    let tab = ch.open_tab(win, "ardia://pg", false);
    let e_tab = ch.app.engine_tab(&tab).unwrap();
    let calls = ch.mock.take_calls();
    let loaded = |c: &MockCall| matches!(c, MockCall::Tab(_, TabCommand::LoadUrl { url, .. }) if url.starts_with("ardia://"));
    let url = ch.mock.tab_info(e_tab).unwrap().url;
    assert!(!url.starts_with("ardia://") && !calls.iter().any(loaded));
    let expected = ("ardia://pg".to_owned(), "Pg Page".to_owned(), false);
    let shown = || {
        let st = ch.app.store().snapshot();
        let t = st.tab(tab.as_str()).unwrap();
        (t.url.clone(), t.title.clone(), t.live.loading)
    };
    assert_eq!(shown(), expected);
    ch.mock.set_page(e_tab, "", false).unwrap();
    ch.mock.emit(UrlChanged {
        tab: e_tab,
        url: String::new(),
    });
    ch.mock.emit(TitleChanged {
        tab: e_tab,
        title: String::new(),
    });
    ch.pump();
    assert_eq!(shown(), expected);
    ch.mock
        .set_page(e_tab, "https://hidden.example/", true)
        .unwrap();
    ch.app.resync();
    ch.pump();
    assert_eq!(shown(), expected);
    assert!(ch.app.back_from_internal_page(&tab) && ch.app.reload_internal_page(&tab));
    let pages = [
        ("ardia://pg", true),
        ("ardia://nobody", false),
        ("ardia://bookmarks", false),
    ];
    for (addr, ok) in pages {
        assert_eq!(Host::is_plugin_page(ch.s.as_ref(), addr), ok);
    }
}

#[test]
fn config_json_themes_from_files_and_plugins_become_the_base_palette() {
    let _base_theme_lock = crate::config_theme::isolated_base_theme();
    use ardia_theme::theme_file::base_roles;
    use ardia_theme::{RgbaColor, tokens};
    let h = Harness::new();
    let m = r#"{"manifest":2,"name":"dusk","title":"Dusk","contributes":{"themes":[{"id":"dusk","title":"Dusk","file":"themes/dusk.json"}]}}"#;
    let dusk = r##"{"dark":{"toastFill":"#112233"},"light":{"toastFill":"#445566"}}"##;
    h.put("dusk", m, &[("themes/dusk.json", dusk)]);
    h.s.start();
    approve(&h.s, "dusk");
    let config = h.data().join("config");
    let write = |name: &str, text: &str| write_at(&config, name, text);
    let cfg = |v: &str| write("config.json", v);
    let shared = h.s.clone();
    let changes = Arc::new(Mutex::new(0));
    let counted = changes.clone();
    let cb = move || *counted.lock() += 1;
    let theme =
        crate::config_theme::ConfigTheme::new(config.clone(), move || Some(shared.clone()), cb);
    let toast = |dark: bool| base_roles(dark).toast_fill;
    let rgb = |r, g, b| RgbaColor::rgba8(r, g, b, 1.0);

    cfg(r#"{"theme":"plugin:dusk/dusk"}"#);
    assert!(theme.reconcile());
    assert_eq!(toast(true), rgb(0x11, 0x22, 0x33));
    assert_eq!(toast(false), rgb(0x44, 0x55, 0x66));
    assert_eq!(base_roles(true).card, tokens::DARK.card);
    assert!(!theme.reconcile());

    assert!(h.s.turn_plugin_off("dusk") && theme.plugins_changed());
    assert_eq!(toast(true), tokens::DARK.toast_fill);
    assert!(theme.problems()[0].contains("needs the dusk plugin turned on"));

    let nord = r##"{"light":{"toastFill":"rgb(1,2,3)"},"dark":{"bogus":"#fff"}}"##;
    write("themes/nord.json", nord);
    cfg(r#"{"theme":"nord"}"#);
    assert!(theme.reconcile() && toast(false) == rgb(1, 2, 3));
    let nord_err = "themes/nord.json: dark.bogus isn't a colour role";
    assert_eq!(theme.problems(), vec![nord_err]);
    let bads = [
        ("themes/nord.json", "{ not json"),
        ("config.json", "{ also not json"),
        ("config.json", "[]"),
    ];
    for (file, bad) in bads {
        write(file, bad);
        assert!(!theme.reconcile() && toast(false) == rgb(1, 2, 3));
    }
    cfg(r#"{"theme":null}"#);
    assert!(theme.reconcile() && toast(false) == tokens::LIGHT.toast_fill);
    assert_eq!(*changes.lock(), 4);

    let widths = Arc::new(Mutex::new(Vec::new()));
    let told = widths.clone();
    theme.on_sidebar_width(move |w| told.lock().push(w));
    let look_json = r#"{"metrics":{"rowHeight":30,"sidebarWidth":240},"icons":{"plus":"plus.circle"},"type":{"bogus":1}}"#;
    write("themes/look.json", look_json);
    cfg(r#"{"theme":"look"}"#);
    assert!(theme.reconcile());
    let look = ardia_theme::theme_look::active_look().unwrap();
    assert_eq!(look.metrics.row_height, 30.0);
    let plus = look.icons.get("plus").map(String::as_str);
    assert_eq!(plus, Some("plus.circle"));
    assert_eq!(*widths.lock(), vec![240.0]);
    let bad = "themes/look.json: type.bogus isn't a type key (family, mono, scale, sizes, weights)";
    assert_eq!(theme.problems(), vec![bad]);
    cfg(r#"{"theme":null}"#);
    assert!(theme.reconcile() && ardia_theme::theme_look::active_look().is_none());
    theme.stop();
    cfg(r#"{"theme":"nord"}"#);
    let nord2 = r##"{"light":{"toastFill":"rgb(9,9,9)"}}"##;
    write("themes/nord.json", nord2);
    assert!(!theme.reconcile() && toast(false) == tokens::LIGHT.toast_fill);
}

#[test]
fn plugin_themes_respect_folder_boundaries_and_watch_symlinks() {
    let h = Harness::new();
    let sly = r#"{"manifest":2,"name":"sly","title":"Sly","contributes":{"themes":[{"id":"out","title":"Out","file":"themes/out.json"},{"id":"ok","title":"Ok","file":"themes/ok.json"}]}}"#;
    let ok_json = r##"{"dark":{"accent":"#010203"}}"##;
    h.put("sly", sly, &[("themes/ok.json", ok_json)]);
    let outside = h.dir.path().join("secret.json");
    fs::write(&outside, r##"{"dark":{"accent":"#FFFFFF"}}"##).unwrap();
    let out_link = h.dir.path().join("config/plugins/sly/themes/out.json");
    symlink(&outside, out_link).unwrap();
    let linked = h.dir.path().join("dotfiles/dusk");
    let dusk = r#"{"manifest":2,"name":"dusk","title":"Dusk","contributes":{"themes":[{"id":"dusk","title":"Dusk","file":"themes/dusk.json"}]}}"#;
    write_at(&linked, "plugin.json", dusk);
    write_at(&linked, "themes/dusk.json", ok_json);
    symlink(&linked, h.dir.path().join("config/plugins/dusk")).unwrap();

    h.s.start();
    approve(&h.s, "sly");
    approve(&h.s, "dusk");
    assert!(h.s.theme_text("sly", "ok").is_ok() && h.s.theme_text("sly", "out").is_err());
    assert!(h.s.theme_mark("sly", "ok").is_some() && h.s.theme_mark("sly", "gone").is_none());

    let shared = h.s.clone();
    let cfg = h.data().join("config");
    let theme = crate::config_theme::ConfigTheme::new(cfg, move || Some(shared.clone()), || {});
    let target = crate::config_theme::ThemeName::Plugin {
        plugin: "dusk".into(),
        id: "dusk".into(),
    };
    let watched = theme.watch_paths(&target);
    let real = fs::canonicalize(&linked).unwrap();
    assert!(watched.contains(&real.to_string_lossy().into_owned()));
}

#[test]
fn tab_panels_and_plugin_open_chaining() {
    let h = Harness::new();
    let pp = r#"{"manifest":2,"name":"pp","title":"Pp","contributes":{"panels":[{"id":"default","mode":"tab","title":"Main","icon":"doc","file":"index.html"},{"id":"second","mode":"tab","title":"Second","icon":"doc","file":"b/two.html"}]}}"#;
    let pp_files = [("index.html", "<p>one</p>"), ("b/two.html", "<p>two</p>")];
    h.put("pp", pp, &pp_files);
    let opener =
        r#"{"manifest":2,"name":"opener","title":"Opener","permissions":{"commands":true}}"#;
    h.put("opener", opener, &[]);
    h.s.start();
    approve(&h.s, "pp");
    let tab = TabId::new("page");
    let panel_tail = "b/two.html?ardiaPath=%3FardiaPanel%3Dsecond";
    let cases = [
        ("ardia://pp", "index.html"),
        ("ardia://pp/notes/1", "index.html?ardiaPath=%2Fnotes%2F1"),
        ("ardia://pp?ardiaPanel=second", panel_tail),
    ];
    for (addr, tail) in cases {
        h.set_url(&tab, addr);
        match Host::page(h.s.as_ref(), &tab, "pp") {
            Some(PluginPageState::File { url, .. }) => {
                assert_eq!(url, format!("ardia-plugin://pp/{tail}"))
            }
            other => panic!("{addr}: {other:?}"),
        }
    }

    let m = h.st().listings["opener"].read.manifest.clone().unwrap();
    let urls =
        json!({"urls": ["https://one.example/", "https://two.example/", "https://three.example/"]});
    let params: Map<String, Value> = serde_json::from_value(urls).unwrap();
    let reply = h.s.open_tabs("opener", &m, &params);
    assert_eq!(reply.pointer("/result/ok"), Some(&Value::Bool(true)));
    let mk = |(h, a): (&str, Option<&str>)| {
        (
            WindowId::new("w1"),
            format!("https://{h}.example/"),
            a.map(TabId::new),
        )
    };
    let want: Vec<_> = [
        ("one", None),
        ("two", Some("new-tab-1")),
        ("three", Some("new-tab-2")),
    ]
    .into_iter()
    .map(mk)
    .collect();
    assert_eq!(*h.e.opened_after.lock(), want);
}

#[test]
fn turning_a_plugin_on_and_off_never_waits_on_a_config_json_that_is_not_a_file() {
    let h = Harness::new();
    let tint = r#"{"manifest":2,"name":"tint","title":"Tint","contributes":{"settings":{"defaults":{"readerFont":"serif"}}}}"#;
    h.put("tint", tint, &[]);
    let config = h.data().join("config/config.json");
    let fifo = std::ffi::CString::new(config.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    h.s.start();
    let (done, finished) = std::sync::mpsc::channel();
    let s = h.s.clone();
    std::thread::spawn(move || {
        approve(&s, "tint");
        let _ = done.send(s.turn_plugin_off("tint"));
    });
    assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Ok(true));
    fs::remove_file(&config).unwrap();
    let pad = "x".repeat(1 << 20);
    let big = format!(r#"{{"settings":{{"readerFont":"serif"}},"pad":"{pad}"}}"#);
    fs::write(&config, &big).unwrap();
    let dir = config.parent().unwrap();
    assert!(crate::plugins::defaults::file_keys(dir).is_empty());
    fs::write(&config, r#"{"settings":{"readerFont":"serif"}}"#).unwrap();
    assert!(crate::plugins::defaults::file_keys(dir).contains("readerFont"));
}
