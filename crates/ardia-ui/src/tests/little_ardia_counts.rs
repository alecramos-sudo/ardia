use std::sync::Arc;

use ardia_state::Action;
use ardia_state::TabId;
use ardia_state::windows::WindowKind;
use gpui::{TestAppContext, WindowHandle};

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
    let scope = ardia_telemetry::scope::isolated();
    let dir = std::env::temp_dir().join(format!("ardia-ui-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555559", "decidedAt": 1, "askDoneAt": 1, "epoch": tag}).to_string(),
    )
    .expect("doc");
    let _ = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: dir.clone(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
    });
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some(), "sharing is on for this test");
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

fn little_ardia(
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
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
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
fn copy_url_in_little_ardia_shows_a_toast_that_expires(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-copy-url-toast");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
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
        f32::from(bounds.top()) > f32::from(viewport.height) * 0.5,
        "toasts should anchor at the bottom of the card, got top={:?} in height={:?}",
        bounds.top(),
        viewport.height
    );
    assert_eq!(taken(&sharing)("little_ardia_url_copies"), 1);
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast::TOAST_MS as u64 + 1,
        ));
    visual.run_until_parked();
    assert!(
        handle
            .read_with(&visual, |view, _| view.toast_leaving_since(copied_id))
            .expect("open")
            .is_some()
    );
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
        ));
    visual.run_until_parked();
    assert!(toasts(&host).is_empty());

    let reveal = format!("{}/tmp/report.pdf", crate::popovers::toast::REVEAL_ACTION);
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: crate::popovers::toast::toast(
            "Saved report.pdf",
            ardia_state::windows::ToastKind::Info,
            Some(&reveal),
            ardia_state::store::now_ms(),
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
fn little_ardia_toast_rearms_expiry_from_first_paint(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let created = ardia_state::store::now_ms() - 2_000;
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
    let visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(1_000));
    visual.run_until_parked();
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
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast::TOAST_MS as u64,
        ));
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
        ));
    visual.run_until_parked();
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
fn escape_from_the_page_counts_a_page_close(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-escape-page");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let page_focused = handle
        .update(cx, |view, window, cx| {
            view.page_focus_handle(&tab, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .expect("open");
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
        handle
            .update(cx, |view, window, cx| {
                view.page_focus_handle(&tab, cx)
                    .is_some_and(|handle| handle.is_focused(window))
            })
            .expect("open")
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

struct SteppedClock;

impl SteppedClock {
    fn start() -> Self {
        crate::sidebar::motion_clock::step_by_hand();
        Self
    }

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

impl Drop for SteppedClock {
    fn drop(&mut self) {
        crate::sidebar::motion_clock::run_freely();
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
    let expected_height = crate::omnibox::view::DROPDOWN_ROW + 2.0 * crate::omnibox::view::HAIRLINE;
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
fn little_ardia_toast_reflow_slides_upper_toast_down_on_stepped_clock(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    crate::sidebar::motion_clock::advance(std::time::Duration::from_secs(2));
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let now_ms = crate::sidebar::motion_clock::now_ms();
    let first = crate::popovers::toast::toast(
        "First toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    let second = crate::popovers::toast::toast(
        "Second toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    let second_id = second.id;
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
        id: second_id,
    });
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let start_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot at slide start")
        .origin
        .y;
    assert!(
        (start_y - upper_before).abs() < gpui::px(0.5),
        "surviving upper toast should start at its old position ({upper_before:?}), not jump to {start_y:?}"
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
        "surviving upper toast should slide down toward bottom ({upper_before:?} < {mid_y:?} < {lower_before:?})"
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
        (settled_y - lower_before).abs() < gpui::px(0.5),
        "surviving upper toast should settle at bottom slot ({lower_before:?}), got {settled_y:?}"
    );
}

#[gpui::test]
fn little_ardia_hands_desktop_undo_and_redo_to_the_app(cx: &mut TestAppContext) {
    use crate::window::command_home::{CommandHome, home_of};
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    for id in ["std:undo:", "std:redo:"] {
        let runs_in_the_app = home_of(id) == Some(CommandHome::App);
        assert_eq!(crate::little_ardia::handles_command(id), runs_in_the_app);
        host.take_calls();
        let action = crate::keybindings::RunCommand::new(id.to_owned());
        handle
            .update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .expect("open");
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

#[gpui::test]
fn little_ardia_runs_the_shortcuts_a_linux_page_hands_it_and_ignores_new_tab(
    cx: &mut TestAppContext,
) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let run = |cx: &mut TestAppContext, id: &str| {
        let action = crate::keybindings::RunReservedCommand::new(id.to_owned());
        handle
            .update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .expect("open");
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
