use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use ardia_engine::{EngineEvent, ServiceEvent};
use ardia_state::actions::Action;
use ardia_state::settings::SettingsPatch;
use serde_json::{Value, json};

use super::{
    Broken, Invariant, Lab, LabOptions, Scenario, Step, assert_holds, expect_only, explore, release,
};

const DEADLINE: &str = "The control server didn't start.";
const LISTEN: &str = "Couldn't listen on 127.0.0.1.";
const OLDER_OFF: &str = "engine: an older generation's off";
const OWN_ON: &str = "engine: the restore's generation on";

const STARTING: u8 = 0;
const ON: u8 = 1;
const REFUSED: u8 = 2;

pub(super) struct RestoreRun {
    reply: u8,
    restore_reply: u64,
    last_person: Rc<Cell<Option<bool>>>,
    reply_before_person: Rc<Cell<Option<bool>>>,
    own_on_clean: Rc<Cell<bool>>,
}

fn emit(lab: &Lab, state: &str, generation: u64, reason: Option<&str>) {
    let mut payload = json!({ "state": state, "connections": 0, "generation": generation });
    if let Some(reason) = reason {
        payload["reason"] = json!(reason);
    }
    lab.engine.emit(EngineEvent::Service(ServiceEvent {
        topic: "cliControl".to_owned(),
        profile: None,
        off_the_record: false,
        payload,
    }));
}

fn reply_seen(lab: &Lab, run_reply: u64) -> bool {
    !lab.held_replies().iter().any(|held| held.id == run_reply)
}

fn restore_start(reply: u8) -> (Lab, RestoreRun) {
    let lab = Lab::new(LabOptions {
        telemetry: true,
        ..LabOptions::default()
    });
    let generation = Arc::new(AtomicU64::new(1));
    let mode = Arc::new(AtomicU8::new(STARTING));
    let (counter, answer) = (generation.clone(), mode.clone());
    lab.engine.set_service_handler("ac_cli_control", move |_, args| {
        if args.get("on").and_then(Value::as_bool) != Some(true) {
            return Ok(
                json!({ "state": "off", "connections": 0, "generation": counter.load(Ordering::SeqCst) }),
            );
        }
        let next = counter.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(match answer.load(Ordering::SeqCst) {
            ON => json!({ "state": "on", "connections": 0, "generation": next }),
            REFUSED => {
                json!({ "state": "off", "connections": 0, "generation": next, "reason": LISTEN })
            }
            _ => json!({ "state": "starting", "connections": 0, "generation": next }),
        })
    });
    let _ = lab.app.dispatch_action(Action::UpdateSettings {
        patch: SettingsPatch::new().set("cliControl", true),
        from_sync: false,
    });
    lab.settle();
    let stale_generation = generation.load(Ordering::SeqCst);
    emit(&lab, "on", stale_generation, None);
    lab.settle();
    emit(&lab, "off", stale_generation, Some(DEADLINE));
    lab.settle();
    assert!(
        lab.app.control_stopped_itself(),
        "the lab starts from a self-stop"
    );
    mode.store(reply, Ordering::SeqCst);
    lab.engine.gate().hold_services(&["ac_cli_control"]);
    lab.app
        .restore_control_at_launch(ardia_telemetry::consent_now());
    lab.settle();
    let held = lab.held_replies();
    assert_eq!(held.len(), 1, "the restore's own request is held");
    let run = RestoreRun {
        reply,
        restore_reply: held[0].id,
        last_person: Rc::new(Cell::new(None)),
        reply_before_person: Rc::new(Cell::new(None)),
        own_on_clean: Rc::new(Cell::new(false)),
    };
    let restore_generation = generation.load(Ordering::SeqCst);
    lab.add_worker(OLDER_OFF, move |lab| {
        emit(lab, "off", stale_generation, None);
    });
    let (person, clean, restore_reply) = (
        run.last_person.clone(),
        run.own_on_clean.clone(),
        run.restore_reply,
    );
    lab.add_worker(OWN_ON, move |lab| {
        clean.set(reply_seen(lab, restore_reply) && person.get().is_none());
        emit(lab, "on", restore_generation, None);
    });
    (lab, run)
}

fn restored() -> u64 {
    ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
        .get("cli_control_restored")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn person(lab: &Lab, run: &RestoreRun, on: bool) {
    if lab.state().settings.cli_control == on {
        return;
    }
    if run.reply_before_person.get().is_none() {
        run.reply_before_person
            .set(Some(reply_seen(lab, run.restore_reply)));
    }
    run.last_person.set(Some(on));
    if on {
        let _ = lab.app.dispatch_action(Action::UpdateSettings {
            patch: SettingsPatch::new().set("cliControl", true),
            from_sync: false,
        });
    } else {
        lab.app.stop_program_control_now();
    }
}

fn expected_restores(run: &RestoreRun) -> u64 {
    let replied_first = run.reply_before_person.get().unwrap_or(true);
    u64::from(match run.reply {
        ON => replied_first,
        REFUSED => false,
        _ => run.own_on_clean.get(),
    })
}

fn restore_check(lab: &Lab, run: &RestoreRun, at_end: bool) -> Vec<Broken> {
    if !at_end {
        return Vec::new();
    }
    let mut broken = Vec::new();
    if run.last_person.get() == Some(false) && lab.state().settings.cli_control {
        broken.push(Broken::new(
            Invariant::UserSettingKept,
            "control came back on after the person turned it off",
        ));
    }
    let restored = restored();
    let expected = expected_restores(run);
    if restored != expected {
        broken.push(Broken::new(
            Invariant::RestoreCountedOnlyWhenBack,
            format!(
                "cli_control_restored was {restored}, the restore's own outcome says {expected}"
            ),
        ));
    }
    broken
}

fn control_restore_with(
    start: fn() -> (Lab, RestoreRun),
    name: &'static str,
) -> Scenario<RestoreRun> {
    Scenario {
        name,
        start,
        injections: vec![
            ("the person turns control off", |lab, run| {
                person(lab, run, false)
            }),
            ("the person turns control on", |lab, run| {
                person(lab, run, true)
            }),
        ],
        max_injections: 2,
        cancels: false,
        check: restore_check,
    }
}

fn control_restore() -> Scenario<RestoreRun> {
    control_restore_with(
        || restore_start(STARTING),
        "program_control.rs restore answered starting",
    )
}

fn assert_every_restore_ordering_holds(scenario: Scenario<RestoreRun>) {
    let report = explore(&scenario);
    assert!(
        report.runs > 20,
        "{} explored only {} orderings",
        scenario.name,
        report.runs
    );
    expect_only(&report, &[]);
}

#[test]
fn class6_control_restore_orderings_when_the_restore_answers_starting() {
    assert_every_restore_ordering_holds(control_restore());
}

#[test]
fn class6_control_restore_orderings_when_the_restore_answers_on() {
    assert_every_restore_ordering_holds(control_restore_with(
        || restore_start(ON),
        "program_control.rs restore answered on",
    ));
}

#[test]
fn class6_control_restore_orderings_when_the_restore_is_refused() {
    assert_every_restore_ordering_holds(control_restore_with(
        || restore_start(REFUSED),
        "program_control.rs restore refused",
    ));
}

#[test]
fn class6_an_older_off_before_the_restores_reply_doesnt_end_it() {
    assert_holds(
        &control_restore(),
        &[
            release(OLDER_OFF),
            release("#1 ac_cli_control"),
            release(OWN_ON),
        ],
        Invariant::RestoreCountedOnlyWhenBack,
    );
}

#[test]
fn class6_a_restore_the_person_cancels_isnt_counted() {
    assert_holds(
        &control_restore(),
        &[
            release("#1 ac_cli_control"),
            Step::Inject("the person turns control off"),
            Step::Inject("the person turns control on"),
            release(OWN_ON),
        ],
        Invariant::RestoreCountedOnlyWhenBack,
    );
}
