use std::time::Duration;

use ardia_state::model::Orientation;
use ardia_state::{Action, ProfileId, TabId};
use gpui::{
    AppContext as _, Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext,
    VisualTestContext, point, px,
};

use super::support::{Browser, CLICK_REACH, release};
use crate::sidebar::drag::with_drag;
use crate::sidebar::drag_profiles::DOT_DROP_SCALE;

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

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

fn widest_quad_in(browser: &Browser, cx: &mut TestAppContext, area: Bounds<Pixels>) -> f32 {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background.as_solid().is_some_and(|fill| fill.a > 0.0))
            .map(|quad| {
                let b = quad.bounds;
                (
                    b.origin.x.0 / scale,
                    b.origin.y.0 / scale,
                    b.size.width.0 / scale,
                    b.size.height.0 / scale,
                )
            })
            .filter(|(x, y, w, h)| {
                *x >= f32::from(area.left()) - 1.0
                    && *y >= f32::from(area.top()) - 1.0
                    && x + w <= f32::from(area.right()) + 1.0
                    && y + h <= f32::from(area.bottom()) + 1.0
            })
            .map(|(_, _, w, _)| w)
            .fold(0.0, f32::max)
    })
    .expect("the window is open")
}

fn dot(browser: &Browser, cx: &mut TestAppContext, profile: &ProfileId) -> Bounds<Pixels> {
    browser
        .bounds(cx, leak(format!("profile-dot:{profile}")))
        .expect("the profile's dot")
}

fn profile_of(browser: &Browser, tab: &TabId) -> Option<ProfileId> {
    browser
        .state()
        .tab(tab.as_str())
        .map(|t| t.profile_id.clone())
}

fn tabs(browser: &Browser, cx: &mut TestAppContext, count: usize) -> Vec<TabId> {
    let tabs = (0..count)
        .map(|i| browser.new_tab(cx, &format!("https://dot{i}.test/")))
        .collect();
    browser.settle_rows(cx);
    tabs
}

fn split(browser: &Browser, cx: &mut TestAppContext, panes: &[TabId]) -> String {
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: panes.to_vec(),
            orientation: Orientation::Horizontal,
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    browser
        .state()
        .split_of(panes[0].as_str())
        .map(|s| s.id.to_string())
        .expect("a split")
}

fn split_panes(browser: &Browser, tab: &TabId) -> Option<Vec<TabId>> {
    browser.state().split_of(tab.as_str()).map(|s| s.tab_ids())
}

#[gpui::test]
fn a_group_dropped_on_another_profiles_dot_moves_there_as_a_group(cx: &mut TestAppContext) {
    let sharing = super::sharing::on("profile-dot-group");
    let browser = Browser::open(cx);
    let work = work_profile(&browser, cx);
    let members = tabs(&browser, cx, 2);
    browser.act(
        cx,
        Action::GroupTabs {
            tabs: members.clone(),
            name: "Client".into(),
            pinned: false,
        },
    );
    browser.new_tab(cx, "https://outside.test/");
    browser.redraw(cx);
    browser.settle_rows(cx);
    let header = browser
        .bounds(cx, "group-header")
        .expect("the group header");
    let cell = dot(&browser, cx, &work);
    let rest = widest_quad_in(&browser, cx, cell);
    assert!(rest > 0.0, "the Work dot paints");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(header.center(), MouseButton::Left, Modifiers::none());
    glide(&mut visual, header.center(), cell.center());
    let window = browser.window.as_str().to_owned();
    assert_eq!(
        with_drag(&window, |s| s
            .profiles
            .dot
            .as_ref()
            .map(|dot| dot.profile.clone())),
        Some(work.clone()),
        "the group drag aims at the Work dot"
    );
    cx.executor().advance_clock(Duration::from_millis(
        crate::sidebar::drag_profiles::PROFILE_HOLD_DEBOUNCE_MS + 100,
    ));
    browser.redraw(cx);
    let shown = browser
        .state()
        .window(browser.window.as_str())
        .map(|w| w.profile_id.clone());
    assert_ne!(
        shown,
        Some(work.clone()),
        "a group drag never pages the profile"
    );
    let grown = widest_quad_in(&browser, cx, cell);
    assert!(
        (grown - rest * DOT_DROP_SCALE).abs() < 0.1,
        "the targeted mark grows to {}, got {grown} (rest {rest})",
        rest * DOT_DROP_SCALE
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    release(&mut visual, cell.center());
    let state = browser.state();
    for tab in &members {
        assert_eq!(profile_of(&browser, tab), Some(work.clone()), "{tab} moves");
    }
    let group = state
        .group_of(members[0].as_str())
        .expect("the tabs arrive still grouped");
    assert_eq!(group.name, "Client");
    assert_eq!(group.profile_id, work);
    assert_eq!(group.tab_ids, members);
    assert_eq!(sharing.taken("profile_dot_group_moves"), 1);
}

#[gpui::test]
fn a_split_row_dropped_on_another_profiles_dot_moves_and_stays_a_split(cx: &mut TestAppContext) {
    let sharing = super::sharing::on("profile-dot-split");
    let browser = Browser::open(cx);
    let work = work_profile(&browser, cx);
    let t = tabs(&browser, cx, 4);
    let id = split(&browser, cx, &[t[1].clone(), t[2].clone()]);
    let row = browser
        .bounds(cx, leak(format!("split-row:{id}")))
        .expect("the split row");
    let cell = dot(&browser, cx, &work);
    let from = point(row.center().x, row.bottom() - px(1.));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    glide(&mut visual, from, cell.center());
    let window = browser.window.as_str().to_owned();
    assert_eq!(
        with_drag(&window, |s| (
            s.profiles.dot.as_ref().map(|dot| dot.profile.clone()),
            s.moving.len()
        )),
        (Some(work.clone()), 2),
        "the whole split aims at the Work dot"
    );
    release(&mut visual, cell.center());
    for tab in [&t[1], &t[2]] {
        assert_eq!(profile_of(&browser, tab), Some(work.clone()), "{tab} moves");
    }
    assert_eq!(
        split_panes(&browser, &t[1]),
        Some(vec![t[1].clone(), t[2].clone()]),
        "the panes arrive as one split"
    );
    assert_eq!(profile_of(&browser, &t[0]), profile_of(&browser, &t[3]));
    assert_ne!(profile_of(&browser, &t[0]), Some(work));
    assert_eq!(sharing.taken("profile_dot_split_moves"), 1);
}

#[gpui::test]
fn moving_a_selected_split_to_a_profile_from_the_menu_keeps_the_split(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let work = work_profile(&browser, cx);
    let t = tabs(&browser, cx, 3);
    split(&browser, cx, &[t[0].clone(), t[1].clone()]);
    browser.act(
        cx,
        Action::SelectTabs {
            window: browser.window.clone(),
            tabs: vec![t[0].clone(), t[1].clone()],
        },
    );
    browser.redraw(cx);
    let chip = browser
        .bounds(cx, leak(format!("split-pane:{}", t[0])))
        .expect("the first pane");
    cx.executor().advance_clock(CLICK_REACH);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(chip.center(), MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(chip.center(), MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
    browser.click(cx, "menu-sub:moveTo");
    browser.click(cx, "menu-sub:moveToProfile");
    browser.click(cx, leak(format!("menu-item:profile:{work}")));
    for tab in [&t[0], &t[1]] {
        assert_eq!(profile_of(&browser, tab), Some(work.clone()), "{tab} moves");
    }
    assert_eq!(
        split_panes(&browser, &t[0]),
        Some(vec![t[0].clone(), t[1].clone()]),
        "the selected split moves whole"
    );
}
