use std::time::Duration;

use ardia_state::{Action, ProfileId};
use gpui::{
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point,
};

use super::support::{Browser, release, tab_row};
use crate::sidebar::drag::with_drag;
use crate::sidebar::footer::{PROFILE_DOT_TIP, TOOLTIP_DELAY, TOOLTIP_FADE};

fn work_profile(browser: &Browser, cx: &mut TestAppContext) -> ProfileId {
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Green),
            icon: None,
        },
    );
    browser.redraw(cx);
    browser
        .state()
        .profiles
        .values()
        .find(|p| p.name == "Work")
        .map(|p| p.id.clone())
        .expect("the Work profile")
}

fn glide(visual: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    let distance = f32::from((to.x - from.x).abs()).max(f32::from((to.y - from.y).abs()));
    let steps = (distance / 4.0).ceil().max(1.0) as usize;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let at = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn opaquest_fill_in(browser: &Browser, cx: &mut TestAppContext, area: Bounds<Pixels>) -> f32 {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| {
                let b = quad.bounds;
                let (x, y) = (b.origin.x.0 / scale, b.origin.y.0 / scale);
                let (w, h) = (b.size.width.0 / scale, b.size.height.0 / scale);
                x >= f32::from(area.left()) - 1.0
                    && y >= f32::from(area.top()) - 1.0
                    && x + w <= f32::from(area.right()) + 1.0
                    && y + h <= f32::from(area.bottom()) + 1.0
            })
            .filter_map(|quad| quad.background.as_solid().map(|fill| fill.a))
            .fold(0.0, f32::max)
    })
    .expect("the window is open")
}

#[gpui::test]
fn a_tab_dragged_onto_another_profiles_dot_names_that_profile_at_once(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let work = work_profile(&browser, cx);
    let tab = browser.new_tab(cx, "https://drop.test/");
    browser.settle_rows(cx);
    let from = tab_row(&browser, cx, &tab).center();
    let dot: &'static str = Box::leak(format!("profile-dot:{work}").into_boxed_str());
    let onto = browser.bounds(cx, dot).expect("the Work dot").center();
    assert!(browser.bounds(cx, PROFILE_DOT_TIP).is_none());
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    glide(&mut visual, from, onto);
    let window = browser.window.as_str().to_owned();
    assert_eq!(
        with_drag(&window, |s| s
            .profiles
            .dot
            .as_ref()
            .map(|dot| dot.profile.clone())),
        Some(work.clone()),
        "the drag aims at the Work dot"
    );
    let tip = browser
        .bounds(cx, PROFILE_DOT_TIP)
        .expect("the dot names its profile while the tab is over it");
    let quick = TOOLTIP_FADE + Duration::from_millis(20);
    assert!(quick < TOOLTIP_DELAY);
    cx.executor().advance_clock(quick);
    let alpha = opaquest_fill_in(&browser, cx, tip);
    assert!(
        alpha > 0.99,
        "the name is fully shown after the fade alone, without the hover delay: alpha {alpha}"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    release(&mut visual, onto);
    assert_eq!(
        browser
            .state()
            .tab(tab.as_str())
            .map(|t| t.profile_id.clone()),
        Some(work),
        "the named profile takes the tab"
    );
}

#[gpui::test]
fn a_tab_dragged_onto_the_shown_profiles_dot_shows_no_name(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    work_profile(&browser, cx);
    let shown = browser
        .state()
        .window(browser.window.as_str())
        .map(|w| w.profile_id.clone())
        .expect("the window");
    let tab = browser.new_tab(cx, "https://drop.test/");
    browser.settle_rows(cx);
    let from = tab_row(&browser, cx, &tab).center();
    let dot: &'static str = Box::leak(format!("profile-dot:{shown}").into_boxed_str());
    let onto = browser.bounds(cx, dot).expect("the shown dot").center();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    glide(&mut visual, from, onto);
    let window = browser.window.as_str().to_owned();
    assert_eq!(
        with_drag(&window, |s| s
            .profiles
            .dot
            .as_ref()
            .map(|dot| dot.profile.clone())),
        Some(shown)
    );
    assert!(browser.bounds(cx, PROFILE_DOT_TIP).is_none());
    release(&mut visual, onto);
}
