use std::sync::Arc;

use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, PageUpdate};
use gpui::{MouseButton, TestAppContext, VisualTestContext, point, px};

use super::sharing::on as sharing_on;
use super::support::Browser;
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

fn press_left(browser: &Browser, cx: &mut TestAppContext, at: gpui::Point<gpui::Pixels>) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(at, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_up(at, MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
}

fn configure(browser: &Browser, cx: &mut TestAppContext, patch: SettingsPatch) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch,
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

#[gpui::test]
fn pressing_any_eight_px_frame_edge_with_collapsed_sidebar_starts_a_window_drag(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-collapsed-8px");
    let browser = Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("pageFrame", 8)
                .set("addressBar", "sidebar")
                .set("autoHideTabs", true),
            from_sync: false,
        });
    });
    let _tab = browser.new_tab(cx, "https://example.com");
    browser.redraw(cx);
    let _ = sharing.taken("window_drags_native");

    assert!(browser.bounds(cx, "sidebar").is_none());
    assert!(browser.bounds(cx, "toolbar").is_none());

    for selector in [
        "window-frame-drag-top",
        "window-frame-drag-bottom",
        "window-frame-drag-left",
        "window-frame-drag-right",
    ] {
        let bounds = browser
            .bounds(cx, selector)
            .unwrap_or_else(|| panic!("{selector} should be present with an 8px frame"));
        press_left(&browser, cx, bounds.center());
        assert_eq!(
            sharing.taken("window_drags_native"),
            1,
            "{selector} should start a native window drag"
        );
    }

    let card = browser
        .bounds(cx, "content-card")
        .expect("content-card is present");
    press_left(&browser, cx, card.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing inside the page card must not start a window drag"
    );
}

#[gpui::test]
fn docked_sidebar_header_outer_edge_drags_while_buttons_and_resize_handle_do_not(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-docked-sidebar");
    let browser = Browser::open(cx);
    let _tab = browser.new_tab(cx, "https://example.com");
    configure(
        &browser,
        cx,
        SettingsPatch::new()
            .set("pageFrame", 8)
            .set("addressBar", "sidebar")
            .set("showSidebarButton", true),
    );
    let _ = sharing.taken("window_drags_native");

    let header = browser
        .bounds(cx, "sidebar-header")
        .expect("sidebar-header is present");
    assert_eq!(f32::from(header.origin.x), 0.0);
    press_left(
        &browser,
        cx,
        point(header.origin.x + px(4.0), header.origin.y + px(4.0)),
    );
    assert_eq!(
        sharing.taken("window_drags_native"),
        1,
        "pressing the outer 10px edge of sidebar-header should drag"
    );

    let top_frame = browser
        .bounds(cx, "window-frame-drag-top")
        .expect("top frame strip above card is present");
    press_left(&browser, cx, top_frame.center());
    assert_eq!(sharing.taken("window_drags_native"), 1);

    let resize = browser
        .bounds(cx, "sidebar-resize")
        .expect("sidebar-resize is present");
    press_left(&browser, cx, resize.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing the sidebar resize handle must not start a window drag"
    );

    let toggle = browser
        .bounds(cx, "arc-sidebar-toggle")
        .expect("arc-sidebar-toggle is present");
    press_left(&browser, cx, toggle.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing a header button must not start a window drag"
    );
}

#[gpui::test]
fn borderless_and_page_fullscreen_remove_frame_drag_strips(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "https://example.com");
    configure(&browser, cx, SettingsPatch::new().set("pageFrame", 0));
    assert!(browser.bounds(cx, "window-frame-drag-top").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-bottom").is_none());

    configure(&browser, cx, SettingsPatch::new().set("pageFrame", 8));
    assert!(browser.bounds(cx, "window-frame-drag-top").is_some());

    browser.act(
        cx,
        Action::UpdatePage {
            tab,
            update: PageUpdate {
                fullscreen: Some(true),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "window-frame-drag-top").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-bottom").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-left").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-right").is_none());
}

#[gpui::test]
fn little_ardia_side_and_bottom_frame_edges_start_a_window_drag(cx: &mut TestAppContext) {
    let sharing = sharing_on("frame-drag-little-ardia");
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: SettingsPatch::new().set("pageFrame", 8),
        from_sync: false,
    });
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://example.com"))
        .expect("little ardia window");
    let shared: Arc<dyn UiHost> = host;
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
        .expect("little ardia view");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    let _ = sharing.taken("window_drags_native");

    for selector in [
        "window-frame-drag-bottom",
        "window-frame-drag-left",
        "window-frame-drag-right",
    ] {
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} should be present in Little Ardia"));
        visual.simulate_mouse_down(bounds.center(), MouseButton::Left, gpui::Modifiers::none());
        visual.simulate_mouse_up(bounds.center(), MouseButton::Left, gpui::Modifiers::none());
        visual.run_until_parked();
        assert_eq!(
            sharing.taken("window_drags_native"),
            1,
            "{selector} in Little Ardia should start a native window drag"
        );
    }
}
