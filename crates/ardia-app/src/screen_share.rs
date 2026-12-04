use std::collections::{HashMap, HashSet};

use ardia_engine::{EngineEvent, EngineQuery, GlobalCommand, PageMessage, TabAction, TabCommand};
use ardia_state::TabId;
use ardia_ui::host_data::HostTopics;
use ardia_ui::media::share::{AudioOffer, DisplayRequest, TabShare};
use serde_json::{Value, json};

use crate::coordinator::AppCoordinator;

const MAX_PENDING: usize = 16;
pub const ANSWERS_FOR_ENDED_REQUESTS: &str = "display_answers_for_ended_requests";
pub const REQUESTS_DROPPED_WITH_PAGE: &str = "display_requests_dropped_with_their_page";
pub const REQUESTS_REFUSED_UNDELIVERED: &str = "display_requests_refused_undelivered";

#[derive(Clone, Debug)]
struct Pending {
    view: DisplayRequest,
    frame: String,
    page_id: u32,
    page_url: String,
    webkit: Option<u64>,
}

#[derive(Debug, Default)]
pub struct ShareState {
    requests: HashMap<TabId, Pending>,
    pub shares: HashMap<TabId, TabShare>,
    picker_set: bool,
    capturing: HashSet<TabId>,
    previews: HashMap<TabId, (std::sync::Arc<gpui::Image>, std::time::Instant)>,
    previewing: HashSet<TabId>,
}

pub const TAB_PREVIEW_REFRESH: std::time::Duration = std::time::Duration::from_millis(5000);
pub const TAB_PREVIEW_DEADLINE: std::time::Duration = std::time::Duration::from_millis(4000);

pub fn audio_offer(message: &Value, support: &Value) -> Option<AudioOffer> {
    if message.get("audio").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let flag = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
    let system = flag(support, "system");
    let application = flag(support, "application");
    let window = match message.get("windowAudio").and_then(Value::as_str) {
        Some("window") if application => Some("application"),
        Some("window") if system => Some("system"),
        Some("system") if system => Some("system"),
        _ => None,
    };
    Some(AudioOffer {
        tab: true,
        screen: system && flag(message, "systemAudio"),
        window: window.map(str::to_owned),
    })
}

pub fn audio_for(offer: Option<&AudioOffer>, source: &str) -> Option<String> {
    let offer = offer?;
    if source.starts_with("screen:") {
        return offer.screen.then(|| "system".to_owned());
    }
    if source.starts_with("window:") {
        return offer.window.clone();
    }
    if source.starts_with("web-contents-media-stream://") {
        return offer.tab.then(|| "tab".to_owned());
    }
    None
}

fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .filter(|o| o != "null")
        .unwrap_or_default()
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

impl AppCoordinator {
    pub(crate) fn note_share_event(&self, event: &EngineEvent) {
        match event {
            EngineEvent::PageMessage { tab, message } => {
                if let Some(tab) = self.state_tab(*tab) {
                    self.share_page_message(&tab, message);
                }
            }
            EngineEvent::MediaAccessChanged { tab, access } => {
                if let Some(tab) = self.state_tab(*tab) {
                    self.capture_changed(&tab, access.screen);
                }
            }
            EngineEvent::UrlChanged { tab, .. } => {
                if let Some(tab) = self.state_tab(*tab) {
                    self.cancel_on_navigation(&tab);
                }
            }
            EngineEvent::DisplayMediaRefused {
                tab,
                frame_id,
                first_id,
                last_id,
            } => {
                if let Some(tab) = self.state_tab(*tab) {
                    ardia_telemetry::counts::add(
                        REQUESTS_REFUSED_UNDELIVERED,
                        u64::from(last_id.saturating_sub(*first_id)) + 1,
                    );
                    let payload = if first_id == last_id {
                        json!({ "id": first_id, "sourceId": null, "audio": false })
                    } else {
                        json!({
                            "fromId": first_id,
                            "throughId": last_id,
                            "sourceId": null,
                            "audio": false,
                        })
                    };
                    self.call_frame(&tab, frame_id, "displayMedia", payload.to_string());
                }
            }
            EngineEvent::DisplayMediaGone { tab, frame_id, id } => {
                if let Some(tab) = self.state_tab(*tab) {
                    self.drop_expired_page_request(&tab, frame_id, *id);
                }
            }
            EngineEvent::DisplayMediaResync => {
                self.resync_page_requests();
            }
            EngineEvent::DocumentCommitted { tab }
            | EngineEvent::RendererGone { tab, .. }
            | EngineEvent::TabWillClose { tab } => {
                if let Some(tab) = self.state_tab(*tab) {
                    self.drop_page_request(&tab);
                }
            }
            _ => {}
        }
    }

    fn ensure_page_picker(&self) {
        if std::mem::replace(&mut self.bridge.lock().share.picker_set, true) {
            return;
        }
        if let Some(engine) = self.engine()
            && let Err(problem) =
                engine.global(GlobalCommand::SetPagesPickDisplayMedia { enabled: true })
        {
            log::debug!("pages couldn't take over the screen share picker: {problem}");
        }
    }

    fn call_frame(&self, tab: &TabId, frame: &str, kind: &str, json: String) -> bool {
        let (Some(engine_tab), Some(engine)) = (self.engine_tab(tab), self.engine()) else {
            return false;
        };
        let command = if frame.is_empty() {
            TabCommand::CallPage {
                kind: kind.into(),
                json,
            }
        } else {
            TabCommand::CallFrame {
                frame: frame.into(),
                kind: kind.into(),
                json,
            }
        };
        if let Err(problem) = engine.tab_command(engine_tab, command) {
            log::debug!("{tab} didn't take {kind}: {problem}");
            return false;
        }
        true
    }

    fn share_page_message(&self, tab: &TabId, message: &PageMessage) {
        match message.kind.as_str() {
            "displayMediaHello" => {
                self.ensure_page_picker();
                self.call_frame(
                    tab,
                    &message.frame_id,
                    "config",
                    json!({ "displayMediaPicker": true }).to_string(),
                );
            }
            "displayMedia" => {
                self.ensure_page_picker();
                let Some(data) = message.data() else {
                    return;
                };
                let Some(page_id) = ardia_engine::display_media_request_id(&data) else {
                    return;
                };
                let Some(sender) = message.origin.clone().filter(|o| !o.is_empty()) else {
                    return;
                };
                let support = self
                    .engine()
                    .and_then(|engine| engine.query(EngineQuery::DesktopCaptureAudio).ok())
                    .unwrap_or(Value::Null);
                let page_url = self
                    .store
                    .snapshot()
                    .tab(tab.as_str())
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                let page_origin = Some(origin_of(&page_url))
                    .filter(|o| !o.is_empty())
                    .unwrap_or_else(|| sender.clone());
                let frame = message.frame_id.clone();
                let request = Pending {
                    view: DisplayRequest {
                        id: uuid::Uuid::new_v4().to_string(),
                        origin: page_origin,
                        frame_origin: sender,
                        audio: audio_offer(&data, &support),
                        controller: data.get("controller").and_then(Value::as_bool) == Some(true),
                    },
                    frame: frame.clone(),
                    page_id,
                    page_url,
                    webkit: None,
                };
                let stale = {
                    let mut bridge = self.bridge.lock();
                    if bridge.share.requests.len() >= MAX_PENDING
                        && !bridge.share.requests.contains_key(tab)
                    {
                        drop(bridge);
                        ardia_telemetry::counts::count("display_requests_refused_full");
                        self.answer_page(tab, &request, None, false);
                        return;
                    }
                    bridge.share.requests.insert(tab.clone(), request)
                };
                if let Some(stale) = stale {
                    self.answer_page(tab, &stale, None, false);
                }
                if !self.call_frame(
                    tab,
                    &frame,
                    "displayMediaAck",
                    json!({ "id": page_id }).to_string(),
                ) {
                    self.drop_expired_page_request(tab, &frame, page_id);
                    return;
                }
                self.signal.emit(HostTopics::PAGE);
            }
            "displayMediaGone" => {
                let Some(data) = message.data() else {
                    return;
                };
                let Some(page_id) = ardia_engine::display_media_request_id(&data) else {
                    return;
                };
                self.drop_expired_page_request(tab, &message.frame_id, page_id);
            }
            _ => {}
        }
    }

    fn drop_expired_page_request(&self, tab: &TabId, frame: &str, page_id: u32) {
        let dropped = {
            let mut bridge = self.bridge.lock();
            bridge.share.requests.get(tab).is_some_and(|pending| {
                pending.webkit.is_none() && pending.frame == frame && pending.page_id == page_id
            }) && bridge.share.requests.remove(tab).is_some()
        };
        if dropped {
            ardia_telemetry::counts::count(REQUESTS_DROPPED_WITH_PAGE);
            self.signal.emit(HostTopics::PAGE);
        }
    }

    fn resync_page_requests(&self) {
        let pending: Vec<(TabId, String, u32)> = self
            .bridge
            .lock()
            .share
            .requests
            .iter()
            .filter(|(_, request)| request.webkit.is_none())
            .map(|(tab, request)| (tab.clone(), request.frame.clone(), request.page_id))
            .collect();
        for (tab, frame, page_id) in pending {
            if !self.call_frame(
                &tab,
                &frame,
                "displayMediaAck",
                json!({ "id": page_id }).to_string(),
            ) {
                self.drop_expired_page_request(&tab, &frame, page_id);
            }
        }
    }

    pub(crate) fn webkit_display_request(
        &self,
        tab: &TabId,
        held: u64,
        origin: String,
        frame_origin: String,
    ) {
        let request = Pending {
            view: DisplayRequest {
                id: uuid::Uuid::new_v4().to_string(),
                origin,
                frame_origin,
                audio: None,
                controller: false,
            },
            frame: String::new(),
            page_id: 0,
            page_url: String::new(),
            webkit: Some(held),
        };
        let stale = self
            .bridge
            .lock()
            .share
            .requests
            .insert(tab.clone(), request);
        if let Some(stale) = stale {
            self.answer_page(tab, &stale, None, false);
        }
        self.signal.emit(HostTopics::PAGE);
    }

    pub(crate) fn forget_webkit_display_request(&self, tab: &TabId) {
        let mut bridge = self.bridge.lock();
        if bridge.share.requests.get(tab).is_some_and(|r| {
            r.webkit
                .is_some_and(|held| !crate::webkit::permissions::display_held(tab, held))
        }) {
            bridge.share.requests.remove(tab);
            drop(bridge);
            self.signal.emit(HostTopics::PAGE);
        }
    }

    pub(crate) fn release_page_request(&self, tab: &TabId) {
        let released = {
            let mut bridge = self.bridge.lock();
            bridge.share.previews.remove(tab);
            bridge.share.previewing.remove(tab);
            if bridge
                .share
                .requests
                .get(tab)
                .is_some_and(|pending| pending.webkit.is_none())
            {
                bridge.share.requests.remove(tab)
            } else {
                None
            }
        };
        if let Some(request) = released {
            ardia_telemetry::counts::count(REQUESTS_DROPPED_WITH_PAGE);
            self.answer_page(tab, &request, None, false);
            self.signal.emit(HostTopics::PAGE);
        }
    }

    fn answer_page(
        &self,
        tab: &TabId,
        request: &Pending,
        source: Option<&str>,
        audio: bool,
    ) -> bool {
        if let Some(held) = request.webkit {
            return crate::webkit::permissions::answer_display(tab, held, source);
        }
        self.call_frame(
            tab,
            &request.frame,
            "displayMedia",
            json!({ "id": request.page_id, "sourceId": source, "audio": audio }).to_string(),
        )
    }

    pub(crate) fn tab_preview_for(&self, tab: &TabId) -> Option<std::sync::Arc<gpui::Image>> {
        let (known, stale) = {
            let mut bridge = self.bridge.lock();
            let share = &mut bridge.share;
            let known = share.previews.get(tab).cloned();
            let stale = !share.previewing.contains(tab)
                && known
                    .as_ref()
                    .is_none_or(|(_, at)| at.elapsed() >= TAB_PREVIEW_REFRESH);
            if stale {
                share.previewing.insert(tab.clone());
            }
            (known.map(|(image, _)| image), stale)
        };
        if stale {
            self.capture_tab_preview(tab.clone());
        }
        known
    }

    fn capture_tab_preview(&self, tab: TabId) {
        let (Some(engine_tab), Some(engine)) = (self.engine_tab(&tab), self.engine()) else {
            self.bridge.lock().share.previewing.remove(&tab);
            return;
        };
        let reply = engine.devtools_call(
            engine_tab,
            "Page.captureScreenshot",
            Some(json!({ "format": "jpeg", "quality": 70, "optimizeForSpeed": true })),
            TAB_PREVIEW_DEADLINE,
        );
        let me = self.weak();
        self.spawn(async move {
            let answer = reply.await;
            let Some(me) = me.upgrade() else {
                return;
            };
            let image = answer
                .ok()
                .and_then(|value| value.get("data").and_then(Value::as_str).map(str::to_owned))
                .and_then(|data| {
                    use base64::Engine as _;
                    base64::engine::general_purpose::STANDARD.decode(data).ok()
                })
                .map(|bytes| {
                    std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, bytes))
                });
            {
                let mut bridge = me.bridge.lock();
                bridge.share.previewing.remove(&tab);
                if let Some(image) = image {
                    bridge
                        .share
                        .previews
                        .insert(tab, (image, std::time::Instant::now()));
                }
            }
            me.signal.emit(HostTopics::PAGE);
        });
    }

    pub(crate) fn display_request_for(&self, tab: &TabId) -> Option<DisplayRequest> {
        self.bridge
            .lock()
            .share
            .requests
            .get(tab)
            .map(|p| p.view.clone())
    }

    fn take_display_request(&self, tab: &TabId, request_id: &str) -> Option<Pending> {
        let mut bridge = self.bridge.lock();
        if bridge
            .share
            .requests
            .get(tab)
            .is_some_and(|pending| pending.view.id == request_id)
        {
            return bridge.share.requests.remove(tab);
        }
        drop(bridge);
        ardia_telemetry::counts::count(ANSWERS_FOR_ENDED_REQUESTS);
        None
    }

    fn drop_page_request(&self, tab: &TabId) {
        let dropped = {
            let mut bridge = self.bridge.lock();
            bridge
                .share
                .requests
                .get(tab)
                .is_some_and(|pending| pending.webkit.is_none())
                && bridge.share.requests.remove(tab).is_some()
        };
        if dropped {
            ardia_telemetry::counts::count(REQUESTS_DROPPED_WITH_PAGE);
            self.signal.emit(HostTopics::PAGE);
        }
    }

    pub(crate) fn answer_display_request(
        &self,
        tab: &TabId,
        request_id: &str,
        source: Option<String>,
        share_audio: bool,
    ) -> bool {
        if let Some(ref source_id) = source
            && let Some((kind, _)) = crate::screen_capture::source_number(source_id)
        {
            let matches_pending = self
                .bridge
                .lock()
                .share
                .requests
                .get(tab)
                .is_some_and(|pending| pending.view.id == request_id);
            if matches_pending {
                let me = self.weak();
                let live = crate::screen_capture::source_live(
                    source_id,
                    kind,
                    std::sync::Arc::new(move || {
                        if let Some(me) = me.upgrade() {
                            me.signal.emit(HostTopics::PAGE);
                        }
                    }),
                );
                if !live {
                    return false;
                }
            }
        }
        let Some(request) = self.take_display_request(tab, request_id) else {
            return false;
        };
        let (delivered, accepted) = self.settle_display_request(tab, request, source, share_audio);
        if !delivered {
            ardia_telemetry::counts::count(ANSWERS_FOR_ENDED_REQUESTS);
        }
        accepted
    }

    fn settle_display_request(
        &self,
        tab: &TabId,
        request: Pending,
        source: Option<String>,
        share_audio: bool,
    ) -> (bool, bool) {
        let asked_share = source.is_some();
        let mut source = source
            .filter(|s| !s.is_empty())
            .filter(|s| crate::screen_capture::may_capture(s));
        let mut audio = source
            .as_deref()
            .filter(|_| share_audio)
            .and_then(|s| audio_for(request.view.audio.as_ref(), s));
        if let (true, Some(grant_source), Some(engine_tab), Some(engine)) = (
            request.webkit.is_none(),
            source.as_deref(),
            self.engine_tab(tab),
            self.engine(),
        ) {
            let frame = (!request.frame.is_empty()).then_some(request.frame.as_str());
            if let Err(problem) = engine.allow_desktop_capture(
                grant_source,
                engine_tab,
                frame,
                Some(&request.view.frame_origin),
                audio.as_deref(),
            ) {
                log::warn!("{tab} couldn't capture {grant_source}: {problem}");
                source = None;
                audio = None;
            }
        }
        let delivered = self.answer_page(tab, &request, source.as_deref(), audio.is_some());
        self.signal.emit(HostTopics::PAGE);
        (delivered, delivered && (!asked_share || source.is_some()))
    }

    pub(crate) fn share_tab_with(
        &self,
        tab: &TabId,
        request_id: &str,
        shared: &TabId,
        audio: bool,
    ) -> bool {
        let webkit = self
            .bridge
            .lock()
            .share
            .requests
            .get(tab)
            .filter(|p| p.view.id == request_id)
            .map(|p| p.webkit.is_some());
        if webkit == Some(true) {
            ardia_telemetry::counts::count("webkit_tab_shares_refused");
            let _ = self.answer_display_request(tab, request_id, None, false);
            return false;
        }
        let source = webkit
            .and_then(|_| self.engine_tab(shared))
            .and_then(|engine_tab| self.engine()?.tab_info(engine_tab).ok())
            .and_then(|info| info.media_capture_source_id);
        let Some(request) = self.take_display_request(tab, request_id) else {
            return false;
        };
        let has_source = source.is_some();
        let origin = request.view.origin.clone();
        let (delivered, accepted) = self.settle_display_request(tab, request, source, audio);
        if has_source && accepted {
            self.bridge.lock().share.shares.insert(
                tab.clone(),
                TabShare {
                    captured: shared.clone(),
                    origin,
                    dismissed: HashSet::new(),
                },
            );
            self.signal.emit(HostTopics::PAGE);
        } else if has_source && !delivered {
            ardia_telemetry::counts::count(ANSWERS_FOR_ENDED_REQUESTS);
        }
        has_source && accepted
    }

    fn cancel_on_navigation(&self, tab: &TabId) {
        let url = self
            .store
            .snapshot()
            .tab(tab.as_str())
            .map(|t| t.url.clone());
        let moved = {
            let mut bridge = self.bridge.lock();
            let moved = bridge.share.requests.get(tab).is_some_and(|p| {
                url.as_deref()
                    .is_some_and(|u| without_fragment(u) != without_fragment(&p.page_url))
            });
            moved.then(|| bridge.share.requests.remove(tab)).flatten()
        };
        if let Some(request) = moved {
            self.settle_display_request(tab, request, None, false);
        }
    }

    fn capture_changed(&self, tab: &TabId, screen: bool) {
        let ended = {
            let mut bridge = self.bridge.lock();
            if screen {
                bridge.share.capturing.insert(tab.clone());
                false
            } else {
                bridge.share.capturing.remove(tab) && bridge.share.shares.contains_key(tab)
            }
        };
        if ended {
            let tab = tab.clone();
            self.share_after(std::time::Duration::from_millis(1500), move |me| {
                let gone = {
                    let mut bridge = me.bridge.lock();
                    let still = bridge.share.capturing.contains(&tab);
                    !still && bridge.share.shares.remove(&tab).is_some()
                };
                if gone {
                    me.signal.emit(HostTopics::PAGE);
                }
            });
        }
        self.signal.emit(HostTopics::PAGE);
    }

    fn share_after(
        &self,
        delay: std::time::Duration,
        job: impl FnOnce(&AppCoordinator) + Send + 'static,
    ) {
        self.later_under("ardia-share-timer", crate::counted::token(), delay, job);
    }

    pub(crate) fn share_bar_for(&self, tab: &TabId) -> Option<(TabId, TabShare)> {
        let state = self.store.snapshot();
        let viewed = state.tab(tab.as_str())?;
        let shareable = viewed.url.starts_with("http:")
            || viewed.url.starts_with("https:")
            || viewed.url.starts_with("file:");
        if !shareable {
            return None;
        }
        let engine_profile = |profile: &ardia_state::ProfileId| state.engine_profile(profile);
        let bridge = self.bridge.lock();
        bridge
            .share
            .shares
            .iter()
            .filter(|(capturer, share)| {
                bridge.share.capturing.contains(*capturer) && !share.dismissed.contains(tab)
            })
            .find(|(capturer, _)| {
                state.tab(capturer.as_str()).is_some_and(|owner| {
                    engine_profile(&owner.profile_id) == engine_profile(&viewed.profile_id)
                })
            })
            .map(|(capturer, share)| (capturer.clone(), share.clone()))
    }

    pub(crate) fn stop_sharing(&self, capturer: &TabId) {
        if let (Some(engine_tab), Some(engine)) = (self.engine_tab(capturer), self.engine())
            && let Err(problem) = engine.tab_action(engine_tab, TabAction::StopCapture)
        {
            log::debug!("{capturer} didn't stop capturing: {problem}");
        }
    }

    pub(crate) fn share_instead(&self, capturer: &TabId, tab: &TabId) {
        let (Some(target), Some(capturing), Some(engine)) = (
            self.engine_tab(tab),
            self.engine_tab(capturer),
            self.engine(),
        ) else {
            return;
        };
        if engine.share_tab_instead(target, capturing).unwrap_or(false) {
            if let Some(share) = self.bridge.lock().share.shares.get_mut(capturer) {
                share.captured = tab.clone();
                share.dismissed.clear();
            }
            self.signal.emit(HostTopics::PAGE);
        }
    }

    pub(crate) fn dismiss_share_bar(&self, capturer: &TabId, tab: &TabId) {
        if let Some(share) = self.bridge.lock().share.shares.get_mut(capturer) {
            share.dismissed.insert(tab.clone());
        }
        self.signal.emit(HostTopics::PAGE);
    }

    pub(crate) fn shared_tab(&self, tab: &TabId) -> bool {
        let bridge = self.bridge.lock();
        bridge.share.shares.iter().any(|(capturer, share)| {
            &share.captured == tab && bridge.share.capturing.contains(capturer)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_screen(lab: &crate::race_lab::Lab, tab: &TabId, page: &str) {
        request_screen_as(lab, tab, page, 1);
    }

    fn request_screen_as(lab: &crate::race_lab::Lab, tab: &TabId, page: &str, page_id: u32) {
        let live = lab.app.engine_tab(tab).expect("a Chromium page");
        lab.engine.emit(EngineEvent::PageMessage {
            tab: live,
            message: PageMessage {
                kind: "displayMedia".into(),
                json: json!({ "id": page_id, "audio": false }).to_string(),
                frame_id: "frame".into(),
                main_frame: true,
                origin: Some(page.into()),
            },
        });
    }

    fn display_answers(lab: &crate::race_lab::Lab, tab: &TabId) -> Vec<Value> {
        let live = lab.app.engine_tab(tab).expect("a Chromium page");
        lab.engine
            .page_calls(live)
            .into_iter()
            .filter(|(kind, _, _)| kind == "displayMedia")
            .filter_map(|(_, _, answer)| serde_json::from_str(&answer).ok())
            .collect()
    }

    #[test]
    fn a_display_request_past_the_pending_limit_is_refused_not_left_waiting() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let pages: Vec<String> = (0..=MAX_PENDING)
            .map(|n| format!("https://site{n}.example"))
            .collect();
        let tabs: Vec<TabId> = pages
            .iter()
            .map(|page| lab.open(&format!("{page}/")))
            .collect();
        lab.settle();
        for (tab, page) in tabs.iter().zip(&pages) {
            request_screen(&lab, tab, page);
        }
        lab.settle();
        let (waiting, past_limit) = tabs.split_at(MAX_PENDING);
        assert!(
            waiting
                .iter()
                .all(|tab| display_answers(&lab, tab).is_empty()),
            "requests within the limit wait for the picker"
        );
        let refused = display_answers(&lab, &past_limit[0]);
        assert_eq!(
            refused.len(),
            1,
            "the request past the limit gets one answer"
        );
        assert_eq!(refused[0]["id"], json!(1));
        assert_eq!(refused[0]["sourceId"], Value::Null);
    }

    fn answered_ids(lab: &crate::race_lab::Lab, tab: &TabId) -> Vec<Value> {
        display_answers(lab, tab)
            .into_iter()
            .map(|answer| answer["id"].clone())
            .collect()
    }

    fn replaced_request(lab: &crate::race_lab::Lab) -> (TabId, TabId, String, String) {
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        let other = lab.open("https://docs.example/");
        lab.settle();
        request_screen_as(lab, &tab, page, 1);
        lab.settle();
        let first = lab.app.display_request_for(&tab).expect("a picker").id;
        request_screen_as(lab, &tab, page, 2);
        lab.settle();
        let second = lab.app.display_request_for(&tab).expect("a picker").id;
        assert_ne!(first, second);
        assert_eq!(
            answered_ids(lab, &tab),
            vec![json!(1)],
            "the replaced request is refused"
        );
        (tab, other, first, second)
    }

    #[test]
    fn a_cancel_for_a_replaced_request_leaves_the_new_one_waiting() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let (tab, _, first, second) = replaced_request(&lab);
        let host: &dyn ardia_ui::UiHost = lab.app.as_ref();

        host.answer_display_request(tab.clone(), first, None, false);
        lab.settle();

        assert_eq!(answered_ids(&lab, &tab), vec![json!(1)]);
        assert_eq!(
            lab.app.display_request_for(&tab).map(|r| r.id),
            Some(second.clone())
        );
        host.answer_display_request(tab.clone(), second, None, false);
        lab.settle();
        assert_eq!(answered_ids(&lab, &tab), vec![json!(1), json!(2)]);
        assert!(lab.app.display_request_for(&tab).is_none());
    }

    #[test]
    fn a_share_for_a_replaced_request_shares_nothing_and_leaves_the_new_one_waiting() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let (tab, other, first, second) = replaced_request(&lab);
        let host: &dyn ardia_ui::UiHost = lab.app.as_ref();

        host.share_tab_with(tab.clone(), first.clone(), other, false);
        host.answer_display_request(tab.clone(), first, Some("screen:1:0".into()), false);
        lab.settle();

        assert_eq!(answered_ids(&lab, &tab), vec![json!(1)]);
        assert!(lab.app.bridge.lock().share.shares.is_empty());
        assert_eq!(
            lab.app.display_request_for(&tab).map(|r| r.id),
            Some(second)
        );
    }

    #[test]
    fn a_new_document_drops_the_request_its_old_page_left_waiting() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        lab.settle();
        request_screen(&lab, &tab, page);
        lab.settle();
        assert!(lab.app.display_request_for(&tab).is_some());

        lab.engine.emit(EngineEvent::DocumentCommitted {
            tab: lab.app.engine_tab(&tab).expect("a Chromium page"),
        });
        lab.settle();

        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "the picker closes when the page that asked is gone"
        );
        request_screen(&lab, &tab, page);
        lab.settle();
        let fresh = lab
            .app
            .display_request_for(&tab)
            .expect("the new page's picker");
        let host: &dyn ardia_ui::UiHost = lab.app.as_ref();
        host.answer_display_request(tab.clone(), fresh.id, None, false);
        lab.settle();
        assert_eq!(
            answered_ids(&lab, &tab),
            vec![json!(1)],
            "only the new page's request is answered"
        );
    }

    #[test]
    fn closing_tabs_with_a_picker_open_frees_their_place_for_new_requests() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let pages: Vec<String> = (0..MAX_PENDING)
            .map(|n| format!("https://site{n}.example"))
            .collect();
        let tabs: Vec<TabId> = pages
            .iter()
            .map(|page| lab.open(&format!("{page}/")))
            .collect();
        lab.settle();
        for (tab, page) in tabs.iter().zip(&pages) {
            request_screen(&lab, tab, page);
        }
        lab.settle();
        assert!(
            tabs.iter()
                .all(|tab| lab.app.display_request_for(tab).is_some())
        );

        for tab in &tabs {
            lab.close(tab);
        }
        lab.settle();

        let fresh = lab.open("https://fresh.example/");
        lab.settle();
        request_screen(&lab, &fresh, "https://fresh.example");
        lab.settle();
        assert!(
            lab.app.display_request_for(&fresh).is_some(),
            "a fresh tab's request still gets a picker"
        );
        assert!(
            display_answers(&lab, &fresh).is_empty(),
            "and isn't refused"
        );
        assert_eq!(lab.app.bridge.lock().share.requests.len(), 1);
    }

    #[test]
    fn an_old_webkit_answer_never_settles_the_callback_held_after_it() {
        use crate::webkit::permissions::{DISPLAY_DENY, drop_tab, hold_display};
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let tab = TabId::new("webkit-share-order");
        let site = "https://meet.example".to_owned();
        let decided = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let hold = |name: &'static str| {
            let decided = decided.clone();
            hold_display(
                &tab,
                Box::new(move |decision| decided.borrow_mut().push((name, decision))),
            )
            .ok()
            .expect("a free callback slot")
        };
        let first = hold("first");
        lab.app
            .webkit_display_request(&tab, first, site.clone(), site.clone());
        let shown = lab.app.display_request_for(&tab).expect("a picker").id;

        drop_tab(&tab);
        let second = hold("second");
        assert!(
            crate::screen_capture::with_live_sources_for_test(&["screen:1:0"], || {
                !lab.app
                    .answer_display_request(&tab, &shown, Some("screen:1:0".into()), false)
            }),
            "a drained WebKit callback reports not accepted so telemetry won't count a stale pick"
        );

        assert_eq!(*decided.borrow(), vec![("first", DISPLAY_DENY)]);
        lab.app
            .webkit_display_request(&tab, second, site.clone(), site);
        lab.app.webkit_capture_dropped(&tab, Vec::new());
        let next = lab
            .app
            .display_request_for(&tab)
            .expect("the cleanup for the old page leaves the new picker")
            .id;
        assert!(lab.app.answer_display_request(&tab, &next, None, false));
        assert_eq!(
            *decided.borrow(),
            vec![("first", DISPLAY_DENY), ("second", DISPLAY_DENY)]
        );
    }

    #[test]
    fn a_request_the_engine_queue_dropped_is_refused_in_its_frame() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let tab = lab.open("https://meet.example/room");
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        lab.engine.emit(EngineEvent::DisplayMediaRefused {
            tab: live,
            frame_id: "frame".into(),
            first_id: 7,
            last_id: 7,
        });
        lab.engine.emit(EngineEvent::DisplayMediaRefused {
            tab: live,
            frame_id: "frame".into(),
            first_id: 10,
            last_id: 12,
        });
        lab.settle();
        let answers: Vec<(String, Value)> = lab
            .engine
            .page_calls(live)
            .into_iter()
            .filter(|(kind, _, _)| kind == "displayMedia")
            .map(|(_, frame, answer)| (frame, serde_json::from_str(&answer).unwrap()))
            .collect();
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].1["id"], json!(7));
        assert_eq!(answers[0].1["sourceId"], Value::Null);
        assert_eq!(answers[1].1["fromId"], json!(10));
        assert_eq!(answers[1].1["throughId"], json!(12));
        assert_eq!(answers[1].1["sourceId"], Value::Null);
        assert!(lab.app.display_request_for(&tab).is_none());
    }

    #[test]
    fn accepted_requests_are_acknowledged_and_only_their_own_gone_reply_closes_them() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        lab.engine.emit(EngineEvent::PageMessage {
            tab: live,
            message: PageMessage {
                kind: "displayMedia".into(),
                json: json!({ "id": 1.0, "audio": false }).to_string(),
                frame_id: "frame".into(),
                main_frame: true,
                origin: Some(page.into()),
            },
        });
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "a fractional id is ignored on the normal path as on the overflow path"
        );
        request_screen_as(&lab, &tab, page, 3);
        lab.settle();
        let acks: Vec<Value> = lab
            .engine
            .page_calls(live)
            .into_iter()
            .filter(|(kind, _, _)| kind == "displayMediaAck")
            .map(|(_, _, body)| serde_json::from_str(&body).unwrap())
            .collect();
        assert_eq!(acks, vec![json!({ "id": 3 })]);
        for (frame, id) in [("other-frame", 3u32), ("frame", 2u32)] {
            lab.engine.emit(EngineEvent::PageMessage {
                tab: live,
                message: PageMessage {
                    kind: "displayMediaGone".into(),
                    json: json!({ "id": id }).to_string(),
                    frame_id: frame.into(),
                    main_frame: false,
                    origin: Some(page.into()),
                },
            });
        }
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_some(),
            "a mismatched frame or id leaves the live picker open"
        );
        lab.engine.emit(EngineEvent::PageMessage {
            tab: live,
            message: PageMessage {
                kind: "displayMediaGone".into(),
                json: json!({ "id": 3 }).to_string(),
                frame_id: "frame".into(),
                main_frame: true,
                origin: Some(page.into()),
            },
        });
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "a matching gone reply closes the expired picker"
        );
    }

    #[test]
    fn dropped_gone_and_resync_events_close_or_recheck_open_pickers() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        request_screen_as(&lab, &tab, page, 5);
        lab.settle();
        lab.engine.emit(EngineEvent::DisplayMediaResync);
        lab.settle();
        let acks: Vec<Value> = lab
            .engine
            .page_calls(live)
            .into_iter()
            .filter(|(kind, _, _)| kind == "displayMediaAck")
            .map(|(_, _, body)| serde_json::from_str(&body).unwrap())
            .collect();
        assert_eq!(acks, vec![json!({ "id": 5 }), json!({ "id": 5 })]);
        assert!(lab.app.display_request_for(&tab).is_some());

        lab.engine.emit(EngineEvent::DisplayMediaGone {
            tab: live,
            frame_id: "frame".into(),
            id: 5,
        });
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "a recovered gone event closes the expired picker"
        );
    }

    #[test]
    fn confirming_a_vanished_window_declines_without_consuming_the_request() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        lab.settle();
        request_screen_as(&lab, &tab, page, 9);
        lab.settle();
        let req = lab.app.display_request_for(&tab).expect("a picker").id;

        let declined = crate::screen_capture::with_live_sources_for_test(&["window:2:0"], || {
            lab.app
                .answer_display_request(&tab, &req, Some("window:1:0".into()), false)
        });
        assert!(!declined);
        assert_eq!(
            lab.app.display_request_for(&tab).map(|r| r.id),
            Some(req.clone()),
            "a vanished window leaves the picker request open"
        );
        assert!(display_answers(&lab, &tab).is_empty());

        let accepted = crate::screen_capture::with_live_sources_for_test(&["window:2:0"], || {
            lab.app
                .answer_display_request(&tab, &req, Some("window:2:0".into()), false)
        });
        assert!(accepted);
        assert!(lab.app.display_request_for(&tab).is_none());
        let answers = display_answers(&lab, &tab);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0]["sourceId"], json!("window:2:0"));
    }

    #[test]
    fn a_failed_resync_drops_the_unreachable_request_instead_of_leaving_it_open() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        lab.settle();
        request_screen_as(&lab, &tab, page, 6);
        lab.settle();
        assert!(lab.app.display_request_for(&tab).is_some());

        lab.app.bridge.lock().tabs.remove_left(&tab);
        lab.engine.emit(EngineEvent::DisplayMediaResync);
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "a resync ack that cannot reach the frame drops the matching request"
        );
    }

    #[test]
    fn a_detached_frame_in_a_live_tab_fails_resync_initial_ack_and_final_answer() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        let other = lab.open(&format!("{page}/lobby"));
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        let other_live = lab.app.engine_tab(&other).expect("a Chromium page");
        request_screen_as(&lab, &tab, page, 7);
        request_screen_as(&lab, &other, page, 8);
        lab.settle();
        assert!(lab.app.display_request_for(&tab).is_some());
        assert!(lab.app.display_request_for(&other).is_some());

        lab.engine.drop_frame(live, "frame");
        lab.engine.emit(EngineEvent::DisplayMediaResync);
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "resync drops a pending picker whose iframe detached in a live tab"
        );
        assert!(
            lab.app.display_request_for(&other).is_some(),
            "resync keeps a live iframe picker open in another tab"
        );
        assert_eq!(lab.app.engine_tab(&tab), Some(live));

        request_screen_as(&lab, &tab, page, 9);
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "a request whose initial ack cannot reach its detached frame is dropped at once"
        );

        let other_req = lab.app.display_request_for(&other).expect("live picker").id;
        lab.engine.drop_frame(other_live, "frame");
        let delivered = crate::screen_capture::with_live_sources_for_test(&["window:2:0"], || {
            lab.app
                .answer_display_request(&other, &other_req, Some("window:2:0".into()), false)
        });
        assert!(
            !delivered,
            "answering a detached iframe reports undelivered instead of succeeding silently"
        );
        assert!(lab.app.display_request_for(&other).is_none());
    }

    #[test]
    fn a_dead_main_renderer_fails_empty_frame_resync_initial_ack_and_final_answer() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        let other = lab.open(&format!("{page}/lobby"));
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        let other_live = lab.app.engine_tab(&other).expect("a Chromium page");
        let request_main = |target: ardia_engine::EngineTabId, id: u32| {
            lab.engine.emit(EngineEvent::PageMessage {
                tab: target,
                message: PageMessage {
                    kind: "displayMedia".into(),
                    json: json!({ "id": id, "audio": false }).to_string(),
                    frame_id: String::new(),
                    main_frame: true,
                    origin: Some(page.into()),
                },
            });
        };
        request_main(live, 11);
        request_main(other_live, 12);
        lab.settle();
        assert!(lab.app.display_request_for(&tab).is_some());
        assert!(lab.app.display_request_for(&other).is_some());

        lab.engine.kill_renderer(live);
        lab.engine.emit(EngineEvent::DisplayMediaResync);
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "resync drops an empty-frame picker when the main renderer died"
        );
        assert!(lab.app.display_request_for(&other).is_some());

        request_main(live, 13);
        lab.settle();
        assert!(
            lab.app.display_request_for(&tab).is_none(),
            "initial ack over CallPage drops the request when the main renderer is dead"
        );

        let other_req = lab.app.display_request_for(&other).expect("live picker").id;
        lab.engine.kill_renderer(other_live);
        let delivered = crate::screen_capture::with_live_sources_for_test(&["window:2:0"], || {
            lab.app
                .answer_display_request(&other, &other_req, Some("window:2:0".into()), false)
        });
        assert!(!delivered);
        assert!(lab.app.display_request_for(&other).is_none());
    }

    #[test]
    fn a_failed_capture_grant_refuses_the_page_and_clears_tab_share_state() {
        let lab = crate::race_lab::Lab::new(crate::race_lab::LabOptions::default());
        let page = "https://meet.example";
        let tab = lab.open(&format!("{page}/room"));
        let shared = lab.open("https://docs.example/");
        let second = lab.open("https://slides.example/");
        lab.settle();
        let live = lab.app.engine_tab(&tab).expect("a Chromium page");
        let shared_live = lab.app.engine_tab(&shared).expect("a shared Chromium page");
        let second_live = lab.app.engine_tab(&second).expect("a second Chromium page");
        lab.engine
            .set_capture_source(shared_live, Some("web-contents-media-stream://1:2"));
        lab.engine
            .set_capture_source(second_live, Some("web-contents-media-stream://1:3"));
        lab.engine.refuse_desktop_capture(true);

        request_screen_as(&lab, &tab, page, 21);
        lab.settle();
        let req = lab.app.display_request_for(&tab).expect("picker").id;
        let accepted = crate::screen_capture::with_live_sources_for_test(&["window:2:0"], || {
            lab.app
                .answer_display_request(&tab, &req, Some("window:2:0".into()), true)
        });
        assert!(!accepted, "failed desktop capture grant is never accepted");
        let answers = display_answers(&lab, &tab);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0]["id"], json!(21));
        assert_eq!(answers[0]["sourceId"], Value::Null);
        assert_eq!(answers[0]["audio"], json!(false));

        request_screen_as(&lab, &tab, page, 22);
        lab.settle();
        let tab_req = lab.app.display_request_for(&tab).expect("picker").id;
        let tab_accepted = lab.app.share_tab_with(&tab, &tab_req, &shared, true);
        assert!(!tab_accepted, "failed tab capture grant is never accepted");
        assert!(
            lab.app.bridge.lock().share.shares.is_empty(),
            "failed tab capture grant cleans up its TabShare state"
        );
        let answers = display_answers(&lab, &tab);
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[1]["id"], json!(22));
        assert_eq!(answers[1]["sourceId"], Value::Null);
        assert_eq!(answers[1]["audio"], json!(false));

        lab.engine.refuse_desktop_capture(false);
        request_screen_as(&lab, &tab, page, 23);
        lab.settle();
        let active_req = lab.app.display_request_for(&tab).expect("picker").id;
        assert!(lab.app.share_tab_with(&tab, &active_req, &shared, false));
        lab.engine.emit(EngineEvent::MediaAccessChanged {
            tab: live,
            access: ardia_engine::MediaAccess {
                screen: true,
                ..Default::default()
            },
        });
        lab.settle();
        assert!(lab.app.shared_tab(&shared));
        assert!(lab.app.share_bar_for(&shared).is_some());

        lab.engine.refuse_desktop_capture(true);
        request_screen_as(&lab, &tab, page, 24);
        lab.settle();
        let failed_req = lab.app.display_request_for(&tab).expect("picker").id;
        assert!(!lab.app.share_tab_with(&tab, &failed_req, &second, false));
        assert!(
            lab.app.shared_tab(&shared) && lab.app.share_bar_for(&shared).is_some(),
            "a failed grant for a replacement share preserves the active share's badge and bar"
        );

        lab.engine.refuse_desktop_capture(false);
        request_screen_as(&lab, &tab, page, 25);
        lab.settle();
        let detached_req = lab.app.display_request_for(&tab).expect("picker").id;
        lab.engine.drop_frame(live, "frame");
        assert!(!lab.app.share_tab_with(&tab, &detached_req, &second, false));
        assert!(
            lab.app.shared_tab(&shared) && lab.app.share_bar_for(&shared).is_some(),
            "an undelivered replacement share preserves the active share's badge and bar"
        );
    }

    #[test]
    fn audio_offers_follow_what_the_engine_can_capture() {
        let support = json!({ "system": true, "application": false });
        let offer = audio_offer(
            &json!({ "audio": true, "systemAudio": true, "windowAudio": "window" }),
            &support,
        )
        .unwrap();
        assert!(offer.tab && offer.screen);
        assert_eq!(offer.window.as_deref(), Some("system"));
        assert!(audio_offer(&json!({ "audio": false }), &support).is_none());
        let no_system =
            audio_offer(&json!({ "audio": true, "systemAudio": true }), &json!({})).unwrap();
        assert!(!no_system.screen && no_system.window.is_none());
        assert_eq!(
            audio_for(Some(&offer), "screen:1:0").as_deref(),
            Some("system")
        );
        assert_eq!(
            audio_for(Some(&offer), "web-contents-media-stream://1:2").as_deref(),
            Some("tab")
        );
        assert_eq!(audio_for(None, "screen:1:0"), None);
    }
}
