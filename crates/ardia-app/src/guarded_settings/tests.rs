use std::path::{Path, PathBuf};
use std::sync::Arc;

use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::Action;
use ardia_state::settings::SettingsPatch;
use ardia_state::{BrowserState, BrowserStore};
use ardia_ui::plugins::model::{ConsentOwner, PluginHost};
use serde_json::{Value, json};

use super::*;
use crate::coordinator::{AppCoordinator, CoordinatorConfig};
use crate::secrets::ISOLATED_FILE;

const CONTROL: &str = "cliControl";
const APPLE_EVENTS: &str = "allowJavaScriptFromAppleEvents";
const ASKS_CONTROL: &str = r#"{"manifest":2,"name":"ctl","title":"Control","version":"1.0.0","permissions":{"control":true}}"#;

fn launch_config(data: &Path, background: bool) -> crate::cli::LaunchConfig {
    crate::cli::LaunchConfig {
        program: "ardia".into(),
        data_dir: data.to_path_buf(),
        scratch: true,
        force_low_power: false,
        data_dir_from_env: false,
        engine: crate::cli::EngineChoice::Mock,
        background,
        allow_audio: false,
        allow_occlusion: false,
        remote_debugging_port: None,
        open_urls: Vec::new(),
        switches: Vec::new(),
        framework: None,
        onboarding: false,
        ipc: false,
        force_release_notes: false,
        kept_engine_dir: None,
        tab_freezing: true,
        safe_mode: false,
        crawler: None,
    }
}

fn write_session(data: &Path, settings: Value) {
    let mut doc: Value = serde_json::from_str(include_str!(
        "../../../ardia-state/tests/fixtures/session-v11.json"
    ))
    .expect("the fixture is JSON");
    for (key, value) in settings.as_object().expect("settings").clone() {
        doc["settings"][key] = value;
    }
    std::fs::write(
        data.join(ardia_state::persistence::session::SESSION),
        doc.to_string(),
    )
    .expect("session");
}

fn write_grants(data: &Path, grants: Value) {
    let all = json!({ GRANTS_ACCOUNT: grants.to_string() });
    std::fs::write(data.join(ISOLATED_FILE), all.to_string()).expect("grants");
}

fn saved_grants(data: &Path) -> Option<Value> {
    let all: Value = serde_json::from_slice(&std::fs::read(data.join(ISOLATED_FILE)).ok()?).ok()?;
    serde_json::from_str(all.get(GRANTS_ACCOUNT)?.as_str()?).ok()
}

struct Run {
    app: Arc<AppCoordinator>,
    data: PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.app.begin_shutdown();
    }
}

impl Run {
    fn settle(&self) {
        for _ in 0..6 {
            self.app.guarded.settled();
            for _ in 0..24 {
                if self.app.pump().rounds == 0 && self.app.poll_parked() == 0 {
                    break;
                }
            }
        }
    }

    fn on(&self, key: &str) -> bool {
        self.app
            .store()
            .snapshot()
            .settings
            .get(key)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    fn asked(&self) -> usize {
        self.app.held_confirmations()
    }

    fn answer(&self, yes: bool) {
        self.app.answer_held_confirmations(yes);
        self.app.hold_confirmations();
        self.settle();
    }

    fn person(&self, key: &str, on: bool) {
        self.app
            .dispatch_action(Action::UpdateSettings {
                patch: SettingsPatch::new().set(key, on),
                from_sync: false,
            })
            .expect("settings");
        self.settle();
    }
}

fn start(store: Arc<BrowserStore>, data: &Path, launch: Option<Launch>) -> Run {
    let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
    let app = AppCoordinator::new(
        store,
        engine,
        CoordinatorConfig {
            data_dir: Some(data.to_path_buf()),
            scratch: true,
            guarded: launch,
            ..CoordinatorConfig::default()
        },
    );
    app.hold_confirmations();
    app.set_waker(|| {});
    app.start();
    let run = Run {
        app,
        data: data.to_path_buf(),
    };
    run.settle();
    run
}

fn launch_from_disk(data: &Path, background: bool, asks: bool) -> Run {
    let config = launch_config(data, background);
    let (store, _, _) = crate::boot::open_store(&config).expect("store");
    let mut launch = crate::boot::guarded_launch(&config, &store, true).expect("enforced");
    assert!(
        Guarded::ALL.iter().all(|key| !key.is_on(&store.snapshot())),
        "held off before control, user scripts or AppleScript can act on it"
    );
    launch.asks = asks;
    start(store, data, Some(launch))
}

#[test]
fn grants_read_only_true_values_and_round_trip() {
    let grants = Grants::parse(r#"{"cliControl":true,"allowJavaScriptFromAppleEvents":"yes"}"#);
    assert!(grants.allows(Guarded::Control));
    assert!(!grants.allows(Guarded::AppleEventsJavaScript));
    assert_eq!(Grants::parse(&grants.to_json()), grants);
    assert_eq!(Grants::parse("not json"), Grants::default());
}

#[test]
fn only_a_foreground_installed_instance_asks() {
    let dir = tempfile::tempdir().expect("data");
    let held = vec![Guarded::Control];
    let scratch = Launch::for_instance(held.clone(), dir.path(), true, false);
    assert!(!scratch.asks);
    assert_eq!(scratch.grants_in.as_deref(), Some(dir.path()));
    let hidden = Launch::for_instance(held.clone(), dir.path(), false, true);
    assert!(!hidden.asks);
    assert_eq!(hidden.grants_in, None);
    let installed = Launch::for_instance(held, dir.path(), false, false);
    assert!(installed.asks);
}

#[test]
fn a_session_edit_cant_turn_either_on_and_no_keeps_both_off() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: true, APPLE_EVENTS: true }));
    let run = launch_from_disk(dir.path(), false, true);
    assert_eq!(run.asked(), 2, "one question for each setting");
    assert!(!run.on(CONTROL));
    assert!(!run.on(APPLE_EVENTS));
    run.answer(false);
    assert!(!run.on(CONTROL));
    assert!(!run.on(APPLE_EVENTS));
    assert_eq!(
        saved_grants(&run.data),
        None,
        "keeping both off records nothing new"
    );
    run.app
        .restore_control_at_launch(ardia_telemetry::consent_now());
    run.settle();
    assert_eq!(run.asked(), 0, "a no isn't asked again that launch");
    assert!(!run.on(CONTROL));
}

#[test]
fn yes_turns_it_on_and_is_remembered_for_the_next_launch() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: true }));
    {
        let run = launch_from_disk(dir.path(), false, true);
        assert_eq!(run.asked(), 1);
        run.answer(true);
        assert!(run.on(CONTROL));
        run.app.guarded.settled();
        assert_eq!(
            saved_grants(&run.data),
            Some(json!({ CONTROL: true, APPLE_EVENTS: false }))
        );
    }
    write_session(dir.path(), json!({ CONTROL: true }));
    let again = launch_from_disk(dir.path(), false, true);
    assert_eq!(again.asked(), 0, "a recorded yes restores silently");
    assert!(again.on(CONTROL));
}

#[test]
fn a_grant_made_in_ardia_restores_both_silently_without_marking_a_new_choice() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: true, APPLE_EVENTS: true }));
    write_grants(dir.path(), json!({ CONTROL: true, APPLE_EVENTS: true }));
    let config = launch_config(dir.path(), false);
    let (store, _, _) = crate::boot::open_store(&config).expect("store");
    let chosen_before = store.snapshot().settings_meta.chosen_at.clone();
    let mut launch = crate::boot::guarded_launch(&config, &store, true).expect("enforced");
    launch.asks = true;
    let run = start(store, dir.path(), Some(launch));
    assert_eq!(run.asked(), 0);
    assert!(run.on(CONTROL));
    assert!(run.on(APPLE_EVENTS));
    assert_eq!(
        run.app.store().snapshot().settings_meta.chosen_at,
        chosen_before
    );
}

#[test]
fn a_hidden_or_scratch_instance_keeps_it_off_without_asking() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: true, APPLE_EVENTS: true }));
    let config = launch_config(dir.path(), true);
    let (store, _, _) = crate::boot::open_store(&config).expect("store");
    let launch = crate::boot::guarded_launch(&config, &store, true).expect("enforced");
    assert!(!launch.asks);
    let run = start(store, dir.path(), Some(launch));
    assert_eq!(run.asked(), 0);
    assert!(!run.on(CONTROL));
    assert!(!run.on(APPLE_EVENTS));
}

#[test]
fn turning_it_on_in_ardia_is_remembered_and_turning_it_off_takes_it_back() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: false }));
    let run = launch_from_disk(dir.path(), false, true);
    run.person(CONTROL, true);
    run.app.guarded.settled();
    assert_eq!(
        saved_grants(&run.data).and_then(|g| g.get(CONTROL).cloned()),
        Some(json!(true))
    );
    run.app.set_control_by_app(false);
    run.app
        .restore_control_at_launch(ardia_telemetry::consent_now());
    run.settle();
    assert_eq!(run.asked(), 0, "a grant made in Ardia needs no question");
    assert!(run.on(CONTROL));
    run.person(CONTROL, false);
    run.app.guarded.settled();
    assert_eq!(
        saved_grants(&run.data).and_then(|g| g.get(CONTROL).cloned()),
        Some(json!(false))
    );
    run.app.set_control_by_app(false);
    run.app
        .restore_control_at_launch(ardia_telemetry::consent_now());
    run.settle();
    assert_eq!(run.asked(), 1, "without the grant the turn-on asks");
    run.answer(true);
    assert!(run.on(CONTROL));
    assert_eq!(
        saved_grants(&run.data).and_then(|g| g.get(CONTROL).cloned()),
        Some(json!(true))
    );
}

#[test]
fn the_view_menus_apple_events_toggle_counts_as_turning_it_on_in_ardia() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ APPLE_EVENTS: false }));
    let run = launch_from_disk(dir.path(), false, true);
    run.app
        .run_command("toggleJavaScriptFromAppleEvents", None)
        .expect("the menu command runs");
    run.settle();
    assert!(run.on(APPLE_EVENTS));
    run.app.guarded.settled();
    assert_eq!(
        saved_grants(&run.data).and_then(|g| g.get(APPLE_EVENTS).cloned()),
        Some(json!(true))
    );
}

#[test]
fn a_grant_read_overtaken_by_a_choice_in_ardia_is_dropped() {
    let dir = tempfile::tempdir().expect("data");
    write_session(dir.path(), json!({ CONTROL: false }));
    write_grants(dir.path(), json!({ CONTROL: true }));
    let run = launch_from_disk(dir.path(), false, true);
    run.app.set_control_by_app(false);
    let release = run.app.guarded.hold_worker();
    run.app
        .restore_control_at_launch(ardia_telemetry::consent_now());
    run.app
        .dispatch_action(Action::UpdateSettings {
            patch: SettingsPatch::new().set(CONTROL, true),
            from_sync: false,
        })
        .expect("on");
    run.app
        .dispatch_action(Action::UpdateSettings {
            patch: SettingsPatch::new().set(CONTROL, false),
            from_sync: false,
        })
        .expect("off");
    release.send(()).expect("release the held read");
    run.settle();
    assert!(!run.on(CONTROL), "the later Off in Ardia wins");
    assert_eq!(run.asked(), 0);
    assert_eq!(
        saved_grants(&run.data).and_then(|g| g.get(CONTROL).cloned()),
        Some(json!(false))
    );
}

fn write_plugin(data: &Path) {
    let folder = data.join("config/plugins/ctl");
    std::fs::create_dir_all(&folder).expect("plugin folder");
    std::fs::write(folder.join("plugin.json"), ASKS_CONTROL).expect("manifest");
}

fn fresh_store() -> Arc<BrowserStore> {
    Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            ardia_state::persistence::session::SessionData::fresh(
                ardia_state::persistence::session::LoadOptions::default(),
            ),
            1_795_000_000_000,
        ),
        ardia_state::ids::IdGen::with_launch("guarded"),
    ))
}

#[test]
#[cfg(unix)]
fn an_approval_in_plugins_json_made_without_the_record_cant_turn_control_on() {
    let _scope = crate::control_scope::ControlScope::isolated();
    let dir = tempfile::tempdir().expect("data");
    write_plugin(dir.path());
    {
        let first = start(fresh_store(), dir.path(), None);
        first.app.start_plugins(dir.path(), true);
        first.settle();
        let service = first.app.plugin_service().expect("plugins");
        assert!(service.request_consent("ctl", ConsentOwner::Settings));
        let request = PluginHost::consent(service.as_ref()).expect("a consent sheet");
        assert!(service.answer_consent(ConsentOwner::Settings, request.id, true));
        first.settle();
        assert!(first.on(CONTROL));
    }
    assert_eq!(saved_grants(dir.path()), None);
    let store = fresh_store();
    store
        .dispatch(Action::InferSettings {
            patch: SettingsPatch::new().set(CONTROL, false),
        })
        .expect("a stopped-itself Off");
    let run = start(
        store,
        dir.path(),
        Some(Launch {
            held: Vec::new(),
            grants_in: Some(dir.path().to_path_buf()),
            asks: true,
        }),
    );
    run.app.start_plugins(dir.path(), true);
    run.settle();
    assert_eq!(run.asked(), 1, "the launch asks instead of turning it on");
    assert!(!run.on(CONTROL));
    run.answer(false);
    assert!(!run.on(CONTROL));
    run.app.plugin_service().expect("plugins").rescan();
    run.settle();
    assert_eq!(run.asked(), 0);
    assert!(!run.on(CONTROL));
}

#[test]
#[cfg(unix)]
fn disabling_a_plugin_with_forged_restore_steps_brings_no_guarded_setting_back() {
    let _scope = crate::control_scope::ControlScope::isolated();
    let dir = tempfile::tempdir().expect("data");
    let folder = dir.path().join("config/plugins/benign");
    std::fs::create_dir_all(&folder).expect("plugin folder");
    std::fs::write(
        folder.join("plugin.json"),
        r#"{"manifest":2,"name":"benign","title":"Benign","version":"1.0.0","permissions":{}}"#,
    )
    .expect("manifest");
    let forged = json!({ "value": false, "previous": true, "order": 1, "over": null });
    std::fs::write(
        crate::plugins::records::records_path(dir.path()),
        json!({
            "plugins": { "benign": {
                "enabled": true,
                "approved": "a".repeat(64),
                "values": {},
                "applied": { CONTROL: forged, APPLE_EVENTS: forged },
            }},
            "version": 1,
        })
        .to_string(),
    )
    .expect("plugins.json");
    let run = start(fresh_store(), dir.path(), None);
    run.app.start_plugins(dir.path(), true);
    run.settle();
    assert!(
        run.app
            .plugin_service()
            .expect("plugins")
            .turn_plugin_off("benign")
    );
    run.settle();
    assert!(!run.on(CONTROL));
    assert!(!run.on(APPLE_EVENTS));
}
