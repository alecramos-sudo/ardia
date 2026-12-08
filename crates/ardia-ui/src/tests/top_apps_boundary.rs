use std::collections::HashMap;
use std::time::Duration;

use ardia_state::model::TabPin;
use ardia_state::{Action, GroupId, TabId};
use gpui::{
    Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};

use super::support::{Browser, tab_row};
use crate::sidebar::drag::with_drag;

const FRAME: Duration = Duration::from_millis(16);
const FOLDERS: [&str; 3] = ["Kyrra", "Github", "trips"];

struct Scene {
    browser: Browser,
    tiles: Vec<TabId>,
    folders: Vec<GroupId>,
    names: HashMap<GroupId, &'static str>,
    dragged: TabId,
}

fn scene(cx: &mut TestAppContext, tiles: usize, balanced: bool) -> Scene {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("addressBar", "sidebar")
                .set("balancedTopApps", balanced),
            from_sync: false,
        },
    );
    let tile_ids: Vec<TabId> = (0..tiles)
        .map(|i| browser.new_tab(cx, &format!("https://top-app-{i}.test/")))
        .collect();
    for tab in &tile_ids {
        browser.act(
            cx,
            Action::SetPin {
                tab: tab.clone(),
                pin: Some(TabPin::TILE),
            },
        );
    }
    let mut folders = Vec::new();
    let mut names = HashMap::new();
    for name in FOLDERS {
        let members: Vec<TabId> = (0..2)
            .map(|i| browser.new_tab(cx, &format!("https://{name}-{i}.test/")))
            .collect();
        browser.act(
            cx,
            Action::GroupTabs {
                tabs: members,
                name: name.into(),
                pinned: true,
            },
        );
        let group = browser
            .state()
            .groups
            .values()
            .find(|g| g.name == name)
            .map(|g| g.id.clone())
            .expect("the folder exists");
        browser.act(
            cx,
            Action::UpdateGroup {
                group: group.clone(),
                patch: ardia_state::actions::GroupPatch {
                    collapsed: Some(true),
                    ..Default::default()
                },
            },
        );
        names.insert(group.clone(), name);
        folders.push(group);
    }
    let today: Vec<TabId> = (0..4)
        .map(|i| browser.new_tab(cx, &format!("https://today-{i}.test/")))
        .collect();
    browser.act(
        cx,
        Action::ActivateTab {
            tab: today[3].clone(),
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    Scene {
        browser,
        tiles: tile_ids,
        folders,
        names,
        dragged: today[1].clone(),
    }
}

fn header_top(browser: &Browser, group: &GroupId) -> f32 {
    let key = crate::sidebar::drag_motion::group_row_key(group);
    crate::sidebar::list_motion::row_frames(browser.window.as_str())
        .into_iter()
        .find(|(id, ..)| *id == key)
        .map(|(_, top, ..)| top)
        .unwrap_or_else(|| panic!("folder {group:?} is on screen"))
}

#[derive(Clone, Debug, PartialEq)]
enum Aim {
    TopApps,
    Into(&'static str),
    Row(String),
    Nothing,
}

#[derive(Clone, Debug)]
struct Seen {
    y: f32,
    aim: Aim,
    both: bool,
    grid_bottom: f32,
    kyrra_top: f32,
}

fn seen(scene: &Scene, visual: &mut VisualTestContext, y: f32) -> Seen {
    let window = scene.browser.window.as_str();
    let (over, into, spot) = with_drag(window, |s| (s.over_tiles, s.into.clone(), s.spot.clone()));
    let aim = match (&into, over, &spot) {
        (Some(group), _, _) => Aim::Into(scene.names.get(group).copied().unwrap_or("other")),
        (None, true, _) => Aim::TopApps,
        (None, false, Some(spot)) => Aim::Row(format!("{spot:?}")),
        (None, false, None) => Aim::Nothing,
    };
    let grid_bottom = visual
        .debug_bounds("pinned-grid")
        .map_or(f32::NAN, |b| f32::from(b.bottom()));
    Seen {
        y,
        aim,
        both: over && into.is_some(),
        grid_bottom,
        kyrra_top: header_top(&scene.browser, &scene.folders[0]),
    }
}

fn frame(visual: &mut VisualTestContext) {
    crate::sidebar::motion_clock::advance(FRAME);
    visual.executor().advance_clock(FRAME);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
}

fn move_to(visual: &mut VisualTestContext, at: Point<Pixels>) {
    visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    frame(visual);
}

fn walk(visual: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    let steps = (f32::from((to.y - from.y).abs()).max(f32::from((to.x - from.x).abs())) / 3.0)
        .ceil()
        .max(1.0) as usize;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        move_to(
            visual,
            point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t),
        );
    }
}

struct Lifted {
    visual: VisualTestContext,
    x: Pixels,
    grid: Bounds<Pixels>,
    kyrra: f32,
    last_folder: f32,
}

fn lift(scene: &Scene, cx: &mut TestAppContext) -> Lifted {
    let grid = scene
        .browser
        .bounds(cx, "pinned-grid")
        .expect("the Top Apps grid");
    let kyrra = header_top(&scene.browser, &scene.folders[0]);
    let last_folder = header_top(&scene.browser, &scene.folders[2]);
    let from = tab_row(&scene.browser, cx, &scene.dragged).center();
    let x = grid.center().x;
    let mut visual = VisualTestContext::from_window(scene.browser.handle.into(), cx);
    crate::sidebar::motion_clock::step_by_hand();
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    move_to(&mut visual, from + point(px(0.), px(-12.)));
    walk(
        &mut visual,
        from + point(px(0.), px(-12.)),
        point(x, grid.bottom() - px(20.)),
    );
    for _ in 0..12 {
        frame(&mut visual);
    }
    Lifted {
        visual,
        x,
        grid,
        kyrra,
        last_folder,
    }
}

fn trace(rows: &[Seen]) -> String {
    let mut out = Vec::new();
    let mut last: Option<(&Aim, bool, i32, i32)> = None;
    for s in rows {
        let key = (
            &s.aim,
            s.both,
            s.grid_bottom.round() as i32,
            s.kyrra_top.round() as i32,
        );
        if last != Some(key) {
            out.push(format!(
                "y {:.1} {:?}{} grid_bottom {:.1} kyrra_top {:.1}",
                s.y,
                s.aim,
                if s.both { " BOTH" } else { "" },
                s.grid_bottom,
                s.kyrra_top
            ));
        }
        last = Some(key);
    }
    out.join("\n")
}

fn runs(rows: &[Seen]) -> Vec<(Aim, f32, f32)> {
    let mut out: Vec<(Aim, f32, f32)> = Vec::new();
    for s in rows {
        match out.last_mut() {
            Some((aim, _, to)) if *aim == s.aim => *to = s.y,
            _ => out.push((s.aim.clone(), s.y, s.y)),
        }
    }
    out
}

fn flips_back(rows: &[Seen], only_targets: bool) -> Vec<String> {
    let runs = runs(rows);
    let mut bad = Vec::new();
    for (i, (aim, from, _)) in runs.iter().enumerate() {
        let watched = !only_targets || matches!(aim, Aim::TopApps | Aim::Into(_));
        if watched && runs[..i].iter().any(|(a, ..)| a == aim) {
            bad.push(format!("{aim:?} comes back at y {from:.1}"));
        }
    }
    bad
}

const STEP: f32 = 0.1;

fn leg(scene: &Scene, lifted: &mut Lifted, from: f32, to: f32) -> Vec<Seen> {
    let mut rows = Vec::new();
    let steps = ((to - from).abs() / STEP).round() as usize;
    for i in 0..=steps {
        let y = from + (to - from) * i as f32 / steps.max(1) as f32;
        move_to(&mut lifted.visual, point(lifted.x, px(y)));
        rows.push(seen(scene, &mut lifted.visual, y));
    }
    rows
}

fn release_at_start(lifted: &mut Lifted) {
    let at = point(lifted.x, lifted.grid.bottom() - px(20.));
    lifted
        .visual
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    lifted.visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
}

fn lit_span(rows: &[Seen], name: &str) -> f32 {
    runs(rows)
        .iter()
        .filter(|(aim, ..)| matches!(aim, Aim::Into(n) if *n == name))
        .map(|(_, from, to)| (to - from).abs())
        .fold(0.0, f32::max)
}

const STEADY_LIT: f32 = 10.0;

fn assert_steady_sweep(scene: &Scene, cx: &mut TestAppContext, label: &str) {
    let mut lifted = lift(scene, cx);
    let top = f32::from(lifted.grid.bottom()) - 20.0;
    let bottom = lifted.kyrra + 80.0;
    let above_kyrra = lifted.kyrra + 2.0;
    let down = leg(scene, &mut lifted, top, bottom);
    let up = leg(scene, &mut lifted, bottom, above_kyrra);
    let again = leg(scene, &mut lifted, above_kyrra, bottom);
    release_at_start(&mut lifted);
    let traces = format!(
        "down:\n{}\nup:\n{}\ndown again:\n{}",
        trace(&down),
        trace(&up),
        trace(&again)
    );
    let both: Vec<f32> = down
        .iter()
        .chain(&up)
        .chain(&again)
        .filter(|s| s.both)
        .map(|s| s.y)
        .collect();
    assert!(
        both.is_empty(),
        "{label}: the pill turns into a Top App while a folder is lit at {both:?}\n{traces}"
    );
    let flipped: Vec<String> = [&down, &up, &again]
        .iter()
        .flat_map(|rows| flips_back(rows, true))
        .collect();
    assert!(
        flipped.is_empty(),
        "{label}: a steady sweep flips back: {flipped:?}\n{traces}"
    );
    for (name, rows) in [("down", &down), ("up", &up), ("down again", &again)] {
        let last = rows.last().map(|s| s.y);
        let flashes: Vec<String> = runs(rows)
            .into_iter()
            .filter(|(aim, _, to)| matches!(aim, Aim::Into(_)) && Some(*to) != last)
            .filter(|(_, from, to)| (to - from).abs() < STEADY_LIT)
            .map(|(aim, from, to)| format!("{aim:?} from y {from:.1} to {to:.1}"))
            .collect();
        assert!(
            flashes.is_empty(),
            "{label}: sweeping {name}, a folder flashes: {flashes:?}\n{traces}"
        );
    }
    for (name, rows) in [("up", &up), ("down again", &again)] {
        let span = lit_span(rows, "Kyrra");
        assert!(
            span >= STEADY_LIT,
            "{label}: sweeping {name}, Kyrra stays lit for only {span:.1}pt of travel\n{traces}"
        );
    }
}

fn held_flips(scene: &Scene, cx: &mut TestAppContext, from_above: bool) -> Vec<String> {
    let mut lifted = lift(scene, cx);
    let top = f32::from(lifted.grid.bottom()) - 10.0;
    let bottom = lifted.kyrra + 30.0;
    let mut flips = Vec::new();
    let mut y = top;
    while y <= bottom {
        let approach = if from_above {
            f32::from(lifted.grid.bottom()) - 20.0
        } else {
            lifted.kyrra + 60.0
        };
        walk(
            &mut lifted.visual,
            point(lifted.x, px(approach)),
            point(lifted.x, px(y)),
        );
        let mut held = Vec::new();
        for i in 0..16 {
            let jitter = if i % 2 == 0 { 0.25 } else { -0.25 };
            move_to(&mut lifted.visual, point(lifted.x, px(y + jitter)));
            held.push(seen(scene, &mut lifted.visual, y + jitter));
        }
        let settled = &held[2..];
        let bad = flips_back(settled, false);
        if !bad.is_empty() || held.iter().any(|s| s.both) {
            flips.push(format!("held at {y:.1}: {bad:?}\n{}", trace(&held)));
        }
        y += 1.0;
    }
    release_at_start(&mut lifted);
    flips
}

#[gpui::test]
fn a_row_swept_across_six_top_apps_and_collapsed_pinned_folders_never_flips_back(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 6, false);
    assert_steady_sweep(&scene, cx, "six Top Apps");
}

#[gpui::test]
fn a_row_held_at_the_edge_of_six_top_apps_settles_from_below(cx: &mut TestAppContext) {
    let scene = scene(cx, 6, false);
    let flips = held_flips(&scene, cx, false);
    assert!(flips.is_empty(), "{}", flips.join("\n\n"));
}

#[gpui::test]
fn a_row_held_at_the_edge_of_six_top_apps_settles_from_above(cx: &mut TestAppContext) {
    let scene = scene(cx, 6, false);
    let flips = held_flips(&scene, cx, true);
    assert!(flips.is_empty(), "{}", flips.join("\n\n"));
}

#[gpui::test]
fn a_row_swept_across_three_top_apps_and_collapsed_pinned_folders_never_flips_back(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 3, false);
    assert_steady_sweep(&scene, cx, "three Top Apps");
}

#[gpui::test]
fn a_row_swept_across_nine_top_apps_and_collapsed_pinned_folders_never_flips_back(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 9, false);
    assert_steady_sweep(&scene, cx, "nine Top Apps");
}

#[gpui::test]
fn a_row_swept_across_balanced_top_apps_and_collapsed_pinned_folders_never_flips_back(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 6, true);
    assert_steady_sweep(&scene, cx, "six balanced Top Apps");
}

#[gpui::test]
fn a_row_dropped_on_six_top_apps_becomes_the_seventh(cx: &mut TestAppContext) {
    let scene = scene(cx, 6, false);
    let mut lifted = lift(&scene, cx);
    let at = point(lifted.grid.right() - px(2.), lifted.grid.bottom() - px(20.));
    for _ in 0..6 {
        move_to(&mut lifted.visual, at);
    }
    lifted
        .visual
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    lifted.visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
    let state = scene.browser.state();
    assert_eq!(
        state
            .tab(scene.dragged.as_str())
            .and_then(|t| t.pin.clone()),
        Some(TabPin::TILE),
        "the row lands as a Top App"
    );
    let tiles = state
        .window(scene.browser.window.as_str())
        .map(|w| w.tab_ids.clone())
        .unwrap_or_default()
        .iter()
        .filter(|id| {
            state
                .tab(id.as_str())
                .and_then(|t| t.pin.clone())
                .is_some_and(|p| p.is_tile())
        })
        .count();
    assert_eq!(tiles, scene.tiles.len() + 1);
}

#[gpui::test]
fn a_row_dropped_on_the_first_collapsed_pinned_folder_goes_inside(cx: &mut TestAppContext) {
    let scene = scene(cx, 6, false);
    let mut lifted = lift(&scene, cx);
    let centre = lifted.kyrra
        + (ardia_theme::layout::sidebar::GROUP_BORDER
            + ardia_theme::layout::sidebar::row_height() / 2.0)
            * crate::scale::current();
    let at = point(lifted.x, px(centre));
    walk(
        &mut lifted.visual,
        point(lifted.x, px(lifted.last_folder + 20.0)),
        at,
    );
    for _ in 0..6 {
        move_to(&mut lifted.visual, at);
    }
    let into = crate::sidebar::drag::snapshot_into(scene.browser.window.as_str());
    lifted
        .visual
        .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    lifted.visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
    assert_eq!(into.as_ref(), Some(&scene.folders[0]), "Kyrra is lit");
    let state = scene.browser.state();
    assert_eq!(
        state.group_of(scene.dragged.as_str()).map(|g| g.id.clone()),
        Some(scene.folders[0].clone()),
        "the row drops into Kyrra"
    );
    assert_eq!(
        state
            .tab(scene.dragged.as_str())
            .and_then(|t| t.pin.clone()),
        None
    );
}

fn tile_order(scene: &Scene) -> Vec<TabId> {
    let state = scene.browser.state();
    state
        .window(scene.browser.window.as_str())
        .map(|w| w.tab_ids.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| {
            state
                .tab(id.as_str())
                .and_then(|t| t.pin.clone())
                .is_some_and(|p| p.is_tile())
        })
        .collect()
}

#[gpui::test]
fn a_row_dropped_on_the_centre_of_the_painted_seventh_slot_becomes_the_last_top_app(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 6, false);
    let tile = |cx: &mut TestAppContext, i: usize| {
        let selector: &'static str =
            Box::leak(format!("tile:{}", scene.tiles[i].as_str()).into_boxed_str());
        scene.browser.bounds(cx, selector).expect("a Top App tile")
    };
    let first = tile(cx, 0);
    let below_first = tile(cx, 3);
    let pitch = below_first.top() - first.top();
    let mut lifted = lift(&scene, cx);
    let centre = point(first.center().x, below_first.center().y + pitch);
    walk(
        &mut lifted.visual,
        point(lifted.x, lifted.grid.bottom() - px(20.)),
        centre,
    );
    for _ in 0..6 {
        move_to(&mut lifted.visual, centre);
    }
    let over = with_drag(scene.browser.window.as_str(), |s| s.over_tiles);
    let grid = lifted.visual.debug_bounds("pinned-grid");
    lifted
        .visual
        .simulate_mouse_up(centre, MouseButton::Left, Modifiers::none());
    lifted.visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
    assert!(
        over,
        "the painted seventh slot still targets Top Apps at its centre {centre:?}, grid {grid:?}"
    );
    let order = tile_order(&scene);
    assert_eq!(order.len(), scene.tiles.len() + 1, "{order:?}");
    assert_eq!(
        order.last(),
        Some(&scene.dragged),
        "the row lands in the seventh slot"
    );
}

#[gpui::test]
fn a_row_brought_down_onto_a_collapsed_pinned_folder_from_above_goes_inside(
    cx: &mut TestAppContext,
) {
    let scene = scene(cx, 6, false);
    let mut lifted = lift(&scene, cx);
    let window = scene.browser.window.as_str().to_owned();
    let below = lifted.kyrra + 80.0;
    let above = lifted.kyrra + 2.0;
    walk(
        &mut lifted.visual,
        point(lifted.x, lifted.grid.bottom() - px(20.)),
        point(lifted.x, px(below)),
    );
    walk(
        &mut lifted.visual,
        point(lifted.x, px(below)),
        point(lifted.x, px(above)),
    );
    for _ in 0..12 {
        frame(&mut lifted.visual);
    }
    let shown = header_top(&scene.browser, &scene.folders[0]);
    let centre = shown
        + (ardia_theme::layout::sidebar::GROUP_BORDER
            + ardia_theme::layout::sidebar::row_height() / 2.0)
            * crate::scale::current();
    let descent = leg(&scene, &mut lifted, above, centre);
    let mut held = Vec::new();
    for _ in 0..12 {
        move_to(&mut lifted.visual, point(lifted.x, px(centre)));
        held.push(seen(&scene, &mut lifted.visual, centre));
    }
    let into = crate::sidebar::drag::snapshot_into(&window);
    lifted.visual.simulate_mouse_up(
        point(lifted.x, px(centre)),
        MouseButton::Left,
        Modifiers::none(),
    );
    lifted.visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
    let traces = format!(
        "gap above Kyrra moved it to {shown:.1}\ndescent:\n{}\nheld:\n{}",
        trace(&descent),
        trace(&held)
    );
    assert!(
        flips_back(&descent, true).is_empty() && flips_back(&held, false).is_empty(),
        "coming down onto Kyrra flickers\n{traces}"
    );
    assert!(
        held.iter().all(|s| s.aim == Aim::Into("Kyrra")),
        "Kyrra stays lit while held\n{traces}"
    );
    assert_eq!(into.as_ref(), Some(&scene.folders[0]), "{traces}");
    assert_eq!(
        scene
            .browser
            .state()
            .group_of(scene.dragged.as_str())
            .map(|g| g.id.clone()),
        Some(scene.folders[0].clone()),
        "the row drops into Kyrra"
    );
}

#[gpui::test]
fn a_top_app_held_over_a_collapsed_pinned_folder_keeps_its_row_face(cx: &mut TestAppContext) {
    let scene = scene(cx, 6, false);
    let window = scene.browser.window.as_str().to_owned();
    let selector: &'static str =
        Box::leak(format!("tile:{}", scene.tiles[5].as_str()).into_boxed_str());
    let from = scene
        .browser
        .bounds(cx, selector)
        .expect("the last Top App")
        .center();
    let trips = header_top(&scene.browser, &scene.folders[2]);
    let x = scene
        .browser
        .bounds(cx, "pinned-grid")
        .expect("the Top Apps grid")
        .center()
        .x;
    let centre = trips
        + (ardia_theme::layout::sidebar::GROUP_BORDER
            + ardia_theme::layout::sidebar::row_height() / 2.0)
            * crate::scale::current();
    let mut visual = VisualTestContext::from_window(scene.browser.handle.into(), cx);
    crate::sidebar::motion_clock::step_by_hand();
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    move_to(&mut visual, from + point(px(0.), px(12.)));
    walk(
        &mut visual,
        from + point(px(0.), px(12.)),
        point(x, px(trips + 80.0)),
    );
    walk(
        &mut visual,
        point(x, px(trips + 80.0)),
        point(x, px(centre)),
    );
    let mut faces = Vec::new();
    for _ in 0..8 {
        move_to(&mut visual, point(x, px(centre)));
        faces.push(with_drag(&window, |s| {
            (
                s.into.clone(),
                s.kind,
                crate::sidebar::drag::ghost_tile_face(
                    s.over_tiles,
                    s.into.is_some(),
                    s.kind == Some(crate::sidebar::drag::DragKind::Tile),
                    s.spot.as_ref(),
                ),
            )
        }));
    }
    visual.simulate_mouse_up(point(x, px(centre)), MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    crate::sidebar::motion_clock::run_freely();
    assert!(
        faces
            .iter()
            .all(|(into, kind, _)| into.as_ref() == Some(&scene.folders[2])
                && *kind == Some(crate::sidebar::drag::DragKind::Tile)),
        "the Top App lights trips while held on it: {faces:?}"
    );
    assert!(
        faces.iter().all(|(.., tile_face)| !tile_face),
        "the pill keeps its row face while trips is lit: {faces:?}"
    );
}
