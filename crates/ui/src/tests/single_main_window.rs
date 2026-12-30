use std::sync::Arc;

use gpui::{SharedString, TestAppContext};
use state::windows::WindowKind;
use state::{Action, ProfileId};

use crate::host::UiHost;
use crate::msg::Msg;
use crate::open_settings_window;
use crate::settings::SettingsWindowView;
use crate::tests::support::{Browser, setting};

fn main_count(browser: &Browser) -> usize {
    browser
        .state()
        .windows
        .values()
        .filter(|w| w.kind == WindowKind::Main)
        .count()
}

#[gpui::test]
fn cmd_n_shift_enter_and_move_tab_stay_in_one_main_window_while_little_and_private_stay_separate(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    setting(&browser, cx, "singleMainWindow", true);
    assert_eq!(main_count(&browser), 1);
    let handle = browser.handle.into();
    let tabs_before = browser.state().tabs.len();

    cx.simulate_keystrokes(handle, &crate::tests::support::chord("cmd-n"));
    cx.run_until_parked();
    assert_eq!(main_count(&browser), 1);
    assert_eq!(browser.state().tabs.len(), tabs_before + 1);

    let moved = browser.new_tab(cx, "https://keep-here.example/");
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                Msg::Command(SharedString::new_static("moveTabToWindow:new")),
                window,
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_count(&browser), 1);
    assert_eq!(
        browser.state().tab(moved.as_str()).map(|t| &t.window_id),
        Some(&browser.window)
    );

    cx.simulate_keystrokes(handle, &crate::tests::support::chord("cmd-l"));
    cx.simulate_input(handle, "https://shifted.example/");
    cx.simulate_keystrokes(handle, "shift-enter");
    cx.run_until_parked();
    assert_eq!(main_count(&browser), 1);
    assert!(
        browser
            .state()
            .tabs
            .values()
            .any(|t| t.url.starts_with("https://shifted.example"))
    );

    cx.simulate_keystrokes(handle, &crate::tests::support::chord("shift-cmd-n"));
    cx.simulate_keystrokes(handle, &crate::tests::support::chord("alt-cmd-n"));
    cx.run_until_parked();
    assert_eq!(main_count(&browser), 1);
    assert!(
        browser
            .state()
            .windows
            .values()
            .any(|w| w.kind == WindowKind::Incognito)
    );
    assert!(
        browser
            .state()
            .windows
            .values()
            .any(|w| w.kind == WindowKind::LittleArdia)
    );
}

#[gpui::test]
fn settings_links_for_another_profile_reuse_the_single_main_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    setting(&browser, cx, "singleMainWindow", true);
    let work: ProfileId = browser
        .host
        .store()
        .dispatch(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .unwrap()
        .profile
        .expect("work profile");
    let shared: Arc<dyn UiHost> = browser.host.clone();
    let settings = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings window")
        .downcast::<SettingsWindowView>()
        .expect("settings view");
    cx.run_until_parked();
    settings
        .update(cx, |view, _, cx| {
            view.open_url("chrome://extensions".into(), Some(work.clone()), cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(main_count(&browser), 1);
    let state = browser.state();
    assert_eq!(state.windows[&browser.window].profile_id, work);
    assert!(
        state
            .active_tab(browser.window.as_str())
            .is_some_and(|t| t.url.contains("extensions"))
    );
}
