use std::sync::Arc;
use std::time::Duration;

use ardia_state::shortcuts::Platform;
use ardia_state::{Action, TabId, WindowId};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px};

use super::support::{Browser, chord};
use crate::msg::Msg;
use crate::plugins::model::{
    HostAction, PageBarButton, PageBarMatch, PluginHost, PluginNode, SurfaceMount,
};
use crate::sidebar::motion_clock;
use crate::window::caption_buttons::draw_as;

struct DrawnAsWindows;

impl DrawnAsWindows {
    fn on() -> DrawnAsWindows {
        draw_as(Some(Platform::Windows));
        DrawnAsWindows
    }
}

impl Drop for DrawnAsWindows {
    fn drop(&mut self) {
        draw_as(None);
        motion_clock::run_freely();
    }
}

fn set(browser: &Browser, cx: &mut TestAppContext, key: &str, value: &str) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set(key, value),
            from_sync: false,
        },
    );
}

fn hide_tabs(browser: &Browser, cx: &mut TestAppContext) {
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(Msg::command("toggleSidebar"), window, cx);
            view.dock.snap(0.0);
        })
        .expect("the window is open");
    browser.redraw(cx);
}

struct TrailingActions;

impl PluginHost for TrailingActions {
    fn window_eligible(&self, _: &WindowId) -> bool {
        true
    }

    fn surface_tree(&self, _: &str, _: &str) -> Option<PluginNode> {
        None
    }

    fn mount_surface(&self, _: SurfaceMount) {}

    fn unmount_surface(&self, _: &str, _: &str, _: &WindowId) {}

    fn fire(
        &self,
        _: &str,
        _: &str,
        _: &WindowId,
        _: &str,
        _: Vec<serde_json::Value>,
        _: bool,
    ) -> bool {
        false
    }

    fn open_url(&self, _: &WindowId, _: &str) {}

    fn page_bar(&self, _: &WindowId, _: &TabId) -> Option<PageBarMatch> {
        Some(PageBarMatch {
            plugin: "Docs".into(),
            url: "https://example.com/docs".into(),
            at: 0,
            buttons: vec![
                PageBarButton::Action(HostAction::Address),
                PageBarButton::Action(HostAction::CopyLink),
                PageBarButton::Action(HostAction::Extensions),
                PageBarButton::Action(HostAction::Split),
            ],
        })
    }
}

#[gpui::test]
fn a_plugin_page_bar_stops_short_of_the_corner_caption_buttons(cx: &mut TestAppContext) {
    let _windows = DrawnAsWindows::on();
    let browser = Browser::open(cx);
    set(&browser, cx, "addressBar", "sidebar");
    let plugins: Arc<dyn PluginHost> = Arc::new(TrailingActions);
    browser.host.set_plugins(Some(plugins));
    hide_tabs(&browser, cx);
    let corner = browser
        .bounds(cx, "caption-corner")
        .expect("a hidden sidebar puts the caption buttons in the corner");
    let trailing = browser
        .bounds(cx, "plugin-page-bar-trailing")
        .expect("the page bar draws its trailing actions");
    assert!(
        trailing.right() <= corner.left(),
        "the page bar's actions {trailing:?} end left of the caption buttons {corner:?}"
    );
}

fn strip_peek_at(browser: &Browser, cx: &mut TestAppContext, out: bool, from: f32, ms: u64) {
    crate::sidebar::tab_strip::with_peek(&browser.window, |peek| {
        peek.out = out;
        peek.from = from;
        peek.leave_at = None;
        peek.moved_at = Some(motion_clock::now());
    });
    motion_clock::advance(Duration::from_millis(ms));
    browser.redraw(cx);
}

#[gpui::test]
fn the_strip_peek_never_doubles_or_covers_the_corner_caption_buttons(cx: &mut TestAppContext) {
    let _windows = DrawnAsWindows::on();
    let browser = Browser::open(cx);
    set(&browser, cx, "tabLayout", "top");
    hide_tabs(&browser, cx);
    motion_clock::step_by_hand();
    for (out, from, ms) in [
        (true, 0.0, 20),
        (true, 0.0, 75),
        (true, 0.0, 400),
        (false, 1.0, 75),
    ] {
        strip_peek_at(&browser, cx, out, from, ms);
        let case = format!("peek {} after {ms} ms", if out { "in" } else { "out" });
        let corner = browser
            .bounds(cx, "caption-corner")
            .unwrap_or_else(|| panic!("{case}: the corner keeps the caption buttons"));
        assert!(corner.top() >= px(0.0), "{case}: {corner:?}");
        for control in ["caption-minimize", "caption-maximize", "caption-close"] {
            let drawn = browser
                .bounds(cx, control)
                .unwrap_or_else(|| panic!("{case}: {control} is drawn"));
            assert!(
                corner.contains(&drawn.center()),
                "{case}: the only {control} is the corner's: {drawn:?} in {corner:?}"
            );
        }
        let sentinel = motion_clock::now();
        crate::sidebar::tab_strip::with_peek(&browser.window, |peek| {
            peek.leave_at = Some(sentinel)
        });
        let close = browser.bounds(cx, "caption-close").expect("close");
        let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_mouse_down(close.center(), MouseButton::Left, Modifiers::none());
        let kept = crate::sidebar::tab_strip::with_peek(&browser.window, |peek| peek.leave_at);
        visual.simulate_mouse_up(close.center(), MouseButton::Left, Modifiers::none());
        assert_eq!(
            kept,
            Some(sentinel),
            "{case}: a press on close reaches the corner button, not the strip under it"
        );
    }
}

#[gpui::test]
fn the_address_panel_opened_from_the_toolbar_stops_short_of_the_corner_caption_buttons(
    cx: &mut TestAppContext,
) {
    let _windows = DrawnAsWindows::on();
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://example.com/docs");
    hide_tabs(&browser, cx);
    let corner = browser
        .bounds(cx, "caption-corner")
        .expect("a hidden sidebar puts the caption buttons in the corner");
    browser.keys(cx, &chord("cmd-l"));
    browser.redraw(cx);
    let panel = browser
        .bounds(cx, "command-panel")
        .expect("the address panel opens over the toolbar field");
    assert!(
        panel.right() <= corner.left(),
        "the address panel {panel:?} ends left of the caption buttons {corner:?}"
    );
}
