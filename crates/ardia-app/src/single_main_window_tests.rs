use std::sync::Arc;

use ardia_engine::{
    BrowserEngine, EngineEvent, EngineWindowId, HostPolicy, MockBrowserEngine, NewBrowserKind,
    NewBrowserWindow,
};
use ardia_state::actions::Action;
use ardia_state::air_traffic::{AirTrafficConfig, LinkSource, OpenAs};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, ProfileId};
use serde_json::json;

use crate::control_decide::plan_routed;
use crate::coordinator::{AppCoordinator, CoordinatorConfig, ShellEffect};
use crate::links::{Batch, LinkPlan, plan_link};
use crate::policy::AppPolicy;

fn boot_app() -> (Arc<AppCoordinator>, Arc<MockBrowserEngine>) {
    let store = Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch("single-main-app"),
    ));
    let engine = Arc::new(MockBrowserEngine::started());
    let shared: Arc<dyn BrowserEngine> = engine.clone();
    let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
    app.start();
    settle(&app);
    app.take_effects();
    (app, engine)
}

fn settle(app: &AppCoordinator) {
    for _ in 0..12 {
        app.poll_parked();
        if app.pump().rounds == 0 && app.poll_parked() == 0 {
            break;
        }
    }
}

fn main_windows(app: &AppCoordinator) -> Vec<ardia_state::WindowId> {
    let state = app.store().snapshot();
    state
        .window_order
        .iter()
        .filter(|id| state.windows[*id].kind == WindowKind::Main)
        .cloned()
        .collect()
}

#[test]
fn policy_reuses_single_main_window_across_regular_profiles_but_isolates_private() {
    let (app, _engine) = boot_app();
    let main = main_windows(&app)[0].clone();
    let main_engine = app.engine_window(&main).expect("main engine window");

    let work = ProfileId::new("work");
    app.dispatch_action(Action::CreateProfileAs {
        id: work.clone(),
        name: "Work".into(),
        color: None,
        icon: None,
    })
    .unwrap();
    let work_little = app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: Some(work.clone()),
            url: Some("https://work.example/".into()),
            frame: None,
        })
        .unwrap()
        .window
        .expect("work little ardia");
    settle(&app);
    let work_engine = app.engine_profile(&work).expect("work engine profile");
    app.dispatch_action(Action::CloseWindow {
        window: work_little,
    })
    .unwrap();
    settle(&app);
    let private_profile = app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: None,
            frame: None,
        })
        .unwrap()
        .window
        .map(|w| app.store().snapshot().windows[&w].profile_id.clone())
        .expect("private profile");
    settle(&app);
    let private_engine = app.bridge.lock().profiles.engine_of(&private_profile);
    let private_win = app
        .store()
        .snapshot()
        .window_order
        .iter()
        .find(|w| app.store().snapshot().windows[*w].kind == WindowKind::Incognito)
        .cloned()
        .expect("private window");
    app.dispatch_action(Action::CloseWindow {
        window: private_win,
    })
    .unwrap();
    settle(&app);

    let policy = AppPolicy::new(app.weak(), Vec::new());
    assert_eq!(
        policy.new_browser_window(Some(work_engine), NewBrowserKind::Normal),
        NewBrowserWindow::Use(main_engine)
    );
    assert_eq!(
        policy.new_browser_window(private_engine, NewBrowserKind::Normal),
        NewBrowserWindow::Create
    );
}

#[test]
fn adopt_engine_window_closes_stray_second_main_and_focuses_existing() {
    let (app, engine) = boot_app();
    let main = main_windows(&app)[0].clone();
    let stray = EngineWindowId::from_raw(99_001).expect("stray engine window");
    engine.emit(EngineEvent::WindowCreatedByEngine {
        window: stray,
        profile: None,
        kind: NewBrowserKind::Normal,
    });
    settle(&app);

    assert_eq!(main_windows(&app), vec![main.clone()]);
    assert!(app.state_window(stray).is_none());
    let effects = app.take_effects();
    assert!(
        effects.contains(&ShellEffect::FocusWindow { window: main }),
        "{effects:?}"
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, ShellEffect::OpenBrowserWindow { .. })),
        "{effects:?}"
    );
}

#[test]
fn launch_open_and_relaunch_stay_in_single_main_while_private_stays_separate() {
    let _scope = crate::control_scope::ControlScope::isolated();
    let (app, engine) = boot_app();
    app.dispatch_action(Action::UpdateSettings {
        patch: SettingsPatch::new().set("openLinksInLittleArdia", false),
        from_sync: false,
    })
    .unwrap();
    settle(&app);
    app.take_effects();

    let main = main_windows(&app)[0].clone();
    assert_eq!(
        app.answer_control(
            "open_window",
            &json!({ "urls": ["https://one.test/", "https://two.test/"] })
        )
        .unwrap(),
        json!({ "opened": true, "links": 2 })
    );
    settle(&app);
    assert_eq!(main_windows(&app), vec![main.clone()]);
    let urls: Vec<String> = {
        let state = app.store().snapshot();
        state.windows[&main]
            .tab_ids
            .iter()
            .map(|id| state.tabs[id].url.clone())
            .collect()
    };
    assert!(
        urls.iter().any(|url| url == "https://one.test/"),
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|url| url == "https://two.test/"),
        "{urls:?}"
    );

    app.take_effects();
    assert_eq!(
        app.answer_control("open_window", &json!({ "private": false }))
            .unwrap(),
        json!({ "opened": true, "links": 0 })
    );
    settle(&app);
    assert_eq!(main_windows(&app), vec![main.clone()]);
    assert!(app.take_effects().contains(&ShellEffect::FocusWindow {
        window: main.clone(),
    }));

    engine.emit(EngineEvent::WindowRequested {
        private: false,
        urls: Vec::new(),
        activation: ardia_engine::LinkActivation::Normal,
    });
    settle(&app);
    assert_eq!(main_windows(&app), vec![main.clone()]);
    assert!(app.take_effects().contains(&ShellEffect::FocusWindow {
        window: main.clone(),
    }));

    assert_eq!(
        app.answer_control("open_window", &json!({ "private": true }))
            .unwrap(),
        json!({ "opened": true, "links": 0 })
    );
    settle(&app);
    assert_eq!(main_windows(&app), vec![main]);
    assert_eq!(
        app.store()
            .snapshot()
            .windows
            .values()
            .filter(|win| win.kind == WindowKind::Incognito)
            .count(),
        1
    );
}

#[test]
fn links_and_routed_window_plans_stay_in_main_while_little_ardia_stays_separate() {
    let mut state = BrowserState::from_session(
        SessionData::fresh(LoadOptions::default()),
        1_795_000_000_000,
    );
    let ids = IdGen::with_launch("single-main-links");
    let main = state
        .apply(
            Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            },
            1,
            &ids,
        )
        .unwrap()
        .window
        .unwrap();
    let work = ProfileId::new("work");
    state
        .apply(
            Action::CreateProfileAs {
                id: work.clone(),
                name: "Work".into(),
                color: None,
                icon: None,
            },
            2,
            &ids,
        )
        .unwrap();
    state
        .apply(
            Action::SetAirTraffic {
                config: AirTrafficConfig::from_value(&json!({
                    "version": 2,
                    "rules": [],
                    "fallback": { "open": "window", "profileId": "work" },
                    "fallbackChosen": true
                })),
            },
            3,
            &ids,
        )
        .unwrap();

    assert_eq!(
        plan_link(
            &state,
            "https://work.example/",
            &LinkSource::default(),
            Batch::SINGLE,
            None,
        ),
        LinkPlan::NewTab {
            window: main.clone(),
            profile: work.clone(),
            group: None,
        }
    );
    assert_eq!(
        plan_routed(
            &state,
            Some(work.clone()),
            Some(OpenAs::Window),
            None,
            "https://work.example/",
            Batch::SINGLE,
        ),
        LinkPlan::NewTab {
            window: main,
            profile: work.clone(),
            group: None,
        }
    );
    assert_eq!(
        plan_routed(
            &state,
            Some(work.clone()),
            Some(OpenAs::LittleArdia),
            None,
            "https://work.example/",
            Batch::SINGLE,
        ),
        LinkPlan::NewWindow {
            kind: WindowKind::LittleArdia,
            profile: work,
        }
    );
}

#[test]
fn open_little_ardia_in_profile_and_reused_open_window_focus_the_single_main_window() {
    let (app, _engine) = boot_app();
    let main = main_windows(&app)[0].clone();
    let work = ProfileId::new("work");
    app.dispatch_action(Action::CreateProfileAs {
        id: work.clone(),
        name: "Work".into(),
        color: None,
        icon: None,
    })
    .unwrap();
    let little = app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("https://little.example/".into()),
            frame: None,
        })
        .unwrap()
        .window
        .unwrap();
    settle(&app);
    app.take_effects();

    app.dispatch_action(Action::OpenLittleArdiaInProfile {
        window: little.clone(),
        profile: work.clone(),
    })
    .unwrap();
    settle(&app);

    assert_eq!(main_windows(&app), vec![main.clone()]);
    assert!(!app.store().snapshot().windows.contains_key(&little));
    assert_eq!(app.store().snapshot().windows[&main].profile_id, work);
    assert!(app.take_effects().contains(&ShellEffect::FocusWindow {
        window: main.clone(),
    }));

    app.dispatch_action(Action::OpenWindow {
        kind: WindowKind::Main,
        profile: Some(ProfileId::default_profile()),
        url: None,
        frame: None,
    })
    .unwrap();
    settle(&app);

    assert_eq!(main_windows(&app), vec![main.clone()]);
    assert_eq!(
        app.store().snapshot().windows[&main].profile_id,
        ProfileId::default_profile()
    );
    assert!(
        app.take_effects()
            .contains(&ShellEffect::FocusWindow { window: main })
    );
}
