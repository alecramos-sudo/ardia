use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, BrowserState, BrowserStore};
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::coordinator::AppCoordinator;
use crate::secrets::{SecretRead, SecretStore};

pub const GRANTS_ACCOUNT: &str = "settingGrants";
pub const ENFORCED: bool = ardia_platform::OsKind::current().is_mac();
pub const KEEP_OFF: &str = "Keep Off";
pub const TURN_ON: &str = "Turn On";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Guarded {
    Control,
    AppleEventsJavaScript,
}

impl Guarded {
    pub const ALL: [Guarded; 2] = [Guarded::Control, Guarded::AppleEventsJavaScript];

    pub const fn key(self) -> &'static str {
        match self {
            Guarded::Control => crate::program_control::CONTROL_KEY,
            Guarded::AppleEventsJavaScript => "allowJavaScriptFromAppleEvents",
        }
    }

    const fn slot(self) -> usize {
        match self {
            Guarded::Control => 0,
            Guarded::AppleEventsJavaScript => 1,
        }
    }

    pub fn is_on(self, state: &BrowserState) -> bool {
        match self {
            Guarded::Control => state.settings.cli_control,
            Guarded::AppleEventsJavaScript => state.settings.allow_javascript_from_apple_events,
        }
    }

    pub fn question(self) -> ardia_ui::Confirmation {
        let (title, message) = match self {
            Guarded::Control => (
                "Let programs control Ardia?",
                "Command-line control is set to come on, but it wasn't turned on in Ardia on this Mac. While it's on, any program you run can drive your tabs and pages, with your logins, and your user scripts run in every page.",
            ),
            Guarded::AppleEventsJavaScript => (
                "Allow JavaScript from Apple Events?",
                "It's set to be allowed, but it wasn't turned on in Ardia on this Mac. While it's allowed, AppleScript and the apps you let control Ardia can run JavaScript in your pages.",
            ),
        };
        ardia_ui::Confirmation {
            title: title.to_owned(),
            message: message.to_owned(),
            confirm: TURN_ON.to_owned(),
            destructive: false,
        }
    }

    fn patch(self, on: bool) -> SettingsPatch {
        SettingsPatch::new().set(self.key(), on)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grants([bool; 2]);

impl Grants {
    pub fn parse(text: &str) -> Grants {
        let saved: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let granted = |key: Guarded| saved.get(key.key()) == Some(&Value::Bool(true));
        Grants([
            granted(Guarded::Control),
            granted(Guarded::AppleEventsJavaScript),
        ])
    }

    pub fn to_json(self) -> String {
        json!({
            Guarded::Control.key(): self.allows(Guarded::Control),
            Guarded::AppleEventsJavaScript.key(): self.allows(Guarded::AppleEventsJavaScript),
        })
        .to_string()
    }

    pub fn allows(self, key: Guarded) -> bool {
        self.0[key.slot()]
    }

    pub fn with(mut self, key: Guarded, on: bool) -> Grants {
        self.0[key.slot()] = on;
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launch {
    pub held: Vec<Guarded>,
    pub grants_in: Option<PathBuf>,
    pub asks: bool,
}

impl Launch {
    pub fn for_instance(
        held: Vec<Guarded>,
        data_dir: &Path,
        scratch: bool,
        background: bool,
    ) -> Launch {
        let test = std::env::var(crate::control_peer::TEST_ENV).ok();
        let answered_from_file =
            crate::menu_test::dialog_test_file(scratch, Some(data_dir), test.as_deref()).is_some();
        Launch {
            held,
            grants_in: scratch.then(|| data_dir.to_path_buf()),
            asks: answered_from_file || (!scratch && !background),
        }
    }

    fn secrets(&self) -> SecretStore {
        match &self.grants_in {
            Some(dir) => SecretStore::isolated(dir.clone()),
            None => SecretStore::keychain(),
        }
    }
}

pub fn hold_at_launch(store: &BrowserStore) -> Vec<Guarded> {
    let state = store.snapshot();
    let held: Vec<Guarded> = Guarded::ALL
        .into_iter()
        .filter(|key| key.is_on(&state))
        .collect();
    if held.is_empty() {
        return held;
    }
    let patch = held.iter().fold(SettingsPatch::new(), |patch, key| {
        patch.set(key.key(), false)
    });
    if let Err(problem) = store.dispatch(Action::UpdateSettings {
        patch,
        from_sync: true,
    }) {
        log::error!("[settings] control settings couldn't be held off at launch: {problem}");
    }
    ardia_telemetry::counts::add("guarded_settings_held", held.len() as u64);
    held
}

struct GrantKeeper {
    secrets: SecretStore,
    known: Option<Grants>,
}

impl GrantKeeper {
    fn grants(&mut self) -> Grants {
        if let Some(known) = self.known {
            return known;
        }
        let read = match self.secrets.read(GRANTS_ACCOUNT) {
            SecretRead::Found(text) => Grants::parse(&text),
            SecretRead::Missing => Grants::default(),
            SecretRead::Error => {
                log::warn!(
                    "[settings] couldn't read which control settings were turned on in Ardia"
                );
                return Grants::default();
            }
        };
        self.known = Some(read);
        read
    }

    fn record(&mut self, key: Guarded, on: bool) {
        let next = self.grants().with(key, on);
        if self.known == Some(next) {
            return;
        }
        if !self.secrets.set(GRANTS_ACCOUNT, &next.to_json()) {
            log::warn!(
                "[settings] couldn't save that {} was turned {} in Ardia",
                key.key(),
                if on { "on" } else { "off" }
            );
        }
        self.known = Some(next);
    }
}

type GrantWork = Box<dyn FnOnce(&mut GrantKeeper) + Send>;

#[derive(Default)]
struct Book {
    primed: bool,
    seen: [Option<(f64, bool)>; 2],
    choices: [u64; 2],
    declined: BTreeSet<Guarded>,
    asking: BTreeSet<Guarded>,
}

#[derive(Default)]
pub struct GuardedSettings {
    launch: Option<Launch>,
    book: Mutex<Book>,
    worker: Option<mpsc::Sender<crate::counted::Counted<GrantWork>>>,
}

impl GuardedSettings {
    pub fn new(launch: Option<Launch>) -> Arc<GuardedSettings> {
        let worker = launch.as_ref().and_then(start_worker);
        Arc::new(GuardedSettings {
            launch,
            book: Mutex::default(),
            worker,
        })
    }

    pub fn enforced(&self) -> bool {
        self.launch.is_some()
    }

    fn asks(&self) -> bool {
        self.launch.as_ref().is_some_and(|launch| launch.asks)
    }

    fn choices(&self, key: Guarded) -> u64 {
        self.book.lock().choices[key.slot()]
    }

    fn send(&self, job: GrantWork) {
        let reached = self
            .worker
            .as_ref()
            .is_some_and(|sender| sender.send(crate::counted::Counted::new(job)).is_ok());
        if !reached {
            log::warn!("[settings] the record of control settings chosen in Ardia isn't reachable");
        }
    }

    fn record(&self, key: Guarded, on: bool) {
        self.send(Box::new(move |keeper| keeper.record(key, on)));
    }

    fn note_commit(&self, state: &BrowserState) {
        let chosen: Vec<(Guarded, bool)> = {
            let mut book = self.book.lock();
            let primed = std::mem::replace(&mut book.primed, true);
            Guarded::ALL
                .into_iter()
                .filter_map(|key| {
                    let meta = &state.settings_meta;
                    let on = key.is_on(state);
                    let seen = meta
                        .chosen_here(key.key())
                        .then(|| meta.chosen_at.get(key.key()).map(|at| (*at, on)))
                        .flatten();
                    let before = std::mem::replace(&mut book.seen[key.slot()], seen);
                    if !primed || seen.is_none() || seen == before {
                        return None;
                    }
                    book.choices[key.slot()] += 1;
                    book.declined.remove(&key);
                    Some((key, on))
                })
                .collect()
        };
        for (key, on) in chosen {
            self.record(key, on);
        }
    }

    fn begin_asking(&self, key: Guarded) -> bool {
        let mut book = self.book.lock();
        !book.declined.contains(&key) && book.asking.insert(key)
    }

    fn done_asking(&self, key: Guarded) {
        self.book.lock().asking.remove(&key);
    }

    fn decline(&self, key: Guarded) {
        self.book.lock().declined.insert(key);
    }

    #[cfg(test)]
    pub(crate) fn settled(&self) {
        let (done, wait) = mpsc::channel();
        self.send(Box::new(move |_| {
            let _ = done.send(());
        }));
        let _ = wait.recv_timeout(std::time::Duration::from_secs(10));
    }

    #[cfg(test)]
    pub(crate) fn hold_worker(&self) -> mpsc::Sender<()> {
        let (release, held) = mpsc::channel::<()>();
        self.send(Box::new(move |_| {
            let _ = held.recv_timeout(std::time::Duration::from_secs(10));
        }));
        release
    }
}

fn start_worker(launch: &Launch) -> Option<mpsc::Sender<crate::counted::Counted<GrantWork>>> {
    let secrets = launch.secrets();
    let (sender, jobs) = mpsc::channel::<crate::counted::Counted<GrantWork>>();
    let started =
        crate::counted::thread_under("ardia-setting-grants", crate::counted::token(), move || {
            let mut keeper = GrantKeeper {
                secrets,
                known: None,
            };
            for job in jobs {
                job.run(|job| job(&mut keeper));
            }
        });
    match started {
        Ok(_) => Some(sender),
        Err(problem) => {
            log::error!("[settings] the control settings record didn't start: {problem}");
            None
        }
    }
}

impl AppCoordinator {
    pub(crate) fn start_guarded_settings(&self) {
        let Some(launch) = self.config.guarded.clone() else {
            return;
        };
        let guard = self.guarded.clone();
        self.store()
            .on_commit(move |state| guard.note_commit(state));
        for key in launch.held {
            self.turn_on_guarded(key, move |coordinator| {
                let restored = coordinator.store().dispatch(Action::UpdateSettings {
                    patch: key.patch(true),
                    from_sync: true,
                });
                if restored.is_ok() {
                    ardia_telemetry::counts::count("guarded_settings_restored");
                }
            });
        }
    }

    pub(crate) fn turn_on_guarded(
        &self,
        key: Guarded,
        granted: impl FnOnce(&AppCoordinator) + Send + 'static,
    ) {
        if !self.guarded.enforced() {
            return granted(self);
        }
        let before = self.guarded.choices(key);
        let weak = self.weak();
        let consent = ardia_telemetry::counts::consent_in_scope();
        self.guarded.send(Box::new(move |keeper| {
            let allowed = keeper.grants().allows(key);
            let Some(coordinator) = weak.upgrade() else {
                return;
            };
            coordinator.post(move |coordinator| {
                if coordinator.guarded.choices(key) != before {
                    return;
                }
                ardia_telemetry::counts::counting_under(consent, || {
                    if allowed {
                        granted(coordinator);
                    } else {
                        coordinator.ask_guarded(key);
                    }
                });
            });
        }));
    }

    fn ask_guarded(&self, key: Guarded) {
        if !self.guarded.asks() {
            log::warn!(
                "[settings] {} was set to come on but wasn't turned on in Ardia, so it stays off",
                key.key()
            );
            ardia_telemetry::counts::count("guarded_settings_kept_off_unasked");
            return;
        }
        if !self.guarded.begin_asking(key) {
            return;
        }
        let before = self.guarded.choices(key);
        self.after_first_windows(move |coordinator| coordinator.show_guarded_question(key, before));
    }

    fn show_guarded_question(&self, key: Guarded, before: u64) {
        let window = self.store().snapshot().main_window_for(None).cloned();
        let Some(window) = window else {
            self.guarded.done_asking(key);
            log::warn!(
                "[settings] {} stays off: there was no window to ask in",
                key.key()
            );
            return;
        };
        ardia_telemetry::counts::count("guarded_settings_asked");
        let reply = self.ask_in_window_titled(&window, key.question(), KEEP_OFF);
        let weak = self.weak();
        self.spawn(async move {
            let confirmed = reply.await.unwrap_or(false);
            if let Some(coordinator) = weak.upgrade() {
                coordinator.answer_guarded(key, before, confirmed);
            }
        });
    }

    fn answer_guarded(&self, key: Guarded, before: u64, confirmed: bool) {
        self.guarded.done_asking(key);
        if self.guarded.choices(key) != before {
            return;
        }
        self.guarded.record(key, confirmed);
        if let Err(problem) = self.dispatch_action(Action::UpdateSettings {
            patch: key.patch(confirmed),
            from_sync: false,
        }) {
            log::warn!(
                "[settings] the answer about {} wasn't applied: {problem}",
                key.key()
            );
        }
        if !confirmed {
            self.guarded.decline(key);
            ardia_telemetry::counts::count("guarded_settings_kept_off");
        }
    }
}

#[cfg(test)]
#[path = "guarded_settings/tests.rs"]
mod tests;
