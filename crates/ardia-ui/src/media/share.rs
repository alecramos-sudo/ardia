use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use ardia_state::TabId;
use ardia_state::tabs::Tab;
use ardia_theme::layout::panel;
use ardia_theme::tokens::{TypeSize, radius, space};
use gpui::{
    AnyElement, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage, div, img,
    prelude::*,
};

use crate::host::UiHost;
use crate::icon_picker::symbols::{SymbolWeight, symbol};
use crate::popovers::panel::{header, pill, primary_pill, surface};
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::{BadgeTone, ButtonKind, Checkbox, PushButton, Segmented, badge};
use crate::primitives::favicon::render_favicon;
use crate::primitives::presence::Presence;
use crate::scale::px;
use crate::sidebar::motion_clock;
use crate::window::chrome::Chrome;

pub const WIDTH: f32 = 600.0;
pub const THUMB_WIDTH: f64 = 320.0;
pub const ASPECT: f32 = 10.0 / 16.0;
pub const LIST_MAX_HEIGHT: f32 = 360.0;
pub const SHARE_BAR_HEIGHT: f32 = 38.0;
pub const KEY_PREFIX: &str = "sharePickerKey:";
pub const SELECTED_RING: f32 = 2.0;
pub const TAB_PREFIX: &str = "tab:";
pub const CANCEL_WITHOUT_DISPLAY: std::time::Duration = std::time::Duration::from_secs(1);
pub const NATIVE_WINDOW_PICK: &str = "window:pick";
pub const NATIVE_SCREEN_PICK: &str = "screen:pick";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Tab,
    Window,
    Screen,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DisplaySource {
    pub id: String,
    pub kind: SourceKind,
    pub name: String,
    pub app: String,
    pub pid: Option<i32>,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOffer {
    pub tab: bool,
    pub screen: bool,
    pub window: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayRequest {
    pub id: String,
    pub origin: String,
    pub frame_origin: String,
    pub audio: Option<AudioOffer>,
    pub controller: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabShare {
    pub id: u64,
    pub switchable: bool,
    pub captured: TabId,
    pub origin: String,
    pub dismissed: HashSet<TabId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Segment {
    Tabs,
    Windows,
    Screen,
}

impl Segment {
    pub const ALL: [Segment; 3] = [Segment::Tabs, Segment::Windows, Segment::Screen];

    pub fn title(self) -> &'static str {
        match self {
            Segment::Tabs => "Tabs",
            Segment::Windows => "Windows",
            Segment::Screen => "Entire Screen",
        }
    }
}

#[derive(Clone, Debug)]
struct PickerState {
    segment: Segment,
    picked: HashMap<Segment, String>,
    seen_segments: HashSet<Segment>,
    audio: HashMap<SourceKind, bool>,
}

impl PickerState {
    fn fresh(tab: &TabId) -> PickerState {
        PickerState {
            segment: Segment::Tabs,
            picked: HashMap::from([(Segment::Tabs, format!("{TAB_PREFIX}{tab}"))]),
            seen_segments: HashSet::new(),
            audio: HashMap::from([
                (SourceKind::Tab, true),
                (SourceKind::Screen, false),
                (SourceKind::Window, false),
            ]),
        }
    }
}

thread_local! {
    static PICKERS: RefCell<HashMap<(TabId, String), PickerState>> = RefCell::new(HashMap::new());
}

fn with_picker<R>(tab: &TabId, request: &str, f: impl FnOnce(&mut PickerState) -> R) -> R {
    PICKERS.with(|pickers| {
        let mut pickers = pickers.borrow_mut();
        let state = pickers
            .entry((tab.clone(), request.to_owned()))
            .or_insert_with(|| PickerState::fresh(tab));
        f(state)
    })
}

pub fn audio_label(kind: SourceKind, offer: &AudioOffer) -> &'static str {
    match kind {
        SourceKind::Tab => "Also share tab audio",
        SourceKind::Window if offer.window.as_deref() == Some("application") => {
            "Also share application audio"
        }
        _ => "Also share system audio",
    }
}

pub fn audio_offered(kind: Option<SourceKind>, offer: Option<&AudioOffer>) -> bool {
    let Some(offer) = offer else {
        return false;
    };
    match kind {
        Some(SourceKind::Tab) => offer.tab,
        Some(SourceKind::Screen) => offer.screen,
        Some(SourceKind::Window) => offer.window.is_some(),
        None => false,
    }
}

pub fn columns_for(width: f32) -> usize {
    if width < 560.0 { 2 } else { 3 }
}

pub fn card_width(width: f32, columns: usize) -> f32 {
    ((width - 2.0 * panel::ROW_INSET - (columns as f32 - 1.0) * space::M) / columns as f32).floor()
}

fn display_host(origin: &str) -> String {
    let host = ardia_state::omnibox::url::host_of(origin);
    if host.is_empty() {
        origin.to_owned()
    } else {
        host
    }
}

pub fn receiver(request: &DisplayRequest) -> String {
    let frame = display_host(&request.frame_origin);
    let page = display_host(&request.origin);
    if !frame.is_empty() && frame != page {
        format!("{frame}, a frame on this page,")
    } else {
        page
    }
}

pub fn subtitle(request: &DisplayRequest, kind: Option<SourceKind>, audio_on: bool) -> String {
    let who = receiver(request);
    if audio_on {
        return format!("{who} will see and hear what you choose.");
    }
    let only_tabs = request
        .audio
        .as_ref()
        .is_some_and(|a| !a.screen && a.window.is_none());
    if only_tabs && kind != Some(SourceKind::Tab) {
        format!("{who} will see what you choose. Only tabs share their audio.")
    } else {
        format!("{who} will see what you choose.")
    }
}

pub fn shareable_tabs(c: &Chrome, tab: &TabId) -> Vec<Arc<Tab>> {
    shareable_tabs_for(c.state, tab)
}

fn shareable_tabs_for(state: &ardia_state::BrowserState, tab: &TabId) -> Vec<Arc<Tab>> {
    let Some(asking) = state.tab(tab.as_str()) else {
        return Vec::new();
    };
    let on_webkit = |id: &TabId| {
        ardia_state::engines::tab_engine(state, id.as_str())
            == ardia_state::model::PageEngine::Webkit
    };
    if on_webkit(tab) {
        return Vec::new();
    }
    let engine = |t: &Tab| state.engine_profile(&t.profile_id);
    let profile = engine(asking);
    let mut tabs: Vec<Arc<Tab>> = state
        .tabs
        .values()
        .filter(|t| {
            t.page.has_page()
                && engine(t) == profile
                && !on_webkit(&t.id)
                && (t.url.starts_with("http:")
                    || t.url.starts_with("https:")
                    || t.url.starts_with("file:"))
        })
        .cloned()
        .collect();
    tabs.sort_by(|a, b| {
        (b.id == *tab)
            .cmp(&(a.id == *tab))
            .then(b.last_active_at.cmp(&a.last_active_at))
    });
    tabs
}

fn source_available(
    host: &Arc<dyn UiHost>,
    state: &ardia_state::BrowserState,
    tab: &TabId,
    id: &str,
    kind: SourceKind,
) -> bool {
    match kind {
        SourceKind::Tab => id.strip_prefix(TAB_PREFIX).is_some_and(|shared| {
            shareable_tabs_for(state, tab)
                .iter()
                .any(|candidate| candidate.id.as_str() == shared)
        }),
        SourceKind::Window | SourceKind::Screen => {
            (id == NATIVE_WINDOW_PICK || id == NATIVE_SCREEN_PICK)
                && host.native_display_picker(tab)
                || host.display_source_live(id, kind)
        }
    }
}

struct Card {
    id: String,
    title: String,
    tab: Option<Arc<Tab>>,
    badge: Option<&'static str>,
    kind: SourceKind,
    pid: Option<i32>,
}

fn selected_first(ids: impl Iterator<Item = String>, selected: Option<&str>) -> Vec<String> {
    let mut ids: Vec<String> = ids.collect();
    if let Some(at) = selected.and_then(|selected| ids.iter().position(|id| id == selected)) {
        ids[..=at].rotate_right(1);
    }
    ids
}

fn card_glyph(c: &Chrome, card: &Card, size: f32, frame: f32) -> AnyElement {
    let app_icon = card.pid.and_then(|pid| c.host.app_icon_for_pid(pid, size));
    match (&card.tab, card.kind, app_icon) {
        (Some(tab), _, _) => render_favicon(&c.favicon(tab), size, c.p),
        (None, SourceKind::Window, Some(icon)) => img(icon)
            .size(px(if size > 20.0 { 28.0 } else { 16.0 }))
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        (None, SourceKind::Screen, _) => symbol(
            c.host.as_ref(),
            "display",
            size * 0.7,
            frame,
            SymbolWeight::Regular,
            c.p.text_secondary,
        ),
        (None, _, _) => symbol(
            c.host.as_ref(),
            "macwindow",
            size * 0.7,
            frame,
            SymbolWeight::Regular,
            c.p.text_secondary,
        ),
    }
}

fn preview_tokens(c: &Chrome) -> (Hsla, Hsla) {
    let shade = |a: f32| crate::primitives::theme_bridge::neutral_ink(c.p.dark).opacity(a);
    if c.p.dark {
        (shade(0.15), shade(0.05))
    } else {
        (shade(0.12), shade(0.03))
    }
}

#[allow(clippy::too_many_arguments)]
fn source_card(
    c: &Chrome,
    tab: &TabId,
    request: &str,
    segment: Segment,
    columns: usize,
    index: usize,
    probe: Rc<RefCell<FrameProbe>>,
    card: Card,
    width: f32,
    thumb: Option<Arc<gpui::Image>>,
    selected: bool,
) -> AnyElement {
    let ring = if selected { SELECTED_RING } else { 0.0 };
    let preview_width = width - 2.0 * space::M;
    let preview_height = preview_width * ASPECT;
    let (border, fill) = preview_tokens(c);
    let picked_fill = crate::primitives::theme_bridge::neutral_ink(c.p.dark).opacity(if c.p.dark {
        0.14
    } else {
        0.08
    });
    let hover = c.p.row_hover;
    let select_window = c.window.id.as_str().to_owned();
    let select_tab = tab.clone();
    let down_window = c.window.id.as_str().to_owned();
    let down_tab = tab.clone();
    let down_request = request.to_owned();
    let down_id = card.id.clone();
    let share_tab = tab.clone();
    let request_select = request.to_owned();
    let id = card.id.clone();
    let share_id = card.id.clone();
    let share_host = Arc::clone(c.host);
    let kind = card.kind;
    div()
        .id(SharedString::from(format!("share-card:{}", card.id)))
        .relative()
        .a11y_button(card.title.clone())
        .aria_selected(selected)
        .debug_selector({
            let id = card.id.clone();
            move || format!("share-card:{id}")
        })
        .w(px(width))
        .p(px(space::M - ring))
        .rounded(px(radius::control()))
        .border(px(ring))
        .border_color(c.p.form_accent)
        .when(selected, |this| this.bg(picked_fill))
        .when(!selected, |this| this.hover(move |s| s.bg(hover)))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            let pressed = ready_picker(window, &down_window, &down_tab)
                .filter(|shown| {
                    card_matches_point(
                        shown,
                        &down_request,
                        segment,
                        columns,
                        index,
                        &down_id,
                        kind,
                        event.position,
                    )
                })
                .map(|_| PressedTarget::Card {
                    request: down_request.clone(),
                    segment,
                    index,
                    id: down_id.clone(),
                    kind,
                });
            set_pressed(&down_window, pressed);
        })
        .on_click(move |event, window, _| {
            let pressed = take_pressed(&select_window);
            let Some(shown) = ready_picker(window, &select_window, &select_tab) else {
                return;
            };
            if shown.request != request_select
                || shown.segment != segment
                || shown.columns != columns
                || shown
                    .order
                    .get(index)
                    .map(|(card_id, card_kind)| (card_id.as_str(), *card_kind))
                    != Some((id.as_str(), kind))
            {
                return;
            }
            if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                let expected = PressedTarget::Card {
                    request: request_select.clone(),
                    segment,
                    index,
                    id: id.clone(),
                    kind,
                };
                if pressed.as_ref() != Some(&expected)
                    || !card_matches_point(
                        &shown,
                        &request_select,
                        segment,
                        columns,
                        index,
                        &id,
                        kind,
                        event.position(),
                    )
                {
                    return;
                }
            }
            if event.click_count() >= 2 {
                let audio = shown
                    .picked
                    .as_ref()
                    .is_some_and(|(_, picked_kind)| *picked_kind == kind)
                    && shown.audio;
                share_shown(
                    &share_host,
                    &share_tab,
                    &shown.request,
                    share_id.clone(),
                    kind,
                    audio,
                );
            } else {
                let changed = with_picker(&select_tab, &request_select, |state| {
                    let changed = state.picked.get(&segment) != Some(&id);
                    state.picked.insert(segment, id.clone());
                    changed
                });
                if changed {
                    mark_picker_changing(&select_window);
                }
            }
            window.refresh();
        })
        .child(
            gpui::canvas(
                move |bounds, _, _| {
                    if let Some(slot) = probe.borrow_mut().card_bounds.get_mut(index) {
                        *slot = Some(bounds_bits(bounds));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .w(px(preview_width))
                .h(px(preview_height))
                .rounded(px(radius::badge()))
                .border(px(0.5))
                .border_color(border)
                .bg(fill)
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .map(|this| match thumb {
                    Some(image) => this.child(
                        img(image)
                            .w(px(preview_width))
                            .h(px(preview_height))
                            .object_fit(ObjectFit::Cover),
                    ),
                    None => this.child(card_glyph(c, &card, 32.0, 28.0)),
                }),
        )
        .child(
            div()
                .mt(px(space::S))
                .flex()
                .items_center()
                .gap(px(space::S))
                .child(card_glyph(c, &card, 16.0, 16.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TypeSize::Small.points()))
                        .child(SharedString::from(card.title)),
                )
                .children(card.badge.map(|text| {
                    badge(text, c.p)
                        .tone(BadgeTone::Accent)
                        .small()
                        .into_any_element()
                })),
        )
        .into_any_element()
}

fn share_shown(
    host: &Arc<dyn UiHost>,
    tab: &TabId,
    request: &str,
    id: String,
    kind: SourceKind,
    shown_audio: bool,
) {
    let state = host.store().snapshot();
    if !source_available(host, &state, tab, &id, kind) {
        return;
    }
    let request_info = host.display_request(tab).filter(|info| info.id == request);
    let controller = request_info.as_ref().is_some_and(|r| r.controller);
    let offer = request_info.and_then(|r| r.audio);
    let audio = shown_audio && audio_offered(Some(kind), offer.as_ref());
    let deferred_native = id == NATIVE_WINDOW_PICK || id == NATIVE_SCREEN_PICK;
    let accepted = match id.strip_prefix(TAB_PREFIX) {
        Some(shared) => {
            host.share_tab_with(tab.clone(), request.to_owned(), TabId::from(shared), audio)
        }
        None => host.answer_display_request(tab.clone(), request.to_owned(), Some(id), audio),
    };
    if !accepted || deferred_native {
        return;
    }
    ardia_telemetry::counts::count(match kind {
        SourceKind::Tab => "shares_picked_tab",
        SourceKind::Window => "shares_picked_window",
        SourceKind::Screen => "shares_picked_screen",
    });
    if controller {
        ardia_telemetry::counts::count("shares_with_capture_controller");
    }
}

type BoundsBits = (u32, u32, u32, u32);

fn bounds_bits(bounds: gpui::Bounds<gpui::Pixels>) -> BoundsBits {
    (
        f32::from(bounds.origin.x).to_bits(),
        f32::from(bounds.origin.y).to_bits(),
        f32::from(bounds.size.width).to_bits(),
        f32::from(bounds.size.height).to_bits(),
    )
}

fn bounds_contains(bits: BoundsBits, at: gpui::Point<gpui::Pixels>) -> bool {
    let x = f32::from_bits(bits.0);
    let y = f32::from_bits(bits.1);
    let w = f32::from_bits(bits.2);
    let h = f32::from_bits(bits.3);
    let px = f32::from(at.x);
    let py = f32::from(at.y);
    w > 0.0 && h > 0.0 && px >= x && px <= x + w && py >= y && py <= y + h
}

struct FrameProbe {
    visible: bool,
    sources_bounds: Option<BoundsBits>,
    card_bounds: Vec<Option<BoundsBits>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PickerSnapshot {
    tab: TabId,
    request: String,
    segment: Segment,
    picked: Option<(String, SourceKind)>,
    audio: bool,
    order: Vec<(String, SourceKind)>,
    card_bounds: Vec<Option<BoundsBits>>,
    sources_bounds: Option<BoundsBits>,
    columns: usize,
    needs_access: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PressedTarget {
    Card {
        request: String,
        segment: Segment,
        index: usize,
        id: String,
        kind: SourceKind,
    },
    Confirm {
        request: String,
        picked: Option<(String, SourceKind)>,
        audio: bool,
    },
    Cancel {
        request: String,
    },
    Audio {
        request: String,
        segment: Segment,
        kind: SourceKind,
        audio: bool,
    },
    Segment {
        request: String,
        segment: Segment,
    },
    Settings {
        request: String,
    },
}

struct WindowPicker {
    since_frame: u64,
    dirty: bool,
    snapshot: Option<PickerSnapshot>,
    drawn: Option<DrawnRequest>,
    pressed: Option<PressedTarget>,
}

#[derive(Clone)]
struct DrawnRequest {
    tab: TabId,
    request: String,
    since: std::time::Instant,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<String, WindowPicker>> = RefCell::new(HashMap::new());
}

#[allow(clippy::too_many_arguments)]
fn card_matches_point(
    shown: &PickerSnapshot,
    request: &str,
    segment: Segment,
    columns: usize,
    index: usize,
    id: &str,
    kind: SourceKind,
    at: gpui::Point<gpui::Pixels>,
) -> bool {
    shown.request == request
        && shown.segment == segment
        && shown.columns == columns
        && shown
            .order
            .get(index)
            .map(|(card_id, card_kind)| (card_id.as_str(), *card_kind))
            == Some((id, kind))
        && shown
            .sources_bounds
            .is_some_and(|bits| bounds_contains(bits, at))
        && shown
            .card_bounds
            .get(index)
            .copied()
            .flatten()
            .is_some_and(|bits| bounds_contains(bits, at))
}

fn audio_matches(
    shown: &PickerSnapshot,
    request: &str,
    segment: Segment,
    kind: SourceKind,
    checked: bool,
) -> bool {
    shown.request == request
        && shown.segment == segment
        && shown.picked.as_ref().map(|(_, picked_kind)| *picked_kind) == Some(kind)
        && shown.audio == checked
}

fn set_pressed(window: &str, target: Option<PressedTarget>) {
    WINDOWS.with(|windows| {
        if let Some(state) = windows.borrow_mut().get_mut(window) {
            state.pressed = target;
        }
    });
}

fn clear_pressed(window: &str) {
    set_pressed(window, None);
}

fn take_pressed(window: &str) -> Option<PressedTarget> {
    WINDOWS.with(|windows| {
        windows
            .borrow_mut()
            .get_mut(window)
            .and_then(|state| state.pressed.take())
    })
}

fn ready_picker(window: &gpui::Window, window_id: &str, tab: &TabId) -> Option<PickerSnapshot> {
    let displayed = window.displayed_frame_id();
    WINDOWS.with(|windows| {
        let windows = windows.borrow();
        let state = windows.get(window_id)?;
        if state.dirty || state.since_frame == 0 || displayed < state.since_frame {
            return None;
        }
        state
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.tab == *tab)
            .cloned()
    })
}

pub fn shown_request(window: &gpui::Window, window_id: &str, tab: &TabId) -> Option<String> {
    ready_picker(window, window_id, tab).map(|picker| picker.request)
}

fn cancellable_request(
    window: &gpui::Window,
    window_id: &str,
    tab: &TabId,
    now: std::time::Instant,
) -> Option<String> {
    shown_request(window, window_id, tab).or_else(|| {
        WINDOWS.with(|windows| {
            let windows = windows.borrow();
            let drawn = windows.get(window_id)?.drawn.as_ref()?;
            (drawn.tab == *tab
                && now.saturating_duration_since(drawn.since) >= CANCEL_WITHOUT_DISPLAY)
                .then(|| drawn.request.clone())
        })
    })
}

fn mark_picker_changing(window: &str) {
    WINDOWS.with(|windows| {
        if let Some(state) = windows.borrow_mut().get_mut(window) {
            state.dirty = true;
            state.pressed = None;
        }
    });
}

fn note_frame(
    window: &str,
    frame_id: u64,
    snapshot: Option<PickerSnapshot>,
    now: std::time::Instant,
) {
    WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        let state = windows
            .entry(window.to_owned())
            .or_insert_with(|| WindowPicker {
                since_frame: frame_id,
                dirty: true,
                snapshot: None,
                drawn: None,
                pressed: None,
            });
        if !state.dirty && state.snapshot == snapshot {
            return;
        }
        state.drawn = snapshot.as_ref().map(|shown| {
            state
                .drawn
                .take()
                .filter(|drawn| drawn.tab == shown.tab && drawn.request == shown.request)
                .unwrap_or_else(|| DrawnRequest {
                    tab: shown.tab.clone(),
                    request: shown.request.clone(),
                    since: now,
                })
        });
        state.since_frame = frame_id;
        state.dirty = false;
        state.snapshot = snapshot;
        state.pressed = None;
    });
}

pub fn note_no_picker(window: &str, frame_id: u64) {
    note_frame(window, frame_id, None, motion_clock::now());
}

fn prune_pickers(state: &ardia_state::BrowserState, host: &Arc<dyn UiHost>) {
    PICKERS.with(|pickers| {
        pickers.borrow_mut().retain(|(tab, request), _| {
            state.tab(tab.as_str()).is_some()
                && host
                    .display_request(tab)
                    .is_some_and(|pending| pending.id == *request)
        });
    });
}

fn forget_closed(state: &ardia_state::BrowserState) {
    WINDOWS.with(|windows| {
        for entry in windows.borrow_mut().values_mut() {
            if entry
                .snapshot
                .as_ref()
                .is_some_and(|picker| state.tab(picker.tab.as_str()).is_none())
            {
                entry.snapshot = None;
                entry.drawn = None;
                entry.dirty = true;
                entry.pressed = None;
            }
        }
    });
}

pub fn picker_key(
    window: &gpui::Window,
    host: &Arc<dyn UiHost>,
    window_id: &str,
    tab: &TabId,
    key: &str,
    is_held: bool,
    now: std::time::Instant,
) -> bool {
    if key == "escape" {
        let Some(request) = cancellable_request(window, window_id, tab, now) else {
            return false;
        };
        if !is_held {
            host.answer_display_request(tab.clone(), request, None, false);
        }
        return true;
    }
    let Some(shown) = ready_picker(window, window_id, tab) else {
        return false;
    };
    let columns = shown.columns.max(1);
    let selected = with_picker(tab, &shown.request, |state| {
        state.picked.get(&shown.segment).cloned()
    })
    .filter(|id| shown.order.iter().any(|(card, _)| card == id))
    .or_else(|| shown.picked.as_ref().map(|(id, _)| id.clone()));
    let at = selected
        .as_ref()
        .and_then(|id| shown.order.iter().position(|(card, _)| card == id));
    let step = |delta: isize| -> Option<usize> {
        if shown.order.is_empty() {
            return None;
        }
        Some(match at {
            None => 0,
            Some(at) => (at as isize + delta).clamp(0, shown.order.len() as isize - 1) as usize,
        })
    };
    let next = match key {
        "enter" => {
            if !is_held && let Some((id, kind)) = shown.picked {
                share_shown(host, tab, &shown.request, id, kind, shown.audio);
            }
            return true;
        }
        "left" => step(-1),
        "right" => step(1),
        "up" => step(-(columns as isize)),
        "down" => step(columns as isize),
        _ => return false,
    };
    if let Some(next) = next {
        let id = shown.order[next].0.clone();
        let changed = with_picker(tab, &shown.request, |state| {
            let changed = state.picked.get(&shown.segment) != Some(&id);
            state.picked.insert(shown.segment, id);
            changed
        });
        if changed {
            mark_picker_changing(window_id);
        }
    }
    true
}

thread_local! {
    static MISSING_NOTED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn share_picker(
    c: &Chrome,
    frame_id: u64,
    tab: Option<&TabId>,
    occluded: bool,
    focus: &gpui::FocusHandle,
) -> Option<AnyElement> {
    forget_closed(c.state);
    prune_pickers(c.state, c.host);
    let request = tab.and_then(|tab| c.host.display_request(tab));
    let (Some(tab), Some(request)) = (tab, request) else {
        note_no_picker(c.window.id.as_str(), frame_id);
        return None;
    };
    let p = c.p;
    let page = c.layout.page();
    let width = WIDTH.min(page.w - 24.0).max(0.0);
    let columns = columns_for(width);
    let card_w = card_width(width, columns);
    let (segment, picked, audio_state) = with_picker(tab, &request.id, |s| {
        (s.segment, s.picked.clone(), s.audio.clone())
    });
    let native = segment != Segment::Tabs && c.host.native_display_picker(tab);
    let allowed = segment == Segment::Tabs || native || c.host.screen_recording_allowed();
    if !allowed
        && MISSING_NOTED
            .with(|noted| noted.replace(Some(request.id.clone())))
            .as_ref()
            != Some(&request.id)
    {
        ardia_telemetry::counts::count("share_picker_screen_recording_missing");
    }
    let sources = if allowed && segment != Segment::Tabs && !native {
        c.host.display_sources()
    } else {
        Vec::new()
    };
    let cards: Vec<Card> = match segment {
        Segment::Windows | Segment::Screen if native => {
            let (id, title, kind) = if segment == Segment::Windows {
                (
                    NATIVE_WINDOW_PICK,
                    crate::i18n::t("Choose a Window…"),
                    SourceKind::Window,
                )
            } else {
                (
                    NATIVE_SCREEN_PICK,
                    crate::i18n::t("Choose a Screen…"),
                    SourceKind::Screen,
                )
            };
            vec![Card {
                id: id.into(),
                title: title.into(),
                tab: None,
                badge: None,
                kind,
                pid: None,
            }]
        }
        Segment::Tabs => shareable_tabs(c, tab)
            .into_iter()
            .map(|t| Card {
                id: format!("{TAB_PREFIX}{}", t.id),
                title: if t.title.is_empty() {
                    t.url.clone()
                } else {
                    t.display_title()
                },
                badge: (t.id == *tab).then_some("This Tab"),
                tab: Some(t),
                kind: SourceKind::Tab,
                pid: None,
            })
            .collect(),
        Segment::Screen => sources
            .iter()
            .filter(|s| s.kind == SourceKind::Screen)
            .map(|s| Card {
                id: s.id.clone(),
                title: s.name.clone(),
                tab: None,
                badge: None,
                kind: SourceKind::Screen,
                pid: None,
            })
            .collect(),
        Segment::Windows => sources
            .iter()
            .filter(|s| s.kind == SourceKind::Window)
            .map(|s| Card {
                id: s.id.clone(),
                title: if s.name.is_empty() {
                    if s.app.is_empty() {
                        "Window".into()
                    } else {
                        s.app.clone()
                    }
                } else {
                    s.name.clone()
                },
                tab: None,
                badge: None,
                kind: SourceKind::Window,
                pid: s.pid,
            })
            .collect(),
    };
    let needs_access = segment != Segment::Tabs && !allowed;
    let mut selected = picked.get(&segment).cloned();
    let first_visit = with_picker(tab, &request.id, |s| {
        if cards.is_empty() || needs_access {
            return false;
        }
        s.seen_segments.insert(segment)
    });
    if first_visit && cards.len() == 1 && !needs_access && selected.is_none() {
        selected = Some(cards[0].id.clone());
        let lone = cards[0].id.clone();
        with_picker(tab, &request.id, |s| {
            s.picked.insert(segment, lone);
        });
    }
    let selected_kind = cards
        .iter()
        .find(|card| Some(&card.id) == selected.as_ref())
        .map(|card| card.kind);
    let audio_on = selected_kind.is_some_and(|k| {
        audio_offered(Some(k), request.audio.as_ref())
            && audio_state.get(&k).copied().unwrap_or(false)
    });
    let thumbs = if segment != Segment::Tabs && allowed && !native {
        let ids = selected_first(
            cards.iter().map(|card| card.id.clone()),
            selected.as_deref(),
        );
        c.host.display_thumbnails(&ids, THUMB_WIDTH, &request.id)
    } else {
        HashMap::new()
    };
    let cancel_host = Arc::clone(c.host);
    let cancel_window = c.window.id.as_str().to_owned();
    let cancel_tab = tab.clone();
    let cancel_request = request.id.clone();
    let share_host = Arc::clone(c.host);
    let share_window = c.window.id.as_str().to_owned();
    let share_tab = tab.clone();
    let share_request = request.id.clone();
    let share_pick = selected.clone().zip(selected_kind);
    let segment_window = c.window.id.as_str().to_owned();
    let segment_tab = tab.clone();
    let segment_request = request.id.clone();
    let order: Vec<(String, SourceKind)> = cards
        .iter()
        .map(|card| (card.id.clone(), card.kind))
        .collect();
    let probe = Rc::new(RefCell::new(FrameProbe {
        visible: false,
        sources_bounds: None,
        card_bounds: vec![None; order.len()],
    }));
    let drawn_window = c.window.id.as_str().to_owned();
    let base_snapshot = PickerSnapshot {
        tab: tab.clone(),
        request: request.id.clone(),
        segment,
        picked: share_pick.clone(),
        audio: audio_on,
        order,
        card_bounds: Vec::new(),
        sources_bounds: None,
        columns,
        needs_access,
    };
    let body = if needs_access {
        let host = Arc::clone(c.host);
        let settings_window = c.window.id.as_str().to_owned();
        let settings_tab = tab.clone();
        let settings_request = request.id.clone();
        let settings_down_window = c.window.id.as_str().to_owned();
        let settings_down_tab = tab.clone();
        let settings_down_request = request.id.clone();
        div()
            .px(px(panel::INSET))
            .pt(px(space::XS))
            .flex()
            .flex_col()
            .gap(px(space::XS))
            .child(
                div()
                    .text_size(px(TypeSize::Small.points()))
                    .text_color(p.text_secondary)
                    .child(crate::i18n::t("To share a window or your entire screen, turn on Ardia in System Settings › Privacy & Security › Screen Recording, then quit and reopen Ardia.")),
            )
            .child(
                div()
                    .flex()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .capture_any_mouse_down(move |event, window, _| {
                        if event.button != MouseButton::Left {
                            return;
                        }
                        let pressed = ready_picker(window, &settings_down_window, &settings_down_tab)
                            .filter(|shown| {
                                shown.request == settings_down_request && shown.needs_access
                            })
                            .map(|_| PressedTarget::Settings {
                                request: settings_down_request.clone(),
                            });
                        set_pressed(&settings_down_window, pressed);
                    })
                    .child(
                        PushButton::new("share-open-settings", crate::i18n::t("Open System Settings"), p)
                            .selector("share-open-settings")
                            .kind(ButtonKind::Link)
                            .on_click(move |event, window, _| {
                        let pressed = take_pressed(&settings_window);
                        if !matches!(event, gpui::ClickEvent::Keyboard(_))
                            && pressed
                                != Some(PressedTarget::Settings {
                                    request: settings_request.clone(),
                                })
                        {
                            return;
                        }
                        if !ready_picker(window, &settings_window, &settings_tab).is_some_and(
                            |shown| shown.request == settings_request && shown.needs_access,
                        ) {
                            return;
                        }
                        ardia_telemetry::counts::count("share_picker_screen_recording_asked");
                        host.screen_share_command(crate::host::ScreenShareCommand::RequestRecording)
                    }),
                    ),
            )
            .into_any_element()
    } else if cards.is_empty() {
        div()
            .px(px(panel::INSET))
            .pt(px(space::XS))
            .text_size(px(TypeSize::Small.points()))
            .text_color(p.text_secondary)
            .child(if segment == Segment::Tabs {
                "No other tabs can be shared right now."
            } else {
                "Nothing can be shared right now."
            })
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_wrap()
            .gap(px(space::M))
            .children(cards.into_iter().enumerate().map(|(index, card)| {
                let is = Some(&card.id) == selected.as_ref();
                let thumb = match &card.tab {
                    Some(shown) => c.host.tab_preview(&shown.id, is),
                    None => thumbs.get(&card.id).cloned(),
                };
                source_card(
                    c,
                    tab,
                    &request.id,
                    segment,
                    columns,
                    index,
                    Rc::clone(&probe),
                    card,
                    card_w,
                    thumb,
                    is,
                )
            }))
            .into_any_element()
    };
    let checkbox = selected_kind
        .filter(|k| audio_offered(Some(*k), request.audio.as_ref()))
        .map(|kind| {
            let audio_window = c.window.id.as_str().to_owned();
            let audio_down_window = c.window.id.as_str().to_owned();
            let audio_key_window = c.window.id.as_str().to_owned();
            let tab = tab.clone();
            let down_tab = tab.clone();
            let key_tab = tab.clone();
            let id = request.id.clone();
            let down_id = request.id.clone();
            let key_id = request.id.clone();
            let checked = audio_state.get(&kind).copied().unwrap_or(false);
            div()
                .debug_selector(|| "share-audio".into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_any_mouse_down(move |event, window, _| {
                    if event.button != MouseButton::Left {
                        return;
                    }
                    let pressed = ready_picker(window, &audio_down_window, &down_tab)
                        .filter(|shown| audio_matches(shown, &down_id, segment, kind, checked))
                        .map(|_| PressedTarget::Audio {
                            request: down_id.clone(),
                            segment,
                            kind,
                            audio: checked,
                        });
                    set_pressed(&audio_down_window, pressed);
                })
                .capture_key_down(move |event, window, _| {
                    if event.is_held
                        || !crate::primitives::controls::presses_focused_button(&event.keystroke)
                    {
                        return;
                    }
                    let pressed = ready_picker(window, &audio_key_window, &key_tab)
                        .filter(|shown| audio_matches(shown, &key_id, segment, kind, checked))
                        .map(|_| PressedTarget::Audio {
                            request: key_id.clone(),
                            segment,
                            kind,
                            audio: checked,
                        });
                    set_pressed(&audio_key_window, pressed);
                })
                .child(
                    Checkbox::new(
                        "share-audio",
                        checked,
                        audio_label(kind, request.audio.as_ref().expect("offered")),
                        p,
                    )
                    .on_toggle(move |_, window, _| {
                        let pressed = take_pressed(&audio_window);
                        let expected = PressedTarget::Audio {
                            request: id.clone(),
                            segment,
                            kind,
                            audio: checked,
                        };
                        if pressed.as_ref() != Some(&expected) {
                            return;
                        }
                        let Some(shown) = ready_picker(window, &audio_window, &tab) else {
                            return;
                        };
                        if !audio_matches(&shown, &id, segment, kind, checked) {
                            return;
                        }
                        let next = !shown.audio;
                        with_picker(&tab, &id, |s| {
                            s.audio.insert(kind, next);
                        });
                        mark_picker_changing(&audio_window);
                        window.refresh();
                    }),
                )
                .into_any_element()
        });
    let card_down_window = c.window.id.as_str().to_owned();
    let card_up_window = c.window.id.as_str().to_owned();
    let segment_down_window = c.window.id.as_str().to_owned();
    let segment_down_tab = tab.clone();
    let segment_down_request = request.id.clone();
    let cancel_down_window = c.window.id.as_str().to_owned();
    let cancel_down_tab = tab.clone();
    let cancel_down_request = request.id.clone();
    let share_down_window = c.window.id.as_str().to_owned();
    let share_down_tab = tab.clone();
    let share_down_request = request.id.clone();
    let share_down_pick = share_pick.clone();
    let scroll_window = c.window.id.as_str().to_owned();
    let sources_probe = Rc::clone(&probe);
    let card = surface("share-picker", width, p)
        .debug_selector(|| "share-picker".into())
        .pb(px(panel::INSET))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            clear_pressed(&card_down_window);
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| {
            clear_pressed(&card_up_window);
        })
        .child(header(
            symbol(
                c.host.as_ref(),
                "rectangle.inset.filled.and.person.filled",
                13.0,
                panel::ICON_SLOT,
                SymbolWeight::Regular,
                p.icon,
            ),
            "Share your screen",
            None,
            p,
        ))
        .child(
            div()
                .px(px(panel::INSET))
                .mt(px(-panel::HEADER_GAP))
                .mb(px(space::XS))
                .text_size(px(TypeSize::Small.points()))
                .text_color(p.text_secondary)
                .child(SharedString::from(subtitle(
                    &request,
                    selected_kind,
                    audio_on,
                ))),
        )
        .child(
            div()
                .debug_selector(|| "share-segments".into())
                .px(px(panel::INSET))
                .mt(px(space::XS))
                .mb(px(space::M))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_any_mouse_down(move |event, window, _| {
                    if event.button != MouseButton::Left {
                        return;
                    }
                    let pressed = ready_picker(window, &segment_down_window, &segment_down_tab)
                        .filter(|shown| {
                            shown.request == segment_down_request && shown.segment == segment
                        })
                        .map(|_| PressedTarget::Segment {
                            request: segment_down_request.clone(),
                            segment,
                        });
                    set_pressed(&segment_down_window, pressed);
                })
                .child(
                    Segment::ALL
                        .iter()
                        .fold(
                            Segmented::new(
                                "share-segments",
                                Segment::ALL.iter().position(|s| *s == segment).unwrap_or(0),
                                p,
                            )
                            .label("Share"),
                            |seg, s| seg.option(s.title(), None),
                        )
                        .fill(true)
                        .on_select(move |index, window, _| {
                            let pressed = take_pressed(&segment_window);
                            if pressed
                                != Some(PressedTarget::Segment {
                                    request: segment_request.clone(),
                                    segment,
                                })
                            {
                                return;
                            }
                            let Some(shown) = ready_picker(window, &segment_window, &segment_tab)
                            else {
                                return;
                            };
                            if shown.request != segment_request || shown.segment != segment {
                                return;
                            }
                            let target = Segment::ALL[index.min(2)];
                            if target == segment {
                                return;
                            }
                            with_picker(&segment_tab, &segment_request, |s| s.segment = target);
                            mark_picker_changing(&segment_window);
                            window.refresh();
                        }),
                ),
        )
        .child(
            div()
                .relative()
                .child(
                    div()
                        .id("share-sources")
                        .max_h(px(LIST_MAX_HEIGHT))
                        .overflow_y_scroll()
                        .px(px(panel::ROW_INSET))
                        .on_scroll(move |_, window, _| {
                            mark_picker_changing(&scroll_window);
                            window.refresh();
                        })
                        .child(body),
                )
                .child(
                    gpui::canvas(
                        move |bounds, _, _| {
                            sources_probe.borrow_mut().sources_bounds = Some(bounds_bits(bounds));
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::M))
                .px(px(panel::INSET))
                .mt(px(space::L))
                .children(checkbox)
                .child(div().flex_1())
                .child(
                    div()
                        .debug_selector(|| "share-cancel".into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .capture_any_mouse_down(move |event, window, cx| {
                            if event.button != MouseButton::Left {
                                return;
                            }
                            let pressed = cancellable_request(
                                window,
                                &cancel_down_window,
                                &cancel_down_tab,
                                motion_clock::now_in(cx),
                            )
                            .filter(|request| *request == cancel_down_request)
                            .map(|request| PressedTarget::Cancel { request });
                            set_pressed(&cancel_down_window, pressed);
                        })
                        .child(pill(
                            "share-cancel",
                            "Cancel",
                            p,
                            move |event, window, cx| {
                                let pressed = take_pressed(&cancel_window);
                                if !matches!(event, gpui::ClickEvent::Keyboard(_))
                                    && pressed
                                        != Some(PressedTarget::Cancel {
                                            request: cancel_request.clone(),
                                        })
                                {
                                    return;
                                }
                                if cancellable_request(
                                    window,
                                    &cancel_window,
                                    &cancel_tab,
                                    motion_clock::now_in(cx),
                                )
                                .is_some_and(|request| request == cancel_request)
                                {
                                    cancel_host.answer_display_request(
                                        cancel_tab.clone(),
                                        cancel_request.clone(),
                                        None,
                                        false,
                                    );
                                }
                            },
                        )),
                )
                .child(
                    div()
                        .debug_selector(|| "share-confirm".into())
                        .when(share_pick.is_none(), |this| this.opacity(0.4))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .capture_any_mouse_down(move |event, window, _| {
                            if event.button != MouseButton::Left {
                                return;
                            }
                            let pressed = share_down_pick
                                .as_ref()
                                .and_then(|_| {
                                    ready_picker(window, &share_down_window, &share_down_tab)
                                })
                                .filter(|shown| {
                                    shown.request == share_down_request
                                        && shown.picked == share_down_pick
                                        && shown.audio == audio_on
                                })
                                .map(|_| PressedTarget::Confirm {
                                    request: share_down_request.clone(),
                                    picked: share_down_pick.clone(),
                                    audio: audio_on,
                                });
                            set_pressed(&share_down_window, pressed);
                        })
                        .child(primary_pill(
                            "share-confirm",
                            "Share",
                            p,
                            move |event, window, _| {
                                let pressed = take_pressed(&share_window);
                                if !matches!(event, gpui::ClickEvent::Keyboard(_))
                                    && pressed
                                        != Some(PressedTarget::Confirm {
                                            request: share_request.clone(),
                                            picked: share_pick.clone(),
                                            audio: audio_on,
                                        })
                                {
                                    return;
                                }
                                if let Some(shown) = ready_picker(window, &share_window, &share_tab)
                                    && shown.request == share_request
                                    && shown.picked == share_pick
                                    && shown.audio == audio_on
                                    && let Some((id, kind)) = shown.picked
                                {
                                    share_shown(
                                        &share_host,
                                        &share_tab,
                                        &shown.request,
                                        id,
                                        kind,
                                        shown.audio,
                                    );
                                }
                            },
                        )),
                ),
        );
    let opacity_probe = Rc::clone(&probe);
    let finalize_probe = Rc::clone(&probe);
    let left = crate::window::overlay_stage::centred_left(c.layout, page, width);
    let edge =
        crate::window::caption_buttons::page_top_clear_of_corner(c.layout, left, width, page.y);
    Some(
        div()
            .track_focus(focus)
            .absolute()
            .left(px(left))
            .top(px(edge + panel::POPOVER_MARGIN))
            .child(crate::primitives::appear::rise_notifying(
                gpui::ElementId::Name(format!("share-picker-in:{}", request.id).into()),
                card,
                crate::primitives::appear::Rise::popover(
                    crate::primitives::appear::OriginX::Left,
                    false,
                ),
                move |pose| {
                    opacity_probe.borrow_mut().visible = !occluded && pose.opacity >= 0.999;
                },
            ))
            .child(
                gpui::canvas(
                    move |_, _, cx| {
                        let probed = finalize_probe.borrow();
                        let snapshot = probed.visible.then(|| PickerSnapshot {
                            card_bounds: probed.card_bounds.clone(),
                            sources_bounds: probed.sources_bounds,
                            ..base_snapshot.clone()
                        });
                        note_frame(&drawn_window, frame_id, snapshot, motion_clock::now_in(cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .into_any_element(),
    )
}

crate::window::forget::window_state! {
    static BARS: HashMap<String, Presence<()>>;
    static LAST_BAR: HashMap<String, (TabId, TabId, TabShare)>;
}

pub fn bar_height(window: &str, shown: bool, now: std::time::Instant) -> (f32, bool) {
    let still = motion_clock::still();
    BARS.with(|bars| {
        let mut bars = bars.borrow_mut();
        let first_seen = !bars.contains_key(window);
        let bar = bars.entry(window.to_owned()).or_default();
        let height = SHARE_BAR_HEIGHT * bar.amount(shown, now, still || first_seen);
        let bars_moving = bar.running(now) || crate::bookmarks_bar::fit::sliding(window, now);
        (height, bars_moving)
    })
}

pub(crate) fn forget_window(window: &str) {
    let empty = WINDOWS.with(|windows| {
        let mut windows = windows.borrow_mut();
        crate::window::forget::forget_in(&mut *windows, window);
        windows.is_empty()
    });
    if empty {
        PICKERS.with(|pickers| pickers.borrow_mut().clear());
    }
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    vec![(
        "share::WINDOWS",
        WINDOWS.with(|windows| crate::window::forget::kept_in(&*windows.borrow(), window)),
    )]
}

fn share_bar_label(is_shared: bool, host: &str, strong: Hsla) -> gpui::StyledText {
    let what = if is_shared { "this tab" } else { "another tab" };
    let lead = "Sharing ";
    let text = format!("{lead}{what} with {host}");
    let bold = gpui::HighlightStyle {
        font_weight: Some(FontWeight::SEMIBOLD),
        color: Some(strong),
        ..Default::default()
    };
    gpui::StyledText::new(text).with_highlights([(lead.len()..lead.len() + what.len(), bold)])
}

pub fn share_bar(c: &Chrome, tab: &TabId) -> Option<AnyElement> {
    let window = c.window.id.as_str().to_owned();
    let (capturer, share) = match c.host.share_bar(tab) {
        Some(found) => {
            LAST_BAR.with(|last| {
                last.borrow_mut()
                    .insert(window, (tab.clone(), found.0.clone(), found.1.clone()))
            });
            found
        }
        None => LAST_BAR.with(|last| {
            last.borrow()
                .get(&window)
                .filter(|(shown, _, _)| shown == tab)
                .map(|(_, capturer, share)| (capturer.clone(), share.clone()))
        })?,
    };
    let p = c.p;
    let is_shared = share.captured == *tab;
    let host = display_host(&share.origin);
    let border = p.panel_border;
    let action = {
        let host_ref = Arc::clone(c.host);
        let capturer = capturer.clone();
        let shown = share.clone();
        let tab = tab.clone();
        if is_shared {
            pill("share-stop", "Stop Sharing", p, move |_, _, _| {
                host_ref.screen_share_command(crate::host::ScreenShareCommand::StopSharing {
                    capturer: capturer.clone(),
                    share: shown.clone(),
                })
            })
        } else if share.switchable {
            div()
                .debug_selector(|| "share-instead".into())
                .child(primary_pill(
                    "share-instead",
                    "Share This Tab Instead",
                    p,
                    move |_, _, _| {
                        host_ref.screen_share_command(
                            crate::host::ScreenShareCommand::ShareInstead {
                                capturer: capturer.clone(),
                                share: shown.clone(),
                                tab: tab.clone(),
                            },
                        )
                    },
                ))
                .into_any_element()
        } else {
            div().into_any_element()
        }
    };
    let dismiss_host = Arc::clone(c.host);
    let dismiss_tab = tab.clone();
    let dismiss_share = share;
    Some(
        div()
            .debug_selector(|| "share-bar".into())
            .h(px(SHARE_BAR_HEIGHT))
            .flex()
            .items_center()
            .gap(px(space::ML))
            .pl(px(space::L))
            .pr(px(space::M))
            .border_b(px(0.5))
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .size(px(20.))
                    .rounded_full()
                    .bg(p.destructive)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(symbol(
                        c.host.as_ref(),
                        "rectangle.inset.filled",
                        9.0,
                        14.0,
                        SymbolWeight::Bold,
                        crate::primitives::theme_bridge::hsla(
                            ardia_theme::tokens::media::FOREGROUND,
                        ),
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "share-bar-label".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(TypeSize::Body.points()))
                    .text_color(p.text_secondary)
                    .child(share_bar_label(is_shared, &host, p.text)),
            )
            .child(action)
            .child(pill("share-dismiss", "Dismiss", p, move |_, _, _| {
                dismiss_host.screen_share_command(crate::host::ScreenShareCommand::DismissBar {
                    capturer: capturer.clone(),
                    share: dismiss_share.clone(),
                    tab: dismiss_tab.clone(),
                })
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(audio: Option<AudioOffer>) -> DisplayRequest {
        DisplayRequest {
            id: "r".into(),
            origin: "https://meet.example".into(),
            frame_origin: "https://meet.example".into(),
            audio,
            controller: false,
        }
    }

    #[test]
    fn the_selected_source_asks_for_its_thumbnail_first() {
        let ids = || (0..300).map(|i| format!("window:{i}:0"));
        let ordered = selected_first(ids(), Some("window:280:0"));
        assert_eq!(ordered.len(), 300);
        assert_eq!(ordered[0], "window:280:0");
        assert_eq!(ordered[1], "window:0:0");
        assert_eq!(ordered[280], "window:279:0");
        assert_eq!(ordered[281], "window:281:0");
        assert_eq!(selected_first(ids(), None), ids().collect::<Vec<_>>());
        assert_eq!(
            selected_first(ids(), Some("window:gone:0")),
            ids().collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_picker_lays_out_like_the_old_one() {
        assert_eq!(columns_for(600.0), 3);
        assert_eq!(columns_for(500.0), 2);
        assert_eq!(
            card_width(600.0, 3),
            ((600.0 - 12.0 - 16.0) / 3.0f32).floor()
        );
    }

    #[test]
    fn subtitles_say_who_sees_and_hears() {
        let tab_only = Some(AudioOffer {
            tab: true,
            screen: false,
            window: None,
        });
        assert_eq!(
            subtitle(&request(None), Some(SourceKind::Tab), false),
            "meet.example will see what you choose."
        );
        assert_eq!(
            subtitle(&request(tab_only.clone()), Some(SourceKind::Tab), true),
            "meet.example will see and hear what you choose."
        );
        assert_eq!(
            subtitle(&request(tab_only), Some(SourceKind::Screen), false),
            "meet.example will see what you choose. Only tabs share their audio."
        );
        let mut framed = request(None);
        framed.frame_origin = "https://widget.example".into();
        assert_eq!(receiver(&framed), "widget.example, a frame on this page,");
    }

    #[test]
    fn audio_labels_match_the_source() {
        let offer = AudioOffer {
            tab: true,
            screen: true,
            window: Some("application".into()),
        };
        assert_eq!(audio_label(SourceKind::Tab, &offer), "Also share tab audio");
        assert_eq!(
            audio_label(SourceKind::Window, &offer),
            "Also share application audio"
        );
        assert_eq!(
            audio_label(SourceKind::Screen, &offer),
            "Also share system audio"
        );
        assert!(audio_offered(Some(SourceKind::Window), Some(&offer)));
        assert!(!audio_offered(None, Some(&offer)));
    }

    #[test]
    fn window_and_screen_audio_start_unchecked_and_only_tab_audio_starts_checked() {
        let state = PickerState::fresh(&TabId::new("tab"));
        for (kind, checked) in [
            (SourceKind::Tab, true),
            (SourceKind::Screen, false),
            (SourceKind::Window, false),
        ] {
            assert_eq!(state.audio.get(&kind), Some(&checked), "{kind:?}");
        }
    }

    #[test]
    fn share_glyphs_draw_without_sf_symbols() {
        for name in [
            "display",
            "macwindow",
            "rectangle.inset.filled",
            "rectangle.inset.filled.and.person.filled",
        ] {
            crate::icon_picker::symbols::assert_draws_own_bundled_glyph(name);
        }
    }
}
