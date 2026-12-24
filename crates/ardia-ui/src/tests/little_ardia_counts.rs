use std::sync::Arc;

use ardia_state::Action;
use ardia_state::TabId;
use ardia_state::windows::WindowKind;
use gpui::{TestAppContext, WindowHandle};

use super::support::{OpenWindow, SteppedClock, Telemetry, start_telemetry};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

struct Sharing {
    dir: std::path::PathBuf,
    on: Option<ardia_telemetry::consent::Consent>,
    _scope: ardia_telemetry::scope::Entered,
}

impl Drop for Sharing {
    fn drop(&mut self) {
        ardia_telemetry::client::stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sharing_on(tag: &str) -> Sharing {
    let Telemetry { dir, on, scope } = start_telemetry(tag, "11111111-2222-4333-8444-555555555559");
    Sharing {
        dir,
        on,
        _scope: scope,
    }
}

fn taken(sharing: &Sharing) -> impl Fn(&str) -> u64 {
    let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
    move |field| {
        counts
            .get(field)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    }
}

pub(super) fn little_ardia(
    cx: &mut TestAppContext,
    host: &Arc<MockUiHost>,
    page_view: bool,
) -> (WindowHandle<LittleArdiaWindowView>, TabId) {
    cx.update(crate::bind_global_keybindings);
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let tab = host
        .store()
        .snapshot()
        .active_tab(id.as_str())
        .map(|tab| tab.id.clone())
        .expect("a tab");
    if page_view {
        host.set_native_views(
            tab.clone(),
            Some(ardia_engine::NativeViewHandle(
                std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            )),
            None,
        );
    }
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle.with_view(cx, |_, window, _| window.activate_window());
    cx.run_until_parked();
    (handle, tab)
}

#[gpui::test]
fn escape_with_nothing_focused_counts_an_unfocused_close(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-escape-unfocused");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_escape_closes_unfocused"), 1);
    assert_eq!(field("little_ardia_escape_closes"), 0);
    assert_eq!(field("little_ardia_escape_closes_blank"), 0);
}

#[gpui::test]
fn copying_the_address_in_little_ardia_teaches_the_copy_url_shortcut(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-copy-url-hint");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-c"));
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://news.example/story")
    );
    let shown = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .len()
    };
    assert_eq!(shown(&host), 0, "the hint waits until the bar closes");
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let state = host.store().snapshot();
    let toasts = &state.window(window.as_str()).expect("window").chrome.toasts;
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].message, crate::popovers::toast::COPY_URL_HINT);
    assert_eq!(
        crate::popovers::toast::hinted_keys(&toasts[0]).map(str::to_owned),
        crate::keybindings::hint(&state, "copyUrl")
    );
    assert_eq!(taken(&sharing)("copy_url_shortcut_hints"), 1);
}

fn pass(visual: &mut gpui::VisualTestContext, ms: u64) {
    let step = std::time::Duration::from_millis(ms);
    crate::sidebar::motion_clock::advance(step);
    visual.executor().advance_clock(step);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
}

fn play_frames(visual: &mut gpui::VisualTestContext, ms: u64) {
    for _ in 0..ms / 16 {
        pass(visual, 16);
    }
}

#[gpui::test]
fn copy_url_in_little_ardia_uses_the_highlighted_address(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, false);
    cx.simulate_keystrokes(handle.into(), &super::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_input(handle.into(), "google.com");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), &super::support::chord("cmd-shift-c"));
    cx.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://google.com")
    );
    let state = host.store().snapshot();
    assert_eq!(
        state.tab(tab.as_str()).expect("tab").url,
        "https://news.example/story"
    );
}

#[gpui::test]
fn copy_url_in_little_ardia_shows_a_toast_that_expires(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let sharing = sharing_on("little-copy-url-toast");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("shift-cmd-c"));
    cx.run_until_parked();
    let toasts = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .clone()
    };
    let shown = toasts(&host);
    assert_eq!(shown.len(), 1);
    let copied_id = shown[0].id;
    assert_eq!(shown[0].message, "Copied Current URL");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://news.example/story")
    );
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let bounds = visual.debug_bounds("toasts").expect("toasts layer");
    let viewport = visual.update(|window, _| window.viewport_size());
    assert!(
        f32::from(bounds.top()) < f32::from(viewport.height) * 0.5,
        "toasts should sit at the top of the card as in the main window, got top={:?} in height={:?}",
        bounds.top(),
        viewport.height
    );
    assert_eq!(taken(&sharing)("little_ardia_url_copies"), 1);
    play_frames(&mut visual, 1_000);
    pass(&mut visual, crate::popovers::toast::TOAST_MS as u64);
    assert!(
        handle
            .read_with(&visual, |view, _| view.toast_leaving_since(copied_id))
            .expect("open")
            .is_some()
    );
    pass(
        &mut visual,
        crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
    );
    assert!(toasts(&host).is_empty());

    let reveal = format!("{}/tmp/report.pdf", crate::popovers::toast::REVEAL_ACTION);
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: crate::popovers::toast::toast(
            "Saved report.pdf",
            ardia_state::windows::ToastKind::Info,
            Some(&reveal),
            crate::sidebar::motion_clock::now_ms(),
        ),
    });
    visual.run_until_parked();
    visual.simulate_keystrokes(&crate::tests::support::chord("shift-cmd-c"));
    visual.run_until_parked();
    assert_eq!(toasts(&host).len(), 2);
    let button = visual
        .debug_bounds("toast-action")
        .expect("the toast's button");
    host.take_calls();
    visual.simulate_click(button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        host.calls()
            .contains(&crate::mock::HostCall::Reveal("/tmp/report.pdf".into()))
    );
    assert_eq!(toasts(&host).len(), 1);
    assert_eq!(toasts(&host)[0].message, "Copied Current URL");
}

#[gpui::test]
fn copy_link_button_in_little_ardia_copies_the_clean_link_and_toasts(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-copy-link-toast");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    host.dispatch(Action::UpdatePage {
        tab,
        update: ardia_state::actions::PageUpdate {
            url: Some("https://news.example/story?utm_source=mail&id=7".into()),
            ..Default::default()
        },
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let button = visual.debug_bounds("little-copy").expect("Copy Link");
    visual.simulate_click(button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://news.example/story?id=7")
    );
    let state = host.store().snapshot();
    let toasts: Vec<&str> = state
        .window(window.as_str())
        .expect("window")
        .chrome
        .toasts
        .iter()
        .map(|toast| toast.message.as_str())
        .collect();
    assert_eq!(toasts, ["Copied a clean link without trackers"]);
    assert_eq!(taken(&sharing)("little_ardia_url_copies"), 1);
}

#[gpui::test]
fn a_little_ardia_toast_sits_below_an_open_find_bar(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-f"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("shift-cmd-c"));
    cx.run_until_parked();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual
        .executor()
        .advance_clock(crate::window::overlay_stage::APPEAR * 2);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let find = visual.debug_bounds("find-bar").expect("the find bar");
    let toasts = visual.debug_bounds("toasts").expect("the toast");
    assert!(
        toasts.top() >= find.bottom(),
        "the toast starts below the find bar ({:?}), got top={:?}",
        find.bottom(),
        toasts.top()
    );
}

#[gpui::test]
fn little_ardia_keeps_the_copy_toast_visible_with_replace_at_minimum_size(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: ardia_state::settings::SettingsPatch::new().set("interfaceScale", 1.5),
        from_sync: false,
    });
    let (handle, _) = little_ardia(cx, &host, false);
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    let [width, height] = ardia_theme::layout::LITTLE_ARDIA_MIN_SIZE;
    visual.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
    for keys in ["alt-cmd-f", "shift-cmd-c"] {
        cx.simulate_keystrokes(handle.into(), &super::support::chord(keys));
        cx.run_until_parked();
    }
    assert!(visual.debug_bounds("find-replace-input").is_some());
    let card = visual.debug_bounds("little-ardia-card").expect("page");
    let bar = visual.debug_bounds("find-bar").expect("find and replace");
    let toast = visual.debug_bounds("toast").expect("copy confirmation");
    assert!(toast.top() >= bar.bottom());
    assert!(toast.bottom() <= card.bottom(), "{toast:?} in {card:?}");
    assert!(
        toast.size.height >= crate::scale::px(ardia_theme::tokens::toast_layout::CAPSULE_HEIGHT)
    );
    for keys in ["cmd-l", "cmd-c", "escape", "alt-cmd-f"] {
        cx.simulate_keystrokes(handle.into(), &super::support::chord(keys));
        cx.run_until_parked();
    }
    let bar = visual.debug_bounds("find-bar").expect("find and replace");
    let copy = visual.debug_bounds("toast-slot:0").expect("copy");
    let hint = visual.debug_bounds("toast-slot:1").expect("shortcut hint");
    let keys = visual.debug_bounds("toast-keys").expect("shortcut");
    let layout = format!("bar={bar:?} copy={copy:?} hint={hint:?} card={card:?}");
    assert!(bar.size.height > gpui::px(0.), "Find collapsed: {layout}");
    let query = visual.debug_bounds("find-input").expect("query");
    assert!(bar.contains(&query.center()), "{query:?} outside {layout}");
    assert!(copy.top() >= bar.bottom(), "Copy overlaps Find: {layout}");
    assert_eq!(hint.intersect(&keys), keys, "{keys:?} outside {layout}");
    assert!(
        hint.size.height > toast.size.height,
        "{hint:?} vs {toast:?}"
    );
    assert!(
        hint.top()
            >= copy.bottom() + crate::scale::px(ardia_theme::tokens::toast_layout::STACK_GAP),
        "Missing gap between notices: {layout}"
    );
    assert!(
        hint.bottom() <= card.bottom(),
        "Hint outside page: {layout}"
    );
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(visual.debug_bounds("find-bar").is_none());
    assert!(visual.debug_bounds("toasts").expect("notices").top() < copy.top());
}

#[gpui::test]
fn a_long_notice_never_squeezes_little_ardia_find_out_of_view(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: ardia_state::settings::SettingsPatch::new().set("interfaceScale", 1.5),
        from_sync: false,
    });
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    let [width, height] = ardia_theme::layout::LITTLE_ARDIA_MIN_SIZE;
    visual.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
    visual.simulate_keystrokes(&super::support::chord("alt-cmd-f"));
    visual.simulate_input("docs");
    let detail = "a plugin explains itself at length ".repeat(28);
    host.dispatch(Action::PushToast {
        window,
        toast: crate::popovers::toast::toast(
            format!("Plugin notice\n{detail}"),
            ardia_state::windows::ToastKind::Info,
            None,
            crate::sidebar::motion_clock::now_ms(),
        ),
    });
    visual.run_until_parked();
    let bar = visual.debug_bounds("find-bar").expect("find and replace");
    let query = visual.debug_bounds("find-input").expect("query");
    let notice = visual.debug_bounds("toasts").expect("notice");
    assert!(
        bar.size.height >= crate::scale::px(26.) && query.intersects(&bar),
        "bar={bar:?} query={query:?} notice={notice:?}"
    );
}

#[gpui::test]
fn switching_little_ardia_tabs_restores_the_query_draft_and_scroll(cx: &mut TestAppContext) {
    use super::support::{bounds, chord};
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px, size};

    cx.update(|cx| cx.set_reduce_motion(true));
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: ardia_state::settings::SettingsPatch::new().set("interfaceScale", 1.5),
        from_sync: false,
    });
    let (handle, first) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    host.dispatch(Action::NewTab {
        window: window.clone(),
        tab: ardia_state::actions::NewTab {
            url: Some("https://second.example/page".into()),
            background: true,
            ..Default::default()
        },
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_resize(size(px(600.), px(540.)));
    let switch = |v: &mut gpui::VisualTestContext, url: &str| {
        v.simulate_keystrokes(&chord("cmd-l"));
        v.simulate_input(url);
        v.simulate_keystrokes("enter");
        let state = host.store().snapshot();
        let tab = state.active_tab(window.as_str()).expect("active tab");
        assert_eq!(tab.url, url);
        tab.id.clone()
    };
    let edit = |v: &mut gpui::VisualTestContext, query: &str, draft: &str| {
        v.simulate_keystrokes(&chord("alt-cmd-f"));
        v.simulate_input(query);
        let field = bounds(v, "find-replace-input");
        v.simulate_click(field.center(), Modifiers::none());
        v.simulate_keystrokes(&chord("cmd-a"));
        v.simulate_input(draft);
    };
    let check_replacements = |v: &mut gpui::VisualTestContext| {
        for (button, all) in [("find-replace-one", false), ("find-replace-all", true)] {
            let action = bounds(v, button);
            v.simulate_click(action.center(), Modifiers::none());
            assert!(host.take_calls().contains(&crate::mock::HostCall::Replace {
                tab: first.clone(),
                query: "docs".into(),
                replacement: "pages".into(),
                all,
            }));
        }
    };
    edit(&mut visual, "docs", "pages");
    let second = switch(&mut visual, "https://second.example/page");
    edit(&mut visual, "cars", "roads");
    assert_eq!(switch(&mut visual, "https://news.example/story"), first);
    check_replacements(&mut visual);
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("find-bar").is_none());
    visual.simulate_keystrokes(&chord("alt-cmd-f"));
    check_replacements(&mut visual);
    let done = bounds(&mut visual, "find-close");
    visual.simulate_click(done.center(), Modifiers::none());
    assert!(visual.debug_bounds("find-bar").is_none());
    visual.simulate_keystrokes(&chord("alt-cmd-f"));
    check_replacements(&mut visual);
    let [width, height] = ardia_theme::layout::LITTLE_ARDIA_MIN_SIZE;
    visual.simulate_resize(size(px(width), px(height)));
    visual.simulate_keystrokes(&chord("shift-cmd-c"));
    let bar = bounds(&mut visual, "find-bar");
    let scroll = ScrollEvent {
        position: bar.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
        ..Default::default()
    };
    visual.simulate_event(scroll.clone());
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds("find-input")
            .is_none_or(|field| !field.is_contained_within(&bar))
    );
    assert_eq!(switch(&mut visual, "https://second.example/page"), second);
    let query = bounds(&mut visual, "find-input");
    assert!(query.is_contained_within(&bounds(&mut visual, "find-bar")));
    visual.simulate_click(query.center(), Modifiers::none());
    visual.simulate_keystrokes(&chord("cmd-a right backspace"));
    visual.simulate_input("t");
    visual.simulate_event(scroll);
    visual.run_until_parked();
    let all = bounds(&mut visual, "find-replace-all");
    visual.simulate_click(all.center(), Modifiers::none());
    visual.run_until_parked();
    assert!(host.calls().contains(&crate::mock::HostCall::Replace {
        tab: second,
        query: "cart".into(),
        replacement: "roads".into(),
        all: true,
    }));
}

#[gpui::test]
fn each_little_ardia_tab_keeps_its_own_find_scroll(cx: &mut TestAppContext) {
    use super::support::{bounds, chord};
    use gpui::{ScrollDelta, ScrollEvent, point, px, size};

    cx.update(|cx| cx.set_reduce_motion(true));
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: ardia_state::settings::SettingsPatch::new().set("interfaceScale", 1.5),
        from_sync: false,
    });
    let (handle, first) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    host.dispatch(Action::NewTab {
        window: window.clone(),
        tab: ardia_state::actions::NewTab {
            url: Some("https://second.example/page".into()),
            background: true,
            ..Default::default()
        },
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    let [width, height] = ardia_theme::layout::LITTLE_ARDIA_MIN_SIZE;
    visual.simulate_resize(size(px(width), px(height)));
    let switch = |v: &mut gpui::VisualTestContext, url: &str| {
        v.simulate_keystrokes(&chord("cmd-l"));
        v.simulate_input(url);
        v.simulate_keystrokes("enter");
        v.run_until_parked();
        let state = host.store().snapshot();
        state
            .active_tab(window.as_str())
            .expect("active tab")
            .id
            .clone()
    };
    visual.simulate_keystrokes(&chord("alt-cmd-f"));
    visual.simulate_input("docs");
    visual.simulate_keystrokes(&chord("shift-cmd-c"));
    visual.run_until_parked();
    let bar = bounds(&mut visual, "find-bar");
    visual.simulate_event(ScrollEvent {
        position: bar.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
        ..Default::default()
    });
    visual.run_until_parked();
    let scrolled = |v: &mut gpui::VisualTestContext| {
        let bar = bounds(v, "find-bar");
        v.debug_bounds("find-input")
            .is_none_or(|field| !field.is_contained_within(&bar))
    };
    assert!(scrolled(&mut visual), "the first tab's panel scrolled");
    switch(&mut visual, "https://second.example/page");
    visual.simulate_keystrokes(&chord("alt-cmd-f"));
    visual.simulate_input("cars");
    assert!(!scrolled(&mut visual), "the second tab starts at its query");
    assert_eq!(switch(&mut visual, "https://news.example/story"), first);
    assert!(
        scrolled(&mut visual),
        "the first tab comes back where it was scrolled"
    );
}

#[gpui::test]
fn little_ardia_toast_rearms_expiry_from_first_paint(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let created = crate::sidebar::motion_clock::now_ms() - 2_000;
    let delayed = crate::popovers::toast::toast(
        "Delayed toast",
        ardia_state::windows::ToastKind::Info,
        None,
        created,
    );
    let delayed_id = delayed.id;
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: delayed,
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    play_frames(&mut visual, 1_000);
    let live = host
        .store()
        .snapshot()
        .window(window.as_str())
        .expect("window")
        .chrome
        .toasts
        .iter()
        .any(|toast| toast.id == delayed_id);
    assert!(live, "first paint should rearm the full toast lifetime");
    pass(&mut visual, crate::popovers::toast::TOAST_MS as u64);
    pass(
        &mut visual,
        crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
    );
    assert!(
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .is_empty()
    );
}

#[gpui::test]
fn a_little_ardia_toast_leaves_only_once_the_motion_clock_reaches_its_deadline(
    cx: &mut TestAppContext,
) {
    let _clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let toast = crate::popovers::toast::toast(
        "Saved",
        ardia_state::windows::ToastKind::Info,
        None,
        crate::sidebar::motion_clock::now_ms(),
    );
    let id = toast.id;
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast,
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    play_frames(&mut visual, 1_000);
    let shown = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .iter()
            .any(|toast| toast.id == id)
    };
    let leaving = |visual: &gpui::VisualTestContext| {
        handle
            .read_with(visual, |view, _| view.toast_leaving_since(id))
            .expect("open")
    };
    let executor_only = |visual: &mut gpui::VisualTestContext, ms: u64| {
        visual
            .executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    };
    executor_only(&mut visual, 10_000);
    assert!(
        shown(&host) && leaving(&visual).is_none(),
        "executor-only time leaves a Little Ardia toast in place while the motion clock holds"
    );
    pass(&mut visual, crate::popovers::toast::TOAST_MS as u64);
    assert!(
        leaving(&visual).is_some(),
        "the toast leaves once the motion clock reaches its deadline"
    );
    executor_only(
        &mut visual,
        crate::popovers::toast_motion::LEAVE_MS as u64 + 50,
    );
    assert!(
        shown(&host),
        "the leave waits for the motion clock to finish it"
    );
    pass(&mut visual, crate::popovers::toast_motion::LEAVE_MS as u64);
    assert!(!shown(&host));
}

#[gpui::test]
fn escape_from_the_page_counts_a_page_close(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-escape-page");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let page_focused = handle.with_view(cx, |view, window, cx| {
        view.page_focus_handle(&tab, cx)
            .is_some_and(|handle| handle.is_focused(window))
    });
    assert!(
        page_focused,
        "closing the bar hands the keyboard to the page"
    );
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_escape_closes"), 1);
    assert_eq!(field("little_ardia_escape_closes_unfocused"), 0);
}

#[gpui::test]
fn a_little_ardia_fitted_below_its_saved_size_is_counted(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-fit-below-saved");
    let host = MockUiHost::fresh();
    let _ = little_ardia(cx, &host, false);
    assert_eq!(
        taken(&sharing)("little_ardia_fits_below_saved_size"),
        0,
        "the default size fits the screen"
    );
    host.store()
        .dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("littleArdiaSize", serde_json::json!([5000, 640])),
            from_sync: false,
        })
        .expect("saved size");
    let _ = little_ardia(cx, &host, false);
    assert_eq!(taken(&sharing)("little_ardia_fits_below_saved_size"), 1);
}

#[gpui::test]
fn a_press_on_the_bar_leaves_keyboard_focus_on_the_page(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let page_focused = |cx: &mut TestAppContext| {
        handle.with_view(cx, |view, window, cx| {
            view.page_focus_handle(&tab, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
    };
    assert!(page_focused(cx), "the page holds the keys before the press");
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let bar = visual
        .debug_bounds("little-ardia-bar")
        .expect("the bar is drawn");
    let address = visual
        .debug_bounds("little-ardia-address")
        .expect("the address is drawn");
    let at = gpui::point(address.center().x, bar.origin.y + gpui::px(2.));
    visual.simulate_mouse_down(at, gpui::MouseButton::Middle, gpui::Modifiers::none());
    visual.simulate_mouse_up(at, gpui::MouseButton::Middle, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        page_focused(cx),
        "a press on Little Ardia's bar keeps page keys and full screen requests working"
    );
}

impl SteppedClock {
    fn settle(&self, visual: &mut gpui::VisualTestContext) {
        let step = std::time::Duration::from_millis(200);
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        crate::sidebar::motion_clock::advance(step);
        visual.executor().advance_clock(step);
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
}

#[gpui::test]
fn clicking_the_address_drops_the_bar_down_from_the_field_as_the_old_little_ardia_did(
    cx: &mut TestAppContext,
) {
    let clock = SteppedClock::start();
    let sharing = sharing_on("little-address-bar");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    let panel = visual
        .debug_bounds("command-panel")
        .expect("clicking the address opens the bar");
    let near = |a: gpui::Pixels, b: gpui::Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;
    assert!(
        near(panel.origin.x, field.origin.x) && near(panel.origin.y, field.origin.y),
        "the bar drops down from the field itself, not from the main window's toolbar: bar {panel:?}, field {field:?}"
    );
    let window_width = handle
        .update(&mut visual, |_, window, _| {
            f32::from(window.viewport_size().width)
        })
        .expect("open");
    let wanted = (f32::from(field.size.width) + crate::omnibox::frame::DROPDOWN_PAST_FIELD)
        .max(crate::omnibox::frame::DROPDOWN_MIN_WIDTH);
    let room = window_width - f32::from(field.origin.x) - crate::omnibox::frame::WINDOW_MARGIN;
    let expected_width = wanted.min(room);
    assert!(
        (f32::from(panel.size.width) - expected_width).abs() < 0.5,
        "width matches 0.2.49's min(max(350, field + 137), room): got {panel:?}, expected width {expected_width}"
    );
    let glass_bar = crate::look::glass_shown(
        &host.store().snapshot().settings,
        crate::look::liquid_glass_available(),
    );
    let rim = if glass_bar {
        0.0
    } else {
        2.0 * crate::omnibox::view::HAIRLINE
    };
    let expected_height = crate::omnibox::view::DROPDOWN_ROW + rim;
    assert!(
        (f32::from(panel.size.height) - expected_height).abs() < 0.5,
        "compact dropdown row height without a bottom row: got {panel:?}, expected height {expected_height}"
    );
    assert!(
        visual.debug_bounds("command-add").is_none(),
        "the dropdown has no Open a tab or file chip"
    );
    assert!(
        visual.debug_bounds("command-go").is_none(),
        "the dropdown has no Go button"
    );
    assert!(
        visual.debug_bounds("command-site-controls").is_none(),
        "Little Ardia omits the Site Controls button until it renders that popover"
    );
    assert_eq!(taken(&sharing)("little_ardia_address_bar_opens"), 1);

    let card = visual
        .debug_bounds("little-ardia-card")
        .expect("the page card");
    visual.simulate_click(
        gpui::point(card.center().x, card.bottom() - gpui::px(24.)),
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    clock.settle(&mut visual);
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "clicking outside the dropdown closes it"
    );
    assert!(
        visual.debug_bounds("command-panel").is_none(),
        "the closed dropdown leaves the screen after its exit motion"
    );
    let page_focused = handle
        .update(&mut visual, |view, window, cx| {
            view.page_focus_handle(&tab, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .expect("open");
    assert!(
        page_focused,
        "closing by clicking outside refocuses the page"
    );
}

#[gpui::test]
fn clicking_a_suggestion_in_little_ardias_dropdown_navigates_and_closes(cx: &mut TestAppContext) {
    let clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("docs.example");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let row = visual
        .debug_bounds("suggestion-0")
        .expect("typing shows a suggestion row in the dropdown");
    visual.simulate_click(row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "picking a suggestion closes the dropdown"
    );
    let navigated = host.calls().into_iter().any(|call| {
        matches!(
            call,
            crate::mock::HostCall::Navigate { tab: target, input, .. }
                if target == tab && input.contains("docs.example")
        )
    });
    assert!(
        navigated,
        "picking a suggestion navigates Little Ardia's tab"
    );
}

const SUGGESTION_SELECTORS: [&str; 8] = [
    "suggestion-0",
    "suggestion-1",
    "suggestion-2",
    "suggestion-3",
    "suggestion-4",
    "suggestion-5",
    "suggestion-6",
    "suggestion-7",
];

#[gpui::test]
fn clicking_calc_and_command_rows_in_little_ardias_dropdown_uses_panel_outcomes(
    cx: &mut TestAppContext,
) {
    let clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("2+2");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let calc_index = handle
        .read_with(&visual, |view, _| {
            view.panel().result.items.iter().position(|item| {
                matches!(
                    item,
                    ardia_state::omnibox::suggest::Suggestion::Calc { value, .. } if value == "4"
                )
            })
        })
        .expect("open")
        .expect("a calculator suggestion");
    let calc_row = visual
        .debug_bounds(SUGGESTION_SELECTORS[calc_index])
        .expect("calculator row");
    host.take_calls();
    visual.simulate_click(calc_row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("4"),
        "clicking a calculator row copies its answer"
    );
    assert!(
        !host
            .calls()
            .into_iter()
            .any(|call| matches!(call, crate::mock::HostCall::Navigate { .. })),
        "clicking a calculator row does not navigate"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("reload");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let action_index = handle
        .read_with(&visual, |view, _| {
            view.panel().result.items.iter().position(|item| {
                matches!(
                    item,
                    ardia_state::omnibox::suggest::Suggestion::Action { id, .. } if id == "reload"
                )
            })
        })
        .expect("open")
        .expect("a reload action suggestion");
    let action_row = visual
        .debug_bounds(SUGGESTION_SELECTORS[action_index])
        .expect("reload action row");
    host.take_calls();
    visual.simulate_click(action_row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "clicking a command row closes the dropdown"
    );
    let calls = host.calls();
    assert!(
        calls.contains(&crate::mock::HostCall::Reload { tab, hard: false }),
        "clicking a command row runs the command instead of searching: {calls:?}"
    );
    assert!(
        !calls
            .into_iter()
            .any(|call| matches!(call, crate::mock::HostCall::Navigate { .. })),
        "clicking a command row does not navigate"
    );
}

fn pinch_gesture(
    visual: &mut gpui::VisualTestContext,
    steps: &[(gpui::TouchPhase, f32)],
) -> Vec<bool> {
    let size = visual.update(|window, _| window.viewport_size());
    let at = gpui::point(size.width / 2., size.height / 2.);
    let mut heard_by_page = Vec::new();
    for (phase, delta) in steps {
        let result = visual.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::Pinch(gpui::PinchEvent {
                    position: at,
                    delta: *delta,
                    modifiers: gpui::Modifiers::none(),
                    phase: *phase,
                    ..Default::default()
                }),
                cx,
            )
        });
        heard_by_page.push(result.propagate);
        visual.run_until_parked();
    }
    heard_by_page
}

const SPREAD_THEN_PINCH_IN: &[(gpui::TouchPhase, f32)] = &[
    (gpui::TouchPhase::Started, 0.0),
    (gpui::TouchPhase::Moved, 0.2),
    (gpui::TouchPhase::Moved, 0.2),
    (gpui::TouchPhase::Moved, -0.4),
    (gpui::TouchPhase::Moved, -0.35),
    (gpui::TouchPhase::Ended, 0.0),
];

const PINCH_IN: &[(gpui::TouchPhase, f32)] = &[
    (gpui::TouchPhase::Started, 0.0),
    (gpui::TouchPhase::Moved, -0.15),
    (gpui::TouchPhase::Moved, -0.15),
    (gpui::TouchPhase::Ended, 0.0),
];

fn closed(host: &MockUiHost, window: &ardia_state::WindowId) -> bool {
    host.calls()
        .contains(&crate::mock::HostCall::CloseWindow(window.clone()))
}

#[gpui::test]
fn a_spread_zooms_the_page_and_never_opens_the_main_window(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-pinch-spread");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, true);
    let little = handle
        .update(cx, |view, _, _| view.window_id().clone())
        .expect("open");
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    let heard = pinch_gesture(
        &mut visual,
        &[
            (gpui::TouchPhase::Started, 0.0),
            (gpui::TouchPhase::Moved, 0.2),
            (gpui::TouchPhase::Moved, 0.2),
            (gpui::TouchPhase::Ended, 0.0),
        ],
    );
    assert!(
        heard.iter().all(|heard| *heard),
        "the page hears the whole spread: {heard:?}"
    );
    assert!(
        !host
            .calls()
            .contains(&crate::mock::HostCall::LittleToMain(little.clone())),
        "a spread no longer opens Little Ardia in the main window"
    );
    assert!(!closed(&host, &little));
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_pinch_page_zooms"), 1);
    assert_eq!(field("little_ardia_pinch_opens"), 0);
    assert_eq!(field("little_ardia_pinch_closes"), 0);
}

#[gpui::test]
fn a_pinch_in_from_normal_zoom_closes_the_window(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-pinch-close");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, true);
    let little = handle
        .update(cx, |view, _, _| view.window_id().clone())
        .expect("open");
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    pinch_gesture(&mut visual, PINCH_IN);
    assert!(closed(&host, &little), "a pinch in from 100% closes");
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_pinch_closes"), 1);
    assert_eq!(field("little_ardia_pinch_page_zooms"), 0);
}

#[gpui::test]
fn a_pinch_in_on_a_zoomed_page_zooms_it_back_and_keeps_the_window(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-pinch-zoomed");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let little = handle
        .update(cx, |view, _, _| view.window_id().clone())
        .expect("open");
    host.set_page_pinch_scale(tab, 1.6);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    let heard = pinch_gesture(&mut visual, PINCH_IN);
    assert!(heard.iter().all(|heard| *heard), "{heard:?}");
    assert!(
        !closed(&host, &little),
        "the page owns a pinch that starts zoomed in"
    );
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_pinch_page_zooms"), 1);
    assert_eq!(field("little_ardia_pinch_closes"), 0);
}

#[gpui::test]
fn a_gesture_that_spreads_first_never_closes_with_or_without_reduce_motion(
    cx: &mut TestAppContext,
) {
    for reduce in [false, true] {
        let sharing = sharing_on(if reduce {
            "little-pinch-spread-reduced"
        } else {
            "little-pinch-spread-back"
        });
        cx.update(|cx| cx.set_reduce_motion(reduce));
        let host = MockUiHost::fresh();
        let (handle, _) = little_ardia(cx, &host, true);
        let little = handle
            .update(cx, |view, _, _| view.window_id().clone())
            .expect("open");
        let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
        pinch_gesture(&mut visual, SPREAD_THEN_PINCH_IN);
        assert!(
            !closed(&host, &little),
            "reduce {reduce}: once a gesture spreads, the page owns all of it"
        );
        assert_eq!(taken(&sharing)("little_ardia_pinch_page_zooms"), 1);
        pinch_gesture(&mut visual, PINCH_IN);
        assert!(
            closed(&host, &little),
            "reduce {reduce}: a new pinch in from 100% still closes"
        );
        drop(sharing);
    }
    cx.update(|cx| cx.set_reduce_motion(false));
}

fn with_work_profile(host: &MockUiHost) -> ardia_state::ProfileId {
    host.dispatch(Action::CreateProfile {
        name: "Work".into(),
        color: None,
        icon: None,
    });
    host.store()
        .snapshot()
        .profile_order
        .last()
        .cloned()
        .expect("a second profile")
}

fn pick_from_profile_menu(
    cx: &mut TestAppContext,
    handle: WindowHandle<LittleArdiaWindowView>,
    host: &MockUiHost,
    pick: &str,
) -> Vec<crate::host::NativeMenuItem> {
    let before = host.calls().len();
    host.set_menu_pick(Some(Some(pick.to_owned())));
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let button = visual
        .debug_bounds("little-profile")
        .expect("the profile button shows with two profiles");
    visual.simulate_click(button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    host.calls()
        .into_iter()
        .skip(before)
        .find_map(|call| match call {
            crate::mock::HostCall::ShowMenu(items) => Some(items),
            _ => None,
        })
        .expect("the profile menu")
}

fn lines(items: &[crate::host::NativeMenuItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| {
            if item.separator {
                "---".to_owned()
            } else if item.checked {
                format!("{} \u{2713}", item.title)
            } else {
                item.title.clone()
            }
        })
        .collect()
}

#[gpui::test]
fn the_profile_menu_is_one_level_and_open_in_another_profile_moves_the_page_there(
    cx: &mut TestAppContext,
) {
    let host = MockUiHost::fresh();
    let work = with_work_profile(&host);
    let (handle, tab) = little_ardia(cx, &host, true);
    let little = handle
        .update(cx, |view, _, _| view.window_id().clone())
        .expect("open");
    let shown = pick_from_profile_menu(cx, handle, &host, &format!("open-in:{work}"));
    assert_eq!(
        lines(&shown),
        [
            "Open in Personal",
            "Open in Work",
            "Open in Incognito",
            "---",
            "Switch This Window to Work",
            "---",
            "Always Open news.example in Personal",
        ]
    );
    assert!(
        shown
            .iter()
            .all(|item| item.children.is_empty() && !item.alternate)
    );
    assert_eq!(
        shown[0].key, "o",
        "Open in this window's profile keeps \u{2318}O"
    );
    let state = host.store().snapshot();
    assert!(
        state.window(little.as_str()).is_none(),
        "Little Ardia closes"
    );
    assert!(state.tab(tab.as_str()).is_none());
    let opened = state
        .tabs
        .values()
        .find(|t| t.url == "https://news.example/story")
        .expect("the page opened as a tab");
    assert_eq!(opened.profile_id, work);
    let target = state.window(opened.window_id.as_str()).expect("its window");
    assert_eq!(target.kind, WindowKind::Main);
    assert_eq!(target.profile_id, work);
    assert_eq!(state.focus_order.first(), Some(&opened.window_id));
    assert!(
        !state
            .closed
            .tabs
            .iter()
            .any(|c| c.tab.url == "https://news.example/story"),
        "the page isn't left in Recently Closed"
    );
}

#[gpui::test]
fn always_open_in_the_profile_menu_adds_and_removes_a_little_ardia_rule(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    with_work_profile(&host);
    let (handle, _) = little_ardia(cx, &host, true);
    let rules = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .air_traffic
            .rules
            .iter()
            .map(|r| (r.when.clone(), r.target.profile_id.clone(), r.target.open))
            .collect::<Vec<_>>()
    };
    pick_from_profile_menu(cx, handle, &host, "always-open");
    assert_eq!(
        rules(&host),
        [(
            ardia_state::air_traffic::LinkCondition::Site("news.example".into()),
            Some(ardia_state::ProfileId::default_profile()),
            ardia_state::air_traffic::OpenAs::LittleArdia,
        )]
    );
    let shown = pick_from_profile_menu(cx, handle, &host, "always-open");
    assert_eq!(
        lines(&shown).last().map(String::as_str),
        Some("Always Open news.example in Personal \u{2713}")
    );
    assert!(rules(&host).is_empty(), "picking it again turns it off");
}

#[gpui::test]
fn the_learned_route_toasts_undo_button_puts_the_old_rules_back(cx: &mut TestAppContext) {
    let browser = crate::tests::support::Browser::open(cx);
    let personal = ardia_state::ProfileId::default_profile();
    browser.act(
        cx,
        Action::SetSiteAlwaysOpens {
            site: "news.example".into(),
            profile: personal,
            on: true,
        },
    );
    let always = browser.state().air_traffic.rules.clone();
    for _ in 0..2 {
        let little = browser
            .host
            .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
            .expect("a little window");
        browser.act(
            cx,
            Action::MarkLinkFromApp {
                window: little.clone(),
                app: "com.tinyspeck.slackmacgap".into(),
            },
        );
        browser.act(cx, Action::PromoteLittleArdia { window: little });
    }
    let state = browser.state();
    assert_eq!(state.air_traffic.rules.len(), 1);
    assert_eq!(
        state.air_traffic.rules[0].target.open,
        ardia_state::air_traffic::OpenAs::Tab,
        "the second send to Personal learned a tab rule"
    );
    let toast = state
        .window(browser.window.as_str())
        .and_then(|w| w.chrome.toasts.back().cloned())
        .expect("the toast shows in the window the page went to");
    assert_eq!(toast.message, "Links to news.example now open in Personal");
    browser.redraw(cx);
    browser.click(cx, "toast-action");
    cx.run_until_parked();
    assert_eq!(
        browser.state().air_traffic.rules,
        always,
        "Undo restores the Always Open rule"
    );
}

fn press(
    cx: &mut TestAppContext,
    handle: WindowHandle<LittleArdiaWindowView>,
    selector: &'static str,
) {
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let button = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is in the bar"));
    visual.simulate_click(button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
}

fn shown(
    cx: &mut TestAppContext,
    handle: WindowHandle<LittleArdiaWindowView>,
    selector: &'static str,
) -> bool {
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual.debug_bounds(selector).is_some()
}

fn devtools_presses(host: &MockUiHost, tab: &TabId) -> usize {
    host.calls()
        .iter()
        .filter(|call| **call == crate::mock::HostCall::DevTools(tab.clone()))
        .count()
}

#[gpui::test]
fn the_developer_tools_button_opens_devtools_for_the_windows_page(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-devtools");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    press(cx, handle, "little-devtools");
    assert_eq!(
        devtools_presses(&host, &tab),
        1,
        "the press reaches the host's DevTools toggle for the window's tab"
    );
    assert_eq!(taken(&sharing)("little_ardia_devtools_opens"), 1);
    host.set_native_views(
        tab.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u16>::dangling().as_ptr().cast(),
        )),
    );
    press(cx, handle, "little-devtools");
    assert_eq!(
        devtools_presses(&host, &tab),
        2,
        "a second press toggles DevTools closed"
    );
    assert_eq!(
        taken(&sharing)("little_ardia_devtools_opens"),
        0,
        "closing DevTools isn't counted as an open"
    );
}

#[gpui::test]
fn a_webkit_page_has_no_developer_tools_button(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    host.set_webkit(true, false, false);
    let (handle, tab) = little_ardia(cx, &host, true);
    assert!(shown(cx, handle, "little-devtools"));
    host.store()
        .dispatch(Action::SetEngine {
            tab,
            engine: Some(ardia_state::model::PageEngine::Webkit),
        })
        .expect("the page moves to WebKit");
    cx.run_until_parked();
    assert!(
        !shown(cx, handle, "little-devtools"),
        "WebKit's inspector has no button to open it from"
    );
    assert!(shown(cx, handle, "little-copy"));
}

fn redraw(cx: &mut TestAppContext, handle: WindowHandle<LittleArdiaWindowView>) {
    handle
        .update(cx, |_, window, _| window.refresh())
        .expect("open");
    cx.run_until_parked();
}

#[gpui::test]
fn the_iphone_button_asks_the_app_to_show_the_page_as_an_iphone(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, true);
    assert!(
        !shown(cx, handle, "little-iphone"),
        "no button where WebKit isn't offered"
    );
    host.set_webkit(true, false, false);
    redraw(cx, handle);
    let window = handle
        .update(cx, |view, _, _| view.window_id().clone())
        .expect("open");
    host.take_calls();
    press(cx, handle, "little-iphone");
    assert!(host.calls().contains(&crate::mock::HostCall::AppCommand {
        window: window.clone(),
        command: "showAsIphone".into(),
    }));
    host.set_iphone(&window, true);
    redraw(cx, handle);
    host.take_calls();
    press(cx, handle, "little-iphone");
    assert!(
        host.calls().contains(&crate::mock::HostCall::AppCommand {
            window,
            command: "showAsIphone".into(),
        }),
        "the same button shows the page as a desktop again"
    );
}

#[gpui::test]
fn a_page_that_isnt_on_the_web_cant_be_shown_as_an_iphone(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    host.set_webkit(true, false, false);
    cx.update(crate::bind_global_keybindings);
    let id = host
        .open_window(WindowKind::LittleArdia, Some("file:///Users/me/page.html"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    cx.run_until_parked();
    host.take_calls();
    press(cx, handle, "little-iphone");
    assert!(
        !host
            .calls()
            .iter()
            .any(|call| matches!(call, crate::mock::HostCall::AppCommand { command, .. } if command == "showAsIphone")),
        "the button is disabled on a file"
    );
}

#[gpui::test]
fn open_in_incognito_in_the_profile_menu_asks_for_the_page_in_a_private_window(
    cx: &mut TestAppContext,
) {
    let host = MockUiHost::fresh();
    with_work_profile(&host);
    let (handle, tab) = little_ardia(cx, &host, true);
    let shown = pick_from_profile_menu(cx, handle, &host, "openInIncognito");
    let item = shown
        .iter()
        .find(|item| item.id == "openInIncognito")
        .expect("the item");
    assert_eq!(item.title, "Open in Incognito");
    assert!(item.enabled);
    let asked: Vec<TabId> = host
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            crate::mock::HostCall::OpenInIncognito(tab) => Some(tab),
            _ => None,
        })
        .collect();
    assert_eq!(asked, vec![tab]);
}

#[gpui::test]
fn little_ardia_toast_reflow_slides_lower_toast_up_on_stepped_clock(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    crate::sidebar::motion_clock::advance(std::time::Duration::from_secs(2));
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let now_ms = crate::sidebar::motion_clock::now_ms();
    let first = crate::popovers::toast::toast(
        "First toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    let first_id = first.id;
    let second = crate::popovers::toast::toast(
        "Second toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: first,
    });
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: second,
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let upper_before = visual
        .debug_bounds("toast-slot:0")
        .expect("upper toast slot")
        .origin
        .y;
    let lower_before = visual
        .debug_bounds("toast-slot:1")
        .expect("lower toast slot")
        .origin
        .y;
    assert!(
        upper_before < lower_before,
        "first toast sits above second toast"
    );
    host.dispatch(Action::DismissToast {
        window,
        id: first_id,
    });
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let start_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot at slide start")
        .origin
        .y;
    assert!(
        (start_y - lower_before).abs() < gpui::px(0.5),
        "surviving lower toast should start at its old position ({lower_before:?}), not jump to {start_y:?}"
    );
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(100));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let mid_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot mid-slide")
        .origin
        .y;
    assert!(
        mid_y > upper_before && mid_y < lower_before,
        "surviving lower toast should slide up toward the top ({upper_before:?} < {mid_y:?} < {lower_before:?})"
    );
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(250));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let settled_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot settled")
        .origin
        .y;
    assert!(
        (settled_y - upper_before).abs() < gpui::px(0.5),
        "surviving lower toast should settle at the top slot ({upper_before:?}), got {settled_y:?}"
    );
}

#[gpui::test]
fn little_ardia_hands_desktop_undo_and_redo_to_the_app(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    for platform in crate::platform::Platform::ALL {
        cx.update(|cx| crate::platform::set(platform, cx));
        for id in ["std:undo:", "std:redo:"] {
            let runs_in_the_app = !platform.is_mac();
            host.take_calls();
            let action = crate::keybindings::RunCommand::new(id.to_owned());
            handle.with_view(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            });
            cx.run_until_parked();
            let forwarded = host.take_calls().into_iter().any(|call| {
                matches!(
                    &call,
                    crate::mock::HostCall::AppCommand { window: sent, command }
                        if sent == &window && command == id
                )
            });
            assert_eq!(forwarded, runs_in_the_app, "{id}");
        }
    }
}

#[gpui::test]
fn little_ardia_runs_the_shortcuts_a_linux_page_hands_it_and_ignores_new_tab(
    cx: &mut TestAppContext,
) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    let run = |cx: &mut TestAppContext, id: &str| {
        let action = crate::keybindings::RunReservedCommand::new(id.to_owned());
        handle.with_view(cx, |_, window, cx| {
            window.dispatch_action(Box::new(action), cx)
        });
        cx.run_until_parked();
    };
    let before = host.calls().len();
    run(cx, "newTab");
    assert_eq!(
        host.calls().len(),
        before,
        "Little Ardia has no new tab, so Ctrl+T must stay with its page"
    );
    assert!(!crate::little_ardia::handles_command("newTab"));
    for id in ["openSettings", "closeTab"] {
        assert!(crate::little_ardia::handles_command(id), "{id}");
    }
    run(cx, "openSettings");
    assert!(host.calls().iter().any(|call| matches!(
        call,
        crate::mock::HostCall::Utility(crate::UtilityWindowKind::Settings)
    )));
    run(cx, "closeTab");
    assert!(host.calls().iter().any(
        |call| matches!(call, crate::mock::HostCall::CloseWindow(closed) if closed == &window)
    ));
}

#[gpui::test]
fn the_address_menu_closes_when_its_tab_closes(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle.read_view(cx, |view, _| view.window_id().clone());
    host.store()
        .dispatch(Action::NewTab {
            window: window.clone(),
            tab: ardia_state::NewTab {
                url: Some("https://second.example/".to_owned()),
                ..Default::default()
            },
        })
        .expect("a second tab");
    let second = host
        .store()
        .snapshot()
        .active_tab(window.as_str())
        .map(|tab| tab.id.clone())
        .expect("the second tab is active");
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let address = visual
        .debug_bounds("little-ardia-address")
        .expect("the address is drawn");
    visual.simulate_mouse_down(
        address.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.simulate_mouse_up(
        address.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("context-menu").is_some(),
        "a right-click on the address opens its menu"
    );
    host.dispatch(Action::CloseTabs {
        tabs: vec![second],
        last_closes_window: false,
    });
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("context-menu").is_none(),
        "the address menu closes with the tab it was opened on"
    );
}
