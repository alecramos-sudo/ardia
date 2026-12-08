use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use ardia_engine::{
    BrowsingDataKind, EngineEvent, EngineProfileId, EngineTabId, EngineWindowId, OpenTab,
    ProfileCommand, ProfileFlag, Rect, TabCommand, WindowCommand,
};
use ardia_state::ProfileId;
use futures::channel::oneshot;
use futures::future::{Either, select};
use serde_json::{Value, json};

use super::bridge::{self, Configured};
use super::queue::{STALE, SUPERSEDED, Step};
use super::selftest::{self, Outcome};
use super::signatures::{self, Signature};
use super::{
    CrawlerBook, CrawlerLaunch, EXTENSION_ID, NOT_READY_EXIT, ProfileState, Reason, ShopifyStatus,
    status,
};
use crate::coordinator::AppCoordinator;
use crate::hidden_windows::{HiddenReservation, Purpose};

pub const START_BUDGET: Duration = Duration::from_secs(8);
pub const CLEAR_DEADLINE: Duration = Duration::from_secs(20);
pub const CALL_DEADLINE: Duration = Duration::from_secs(15);
pub const RETRY_AFTER: Duration = Duration::from_millis(250);
pub const TEST_RETRY_AFTER: Duration = Duration::from_millis(1500);
pub const SELFTEST_DEADLINE: Duration = Duration::from_secs(6);
pub const FAIL_CLOSED_DEADLINE: Duration = Duration::from_secs(10);
pub const CLOSE_DEADLINE: Duration = Duration::from_secs(6);
pub const CLOSE_POLL: Duration = Duration::from_millis(100);
pub const STATS_EVERY: Duration = Duration::from_secs(15);
pub const PAGE_LOAD_LIMIT: Duration = Duration::from_secs(10);

type Failure = (Reason, String);

fn delay(duration: Duration) -> oneshot::Receiver<()> {
    crate::counted::sleep_under("ardia-crawler-timer", duration)
}

fn upgrade(me: &Weak<AppCoordinator>) -> Result<Arc<AppCoordinator>, String> {
    me.upgrade().ok_or_else(|| "unavailable".to_owned())
}

fn other(detail: impl Into<String>) -> Failure {
    (Reason::Other, detail.into())
}

async fn within<T>(
    work: impl std::future::Future<Output = T> + Unpin,
    limit: Duration,
) -> Option<T> {
    match select(work, delay(limit)).await {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}

struct Plan {
    entries: Vec<Signature>,
    sendable: usize,
    not_sent: HashMap<String, &'static str>,
}

pub fn shopify_statuses(
    entries: &[Signature],
    installed: &[String],
    not_sent: &HashMap<String, &'static str>,
) -> Vec<ShopifyStatus> {
    entries
        .iter()
        .map(|entry| {
            let sent = installed.contains(&entry.domain);
            ShopifyStatus {
                domain: entry.domain.clone(),
                expires: signatures::expiry(&entry.signature_input).ok().flatten(),
                sent,
                detail: (!sent).then(|| {
                    not_sent
                        .get(&entry.domain)
                        .copied()
                        .unwrap_or("not installed")
                        .to_owned()
                }),
            }
        })
        .collect()
}

pub fn earliest_installed_expiry(entries: &[Signature], installed: &[String]) -> Option<i64> {
    entries
        .iter()
        .filter(|entry| installed.contains(&entry.domain))
        .filter_map(|entry| signatures::expiry(&entry.signature_input).ok().flatten())
        .min()
}

impl AppCoordinator {
    pub(crate) fn crawler<R>(&self, run: impl FnOnce(&mut CrawlerBook) -> R) -> R {
        run(&mut self.bridge.lock().crawler)
    }

    pub fn crawler_launch(&self) -> Option<Arc<CrawlerLaunch>> {
        self.config().crawler.clone()
    }

    pub fn crawler_instance(&self) -> bool {
        self.config().crawler.is_some()
    }

    pub fn set_crawler_extension(&self, path: PathBuf, id: String) {
        self.crawler(|book| book.extension = Some(Some((path, id))));
    }

    pub fn set_crawler_exit(&self, exit: impl Fn(i32) + Send + Sync + 'static) {
        self.crawler(|book| book.exit = Some(Arc::new(exit)));
    }

    pub fn set_crawler_start_budget(&self, budget: Duration) {
        self.crawler(|book| book.start_budget = Some(budget));
    }

    fn crawler_extension(&self) -> Option<(PathBuf, String)> {
        self.crawler(|book| {
            book.extension
                .get_or_insert_with(|| {
                    self.config()
                        .crawler
                        .as_ref()
                        .and_then(|launch| launch.extension.clone())
                        .map(|path| (path, EXTENSION_ID.to_owned()))
                })
                .clone()
        })
    }

    pub fn crawler_rules_version(&self) -> String {
        if let Some(known) = self.crawler(|book| book.rules_version.clone()) {
            return known;
        }
        let version =
            super::rules_version_of(self.crawler_extension().as_ref().map(|(p, _)| p.as_path()));
        self.crawler(|book| book.rules_version = Some(version.clone()));
        version
    }

    pub(crate) fn crawler_now(&self) -> i64 {
        status::now_seconds() + self.crawler(|book| book.clock_offset)
    }

    fn crawler_net_log_page_open(&self) -> bool {
        self.store()
            .snapshot()
            .tabs
            .values()
            .any(|tab| super::is_net_log_page(&tab.url))
    }

    pub(crate) fn crawler_profile_loaded(&self, profile: &ProfileId, id: EngineProfileId) {
        if !self.crawler_instance() {
            return;
        }
        if profile.is_incognito() {
            self.crawler_terminate(&format!(
                "a private window opened in {profile}: crawler mode doesn't cover private windows"
            ));
            return;
        }
        if self.crawler(|book| book.profiles.get(profile).map(|state| state.engine)) == Some(id) {
            return;
        }
        self.crawler_start(profile.clone(), id);
    }

    fn crawler_start(&self, profile: ProfileId, id: EngineProfileId) {
        let Some(launch) = self.crawler_launch() else {
            return;
        };
        let snapshot = self.store().snapshot();
        let name = snapshot
            .profiles
            .get(&profile)
            .map(|p| p.name.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| profile.to_string());
        let folder = snapshot.engine_profile(&profile);
        let shopify: Vec<ShopifyStatus> = launch
            .shopify_domains()
            .into_iter()
            .map(|domain| ShopifyStatus {
                domain,
                expires: None,
                sent: false,
                detail: None,
            })
            .collect();
        let (token, extension_loaded, budget) = self.crawler(|book| {
            let token = book.queues.begin(&profile);
            let state = book
                .profiles
                .entry(profile.clone())
                .or_insert_with(|| ProfileState::new(id, name.clone(), folder.clone()));
            state.engine = id;
            state.name = name;
            state.engine_folder = folder;
            state.ready = false;
            state.reason = None;
            state.detail = Some("starting".into());
            state.ready_since = None;
            state.navigation_header = false;
            state.blocked.clear();
            state.shopify = shopify;
            (
                token,
                state.extension_loaded,
                book.start_budget.unwrap_or(START_BUDGET),
            )
        });
        if let Some(engine) = self.engine() {
            if !extension_loaded
                && engine
                    .profile_command(
                        id,
                        ProfileCommand::HoldNavigationsUntilRulesetsOf {
                            extension_id: EXTENSION_ID.to_owned(),
                        },
                    )
                    .is_ok()
            {
                self.crawler(|book| {
                    if let Some(state) = book.profiles.get_mut(&profile) {
                        state.held = true;
                    }
                });
            }
            if let Err(problem) = engine.set_profile_flag(id, ProfileFlag::PreloadPages, false) {
                log::warn!(
                    "[crawler] profile \"{profile}\": preloading wasn't turned off ({problem})"
                );
            }
        }
        self.crawler_publish();
        let me = self.weak();
        let watched = profile.clone();
        self.spawn(async move {
            let _ = delay(budget).await;
            let Some(me) = me.upgrade() else {
                return;
            };
            let late = me.crawler(|book| {
                book.queues.live(&watched, token)
                    && book.profiles.get(&watched).is_some_and(|s| !s.ready)
            });
            if late {
                me.crawler_fail(
                    &watched,
                    token,
                    Reason::Timeout,
                    format!(
                        "not ready within {} s, before the engine's own hold ends",
                        budget.as_secs()
                    ),
                );
            }
        });
        let me = self.weak();
        self.spawn(async move {
            let result = activate(&me, &profile, id, token).await;
            let Some(me) = me.upgrade() else {
                return;
            };
            match result {
                Ok(()) => me.crawler_mark_ready(&profile, token),
                Err((reason, detail)) => me.crawler_fail(&profile, token, reason, detail),
            }
        });
    }

    fn crawler_mark_ready(&self, profile: &ProfileId, token: u64) {
        let held = self.crawler(|book| {
            if !book.queues.live(profile, token) {
                return None;
            }
            let state = book.profiles.get_mut(profile)?;
            state.ready = true;
            state.reason = None;
            state.detail = None;
            state.ready_since = Some(status::now_seconds());
            Some((std::mem::take(&mut state.held), state.engine))
        });
        let Some((held, id)) = held else {
            return;
        };
        if held && let Some(engine) = self.engine() {
            let _ = engine.profile_command(id, ProfileCommand::ReleaseNavigationHoldReady);
        }
        log::info!("[crawler] profile \"{profile}\" is ready");
        self.crawler_publish();
        self.crawler_poll_stats();
    }

    pub(crate) fn crawler_fail(
        &self,
        profile: &ProfileId,
        token: u64,
        reason: Reason,
        detail: String,
    ) {
        let applied = self.crawler(|book| {
            if !book.queues.live(profile, token) {
                return false;
            }
            book.queues.begin(profile);
            if let Some(state) = book.profiles.get_mut(profile) {
                state.not_ready(Some(reason), &detail, "crawler mode isn't ready");
            }
            true
        });
        if !applied {
            return;
        }
        log::warn!(
            "[crawler] profile \"{profile}\" isn't ready ({}): {detail}",
            reason.as_str()
        );
        self.crawler_publish();
        self.crawler_terminate(&format!("profile {profile} isn't ready: {detail}"));
    }

    pub(crate) fn crawler_terminate(&self, why: &str) {
        let exit = self.crawler(|book| {
            book.terminated.get_or_insert_with(|| why.to_owned());
            book.exit.clone()
        });
        log::error!(
            "[crawler] {why}; crawler mode can't keep this instance safe, so Ardia quits now"
        );
        self.crawler_publish();
        log::logger().flush();
        match exit {
            Some(exit) => exit(NOT_READY_EXIT),
            None => unsafe { libc::_exit(NOT_READY_EXIT) },
        }
    }

    pub fn crawler_snapshot(&self) -> Value {
        let profiles: Vec<Value> = self.crawler(|book| {
            book.profiles
                .iter()
                .map(|(id, state)| state.state_entry(id))
                .collect()
        });
        json!({
            "instanceMode": self.crawler_instance(),
            "rulesVersion": self.crawler_rules_version(),
            "profiles": profiles,
        })
    }

    pub(crate) fn crawler_publish(&self) {
        if !self.crawler_instance() {
            return;
        }
        let Some(data_dir) = self.config().data_dir.clone() else {
            return;
        };
        let profiles: serde_json::Map<String, Value> = self.crawler(|book| {
            book.profiles
                .iter()
                .map(|(id, state)| (id.to_string(), state.status_entry()))
                .collect()
        });
        let started = crate::telemetry_events::process_start_ms()
            .map_or_else(status::now_seconds, |ms| ms.div_euclid(1000));
        let file = status::status_file(
            std::process::id(),
            &status::iso(started),
            &self.crawler_rules_version(),
            Value::Object(profiles),
        );
        let Ok(bytes) = serde_json::to_vec_pretty(&file) else {
            return;
        };
        if self.crawler(|book| book.last_written.as_ref() == Some(&bytes)) {
            return;
        }
        match status::write_atomically(&data_dir, &bytes) {
            Ok(()) => self.crawler(|book| book.last_written = Some(bytes)),
            Err(problem) => log::error!("[crawler] the status file didn't write: {problem}"),
        }
    }

    fn crawler_window(&self, profile: EngineProfileId) -> Result<HiddenReservation, String> {
        let engine = self.engine().ok_or("unavailable")?;
        let mut made_error = None;
        self.reserve_hidden(
            profile,
            Purpose::Crawler,
            || match engine.create_window(Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 300.0,
            }) {
                Ok(window) => Some(window),
                Err(problem) => {
                    made_error = Some(problem.to_string());
                    None
                }
            },
            |window| {
                engine
                    .window_command(window, WindowCommand::SetInternal { on: true })
                    .is_ok()
            },
        )
        .ok_or_else(|| made_error.unwrap_or_else(|| "no hidden window".to_owned()))
    }

    fn crawler_page(
        &self,
        profile: &ProfileId,
        id: EngineProfileId,
        window: EngineWindowId,
    ) -> Result<EngineTabId, String> {
        let engine = self.engine().ok_or("unavailable")?;
        let known = self.crawler(|book| book.pages.get(profile).copied());
        if let Some((owner, tab)) = known
            && owner == window
            && engine
                .tabs_for_profile(window, id)
                .map_err(|problem| problem.to_string())?
                .contains(&tab)
            && engine.tab_info(tab).is_ok_and(|info| !info.closed)
        {
            return Ok(tab);
        }
        let tab = engine
            .open_tab(
                window,
                OpenTab {
                    url: bridge::page_url(),
                    profile: id,
                    foreground: true,
                },
            )
            .map_err(|problem| problem.to_string())?;
        self.hidden_tab_added(window, tab);
        self.crawler(|book| book.pages.insert(profile.clone(), (window, tab)));
        Ok(tab)
    }

    fn crawler_close_page(&self, profile: &ProfileId) {
        let page = self.crawler(|book| book.pages.remove(profile));
        if let (Some((_, tab)), Some(engine)) = (page, self.engine()) {
            let _ = engine.tab_command(tab, TabCommand::CloseNow);
        }
    }

    fn crawler_load_extension(
        &self,
        profile: &ProfileId,
        id: EngineProfileId,
    ) -> Result<(), Failure> {
        if self.crawler(|book| {
            book.profiles
                .get(profile)
                .is_some_and(|s| s.extension_loaded)
        }) {
            return Ok(());
        }
        let (path, expected) = self
            .crawler_extension()
            .ok_or_else(|| other("the crawler extension isn't in the app bundle"))?;
        let engine = self
            .engine()
            .ok_or_else(|| other("the engine isn't running"))?;
        match engine
            .load_component_extension(id, &path.to_string_lossy())
            .block()
        {
            Ok(Some(loaded)) if loaded == expected => {
                self.crawler(|book| {
                    if let Some(state) = book.profiles.get_mut(profile) {
                        state.extension_loaded = true;
                    }
                });
                Ok(())
            }
            other_result => Err(other(format!(
                "the crawler extension didn't load ({})",
                match other_result {
                    Ok(Some(loaded)) => loaded,
                    Ok(None) => "no id".to_owned(),
                    Err(problem) => problem.to_string(),
                }
            ))),
        }
    }

    fn crawler_tabs_of(&self, id: EngineProfileId) -> Vec<EngineTabId> {
        let Some(engine) = self.engine() else {
            return Vec::new();
        };
        let mut windows: Vec<EngineWindowId> = self
            .bridge
            .lock()
            .windows
            .iter()
            .map(|(_, window)| *window)
            .collect();
        windows.extend(self.hidden(|book| book.windows_of(Some(id), None)));
        windows.sort_by_key(|window| window.get());
        windows.dedup();
        let mut tabs: Vec<EngineTabId> = windows
            .into_iter()
            .filter_map(|window| engine.tabs_for_profile(window, id).ok())
            .flatten()
            .collect();
        tabs.sort_by_key(|tab| tab.get());
        tabs.dedup();
        tabs
    }

    pub(crate) fn note_crawler_event(&self, event: &EngineEvent) {
        if self.crawler(|book| book.selftests.is_empty()) {
            return;
        }
        let (tab, outcome) = match event {
            EngineEvent::LoadFailed {
                tab,
                code,
                description,
                ..
            } => (*tab, selftest::on_load_failed(*code, description)),
            EngineEvent::DocumentCommitted { tab } => {
                let outcome = self
                    .engine()
                    .and_then(|engine| engine.tab_info(*tab).ok())
                    .and_then(|info| selftest::on_commit(&info.url, info.committed_http_status));
                (*tab, outcome)
            }
            EngineEvent::TabWillClose { tab } => (*tab, Some(selftest::on_closed())),
            EngineEvent::RendererGone { tab, status, .. } => {
                (*tab, Some(selftest::on_renderer_gone(status)))
            }
            _ => return,
        };
        let Some(outcome) = outcome else {
            return;
        };
        if let Some((_, answer)) = self.crawler(|book| book.selftests.remove(&tab)) {
            let _ = answer.send(outcome);
        }
    }

    fn crawler_poll_stats(&self) {
        if self.crawler(|book| std::mem::replace(&mut book.polling, true)) {
            return;
        }
        let me = self.weak();
        self.spawn(async move {
            loop {
                let _ = delay(STATS_EVERY).await;
                let Ok(coordinator) = upgrade(&me) else {
                    return;
                };
                let ready: Vec<(ProfileId, u64)> = coordinator.crawler(|book| {
                    book.profiles
                        .iter()
                        .filter(|(_, state)| state.ready)
                        .filter_map(|(id, _)| Some((id.clone(), book.queues.generation(id)?)))
                        .collect()
                });
                if ready.is_empty() {
                    coordinator.crawler(|book| book.polling = false);
                    return;
                }
                drop(coordinator);
                for (profile, token) in ready {
                    let read = call(
                        &me,
                        &profile,
                        Step {
                            token,
                            request: None,
                        },
                        bridge::STATS_EXPRESSION.to_owned(),
                    )
                    .await;
                    let Ok(coordinator) = upgrade(&me) else {
                        return;
                    };
                    let counts = match read {
                        Ok(stats) => bridge::blocked_counts(&stats),
                        Err(problem) => {
                            if problem != STALE {
                                log::info!(
                                    "[crawler] profile \"{profile}\": stats failed: {problem}"
                                );
                            }
                            None
                        }
                    };
                    let changed = counts.is_some_and(|counts| {
                        coordinator.crawler(|book| {
                            book.profiles.get_mut(&profile).is_some_and(|state| {
                                let changed = state.blocked != counts;
                                state.blocked = counts;
                                changed
                            })
                        })
                    });
                    if changed {
                        coordinator.crawler_publish();
                    }
                }
            }
        });
    }

    pub fn crawler_reset(
        &self,
        profile: &ProfileId,
    ) -> Result<oneshot::Receiver<Result<Value, String>>, String> {
        let work = self.crawler_reset_work(profile)?;
        let (answer, reply) = oneshot::channel();
        self.spawn(async move {
            let _ = answer.send(work.await);
        });
        Ok(reply)
    }

    fn crawler_reset_work(
        &self,
        profile: &ProfileId,
    ) -> Result<impl std::future::Future<Output = Result<Value, String>> + 'static, String> {
        if !self.crawler_instance() {
            return Err(super::EVERYDAY_REFUSAL.into());
        }
        let checked = self.crawler(|book| {
            let state = book.profiles.get(profile)?;
            Some((
                state.containing,
                state.extension_loaded,
                state.engine,
                book.queues.generation(profile),
                state.name.clone(),
                state.engine_folder.clone(),
            ))
        });
        let Some((containing, loaded, id, Some(before), name, folder)) = checked else {
            return Err(format!("{profile} isn't a crawler profile that has loaded"));
        };
        if containing {
            return Err(
                "crawler mode is still clearing this profile; try again in a moment".into(),
            );
        }
        if !loaded {
            return Err("the crawler extension isn't loaded in this profile".into());
        }
        let me = self.weak();
        let profile = profile.clone();
        Ok(async move {
            let confirmed = within(
                Box::pin(call(
                    &me,
                    &profile,
                    Step {
                        token: before,
                        request: None,
                    },
                    bridge::fail_closed_expression(),
                )),
                FAIL_CLOSED_DEADLINE,
            )
            .await;
            match confirmed {
                None => {
                    return Err(format!(
                        "the block-everything rule wasn't confirmed within {} s; nothing was cleared",
                        FAIL_CLOSED_DEADLINE.as_secs()
                    ));
                }
                Some(Err(problem)) => {
                    return Err(format!(
                        "the block-everything rule didn't apply ({problem}); nothing was cleared"
                    ));
                }
                Some(Ok(_)) => {}
            }
            let coordinator = upgrade(&me)?;
            let token = coordinator.crawler(|book| {
                if !book.queues.live(&profile, before) {
                    return None;
                }
                let token = book.queues.begin(&profile);
                let state = book.profiles.get_mut(&profile)?;
                state.block_all = true;
                state.not_ready(None, "clearing crawler data", "clearing crawler data");
                Some(token)
            });
            let Some(token) = token else {
                return Err("crawler mode changed while clearing".into());
            };
            coordinator.crawler_publish();
            drop(coordinator);
            if let Err(problem) = contain(&me, &profile, id).await {
                if let Ok(coordinator) = upgrade(&me) {
                    coordinator.crawler_keep_blocked(&profile, token, &problem);
                }
                return Err(problem);
            }
            let coordinator = upgrade(&me)?;
            if !coordinator.crawler(|book| book.queues.live(&profile, token)) {
                return Err("crawler mode changed while clearing".into());
            }
            log::info!("[crawler] profile \"{profile}\": crawler data cleared; checking it again");
            coordinator.crawler_start(profile.clone(), id);
            Ok(
                json!({"ok": true, "profile": profile.as_str(), "name": name, "engineProfile": folder}),
            )
        })
    }

    fn crawler_keep_blocked(&self, profile: &ProfileId, token: u64, problem: &str) {
        let kept = self.crawler(|book| {
            if !book.queues.live(profile, token) {
                return false;
            }
            if let Some(state) = book.profiles.get_mut(profile) {
                state.not_ready(Some(Reason::Other), problem, "crawler mode isn't ready");
            }
            true
        });
        if kept {
            log::warn!(
                "[crawler] profile \"{profile}\": {problem}; it stays blocked and not ready"
            );
            self.crawler_publish();
        }
    }

    pub fn crawler_test(&self, action: &str, seconds: Option<i64>) -> Result<Value, String> {
        if !self.crawler_instance() {
            return Err(super::EVERYDAY_REFUSAL.into());
        }
        if !crate::cli::test_hooks_allowed(self.config().scratch) {
            return Err("crawler.test works only in a test instance".into());
        }
        match action {
            "failNextBridge" => self.crawler(|book| book.fail_next_bridge = true),
            "retryNextBridge" => self.crawler(|book| book.retry_next_bridge = true),
            "fail" => {
                let all: Vec<(ProfileId, u64)> = self.crawler(|book| {
                    book.profiles
                        .keys()
                        .filter_map(|id| Some((id.clone(), book.queues.generation(id)?)))
                        .collect()
                });
                for (profile, token) in all {
                    self.crawler_fail(&profile, token, Reason::Other, "failed by a test".into());
                }
            }
            "reconfigure" => self.crawler_reconfigure_all(),
            "clock" => {
                self.crawler(|book| book.clock_offset = seconds.unwrap_or(0).max(0));
                self.crawler_reconfigure_all();
            }
            "logRules" => {
                let all: Vec<(ProfileId, u64)> = self.crawler(|book| {
                    book.profiles
                        .keys()
                        .filter_map(|id| Some((id.clone(), book.queues.generation(id)?)))
                        .collect()
                });
                let me = self.weak();
                self.spawn(async move {
                    for (profile, token) in all {
                        let rules = call(
                            &me,
                            &profile,
                            Step {
                                token,
                                request: None,
                            },
                            bridge::LOG_RULES_EXPRESSION.to_owned(),
                        )
                        .await;
                        log::info!("[crawler] test: profile \"{profile}\" session rules {rules:?}");
                    }
                });
            }
            _ => return Err(format!("crawler.test doesn't know {action}")),
        }
        Ok(json!({"ok": true, "action": action}))
    }

    fn crawler_reconfigure_all(&self) {
        let ready: Vec<(ProfileId, u64)> = self.crawler(|book| {
            book.profiles
                .iter()
                .filter(|(_, state)| state.ready && !state.containing)
                .filter_map(|(id, _)| Some((id.clone(), book.queues.generation(id)?)))
                .collect()
        });
        for (profile, token) in ready {
            let me = self.weak();
            self.spawn(async move {
                if let Err(problem) = configure(&me, &profile, token, None).await
                    && let Ok(coordinator) = upgrade(&me)
                {
                    coordinator.crawler_fail(&profile, token, Reason::ConfigureFailed, problem);
                }
            });
        }
    }

    fn crawler_schedule_expiry(&self, profile: &ProfileId, earliest: Option<i64>) {
        let timer = self.crawler(|book| {
            book.profiles.get_mut(profile).map(|state| {
                state.expiry_timer += 1;
                state.expiry_timer
            })
        });
        let (Some(timer), Some(expires)) = (timer, earliest) else {
            return;
        };
        let wait = (expires - self.crawler_now() - signatures::EXPIRY_MARGIN_SECONDS).max(0);
        let me = self.weak();
        let profile = profile.clone();
        self.spawn(async move {
            let _ = delay(Duration::from_secs(wait as u64)).await;
            let Ok(coordinator) = upgrade(&me) else {
                return;
            };
            let current = coordinator.crawler(|book| {
                let state = book.profiles.get(&profile)?;
                (state.expiry_timer == timer).then(|| {
                    (
                        book.queues.generation(&profile),
                        state.ready && !state.containing,
                        state.block_all,
                    )
                })
            });
            let Some((Some(token), ready, block_all)) = current else {
                return;
            };
            log::info!(
                "[crawler] profile \"{profile}\": a Shopify signature expires within {} s; it stops being sent",
                signatures::EXPIRY_MARGIN_SECONDS
            );
            drop(coordinator);
            if ready {
                let cleared = configure(&me, &profile, token, Some(Vec::new())).await;
                let result = match cleared {
                    Ok(()) => configure(&me, &profile, token, None).await,
                    Err(problem) => Err(problem),
                };
                if let Err(problem) = result
                    && let Ok(coordinator) = upgrade(&me)
                {
                    coordinator.crawler_fail(&profile, token, Reason::ConfigureFailed, problem);
                }
                return;
            }
            let removed = call(
                &me,
                &profile,
                Step {
                    token,
                    request: None,
                },
                bridge::remove_signature_rules_expression().to_owned(),
            )
            .await;
            let Ok(coordinator) = upgrade(&me) else {
                return;
            };
            coordinator.crawler(|book| {
                if let Some(state) = book.profiles.get_mut(&profile) {
                    state.shopify = state.shopify.iter().map(|s| s.withheld("expired")).collect();
                }
            });
            coordinator.crawler_publish();
            if let Err(problem) = removed
                && !block_all
            {
                coordinator.crawler_terminate(&format!(
                    "an expiring signature couldn't be removed ({problem}) and nothing blocks it"
                ));
            }
        });
    }
}

async fn activate(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    id: EngineProfileId,
    token: u64,
) -> Result<(), Failure> {
    let coordinator = upgrade(me).map_err(other)?;
    let engine = coordinator
        .engine()
        .ok_or_else(|| other("the engine isn't running"))?;
    let launch = coordinator
        .crawler_launch()
        .ok_or_else(|| other("crawler mode is off"))?;
    drop(coordinator);
    let clear = engine.clear_browsing_data(
        id,
        &[BrowsingDataKind::SiteData, BrowsingDataKind::Cache],
        None,
    );
    match within(clear, CLEAR_DEADLINE).await {
        Some(Ok(())) => {}
        Some(Err(problem)) => {
            return Err(other(format!(
                "its site data couldn't be cleared ({problem})"
            )));
        }
        None => {
            return Err((
                Reason::Timeout,
                format!(
                    "its site data wasn't cleared within {} s",
                    CLEAR_DEADLINE.as_secs()
                ),
            ));
        }
    }
    let coordinator = upgrade(me).map_err(other)?;
    if !coordinator.crawler(|book| book.queues.live(profile, token)) {
        return Err(other(STALE));
    }
    log::info!("[crawler] profile \"{profile}\": started from cleared site data");
    coordinator.crawler_load_extension(profile, id)?;
    drop(coordinator);
    let step = Step {
        token,
        request: None,
    };
    let enabled = call(
        me,
        profile,
        step,
        bridge::rulesets_expression(launch.rules_fail),
    )
    .await
    .map_err(|problem| (Reason::ConfigureFailed, problem))?;
    log::info!(
        "[crawler] profile \"{profile}\": rulesets on: {}",
        bridge::enabled_rulesets(&enabled).join(", ")
    );
    configure(me, profile, token, None)
        .await
        .map_err(|problem| (Reason::ConfigureFailed, problem))?;
    run_selftest(me, profile, id, token).await?;
    let released = call(me, profile, step, bridge::release_until_ready_expression())
        .await
        .map_err(|problem| (Reason::ConfigureFailed, problem))?;
    bridge::released_until_ready(&released).map_err(|problem| (Reason::ConfigureFailed, problem))
}

async fn run_selftest(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    id: EngineProfileId,
    token: u64,
) -> Result<(), Failure> {
    let coordinator = upgrade(me).map_err(other)?;
    if !coordinator.crawler(|book| book.queues.live(profile, token)) {
        return Err(other(STALE));
    }
    let engine = coordinator
        .engine()
        .ok_or_else(|| other("the engine isn't running"))?;
    let reservation = coordinator.crawler_window(id).map_err(other)?;
    let tab = engine
        .open_tab(
            reservation.window,
            OpenTab {
                url: selftest::URL.to_owned(),
                profile: id,
                foreground: true,
            },
        )
        .map_err(|problem| other(format!("the self-test tab didn't open ({problem})")))?;
    coordinator.hidden_tab_added(reservation.window, tab);
    let (answer, outcome) = oneshot::channel();
    coordinator.crawler(|book| book.selftests.insert(tab, (profile.clone(), answer)));
    drop(coordinator);
    let outcome = match within(outcome, SELFTEST_DEADLINE).await {
        Some(Ok(outcome)) => outcome,
        Some(Err(_)) => Outcome::Failed(Reason::Other, "the self-test was cancelled".into()),
        None => Outcome::Failed(
            Reason::Timeout,
            format!(
                "the self-test page neither loaded nor failed in {} s",
                SELFTEST_DEADLINE.as_secs()
            ),
        ),
    };
    if let Ok(coordinator) = upgrade(me) {
        coordinator.crawler(|book| book.selftests.remove(&tab));
        if engine.tab_info(tab).is_ok_and(|info| !info.closed) {
            let _ = engine.tab_command(tab, TabCommand::CloseNow);
        }
    }
    drop(reservation);
    match outcome {
        Outcome::Passed => Ok(()),
        Outcome::Failed(reason, detail) => Err((reason, detail)),
    }
}

async fn configure(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    token: u64,
    explicit: Option<Vec<Signature>>,
) -> Result<(), String> {
    let step = upgrade(me)?.crawler(|book| book.queues.configure_step(profile, token));
    let build = move |coordinator: &AppCoordinator| -> Result<(String, Plan), String> {
        let launch = coordinator.crawler_launch().ok_or("crawler mode is off")?;
        let entries = match explicit {
            Some(entries) => entries,
            None => launch.signatures.clone()?,
        };
        let now = coordinator.crawler_now();
        let page_open = coordinator.crawler_net_log_page_open();
        let mut not_sent = HashMap::new();
        let mut sendable = Vec::new();
        for entry in &entries {
            match signatures::withheld_because(entry, now, launch.net_log, page_open) {
                Some(why) => {
                    not_sent.insert(entry.domain.clone(), why);
                }
                None => sendable.push(json!({
                    "domain": entry.domain,
                    "signatureInput": entry.signature_input,
                    "signature": entry.signature,
                })),
            }
        }
        let config = json!({
            "navigationHeader": launch.navigation_header(),
            "shopify": sendable,
        });
        let count = sendable.len();
        Ok((
            bridge::configure_expression(&config),
            Plan {
                entries,
                sendable: count,
                not_sent,
            },
        ))
    };
    let (reply, plan) = match call_built(me, profile, step, build).await {
        Err(problem) if problem == SUPERSEDED => return Ok(()),
        Err(problem) => return Err(problem),
        Ok(done) => done,
    };
    let Configured {
        session_rules,
        signed,
    } = bridge::configured(&reply)?;
    let expected = 1 + plan.sendable as i64;
    let coordinator = upgrade(me)?;
    let live = coordinator.crawler(|book| {
        if !book.queues.live(profile, token) {
            return false;
        }
        if let Some(state) = book.profiles.get_mut(profile) {
            state.block_all = false;
            state.navigation_header = session_rules == expected;
            state.shopify = shopify_statuses(&plan.entries, &signed, &plan.not_sent);
        }
        true
    });
    if !live {
        return Ok(());
    }
    if session_rules != expected {
        return Err(format!(
            "configure answered {session_rules} session rules, expected {expected}"
        ));
    }
    coordinator.crawler_schedule_expiry(profile, earliest_installed_expiry(&plan.entries, &signed));
    coordinator.crawler_publish();
    Ok(())
}

async fn call(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    step: Step,
    expression: String,
) -> Result<Value, String> {
    call_built(me, profile, step, move |_| Ok((expression, ())))
        .await
        .map(|(value, ())| value)
}

async fn call_built<T>(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    step: Step,
    build: impl FnOnce(&AppCoordinator) -> Result<(String, T), String>,
) -> Result<(Value, T), String> {
    let turn = upgrade(me)?.crawler(|book| book.queues.turn(profile));
    let _turn = turn.lock().await;
    let coordinator = upgrade(me)?;
    if let Some(refusal) = coordinator
        .crawler(|book| book.queues.verdict(profile, step))
        .refusal()
    {
        log::info!("[crawler] profile \"{profile}\": dropped a crawler step ({refusal})");
        return Err(refusal.to_owned());
    }
    let (expression, extra) = build(&coordinator)?;
    drop(coordinator);
    let script = bridge::script(5_000, &expression);
    let mut deadline = Instant::now() + CALL_DEADLINE;
    let mut held: Option<HiddenReservation> = None;
    loop {
        let coordinator = upgrade(me)?;
        if let Some(refusal) = coordinator
            .crawler(|book| book.queues.verdict(profile, step))
            .refusal()
        {
            return Err(refusal.to_owned());
        }
        if Instant::now() >= deadline {
            return Err("the crawler call timed out".into());
        }
        if coordinator.crawler(|book| std::mem::take(&mut book.fail_next_bridge)) {
            return Err("failed (test)".into());
        }
        if coordinator.crawler(|book| std::mem::take(&mut book.retry_next_bridge)) {
            log::info!(
                "[crawler] test: the bridge call gets a retriable error and retries in {:.1} s",
                TEST_RETRY_AFTER.as_secs_f64()
            );
            drop(coordinator);
            let _ = delay(TEST_RETRY_AFTER).await;
            deadline += TEST_RETRY_AFTER;
            continue;
        }
        let id = coordinator
            .crawler(|book| book.profiles.get(profile).map(|state| state.engine))
            .ok_or("the profile went")?;
        if held
            .as_ref()
            .is_some_and(|reservation| !coordinator.hidden_window_open(reservation.window))
        {
            held = None;
        }
        if held.is_none() {
            held = Some(coordinator.crawler_window(id)?);
        }
        let window = held
            .as_ref()
            .map(|reservation| reservation.window)
            .ok_or("no hidden window")?;
        let tab = coordinator.crawler_page(profile, id, window)?;
        drop(coordinator);
        let attempt = match page_loaded(me, tab).await {
            Ok(()) => {
                let coordinator = upgrade(me)?;
                let left = deadline.saturating_duration_since(Instant::now());
                let reply = coordinator.evaluate_engine_tab(
                    tab,
                    &script,
                    Some(left + Duration::from_secs(2)),
                );
                drop(coordinator);
                match reply.await {
                    Some(answer) => crate::content_blocker::scripts::answer(Some(answer)),
                    None => Err("no answer".to_owned()),
                }
            }
            Err(problem) => Err(problem),
        };
        match attempt {
            Ok(value) => return Ok((value, extra)),
            Err(problem)
                if bridge::retriable(&problem) && Instant::now() + RETRY_AFTER < deadline =>
            {
                if let Ok(coordinator) = upgrade(me) {
                    coordinator.crawler_close_page(profile);
                }
                let _ = delay(RETRY_AFTER).await;
            }
            Err(problem) => return Err(problem),
        }
    }
}

async fn page_loaded(me: &Weak<AppCoordinator>, tab: EngineTabId) -> Result<(), String> {
    let origin = bridge::origin();
    let started = Instant::now();
    loop {
        let engine = upgrade(me)?.engine().ok_or("unavailable")?;
        let info = engine.tab_info(tab).map_err(|_| "closed".to_owned())?;
        if info.closed {
            return Err("closed".into());
        }
        let on_page = info.url.starts_with(&origin);
        if on_page && !info.loading {
            return Ok(());
        }
        if !info.url.is_empty() && !on_page && !info.loading {
            return Err(format!("not the extension page: {}", info.url));
        }
        if started.elapsed() > PAGE_LOAD_LIMIT {
            return Err("the crawler page didn't load".into());
        }
        let _ = delay(Duration::from_millis(50)).await;
    }
}

async fn contain(
    me: &Weak<AppCoordinator>,
    profile: &ProfileId,
    id: EngineProfileId,
) -> Result<(), String> {
    let coordinator = upgrade(me)?;
    let engine = coordinator.engine().ok_or("the engine isn't running")?;
    coordinator.crawler(|book| {
        if let Some(state) = book.profiles.get_mut(profile) {
            state.containing = true;
        }
        book.selftests.retain(|_, (owner, _)| owner != profile);
    });
    coordinator.crawler_close_page(profile);
    let tabs = coordinator.crawler_tabs_of(id);
    drop(coordinator);
    for tab in &tabs {
        let _ = engine.tab_command(*tab, TabCommand::CloseNow);
    }
    let started = Instant::now();
    let left = loop {
        let left = tabs
            .iter()
            .filter(|tab| match engine.tab_info(**tab) {
                Ok(info) => !info.closed,
                Err(problem) => !problem.is_gone(),
            })
            .count();
        if left == 0 || started.elapsed() >= CLOSE_DEADLINE {
            break left;
        }
        let _ = delay(CLOSE_POLL).await;
    };
    log::info!(
        "[crawler] profile \"{profile}\": closed its {} tabs ({left} still unloading at the deadline); clearing its site data",
        tabs.len()
    );
    let clear = engine.clear_browsing_data(
        id,
        &[BrowsingDataKind::SiteData, BrowsingDataKind::Cache],
        None,
    );
    let cleared = within(clear, CLEAR_DEADLINE).await;
    let problem = if left > 0 {
        Some(format!(
            "{left} of its pages didn't close within {} s",
            CLOSE_DEADLINE.as_secs()
        ))
    } else {
        match cleared {
            Some(Ok(())) => None,
            Some(Err(problem)) => Some(format!("its site data couldn't be cleared ({problem})")),
            None => Some(format!(
                "its site data wasn't cleared within {} s",
                CLEAR_DEADLINE.as_secs()
            )),
        }
    };
    let coordinator = upgrade(me)?;
    let block_all = coordinator.crawler(|book| {
        book.profiles.get_mut(profile).is_some_and(|state| {
            state.containing = false;
            state.block_all
        })
    });
    match problem {
        Some(problem) if !block_all => {
            coordinator.crawler_terminate(&format!(
                "{problem}, and its block-everything rule didn't apply"
            ));
            Err(problem)
        }
        Some(problem) => Err(problem),
        None => Ok(()),
    }
}
