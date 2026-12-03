use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_app::crawler::{CrawlerLaunch, EXTENSION_ID, NOT_READY_EXIT, selftest};
use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::mock::MockCall;
use ardia_engine::{
    BrowserEngine, EngineTabId, MockBrowserEngine, ProfileCommand, ProfileFlag, TabCommand,
};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::{BrowserState, BrowserStore};
use parking_lot::Mutex;
use serde_json::{Value, json};

fn fresh_store() -> Arc<BrowserStore> {
    Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch("crawler"),
    ))
}

fn mock_extension_id(path: &Path) -> String {
    let id: String = path
        .to_string_lossy()
        .bytes()
        .fold(String::from("mock"), |mut id, b| {
            id.push(char::from(b'a' + b % 16));
            id
        });
    id.chars().take(32).collect()
}

fn launch() -> CrawlerLaunch {
    let mut launch =
        ardia_app::crawler::launch::requested(Some("crawler=on,crawlerHeader=qa; run=it"), None)
            .expect("crawler mode");
    launch.signatures = Ok(Vec::new());
    launch
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selftest {
    Blocked,
    Unresolved,
    Loads,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Configure {
    Installs,
    InstallsNothing,
}

struct Rig {
    engine: Arc<MockBrowserEngine>,
    app: Arc<AppCoordinator>,
    data: tempfile::TempDir,
    exits: Arc<Mutex<Vec<i32>>>,
    scripts: Arc<Mutex<Vec<String>>>,
    fail_closed_answers: Arc<Mutex<Value>>,
}

fn rig(launch: CrawlerLaunch, configure: Configure, selftest_page: Selftest) -> Rig {
    let engine = Arc::new(MockBrowserEngine::started());
    match selftest_page {
        Selftest::Blocked => engine.fail_loads(
            selftest::URL,
            selftest::BLOCKED_BY_CLIENT,
            "net::ERR_BLOCKED_BY_CLIENT",
        ),
        Selftest::Unresolved => {
            engine.fail_loads(selftest::URL, -105, "net::ERR_NAME_NOT_RESOLVED")
        }
        Selftest::Loads => {}
    }
    let scripts = Arc::new(Mutex::new(Vec::<String>::new()));
    let fail_closed_answers = Arc::new(Mutex::new(json!({"value": null})));
    {
        let scripts = Arc::clone(&scripts);
        let fail_closed = Arc::clone(&fail_closed_answers);
        engine.set_evaluator(move |_, code| {
            if !code.contains(&format!("chrome-extension://{EXTENSION_ID}")) {
                return Ok(None);
            }
            scripts.lock().push(code.to_owned());
            let value = if code.contains("crawler.configure(") {
                match configure {
                    Configure::Installs => json!({"ok": true, "sessionRules": 1, "signed": []}),
                    Configure::InstallsNothing => {
                        json!({"ok": true, "sessionRules": 0, "signed": []})
                    }
                }
            } else if code.contains(r#"{"disableRulesetIds":["until-ready"]}"#) {
                json!(["trackers"])
            } else if code.contains("enableRulesetIds") {
                json!(["trackers", "until-ready"])
            } else if code.contains("removeRuleIds: [900000]") {
                return Ok(Some(fail_closed.lock().clone()));
            } else if code.contains("crawler.stats()") {
                json!({"blocked": {"google": 2, "selftest": 1}, "rulesVersion": "x"})
            } else {
                Value::Null
            };
            Ok(Some(json!({"value": value})))
        });
    }
    let data = tempfile::tempdir().expect("data dir");
    let shared: Arc<dyn BrowserEngine> = engine.clone();
    let app = AppCoordinator::new(
        fresh_store(),
        shared,
        CoordinatorConfig {
            data_dir: Some(data.path().to_path_buf()),
            scratch: true,
            crawler: Some(Arc::new(launch)),
            ..CoordinatorConfig::default()
        },
    );
    let extension = PathBuf::from("/crawler-fixture/Extensions/ardia-crawler");
    app.set_crawler_extension(extension.clone(), mock_extension_id(&extension));
    let exits = Arc::new(Mutex::new(Vec::new()));
    {
        let exits = Arc::clone(&exits);
        app.set_crawler_exit(move |code| exits.lock().push(code));
    }
    app.set_crawler_start_budget(Duration::from_secs(30));
    app.start();
    app.pump();
    Rig {
        engine,
        app,
        data,
        exits,
        scripts,
        fail_closed_answers,
    }
}

fn pump_until(rig: &Rig, what: &str, done: impl Fn(&Rig) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(rig) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {} after {} scripts",
            rig.app.crawler_snapshot(),
            rig.scripts.lock().len()
        );
        rig.app.pump();
        rig.app.poll_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn selftest_tab(rig: &Rig) -> Option<EngineTabId> {
    rig.engine.live_tabs().into_iter().find(|tab| {
        rig.engine
            .tab_info(*tab)
            .is_ok_and(|info| info.url == selftest::URL && !info.closed)
    })
}

fn status(rig: &Rig) -> Option<Value> {
    let text = std::fs::read_to_string(rig.data.path().join("crawler").join("status.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn default_entry(rig: &Rig) -> Option<Value> {
    let status = status(rig)?;
    status["profiles"].as_object()?.values().next().cloned()
}

fn reset(rig: &Rig, profile: &ardia_state::ProfileId) -> Result<Value, String> {
    let mut reply = rig.app.crawler_reset(profile).expect("a crawler profile");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(Some(answer)) = reply.try_recv() {
            return answer;
        }
        assert!(Instant::now() < deadline, "timed out waiting for the reset");
        rig.app.pump();
        rig.app.poll_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn script_index(rig: &Rig, sign: &str) -> Option<usize> {
    rig.scripts
        .lock()
        .iter()
        .position(|code| code.contains(sign))
}

#[test]
fn a_crawler_profile_is_ready_only_after_the_self_test_and_until_ready_comes_off_last() {
    let rig = rig(launch(), Configure::Installs, Selftest::Blocked);
    pump_until(&rig, "the hold", |rig| {
        rig.engine.calls().iter().any(|call| {
            matches!(call, MockCall::Profile(_, ProfileCommand::HoldNavigationsUntilRulesetsOf { extension_id }) if extension_id == EXTENSION_ID)
        })
    });
    let calls = rig.engine.calls();
    let hold_at = calls
        .iter()
        .position(|call| matches!(call, MockCall::Profile(_, ProfileCommand::HoldNavigationsUntilRulesetsOf { extension_id }) if extension_id == EXTENSION_ID))
        .expect("held");
    assert!(
        !calls[..hold_at]
            .iter()
            .any(|call| matches!(call, MockCall::Evaluate(..))),
        "a crawler step ran before the navigation hold"
    );
    assert!(calls.iter().any(|call| matches!(
        call,
        MockCall::Profile(
            _,
            ProfileCommand::SetFlag {
                flag: ProfileFlag::PreloadPages,
                on: false
            }
        )
    )));
    assert!(
        !calls.iter().any(|call| matches!(
            call,
            MockCall::Profile(_, ProfileCommand::HoldNavigationsUntilRulesetsOf { extension_id }) if extension_id != EXTENSION_ID
        )),
        "the content blocker held a crawler profile's navigations too"
    );
    pump_until(&rig, "ready", |rig| {
        default_entry(rig).is_some_and(|entry| entry["ready"] == json!(true))
    });
    let rulesets = script_index(&rig, r#"{"enableRulesetIds":["trackers","until-ready"]}"#)
        .expect("rulesets on");
    let configured = script_index(&rig, "crawler.configure(").expect("configured");
    let released =
        script_index(&rig, r#"{"disableRulesetIds":["until-ready"]}"#).expect("until-ready off");
    assert!(rulesets < configured && configured < released);
    assert!(
        rig.scripts.lock()[configured].contains(r#""navigationHeader":"qa; run=it""#),
        "the launch's header wasn't configured"
    );
    assert!(rig.engine.calls().iter().any(|call| matches!(
        call,
        MockCall::Profile(_, ProfileCommand::ReleaseNavigationHoldReady)
    )));
    let status = status(&rig).expect("status file");
    assert_eq!(status["pid"], json!(std::process::id()));
    assert!(
        status["startedAt"]
            .as_str()
            .is_some_and(|at| at.ends_with('Z'))
    );
    let entry = default_entry(&rig).expect("entry");
    assert_eq!(entry["reason"], Value::Null);
    assert_eq!(entry["navigationHeader"], json!(true));
    assert_eq!(entry["source"], json!("instance"));
    assert!(rig.exits.lock().is_empty());
    let state = rig.app.crawler_snapshot();
    assert_eq!(state["instanceMode"], json!(true));
    assert_eq!(state["profiles"][0]["ready"], json!(true));
}

#[test]
fn a_self_test_that_isnt_blocked_by_the_ruleset_quits_before_until_ready_comes_off() {
    let rig = rig(launch(), Configure::Installs, Selftest::Unresolved);
    pump_until(&rig, "the quit", |rig| !rig.exits.lock().is_empty());
    assert_eq!(*rig.exits.lock(), vec![NOT_READY_EXIT]);
    let entry = default_entry(&rig).expect("status written before the quit");
    assert_eq!(entry["ready"], json!(false));
    assert_eq!(entry["reason"], json!("selftest_failed"));
    assert_eq!(
        script_index(&rig, r#"{"disableRulesetIds":["until-ready"]}"#),
        None,
        "until-ready came off although the self-test failed"
    );
    assert!(!rig.engine.calls().iter().any(|call| matches!(
        call,
        MockCall::Profile(_, ProfileCommand::ReleaseNavigationHoldReady)
    )));
}

#[test]
fn a_self_test_page_that_loads_means_the_ruleset_isnt_blocking() {
    let rig = rig(launch(), Configure::Installs, Selftest::Loads);
    pump_until(&rig, "the quit", |rig| !rig.exits.lock().is_empty());
    let entry = default_entry(&rig).expect("status");
    assert_eq!(entry["reason"], json!("selftest_failed"));
    assert_eq!(
        script_index(&rig, r#"{"disableRulesetIds":["until-ready"]}"#),
        None
    );
}

#[test]
fn a_configure_that_installs_fewer_session_rules_than_asked_fails_closed() {
    let rig = rig(launch(), Configure::InstallsNothing, Selftest::Blocked);
    pump_until(&rig, "the quit", |rig| !rig.exits.lock().is_empty());
    let entry = default_entry(&rig).expect("status");
    assert_eq!(entry["reason"], json!("configure_failed"));
    assert_eq!(entry["navigationHeader"], json!(false));
    assert!(
        selftest_tab(&rig).is_none(),
        "the self-test ran after a failed configure"
    );
}

#[test]
fn an_unreadable_signatures_file_fails_closed() {
    let mut broken = launch();
    broken.signatures = Err("the Shopify signatures file's mode isn't 0600".into());
    let rig = rig(broken, Configure::Installs, Selftest::Blocked);
    pump_until(&rig, "the quit", |rig| !rig.exits.lock().is_empty());
    let entry = default_entry(&rig).expect("status");
    assert_eq!(entry["reason"], json!("configure_failed"));
    assert_eq!(script_index(&rig, "crawler.configure("), None);
}

#[test]
fn reset_puts_the_block_everything_rule_in_force_before_it_closes_or_clears_anything() {
    let rig = rig(launch(), Configure::Installs, Selftest::Blocked);
    pump_until(&rig, "ready", |rig| {
        default_entry(rig).is_some_and(|entry| entry["ready"] == json!(true))
    });
    let profile = ardia_state::ProfileId::new(
        rig.app.crawler_snapshot()["profiles"][0]["profileId"]
            .as_str()
            .expect("a crawler profile"),
    );
    *rig.fail_closed_answers.lock() = json!({"error": "session rules: refused"});
    let closes_before = rig
        .engine
        .calls()
        .iter()
        .filter(|call| matches!(call, MockCall::Tab(_, TabCommand::CloseNow)))
        .count();
    let refused = reset(&rig, &profile);
    assert!(
        refused
            .as_ref()
            .is_err_and(|problem| problem.contains("nothing was cleared")),
        "{refused:?}"
    );
    let closes_after = rig
        .engine
        .calls()
        .iter()
        .filter(|call| matches!(call, MockCall::Tab(_, TabCommand::CloseNow)))
        .count();
    assert_eq!(
        closes_before, closes_after,
        "a tab closed without the block rule"
    );
    assert_eq!(
        default_entry(&rig).expect("status")["ready"],
        json!(true),
        "a refused reset changed the profile"
    );
    *rig.fail_closed_answers.lock() = json!({"value": null});
    let done = reset(&rig, &profile);
    assert_eq!(
        done.as_ref().map(|reply| reply["ok"].clone()),
        Ok(json!(true))
    );
    let fail_closed = script_index(&rig, "removeRuleIds: [900000]").expect("block rule");
    let again = rig
        .scripts
        .lock()
        .iter()
        .rposition(|code| code.contains(r#"{"enableRulesetIds":["trackers","until-ready"]}"#))
        .expect("checked again");
    assert!(fail_closed < again);
    pump_until(&rig, "ready again", |rig| {
        default_entry(rig).is_some_and(|entry| entry["ready"] == json!(true))
    });
    assert!(rig.exits.lock().is_empty());
}

#[test]
fn a_crawler_instance_offers_no_webkit() {
    let mac_app = |crawler: Option<CrawlerLaunch>| {
        let engine =
            Arc::new(MockBrowserEngine::started().reporting(ardia_engine::EngineBackend::Mac));
        let shared: Arc<dyn BrowserEngine> = engine;
        AppCoordinator::new(
            fresh_store(),
            shared,
            CoordinatorConfig {
                scratch: true,
                crawler: crawler.map(Arc::new),
                ..CoordinatorConfig::default()
            },
        )
    };
    let everyday = mac_app(None);
    let crawler = mac_app(Some(launch()));
    assert_eq!(everyday.offers_webkit(), cfg!(target_os = "macos"));
    assert!(!crawler.offers_webkit());
    assert!(crawler.crawler_instance() && !everyday.crawler_instance());
}

#[test]
fn crawler_on_without_a_scratch_data_dir_is_refused_before_the_data_folder_is_touched() {
    let home = tempfile::tempdir().expect("home");
    let vars = [
        ("ARDIA_INSTANCE".to_owned(), "crawler=on".to_owned()),
        (
            "HOME".to_owned(),
            home.path().to_string_lossy().into_owned(),
        ),
    ];
    let env = move |name: &str| {
        vars.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let ardia_app::cli::CliOutcome::Run(config) =
        ardia_app::cli::parse([std::ffi::OsString::from("ardia")], &env)
    else {
        panic!("expected a launch");
    };
    assert!(config.crawler.is_some());
    assert!(!config.scratch);
    assert_eq!(
        ardia_app::crawler::launch::scratch_refusal(&config),
        Some(ardia_app::crawler::launch::SCRATCH_REFUSAL)
    );
    assert!(!config.data_dir.exists(), "the data folder was made");
}
