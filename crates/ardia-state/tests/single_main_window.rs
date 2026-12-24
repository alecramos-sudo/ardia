mod common;

use ardia_state::actions::{Action, NewTab, Outcome};
use ardia_state::ids::{ProfileId, WindowId};
use ardia_state::model::{Orientation, TabPin};
use ardia_state::persistence::session::{LoadOptions, session_from_doc};
use ardia_state::settings::SettingsPatch;
use ardia_state::state::BrowserState;
use ardia_state::windows::WindowKind;
use common::{T0, World, check_invariants};
use serde_json::Value;

fn work_profile(w: &mut World) -> ProfileId {
    w.act(Action::CreateProfile {
        name: "Work".into(),
        color: None,
        icon: None,
    })
    .profile
    .expect("work profile")
}

fn main_windows(w: &World) -> Vec<WindowId> {
    w.state
        .window_order
        .iter()
        .filter(|id| w.state.windows[*id].kind == WindowKind::Main)
        .cloned()
        .collect()
}

fn counted(out: &Outcome, field: &str) -> u64 {
    out.counts
        .iter()
        .filter(|(name, _)| *name == field)
        .map(|(_, by)| by)
        .sum()
}

#[test]
fn single_main_window_is_on_by_default_and_redirects_new_main_windows() {
    let mut w = World::new();
    assert!(w.state.settings.single_main_window);
    let main = w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    w.open_tab(&main, "https://home.example/");

    let with_url = w.act(Action::OpenWindow {
        kind: WindowKind::Main,
        profile: Some(work.clone()),
        url: Some("https://work.example/task".into()),
        frame: None,
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(with_url.window.as_ref(), Some(&main));
    assert_eq!(w.state.windows[&main].profile_id, work);
    assert_eq!(w.active_url(&main), "https://work.example/task");
    assert_eq!(counted(&with_url, "single_main_window_reuses"), 1);
    check_invariants(&w.state);

    let switch_only = w.act(Action::OpenWindow {
        kind: WindowKind::Main,
        profile: Some(personal.clone()),
        url: None,
        frame: None,
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(switch_only.window.as_ref(), Some(&main));
    assert_eq!(w.state.windows[&main].profile_id, personal);
    assert_eq!(w.active_url(&main), "https://home.example/");
    assert_eq!(counted(&switch_only, "single_main_window_reuses"), 1);
    check_invariants(&w.state);

    let tabs_before = w.state.windows[&main].tab_ids.len();
    let blank_same = w.act(Action::OpenWindow {
        kind: WindowKind::Main,
        profile: None,
        url: None,
        frame: None,
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(blank_same.window.as_ref(), Some(&main));
    assert_eq!(w.state.windows[&main].tab_ids.len(), tabs_before + 1);
    assert_eq!(w.active_url(&main), "");
    assert_eq!(counted(&blank_same, "single_main_window_reuses"), 1);
    check_invariants(&w.state);
}

#[test]
fn little_ardia_and_private_windows_stay_separate_while_main_stays_single() {
    let mut w = World::new();
    let main = w.open();
    let work = work_profile(&mut w);

    let little_a = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(w.default_profile()),
            url: Some("https://a.example/".into()),
            frame: None,
        })
        .window
        .expect("first little ardia");
    let little_b = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(work.clone()),
            url: Some("https://b.example/".into()),
            frame: None,
        })
        .window
        .expect("second little ardia");
    let private_a = w
        .act(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: Some(w.default_profile()),
            url: Some("https://shop.example/".into()),
            frame: None,
        })
        .window
        .expect("private window");

    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_ne!(little_a, main);
    assert_ne!(little_b, little_a);
    assert_ne!(private_a, main);
    assert_eq!(w.state.windows[&little_a].kind, WindowKind::LittleArdia);
    assert_eq!(w.state.windows[&little_b].kind, WindowKind::LittleArdia);
    assert_eq!(w.state.windows[&private_a].kind, WindowKind::Incognito);
    check_invariants(&w.state);

    let blank_little = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(w.default_profile()),
            url: None,
            frame: None,
        })
        .window
        .expect("blank little ardia");
    w.act(Action::OpenLittleArdiaInProfile {
        window: blank_little.clone(),
        profile: work.clone(),
    });
    assert!(!w.state.windows.contains_key(&blank_little));
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(w.state.windows[&main].profile_id, work);
    assert_eq!(w.state.focus_order[0], main);
    check_invariants(&w.state);
}

#[test]
fn tear_off_and_reopen_closed_window_keep_the_single_main_window() {
    let mut w = World::multi_window();
    let main = w.open();
    let keep = w.open_tab(&main, "https://keep.example/");
    let second = w.open();
    let closed_a = w.open_tab(&second, "https://closed-a.example/");
    let closed_b = w.open_tab(&second, "https://closed-b.example/");
    w.act(Action::GroupTabs {
        tabs: vec![closed_a.clone(), closed_b.clone()],
        name: "Saved".into(),
        pinned: false,
    });
    w.act(Action::SplitTabs {
        tabs: vec![closed_a, closed_b],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::CloseWindow { window: second });

    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("singleMainWindow", true),
        from_sync: false,
    });

    let tear = w.act(Action::TearOffTabs {
        tabs: vec![keep.clone()],
        frame: None,
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(tear.window.as_ref(), Some(&main));
    assert_eq!(w.state.tabs[&keep].window_id, main);
    assert_eq!(counted(&tear, "single_main_window_reuses"), 1);
    check_invariants(&w.state);

    let reopen = w.act(Action::ReopenClosed { window: None });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(reopen.window.as_ref(), Some(&main));
    assert_eq!(counted(&reopen, "single_main_window_reuses"), 1);
    let urls = w.urls(&main);
    assert!(urls.iter().any(|u| u == "https://closed-a.example/"));
    assert!(urls.iter().any(|u| u == "https://closed-b.example/"));
    assert_eq!(w.state.groups.len(), 1);
    assert_eq!(w.state.splits.len(), 1);
    check_invariants(&w.state);
}

#[test]
fn enabling_single_main_window_and_loading_a_multi_window_session_merge_into_one_main_window() {
    let mut w = World::multi_window();
    let first = w.open();
    let work = work_profile(&mut w);
    let pin = w.open_tab(&first, "https://mail.example/");
    w.act(Action::SetPin {
        tab: pin,
        pin: Some(TabPin::TILE),
    });
    w.open_tab(&first, "https://one.example/");

    let second = w.open();
    let tab_a = w.open_tab(&second, "https://two.example/");
    let tab_b = w.open_tab(&second, "https://three.example/");
    w.act(Action::GroupTabs {
        tabs: vec![tab_a, tab_b],
        name: "Extra".into(),
        pinned: false,
    });
    w.act(Action::NewTab {
        window: second.clone(),
        tab: NewTab {
            url: Some("https://work-only.example/".into()),
            profile: Some(work),
            ..NewTab::default()
        },
    });
    w.act(Action::FocusWindow {
        window: first.clone(),
    });
    assert_eq!(main_windows(&w).len(), 2);

    let mut saved = w.state.to_session_value();
    saved["settings"]["singleMainWindow"] = Value::Bool(true);
    let Value::Object(doc) = saved else {
        panic!("session must be an object");
    };
    let loaded = BrowserState::from_session(session_from_doc(doc, LoadOptions::default()).0, T0);
    let loaded_mains: Vec<_> = loaded
        .window_order
        .iter()
        .filter(|id| loaded.windows[*id].kind == WindowKind::Main)
        .cloned()
        .collect();
    assert_eq!(loaded_mains, vec![first.clone()]);
    let loaded_urls: Vec<_> = loaded.tabs.values().map(|t| t.url.as_str()).collect();
    assert!(loaded_urls.contains(&"https://mail.example/"));
    assert!(loaded_urls.contains(&"https://one.example/"));
    assert!(loaded_urls.contains(&"https://two.example/"));
    assert!(loaded_urls.contains(&"https://three.example/"));
    assert!(loaded_urls.contains(&"https://work-only.example/"));
    assert_eq!(
        loaded_urls
            .iter()
            .filter(|u| **u == "https://mail.example/")
            .count(),
        1,
        "mirrored pins are not duplicated when merging windows"
    );
    assert_eq!(loaded.groups.len(), 1);
    check_invariants(&loaded);

    let merged = w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("singleMainWindow", true),
        from_sync: false,
    });
    assert_eq!(main_windows(&w), vec![first.clone()]);
    assert_eq!(counted(&merged, "single_main_window_merges"), 1);
    let live_urls: Vec<_> = w.state.tabs.values().map(|t| t.url.as_str()).collect();
    assert!(live_urls.contains(&"https://two.example/"));
    assert!(live_urls.contains(&"https://work-only.example/"));
    check_invariants(&w.state);
}

#[test]
fn opening_a_container_in_a_new_window_reuses_the_single_main_window() {
    let mut w = World::new();
    let main = w.open();
    let home = w.default_profile();
    let container = w.state.profiles[&home].containers[0].id.clone();
    let out = w.act(Action::OpenInContainer {
        profile: home.clone(),
        container: Some(container.clone()),
        window: None,
        url: Some("https://contained.example/".into()),
        new_window: true,
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(out.window.as_ref(), Some(&main));
    let tab = w.state.windows[&main]
        .active_tab()
        .cloned()
        .expect("an active tab");
    assert_eq!(w.state.tabs[&tab].url, "https://contained.example/");
    assert_eq!(w.state.tabs[&tab].container_id.as_ref(), Some(&container));
    assert_eq!(counted(&out, "single_main_window_reuses"), 1);
    check_invariants(&w.state);
}

#[test]
fn a_background_main_window_request_adds_a_background_tab_without_taking_focus() {
    let mut w = World::new();
    let main = w.open();
    let home = w.default_profile();
    let shown = w.open_tab(&main, "https://shown.example/");
    let private = w
        .act(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: None,
            frame: None,
        })
        .window
        .expect("a private window");
    assert_eq!(w.state.focus_order[0], private);
    let out = w.act(Action::OpenBackgroundWindow {
        kind: WindowKind::Main,
        profile: home,
        url: "https://later.example/".into(),
    });
    assert_eq!(main_windows(&w), vec![main.clone()]);
    assert_eq!(out.window.as_ref(), Some(&main));
    assert_eq!(w.state.focus_order[0], private);
    assert_eq!(w.state.windows[&main].active_tab(), Some(&shown));
    assert!(w.urls(&main).iter().any(|u| u == "https://later.example/"));
    check_invariants(&w.state);
}

#[test]
fn reopening_a_grouped_window_into_the_single_main_window_keeps_its_chromium_group() {
    let mut w = World::multi_window();
    let main = w.open();
    w.open_tab(&main, "https://keep.example/");
    let second = w.open();
    let a = w.open_tab(&second, "https://a.example/");
    let b = w.open_tab(&second, "https://b.example/");
    let group = w
        .act(Action::GroupTabs {
            tabs: vec![a, b],
            name: "Saved".into(),
            pinned: false,
        })
        .group
        .expect("a group");
    w.act(Action::UpdateGroup {
        group,
        patch: ardia_state::GroupPatch {
            chromium_group_id: Some("token".into()),
            ..Default::default()
        },
    });
    w.act(Action::CloseWindow { window: second });
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("singleMainWindow", true),
        from_sync: false,
    });
    let reopen = w.act(Action::ReopenClosed { window: None });
    assert_eq!(reopen.window.as_ref(), Some(&main));
    let restored = w
        .state
        .groups
        .values()
        .find(|g| g.name == "Saved")
        .expect("the reopened group");
    assert_eq!(restored.chromium_group_id(), Some("token"));
    check_invariants(&w.state);
}
