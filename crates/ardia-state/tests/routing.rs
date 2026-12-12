mod common;

use ardia_state::actions::{Action, Outcome, UNDO_LEARNED_ROUTE};
use ardia_state::air_traffic::{AirTrafficConfig, LinkCondition, LinkSource, OpenAs, RoutedBy};
use ardia_state::ids::{ProfileId, RuleId, WindowId};
use ardia_state::persistence::DataDir;
use ardia_state::persistence::session::LoadOptions;
use ardia_state::settings::SettingsPatch;
use ardia_state::store::BrowserStore;
use ardia_state::windows::{Toast, ToastKind, WindowKind};
use common::{World, check_invariants};
use serde_json::json;
use std::time::Duration;

fn slack() -> LinkSource {
    LinkSource {
        bundle_id: Some("com.tinyspeck.slackmacgap".into()),
        app_name: Some("Slack".into()),
    }
}

fn mail() -> LinkSource {
    LinkSource {
        bundle_id: Some("com.apple.mail".into()),
        app_name: Some("Mail".into()),
    }
}

fn rules(work: &ProfileId, group_key: &str) -> AirTrafficConfig {
    AirTrafficConfig::from_value(&json!({
        "version": 2,
        "rules": [
            {"id": "r-gh", "enabled": true, "from": {"bundleId": "com.tinyspeck.slackmacgap", "name": "Slack"}, "when": {"kind": "site", "host": "github.com"}, "profileId": work.as_str(), "open": "tab", "groupKey": group_key},
            {"id": "r-gone", "enabled": true, "from": null, "when": {"kind": "site", "host": "figma.com"}, "profileId": "p-deleted", "open": "window"},
            {"id": "r-docs", "enabled": true, "from": null, "when": {"kind": "pattern", "pattern": "https://*.example.com/docs/*"}, "profileId": null, "open": "littleArdia"}
        ],
        "fallback": null,
        "fallbackChosen": false
    }))
}

#[test]
fn links_without_a_rule_go_to_the_last_active_profile() {
    let mut w = World::new();
    w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let decision = w.state.route_link("https://news.ycombinator.com/", &mail());
    assert_eq!(decision.profile_id, w.default_profile());
    assert_eq!(
        decision.open,
        OpenAs::LittleArdia,
        "links open in Little Ardia by default"
    );
    assert_eq!(decision.by, None);
    let win = w.state.window_order[0].clone();
    w.act(Action::SwitchProfile {
        window: win,
        profile: work.clone(),
    });
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("openLinksInLittleArdia", false),
        from_sync: false,
    });
    let decision = w.state.route_link("https://news.ycombinator.com/", &mail());
    assert_eq!(decision.profile_id, work);
    assert_eq!(decision.open, OpenAs::Tab);
}

#[test]
fn rules_pick_the_profile_and_keep_groups_only_when_they_exist() {
    let mut w = World::new();
    let win = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    w.act(Action::SetAirTraffic {
        config: rules(&work, "g-missing"),
    });
    let decision = w
        .state
        .route_link("https://github.com/ardia-browser/ardia", &slack());
    assert_eq!(decision.profile_id, work);
    assert_eq!(
        decision.by,
        Some(RoutedBy::Rule(ardia_state::ids::RuleId::new("r-gh")))
    );
    assert_eq!(
        decision.group_key, None,
        "a rule's group that no longer exists is ignored"
    );
    let from_mail = w.state.route_link("https://github.com/", &mail());
    assert_eq!(from_mail.by, None, "the rule only covers links from Slack");
    w.act(Action::SwitchProfile {
        window: win.clone(),
        profile: work.clone(),
    });
    let tab = w.open_tab(&win, "github.com");
    let group = w
        .act(Action::CreateGroup {
            tabs: vec![tab],
            name: "Reviews".into(),
        })
        .group
        .unwrap();
    w.act(Action::SetAirTraffic {
        config: rules(&work, group.as_str()),
    });
    assert_eq!(
        w.state
            .route_link("https://github.com/x", &slack())
            .group_key
            .as_deref(),
        Some(group.as_str())
    );
    let gone = w.state.route_link("https://figma.com/file/1", &mail());
    assert_eq!(gone.by, None, "rules for deleted profiles are skipped");
    let docs = w
        .state
        .route_link("https://api.example.com/docs/start", &mail());
    assert_eq!(docs.open, OpenAs::LittleArdia);
    assert_eq!(
        docs.profile_id, work,
        "a rule without a profile uses the last active one"
    );
}

#[test]
fn private_and_little_windows_never_become_the_link_profile() {
    let mut w = World::new();
    let main = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    w.act(Action::SwitchProfile {
        window: main,
        profile: work.clone(),
    });
    w.act(Action::OpenWindow {
        kind: WindowKind::Incognito,
        profile: None,
        url: None,
        frame: None,
    });
    assert_eq!(w.state.last_active_profile(), work);
    w.act(Action::OpenWindow {
        kind: WindowKind::LittleArdia,
        profile: Some(w.default_profile()),
        url: Some("a.com".into()),
        frame: None,
    });
    assert_eq!(w.state.last_active_profile(), work);
    assert_eq!(
        w.state.route_link("https://a.com/", &mail()).profile_id,
        work
    );
}

#[test]
fn closing_the_focused_window_hands_links_to_the_next_one() {
    let mut w = World::multi_window();
    let first = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let second = w.open();
    w.act(Action::SwitchProfile {
        window: second.clone(),
        profile: work.clone(),
    });
    assert_eq!(w.state.last_active_profile(), work);
    w.act(Action::CloseWindow { window: second });
    assert_eq!(w.state.focus_order[0], first);
    assert_eq!(w.state.last_active_profile(), w.default_profile());
}

#[test]
fn air_traffic_rules_are_saved_to_their_own_document() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
    let work = store
        .dispatch(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .unwrap()
        .profile
        .unwrap();
    store
        .dispatch(Action::SetAirTraffic {
            config: rules(&work, "g-x"),
        })
        .unwrap();
    assert!(store.flush(Duration::from_secs(5)));
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join(ardia_state::air_traffic::DOCUMENT)).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["rules"].as_array().map(Vec::len), Some(3));
    drop(store);
    let (again, _) = BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
    assert_eq!(again.snapshot().air_traffic.rules.len(), 3);
}
#[test]
fn incoming_links_follow_tab_activation_across_profiles_in_the_focused_window() {
    let mut w = World::new();
    let window = w.open();
    let personal = w.default_profile();
    let personal_tab = w.open_tab(&window, "https://personal.example/");
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    w.act(Action::SwitchProfile {
        window: window.clone(),
        profile: work.clone(),
    });
    let work_tab = w.open_tab(&window, "https://work.example/");
    w.act(Action::SetAirTraffic {
        config: rules(&work, "missing"),
    });
    for (tab, profile) in [
        (personal_tab.clone(), personal.clone()),
        (work_tab, work.clone()),
        (personal_tab, personal),
    ] {
        w.act(Action::ActivateTab { tab });
        assert_eq!(w.state.windows[&window].profile_id, profile);
        let decision = w.state.route_link("https://news.example/", &mail());
        assert_eq!(decision.profile_id, profile);
        assert_eq!(decision.by, None);
        let rule = w
            .state
            .route_link("https://github.com/ardia-browser/ardia", &slack());
        assert_eq!(rule.profile_id, work);
        assert!(matches!(rule.by, Some(RoutedBy::Rule(_))));
    }
    w.act(Action::OpenWindow {
        kind: WindowKind::LittleArdia,
        profile: Some(work),
        url: Some("https://little.example/".into()),
        frame: None,
    });
    assert_eq!(
        w.state
            .route_link("https://news.example/", &mail())
            .profile_id,
        w.default_profile()
    );
}

#[test]
fn opening_little_ardia_does_not_let_a_background_profile_switch_route_the_next_link() {
    let mut w = World::multi_window();
    let background = w.open();
    let front = w.open();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    w.act(Action::SwitchProfile {
        window: background,
        profile: work,
    });
    assert_eq!(w.state.focus_order.first(), Some(&front));
    for _ in 0..2 {
        let decision = w.state.route_link("https://news.example/", &mail());
        assert_eq!(decision.profile_id, w.default_profile());
        assert_eq!(decision.open, OpenAs::LittleArdia);
        w.act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(decision.profile_id),
            url: Some("https://news.example/".into()),
            frame: None,
        });
    }
}

fn work_profile(w: &mut World) -> ProfileId {
    w.act(Action::CreateProfile {
        name: "Work".into(),
        color: None,
        icon: None,
    })
    .profile
    .unwrap()
}

fn little(w: &mut World, profile: &ProfileId, url: &str, from_app: bool) -> WindowId {
    let window = w
        .act(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(profile.clone()),
            url: Some(url.into()),
            frame: None,
        })
        .window
        .unwrap();
    if from_app {
        w.act(Action::MarkLinkFromApp {
            window: window.clone(),
            app: "com.tinyspeck.slackmacgap".into(),
        });
    }
    window
}

fn site_rules(w: &World) -> Vec<(String, Option<ProfileId>, OpenAs)> {
    w.state
        .air_traffic
        .rules
        .iter()
        .filter_map(|r| match &r.when {
            LinkCondition::Site(host) if r.from.is_none() && r.enabled => {
                Some((host.clone(), r.target.profile_id.clone(), r.target.open))
            }
            _ => None,
        })
        .collect()
}

fn last_toast(w: &World, window: &WindowId) -> Option<Toast> {
    w.state.windows[window].chrome.toasts.back().cloned()
}

fn counted(outcome: &Outcome, field: &str) -> u64 {
    outcome
        .counts
        .iter()
        .filter(|(name, _)| *name == field)
        .map(|(_, by)| by)
        .sum()
}

const PR: &str = "https://github.com/acme/app/pull/3";

#[test]
fn open_in_another_profile_opens_the_page_as_its_tab_and_leaves_nothing_in_recently_closed() {
    let mut w = World::new();
    let personal_main = w.open();
    let work = work_profile(&mut w);
    let personal = w.default_profile();
    let small = little(&mut w, &personal, PR, false);
    let closed_before = w.state.closed.tabs.len();
    let outcome = w.act(Action::OpenLittleArdiaInProfile {
        window: small.clone(),
        profile: work.clone(),
    });
    assert!(!w.state.windows.contains_key(&small));
    let work_main = w.state.focus_order[0].clone();
    assert_eq!(
        work_main, personal_main,
        "an open main window switches to Work instead of opening a second window"
    );
    assert_eq!(w.state.windows[&work_main].kind, WindowKind::Main);
    assert_eq!(w.state.windows[&work_main].profile_id, work);
    assert_eq!(w.active_url(&work_main), PR);
    assert_eq!(w.state.closed.tabs.len(), closed_before);
    assert_eq!(counted(&outcome, "little_ardia_opened_in_other_profile"), 1);
    check_invariants(&w.state);

    let again = little(&mut w, &personal, "https://linear.app/acme", false);
    w.act(Action::SwitchProfile {
        window: personal_main,
        profile: personal,
    });
    let tabs_before = w.state.windows[&work_main].tab_ids.len();
    w.act(Action::OpenLittleArdiaInProfile {
        window: again,
        profile: work.clone(),
    });
    assert_eq!(
        w.state.focus_order[0], work_main,
        "the single main window comes forward in Work"
    );
    assert_eq!(w.state.windows[&work_main].profile_id, work);
    assert_eq!(w.state.windows[&work_main].tab_ids.len(), tabs_before + 1);
    assert_eq!(w.active_url(&work_main), "https://linear.app/acme");
    assert_eq!(w.state.closed.tabs.len(), closed_before);
    check_invariants(&w.state);
}

#[test]
fn sending_a_sites_link_to_one_profile_twice_learns_a_route_and_undo_puts_the_old_rule_back() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    w.act(Action::SetSiteAlwaysOpens {
        site: "github.com".into(),
        profile: personal.clone(),
        on: true,
    });
    let always = vec![(
        "github.com".to_owned(),
        Some(personal.clone()),
        OpenAs::LittleArdia,
    )];
    assert_eq!(site_rules(&w), always);
    let first = little(&mut w, &personal, PR, true);
    w.act(Action::OpenLittleArdiaInProfile {
        window: first,
        profile: work.clone(),
    });
    assert_eq!(site_rules(&w), always, "one send isn't a habit yet");
    let work_main = w.state.focus_order[0].clone();
    assert!(last_toast(&w, &work_main).is_none());
    let second = little(&mut w, &personal, PR, true);
    let outcome = w.act(Action::OpenLittleArdiaInProfile {
        window: second,
        profile: work.clone(),
    });
    assert_eq!(
        site_rules(&w),
        [("github.com".to_owned(), Some(work.clone()), OpenAs::Tab)]
    );
    assert_eq!(counted(&outcome, "link_routes_learned"), 1);
    let toast = last_toast(&w, &work_main).expect("a toast in the Work window");
    assert_eq!(toast.message, "Links to github.com now open in Work");
    assert_eq!(toast.kind, ToastKind::Undo);
    let undo = toast
        .action
        .as_deref()
        .and_then(|a| a.strip_prefix(UNDO_LEARNED_ROUTE))
        .expect("an undo action");
    let decision = w.state.route_link(PR, &slack());
    assert_eq!((decision.profile_id, decision.open), (work, OpenAs::Tab));
    assert!(matches!(decision.by, Some(RoutedBy::Rule(_))));
    let outcome = w.act(Action::UndoLearnedRoute {
        rule: RuleId::new(undo),
    });
    assert_eq!(site_rules(&w), always);
    assert_eq!(counted(&outcome, "link_routes_learned_undos"), 1);
    assert!(
        w.try_act(Action::UndoLearnedRoute {
            rule: RuleId::new(undo),
        })
        .is_err(),
        "an undo runs once"
    );
}

#[test]
fn open_in_ardia_counts_too_and_the_app_a_link_came_from_survives_a_profile_switch() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    let small = little(&mut w, &personal, PR, true);
    w.act(Action::SwitchProfile {
        window: small.clone(),
        profile: work.clone(),
    });
    assert_eq!(
        w.state.windows[&small].chrome.link_app.as_deref(),
        Some("com.tinyspeck.slackmacgap")
    );
    w.act(Action::PromoteLittleArdia { window: small });
    assert_eq!(
        w.state.link_habits.habit("github.com").map(|h| h.times),
        Some(1)
    );
    let again = little(&mut w, &work, PR, true);
    w.act(Action::PromoteLittleArdia { window: again });
    assert_eq!(
        site_rules(&w),
        [("github.com".to_owned(), Some(work.clone()), OpenAs::Tab)]
    );
}

#[test]
fn a_send_to_another_profile_in_between_starts_the_count_again_and_sites_count_apart() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    for (url, to) in [
        (PR, &work),
        ("https://www.figma.com/file/1", &work),
        (PR, &personal),
        (PR, &work),
    ] {
        let small = little(&mut w, &personal, url, true);
        w.act(Action::OpenLittleArdiaInProfile {
            window: small,
            profile: to.clone(),
        });
    }
    assert!(site_rules(&w).is_empty(), "{:?}", site_rules(&w));
    let small = little(&mut w, &personal, "https://figma.com/file/2", true);
    w.act(Action::OpenLittleArdiaInProfile {
        window: small,
        profile: work.clone(),
    });
    assert_eq!(
        site_rules(&w),
        [("figma.com".to_owned(), Some(work.clone()), OpenAs::Tab)],
        "www. and the bare host are one site"
    );
}

#[test]
fn nothing_is_learned_from_a_window_a_page_opened_or_with_learning_off() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    for _ in 0..2 {
        let small = little(&mut w, &personal, PR, false);
        w.act(Action::OpenLittleArdiaInProfile {
            window: small,
            profile: work.clone(),
        });
    }
    assert!(site_rules(&w).is_empty());
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("learnLinkRoutes", false),
        from_sync: false,
    });
    for _ in 0..2 {
        let small = little(&mut w, &personal, PR, true);
        w.act(Action::OpenLittleArdiaInProfile {
            window: small,
            profile: work.clone(),
        });
    }
    assert!(site_rules(&w).is_empty());
    assert!(w.state.link_habits.habit("github.com").is_none());
}

#[test]
fn always_open_toggles_a_site_rule_that_sends_its_links_to_little_ardia() {
    let mut w = World::new();
    w.open();
    let personal = w.default_profile();
    let work = work_profile(&mut w);
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("openLinksInLittleArdia", false),
        from_sync: false,
    });
    w.act(Action::SetSiteAlwaysOpens {
        site: "github.com".into(),
        profile: work.clone(),
        on: true,
    });
    let decision = w.state.route_link(PR, &slack());
    assert_eq!(
        (decision.profile_id, decision.open),
        (work.clone(), OpenAs::LittleArdia)
    );
    let outcome = w.act(Action::SetSiteAlwaysOpens {
        site: "github.com".into(),
        profile: personal.clone(),
        on: true,
    });
    assert_eq!(counted(&outcome, "little_ardia_always_open_on"), 1);
    assert_eq!(
        site_rules(&w),
        [(
            "github.com".to_owned(),
            Some(personal.clone()),
            OpenAs::LittleArdia
        )],
        "a site has one plain rule"
    );
    w.act(Action::SetSiteAlwaysOpens {
        site: "github.com".into(),
        profile: personal.clone(),
        on: true,
    });
    assert_eq!(
        site_rules(&w).len(),
        1,
        "turning it on twice changes nothing"
    );
    let outcome = w.act(Action::SetSiteAlwaysOpens {
        site: "github.com".into(),
        profile: personal,
        on: false,
    });
    assert_eq!(counted(&outcome, "little_ardia_always_open_off"), 1);
    assert!(site_rules(&w).is_empty());
    assert!(
        w.try_act(Action::SetSiteAlwaysOpens {
            site: "not a site".into(),
            profile: work,
            on: true,
        })
        .is_err()
    );
}

#[test]
fn link_habits_are_saved_to_their_own_document_and_carry_over_a_relaunch() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
    store
        .dispatch(Action::OpenWindow {
            kind: WindowKind::Main,
            profile: None,
            url: None,
            frame: None,
        })
        .unwrap();
    let work = store
        .dispatch(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .unwrap()
        .profile
        .unwrap();
    let send = |store: &BrowserStore| {
        let small = store
            .dispatch(Action::OpenWindow {
                kind: WindowKind::LittleArdia,
                profile: None,
                url: Some(PR.into()),
                frame: None,
            })
            .unwrap()
            .window
            .unwrap();
        store
            .dispatch(Action::MarkLinkFromApp {
                window: small.clone(),
                app: "com.apple.mail".into(),
            })
            .unwrap();
        store
            .dispatch(Action::OpenLittleArdiaInProfile {
                window: small,
                profile: work.clone(),
            })
            .unwrap();
    };
    send(&store);
    assert!(store.flush(Duration::from_secs(5)));
    let saved: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join(ardia_state::link_habits::DOCUMENT)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        saved,
        json!({"sites": {"github.com": {"profileId": work.as_str(), "times": 1}}, "version": 1})
    );
    drop(store);
    let (again, _) = BrowserStore::open(DataDir::new(dir.path()), LoadOptions::default()).unwrap();
    send(&again);
    let rules = &again.snapshot().air_traffic.rules;
    assert_eq!(
        rules.len(),
        1,
        "the second send after a relaunch is learned"
    );
    assert_eq!(rules[0].target.profile_id.as_ref(), Some(&work));
}
