use std::collections::HashMap;
use std::rc::Rc;

use ardia_engine::NativeWindowHandle;
use ardia_state::engines::{self, mode_engine_for, tab_engine};
use ardia_state::model::PageEngine;
use ardia_state::windows::{Toast, ToastKind, WindowKind};
use ardia_state::{Action, BrowserState, TabId, WindowId};

use crate::coordinator::AppCoordinator;
use crate::menu_bridge::CommandOutcome;
use crate::webkit::page::{self, DeviceLook};
use crate::window_frames::{self, Rect};

pub const IPHONE_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1";
pub const IPHONE_PAGE: [f64; 2] = [402.0, 874.0];
pub const NEEDS_WEBKIT_TOAST: &str =
    "Show as iPhone needs WebKit\nSet Engine to Automatic or WebKit in Settings.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Desktop,
    Closed,
    Moved,
    TabChanged,
    LeftWebKit,
    Refused,
}

#[derive(Clone, Debug)]
struct Session {
    generation: u64,
    tab: TabId,
    engine: Option<PageEngine>,
    was: PageEngine,
    frame: Option<Rect>,
    scale: f64,
    settled: bool,
}

#[derive(Default)]
pub struct IphoneBook {
    sessions: HashMap<WindowId, Session>,
    next: u64,
}

impl IphoneBook {
    pub fn shown(&self, window: &WindowId) -> bool {
        self.sessions.contains_key(window)
    }

    pub fn look_for(&self, tab: &TabId) -> Option<DeviceLook> {
        self.sessions
            .values()
            .find(|session| session.tab == *tab)
            .map(|session| DeviceLook {
                user_agent: IPHONE_USER_AGENT.to_owned(),
                scale: session.scale,
            })
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    fn holds(&self, window: &WindowId, tab: &TabId, generation: u64) -> bool {
        self.sessions
            .get(window)
            .is_some_and(|session| session.generation == generation && session.tab == *tab)
    }
}

pub fn end_cause(
    state: &BrowserState,
    window: &WindowId,
    tab: &TabId,
    settled: bool,
) -> Option<End> {
    let listed = state.tab(tab.as_str());
    if state.window(window.as_str()).is_none() {
        return Some(if listed.is_some() {
            End::Moved
        } else {
            End::Closed
        });
    }
    let Some(listed) = listed else {
        return Some(End::TabChanged);
    };
    if listed.window_id != *window {
        return Some(End::Moved);
    }
    if state.active_tab(window.as_str()).map(|active| &active.id) != Some(tab) {
        return Some(End::TabChanged);
    }
    if settled && tab_engine(state, tab.as_str()) != PageEngine::Webkit {
        return Some(End::LeftWebKit);
    }
    None
}

impl AppCoordinator {
    pub fn little_iphone_shown(&self, window: &WindowId) -> bool {
        self.bridge.lock().iphone.shown(window)
    }

    pub(crate) fn little_iphone_look(&self, tab: &TabId) -> Option<DeviceLook> {
        self.bridge.lock().iphone.look_for(tab)
    }

    pub(crate) fn little_iphone_available(
        &self,
        state: &BrowserState,
        window: Option<&WindowId>,
    ) -> bool {
        let Some(window) = window else {
            return false;
        };
        if self.little_iphone_shown(window) {
            return true;
        }
        self.offers_webkit()
            && state
                .window(window.as_str())
                .is_some_and(|w| w.kind == WindowKind::LittleArdia)
            && state
                .active_tab(window.as_str())
                .is_some_and(|tab| engines::shows_as_iphone(engines::current_url(tab)))
    }

    pub(crate) fn toggle_little_iphone(
        &self,
        window: Option<WindowId>,
    ) -> Result<CommandOutcome, String> {
        let window = window.ok_or("there's no window to show as an iPhone")?;
        if self.little_iphone_shown(&window) {
            self.end_little_iphone(&window, End::Desktop);
            return Ok(CommandOutcome::Ran);
        }
        self.start_little_iphone(window)
            .map(|()| CommandOutcome::Ran)
    }

    fn start_little_iphone(&self, window: WindowId) -> Result<(), String> {
        let state = self.store().snapshot();
        if state
            .window(window.as_str())
            .is_none_or(|w| w.kind != WindowKind::LittleArdia)
        {
            return Err("Show as iPhone works in Little Ardia windows".into());
        }
        if !self.offers_webkit() {
            return Err("Show as iPhone needs WebKit, which this Ardia doesn't have".into());
        }
        let listed = state
            .active_tab(window.as_str())
            .ok_or("Little Ardia has no page to show as an iPhone")?;
        let url = engines::current_url(listed).to_owned();
        if !engines::shows_as_iphone(&url) {
            return Err("Show as iPhone works on web pages".into());
        }
        if mode_engine_for(&state, listed, &url).is_some_and(|only| only != PageEngine::Webkit) {
            self.tell_iphone_needs_webkit(&window);
            return Err("the Engine setting keeps this page in Chromium".into());
        }
        let tab = listed.id.clone();
        let was = tab_engine(&state, tab.as_str());
        let (frame, scale) = self.fit_iphone_frame(&window, &state);
        let generation = {
            let mut bridge = self.bridge.lock();
            let book = &mut bridge.iphone;
            book.next += 1;
            let generation = book.next;
            book.sessions.insert(
                window.clone(),
                Session {
                    generation,
                    tab: tab.clone(),
                    engine: listed.engine,
                    was,
                    frame,
                    scale,
                    settled: was == PageEngine::Webkit,
                },
            );
            generation
        };
        ardia_telemetry::counts::count("little_ardia_iphone_on");
        self.touch(window.clone());
        self.mark_dirty();
        if was == PageEngine::Webkit {
            page::set_device(&tab, self.little_iphone_look(&tab).as_ref());
            page::reload(&tab, false);
            return Ok(());
        }
        let holds: crate::webkit::tabs::RoutedHere = {
            let window = window.clone();
            let tab = tab.clone();
            Rc::new(move |app: &AppCoordinator, _: &str| {
                app.bridge.lock().iphone.holds(&window, &tab, generation)
            })
        };
        match self.switch_engine_routed(&tab, PageEngine::Webkit, None, true, Some(holds), None) {
            Some(work) => {
                let me = self.weak();
                self.spawn(async move {
                    let moved = work.await;
                    if let Some(me) = me.upgrade() {
                        me.little_iphone_switched(&window, generation, moved);
                    }
                });
                Ok(())
            }
            None => {
                self.end_little_iphone(&window, End::Refused);
                Err("this page can't move to WebKit right now".into())
            }
        }
    }

    fn little_iphone_switched(&self, window: &WindowId, generation: u64, moved: bool) {
        let current = {
            let mut bridge = self.bridge.lock();
            match bridge.iphone.sessions.get_mut(window) {
                Some(session) if session.generation == generation => {
                    session.settled |= moved;
                    true
                }
                _ => false,
            }
        };
        if current && !moved {
            self.end_little_iphone(window, End::Refused);
        }
    }

    pub(crate) fn settle_little_iphones(&self, state: &BrowserState) {
        let sessions: Vec<(WindowId, TabId, bool)> = {
            let bridge = self.bridge.lock();
            if bridge.iphone.is_empty() {
                return;
            }
            bridge
                .iphone
                .sessions
                .iter()
                .map(|(window, session)| (window.clone(), session.tab.clone(), session.settled))
                .collect()
        };
        for (window, tab, settled) in sessions {
            if let Some(cause) = end_cause(state, &window, &tab, settled) {
                self.end_little_iphone(&window, cause);
            }
        }
    }

    pub(crate) fn end_little_iphone(&self, window: &WindowId, cause: End) {
        let Some(session) = self.bridge.lock().iphone.sessions.remove(window) else {
            return;
        };
        log::info!("{window} shows as a desktop again ({cause:?})");
        self.touch(window.clone());
        self.mark_dirty();
        let state = self.store().snapshot();
        if cause != End::Closed && state.window(window.as_str()).is_some() {
            self.restore_iphone_frame(window, session.frame);
        }
        if cause == End::Closed || state.tab(session.tab.as_str()).is_none() {
            return;
        }
        self.restore_iphone_page(&state, &session, cause);
    }

    fn restore_iphone_page(&self, state: &BrowserState, session: &Session, cause: End) {
        let tab = &session.tab;
        page::set_device(tab, None);
        let now = tab_engine(state, tab.as_str());
        if session.was == PageEngine::Webkit {
            if now == PageEngine::Webkit && cause != End::LeftWebKit {
                page::reload(tab, false);
            }
            return;
        }
        if now != PageEngine::Webkit {
            self.put_engine_back(tab, session.engine);
            return;
        }
        if let Some(work) = self.switch_engine(tab, session.was, None, false) {
            let me = self.weak();
            let tab = tab.clone();
            let engine = session.engine;
            self.spawn(async move {
                if work.await
                    && let Some(me) = me.upgrade()
                {
                    me.put_engine_back(&tab, engine);
                }
            });
        }
    }

    fn put_engine_back(&self, tab: &TabId, engine: Option<PageEngine>) {
        let differs = self
            .store()
            .snapshot()
            .tab(tab.as_str())
            .is_some_and(|listed| listed.engine != engine);
        if differs {
            self.dispatch_quietly(Action::SetEngine {
                tab: tab.clone(),
                engine,
            });
        }
    }

    fn little_native(&self, window: &WindowId) -> Option<NativeWindowHandle> {
        let engine_window = self.engine_window(window)?;
        Some(self.hosted_native_window(engine_window)?.handle())
    }

    fn fit_iphone_frame(&self, window: &WindowId, state: &BrowserState) -> (Option<Rect>, f64) {
        let Some(handle) = self.little_native(window) else {
            return (None, 1.0);
        };
        let Some((current, visible)) = window_frames::shown_frame(handle) else {
            return (None, 1.0);
        };
        let inset = f64::from(state.settings.page_frame_inset(false, false));
        let chrome = [
            2.0 * inset,
            f64::from(ardia_theme::layout::LITTLE_ARDIA_BAR_HEIGHT) + inset,
        ];
        let (frame, scale) = window_frames::device_frame(visible, current, IPHONE_PAGE, chrome);
        if let Some(size) = window_frames::set_frame(handle, frame) {
            window_frames::refit(handle, size);
        }
        (Some(current), scale)
    }

    fn restore_iphone_frame(&self, window: &WindowId, frame: Option<Rect>) {
        let (Some(frame), Some(handle)) = (frame, self.little_native(window)) else {
            return;
        };
        if let Some(size) = window_frames::set_frame(handle, frame) {
            window_frames::refit(handle, size);
        }
    }

    fn tell_iphone_needs_webkit(&self, window: &WindowId) {
        self.dispatch_quietly(Action::PushToast {
            window: window.clone(),
            toast: Toast {
                id: 0,
                kind: ToastKind::Info,
                message: NEEDS_WEBKIT_TOAST.into(),
                action: Some(crate::webkit::tabs::OPEN_SETTINGS.into()),
                icon: Some("iphone".into()),
                created_at: ardia_state::Millis::default(),
                expires_at: None,
            },
        });
    }
}

#[cfg(test)]
mod tests {
    use ardia_state::model::Frame;
    use ardia_state::settings::SettingsPatch;

    use super::*;
    use crate::race_lab::{Lab, LabOptions, set_offers_webkit};

    struct WebKitOffered(#[allow(dead_code)] parking_lot::MutexGuard<'static, ()>);

    impl Drop for WebKitOffered {
        fn drop(&mut self) {
            set_offers_webkit(false);
        }
    }

    fn webkit_lab() -> (WebKitOffered, Lab) {
        let offered = WebKitOffered(crate::control_tabs::HOLD_TESTS.lock());
        set_offers_webkit(true);
        let lab = Lab::new(LabOptions {
            telemetry: true,
            ..LabOptions::default()
        });
        lab.app.dispatch_quietly(Action::UpdateSettings {
            patch: SettingsPatch::new().set("engineSwitchCarriesSiteData", false),
            from_sync: false,
        });
        lab.settle();
        (offered, lab)
    }

    fn little(lab: &Lab, url: &str) -> (WindowId, TabId) {
        let window = lab
            .app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::LittleArdia,
                profile: None,
                url: Some(url.into()),
                frame: None,
            })
            .expect("a Little Ardia window")
            .window
            .expect("its id");
        lab.settle();
        let tab = lab
            .state()
            .active_tab(window.as_str())
            .map(|tab| tab.id.clone())
            .expect("its page");
        (window, tab)
    }

    fn toggle(lab: &Lab, window: &WindowId) -> Result<CommandOutcome, String> {
        lab.app
            .run_command_at("showAsIphone", None, Some(window.clone()), None)
    }

    fn engine(lab: &Lab, tab: &TabId) -> PageEngine {
        tab_engine(&lab.state(), tab.as_str())
    }

    fn agent(lab: &Lab, tab: &TabId) -> Option<String> {
        lab.app.little_iphone_look(tab).map(|look| look.user_agent)
    }

    fn turned_on() -> u64 {
        ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
            .get("little_ardia_iphone_on")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    }

    fn shown_on_webkit(lab: &Lab, window: &WindowId, tab: &TabId) {
        toggle(lab, window).expect("Show as iPhone runs");
        lab.settle_until("the page moves to WebKit", |lab| {
            engine(lab, tab) == PageEngine::Webkit
        });
    }

    #[test]
    fn show_as_iphone_moves_only_this_page_to_webkit_with_the_iphone_agent() {
        let (_offered, lab) = webkit_lab();
        let (window, tab) = little(&lab, "https://phone.example/a");
        let (other_window, other) = little(&lab, "https://phone.example/b");
        assert_eq!(engine(&lab, &tab), PageEngine::Chromium);
        let _ = turned_on();
        shown_on_webkit(&lab, &window, &tab);
        let state = lab.state();
        assert!(lab.app.little_iphone_shown(&window));
        assert!(!lab.app.little_iphone_shown(&other_window));
        assert_eq!(agent(&lab, &tab).as_deref(), Some(IPHONE_USER_AGENT));
        assert_eq!(agent(&lab, &other), None);
        assert_eq!(state.tabs[&tab].engine, Some(PageEngine::Webkit));
        assert_eq!(engine(&lab, &other), PageEngine::Chromium);
        assert!(
            state.settings.website_engines.is_empty(),
            "no site rule is made"
        );
        assert_eq!(turned_on(), 1);
        let saved = state.settings.little_ardia_size;
        (lab.app.frame_sink())(window.clone(), Frame::new(10.0, 10.0, 420.0, 921.0), false);
        lab.settle();
        assert_eq!(
            lab.state().settings.little_ardia_size,
            saved,
            "an iPhone frame is never saved as Little Ardia's size"
        );
    }

    #[test]
    fn show_as_desktop_puts_back_the_engine_and_agent() {
        let (_offered, lab) = webkit_lab();
        let (window, tab) = little(&lab, "https://phone.example/a");
        let before = lab.state().tabs[&tab].engine;
        shown_on_webkit(&lab, &window, &tab);
        toggle(&lab, &window).expect("Show as Desktop runs");
        assert!(!lab.app.little_iphone_shown(&window));
        assert_eq!(agent(&lab, &tab), None, "the agent goes at once");
        lab.settle_until("the page moves back to Chromium", |lab| {
            engine(lab, &tab) == PageEngine::Chromium
        });
        assert_eq!(lab.state().tabs[&tab].engine, before);
        assert!(lab.state().settings.website_engines.is_empty());
    }

    #[test]
    fn closing_the_window_ends_iphone_mode_without_moving_anything() {
        let (_offered, lab) = webkit_lab();
        let (window, tab) = little(&lab, "https://phone.example/a");
        shown_on_webkit(&lab, &window, &tab);
        lab.app
            .dispatch_action(Action::CloseWindow {
                window: window.clone(),
            })
            .expect("the window closes");
        lab.settle();
        assert!(!lab.app.little_iphone_shown(&window));
        assert!(lab.app.bridge.lock().iphone.is_empty());
        assert!(lab.state().tab(tab.as_str()).is_none());
        assert_eq!(agent(&lab, &tab), None);
    }

    #[test]
    fn opening_in_ardia_ends_iphone_mode_and_the_main_window_gets_the_desktop_page() {
        let (_offered, lab) = webkit_lab();
        let (window, tab) = little(&lab, "https://phone.example/a");
        let before = lab.state().tabs[&tab].engine;
        shown_on_webkit(&lab, &window, &tab);
        lab.app
            .dispatch_action(Action::PromoteLittleArdia {
                window: window.clone(),
            })
            .expect("the page opens in Ardia");
        lab.settle_until("the page moves back to Chromium", |lab| {
            engine(lab, &tab) == PageEngine::Chromium
        });
        let state = lab.state();
        assert_eq!(state.tabs[&tab].window_id, lab.main_window());
        assert_eq!(state.tabs[&tab].engine, before);
        assert!(!lab.app.little_iphone_shown(&window));
        assert_eq!(agent(&lab, &tab), None);
    }

    #[test]
    fn switching_the_windows_profile_ends_iphone_mode() {
        let (_offered, lab) = webkit_lab();
        let work = lab
            .app
            .dispatch_action(Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            })
            .expect("a profile")
            .profile
            .expect("its id");
        let (window, tab) = little(&lab, "https://phone.example/a");
        shown_on_webkit(&lab, &window, &tab);
        lab.app
            .dispatch_action(Action::SwitchProfile {
                window: window.clone(),
                profile: work,
            })
            .expect("the window switches profile");
        lab.settle();
        assert!(!lab.app.little_iphone_shown(&window));
        let shown = lab
            .state()
            .active_tab(window.as_str())
            .map(|t| t.id.clone())
            .expect("the window's new page");
        assert_ne!(shown, tab);
        assert_eq!(agent(&lab, &shown), None);
        assert_eq!(engine(&lab, &shown), PageEngine::Chromium);
    }

    #[test]
    fn a_switch_that_lands_after_show_as_desktop_is_never_applied() {
        let (_offered, lab) = webkit_lab();
        let (window, tab) = little(&lab, "https://phone.example/a");
        let before = lab.state().tabs[&tab].engine;
        lab.engine.gate().hold(|kind| {
            matches!(kind, ardia_engine::mock_gate::HeldKind::Evaluate { .. })
                || matches!(kind, ardia_engine::mock_gate::HeldKind::DevTools { method, .. } if method == "Runtime.evaluate")
        });
        toggle(&lab, &window).expect("Show as iPhone runs");
        lab.settle();
        assert!(
            !lab.held_replies().is_empty(),
            "the switch waits on the page"
        );
        assert!(lab.app.bridge.lock().webkit.switching.contains(&tab));
        toggle(&lab, &window).expect("Show as Desktop runs");
        lab.engine.gate().stop_holding();
        lab.engine.gate().release_all();
        lab.settle_until("the switch Show as iPhone started settles", |lab| {
            lab.app.bridge.lock().webkit.switching.is_empty()
        });
        assert_eq!(engine(&lab, &tab), PageEngine::Chromium);
        assert_eq!(lab.state().tabs[&tab].engine, before);
        assert_eq!(agent(&lab, &tab), None);
        assert!(lab.app.bridge.lock().iphone.is_empty());
    }

    #[test]
    fn show_as_iphone_is_only_offered_on_a_little_ardia_web_page() {
        let (_offered, lab) = webkit_lab();
        let main = lab.main_window();
        lab.open("https://phone.example/main");
        assert!(toggle(&lab, &main).is_err());
        let (window, _) = little(&lab, "https://phone.example/a");
        let state = lab.state();
        assert!(lab.app.little_iphone_available(&state, Some(&window)));
        assert!(!lab.app.little_iphone_available(&state, Some(&main)));
        lab.app
            .dispatch_action(Action::UpdateSettings {
                patch: SettingsPatch::new().set("engineMode", "chromium"),
                from_sync: false,
            })
            .expect("Chromium only");
        lab.settle();
        assert!(toggle(&lab, &window).is_err());
        assert!(!lab.app.little_iphone_shown(&window));
        let toast = lab
            .state()
            .window(window.as_str())
            .and_then(|w| w.chrome.toasts.back().cloned())
            .expect("a toast says why");
        assert_eq!(toast.message, NEEDS_WEBKIT_TOAST);
    }
}
