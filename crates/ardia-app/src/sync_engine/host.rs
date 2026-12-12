use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use ardia_engine::{SecretValue, Services};
use ardia_state::actions::{Action, ActionError, Outcome};
use ardia_state::{BrowserState, BrowserStore, ProfileId};
use serde_json::Value;

use crate::coordinator::AppCoordinator;

pub const ENGINE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAIN_TIMEOUT: Duration = Duration::from_secs(10);
pub const STALE_TRIES: usize = 6;
pub const QUIT_CHECK: Duration = Duration::from_millis(20);

#[cfg(test)]
pub type BeforeInstall = Arc<parking_lot::Mutex<Option<Box<dyn FnMut(&BrowserStore) + Send>>>>;

#[derive(Clone)]
pub struct SyncHost {
    store: Arc<BrowserStore>,
    main: Option<Weak<AppCoordinator>>,
    quitting: Arc<AtomicBool>,
    #[cfg(test)]
    pub before_install: BeforeInstall,
    #[cfg(test)]
    pub unanswered: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    pub empty_outcome: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    pub fail_on_call: Arc<std::sync::atomic::AtomicUsize>,
}

impl SyncHost {
    pub fn new(
        store: Arc<BrowserStore>,
        main: Option<Weak<AppCoordinator>>,
        quitting: Arc<AtomicBool>,
    ) -> Self {
        SyncHost {
            store,
            main,
            quitting,
            #[cfg(test)]
            before_install: BeforeInstall::default(),
            #[cfg(test)]
            unanswered: Arc::default(),
            #[cfg(test)]
            empty_outcome: Arc::default(),
            #[cfg(test)]
            fail_on_call: Arc::default(),
        }
    }

    pub fn detached(store: Arc<BrowserStore>) -> Self {
        SyncHost {
            store,
            main: None,
            quitting: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            before_install: BeforeInstall::default(),
            #[cfg(test)]
            unanswered: Arc::default(),
            #[cfg(test)]
            empty_outcome: Arc::default(),
            #[cfg(test)]
            fail_on_call: Arc::default(),
        }
    }

    pub fn store(&self) -> &Arc<BrowserStore> {
        &self.store
    }

    pub fn state(&self) -> Arc<BrowserState> {
        self.store.snapshot()
    }

    pub fn quitting(&self) -> bool {
        self.quitting.load(Ordering::Acquire)
    }

    pub fn stop_waiting_for_main(&self) {
        self.quitting.store(true, Ordering::Release);
    }

    pub fn app_shutting_down(&self) -> bool {
        self.main
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|coordinator| coordinator.is_shutting_down())
    }

    pub fn has_main(&self) -> bool {
        self.main.as_ref().is_some_and(|m| m.strong_count() > 0)
    }

    pub fn on_main<T: Send + 'static>(
        &self,
        timeout: Duration,
        job: impl FnOnce(&AppCoordinator) -> T + Send + 'static,
    ) -> Option<T> {
        let coordinator = self.main.as_ref()?.upgrade()?;
        if self.quitting() || coordinator.is_shutting_down() {
            return None;
        }
        if coordinator.on_main_thread() {
            return Some(super::pin_choices::from_sync(|| job(&coordinator)));
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let given_up = Arc::new(AtomicBool::new(false));
        let skip = given_up.clone();
        coordinator.post(move |coordinator| {
            if skip.load(Ordering::Acquire) || coordinator.is_shutting_down() {
                return;
            }
            let _ = sender.send(super::pin_choices::from_sync(|| job(coordinator)));
        });
        drop(coordinator);
        let answer = self.answer_unless_quitting(&receiver, timeout);
        if answer.is_none() {
            given_up.store(true, Ordering::Release);
        }
        answer
    }

    fn answer_unless_quitting<T>(
        &self,
        receiver: &std::sync::mpsc::Receiver<T>,
        timeout: Duration,
    ) -> Option<T> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match receiver.recv_timeout(left.min(QUIT_CHECK)) {
                Ok(answer) => return Some(answer),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if left.is_zero() || self.quitting() || self.app_shutting_down() {
                        return None;
                    }
                }
            }
        }
    }

    pub fn post(&self, job: impl FnOnce(&AppCoordinator) + Send + 'static) {
        if let Some(coordinator) = self.main.as_ref().and_then(Weak::upgrade) {
            coordinator.post(job);
        }
    }

    pub fn post_action(&self, action: Action) {
        if !self.has_main() {
            let _ = self.store.dispatch(action);
            return;
        }
        self.post(move |coordinator| {
            if !coordinator.is_shutting_down() {
                let _ = coordinator.dispatch_action(action);
            }
        });
    }

    #[cfg(test)]
    fn goes_unanswered(&self) -> bool {
        self.unanswered
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .is_ok()
    }

    #[cfg(not(test))]
    fn goes_unanswered(&self) -> bool {
        false
    }

    #[cfg(test)]
    fn takes_empty_outcome(&self) -> bool {
        self.empty_outcome
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .is_ok()
    }

    #[cfg(not(test))]
    fn takes_empty_outcome(&self) -> bool {
        false
    }

    #[cfg(test)]
    fn fails_this_call(&self) -> bool {
        self.fail_on_call
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1))
            .is_ok_and(|prev| prev == 1)
    }

    #[cfg(not(test))]
    fn fails_this_call(&self) -> bool {
        false
    }

    pub fn dispatch(&self, action: Action) -> Result<Outcome, ActionError> {
        if self.goes_unanswered() || self.fails_this_call() {
            return Err(ActionError::Invalid("the app didn't answer"));
        }
        if self.takes_empty_outcome() {
            return Ok(Outcome::default());
        }
        if !self.has_main() {
            return super::pin_choices::from_sync(|| self.store.dispatch(action));
        }
        self.on_main(MAIN_TIMEOUT, move |coordinator| {
            coordinator.dispatch_action(action)
        })
        .unwrap_or(Err(ActionError::Invalid("the app didn't answer")))
    }

    pub fn dispatch_started_by_sync(&self, action: Action) -> Result<Outcome, ActionError> {
        use ardia_state::sync_writes::started_by_sync;
        if self.goes_unanswered() {
            return Err(ActionError::Invalid("the app didn't answer"));
        }
        let Some(coordinator) = self.main.as_ref().and_then(Weak::upgrade) else {
            return started_by_sync(|| self.store.dispatch(action));
        };
        if self.quitting() || coordinator.is_shutting_down() {
            return Err(ActionError::Invalid("the app is quitting"));
        }
        if coordinator.on_main_thread() {
            return started_by_sync(|| coordinator.dispatch_action(action));
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let given_up = Arc::new(AtomicBool::new(false));
        let skip = given_up.clone();
        coordinator.post(move |coordinator| {
            if skip.load(Ordering::Acquire) || coordinator.is_shutting_down() {
                return;
            }
            let _ = sender.send(started_by_sync(|| coordinator.dispatch_action(action)));
        });
        drop(coordinator);
        let answer = self.answer_unless_quitting(&receiver, MAIN_TIMEOUT);
        if answer.is_none() {
            given_up.store(true, Ordering::Release);
        }
        answer.unwrap_or(Err(ActionError::Invalid("the app didn't answer")))
    }

    pub fn update_state<T>(
        &self,
        mut compute: impl FnMut(&BrowserState) -> (Option<BrowserState>, T),
    ) -> Option<T> {
        for _ in 0..STALE_TRIES {
            let base = self.state();
            let (next, out) = compute(&base);
            let Some(next) = next else {
                return Some(out);
            };
            match self.install_if_current(base, next) {
                Some(true) => return Some(out),
                Some(false) => ardia_telemetry::counts::count("sync_stale_state_retries"),
                None => return None,
            }
        }
        ardia_telemetry::counts::count("sync_stale_state_gave_up");
        None
    }

    fn install_if_current(&self, base: Arc<BrowserState>, next: BrowserState) -> Option<bool> {
        #[cfg(test)]
        let before = self.before_install.clone();
        let install = move |store: &BrowserStore| {
            #[cfg(test)]
            if let Some(hook) = before.lock().as_mut() {
                hook(store);
            }
            store.replace_settled_if_current(&base, next).is_ok()
        };
        if !self.has_main() {
            return Some(super::pin_choices::from_sync(|| install(&self.store)));
        }
        self.on_main(MAIN_TIMEOUT, move |coordinator| install(&coordinator.store))
    }

    pub fn engine_call(
        &self,
        profile: &ProfileId,
        name: &str,
        args: Value,
        timeout: Duration,
    ) -> Option<Value> {
        let profile = profile.clone();
        let name = name.to_owned();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let started = self.on_main(MAIN_TIMEOUT, move |coordinator| {
            let (Some(engine), Some(dir)) = (
                coordinator.engine(),
                coordinator.service_profile_dir(&profile),
            ) else {
                return false;
            };
            let reply = Services::new(engine.as_ref(), &dir).call(&name, args);
            coordinator.spawn(async move {
                let _ = sender.send(reply.await.ok());
            });
            true
        })?;
        if !started {
            return None;
        }
        self.answer_unless_quitting(&receiver, timeout).flatten()
    }

    pub fn engine_call_secret(
        &self,
        profile: &ProfileId,
        name: &str,
        args: Value,
        timeout: Duration,
    ) -> Option<SecretValue> {
        let profile = profile.clone();
        let name = name.to_owned();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let started = self.on_main(MAIN_TIMEOUT, move |coordinator| {
            let (Some(engine), Some(dir)) = (
                coordinator.engine(),
                coordinator.service_profile_dir(&profile),
            ) else {
                return false;
            };
            let reply = Services::new(engine.as_ref(), &dir).call_secret(&name, args);
            coordinator.spawn(async move {
                let _ = sender.send(reply.await.ok());
            });
            true
        })?;
        if !started {
            return None;
        }
        self.answer_unless_quitting(&receiver, timeout).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_state::persistence::session::{LoadOptions, SessionData};

    fn coordinator() -> Arc<AppCoordinator> {
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            ardia_state::ids::IdGen::with_launch("sync-host"),
        ));
        let engine: Arc<dyn ardia_engine::BrowserEngine> =
            Arc::new(ardia_engine::MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, crate::CoordinatorConfig::default());
        app.start();
        app.pump();
        app
    }

    #[test]
    fn main_thread_jobs_run_inline_instead_of_waiting_on_their_own_pump() {
        let app = coordinator();
        app.dispatch_quietly(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("singleMainWindow", false),
            from_sync: false,
        });
        let host = SyncHost::new(
            app.store.clone(),
            Some(app.weak()),
            Arc::new(AtomicBool::new(false)),
        );
        let started = std::time::Instant::now();
        assert_eq!(host.on_main(Duration::from_secs(3), |_| 7), Some(7));
        let windows = app.store.snapshot().windows.len();
        let opened = host.dispatch_started_by_sync(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(ProfileId::new("default")),
            url: Some("https://example.com/".to_owned()),
            frame: None,
        });
        assert!(opened.is_ok(), "{opened:?}");
        assert_eq!(app.store.snapshot().windows.len(), windows + 1);
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
