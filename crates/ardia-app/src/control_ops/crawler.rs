use ardia_state::{BrowserState, ProfileId};
use serde_json::{Value, json};

use super::kit::{bad, failed, later, now, refused};
use super::table::{Done, Run, SocketMethod};
use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;

const TEST_ACTIONS: [&str; 6] = [
    "failNextBridge",
    "retryNextBridge",
    "fail",
    "reconfigure",
    "clock",
    "logRules",
];

fn profile_param() -> Value {
    json!({
        "type": "string",
        "description": "A profile's id from profiles.list, or its name",
    })
}

fn find_profile(state: &BrowserState, wanted: &str) -> Result<(ProfileId, String), ControlError> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Err(bad("Name a profile by its id or name."));
    }
    let usable: Vec<(ProfileId, String)> = state
        .profile_order
        .iter()
        .filter(|id| !id.is_incognito())
        .filter_map(|id| state.profiles.get(id).map(|p| (id.clone(), p.name.clone())))
        .collect();
    if let Some(found) = usable.iter().find(|(id, _)| id.as_str() == wanted) {
        return Ok(found.clone());
    }
    let named: Vec<&(ProfileId, String)> = usable
        .iter()
        .filter(|(_, name)| name.eq_ignore_ascii_case(wanted))
        .collect();
    match named.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(ControlError::new(
            "no_window",
            format!("There's no profile {wanted}."),
        )),
        many => Err(bad(format!(
            "{} profiles are named {wanted}: {}. Name one by its id.",
            many.len(),
            many.iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn state(c: &AppCoordinator, _: u64, _: &Value) -> Result<Value, ControlError> {
    Ok(c.crawler_snapshot())
}

fn profile(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let wanted = p.get("profile").and_then(Value::as_str).unwrap_or_default();
    let (id, name) = find_profile(&now(c), wanted)?;
    let entry = c.crawler(|book| {
        book.profile(&id)
            .map(|state| (state.ready, state.reason, state.engine_folder.clone()))
    });
    let Some((ready, reason, folder)) = entry else {
        return Err(refused(format!(
            "{name} isn't a crawler profile: only a scratch instance started with ARDIA_INSTANCE crawler=on has crawler profiles, once they've loaded."
        )));
    };
    Ok(json!({
        "id": id.as_str(),
        "name": name,
        "engineProfile": folder,
        "ready": ready,
        "reason": if ready { None } else { reason.map(crate::crawler::Reason::as_str) },
    }))
}

fn reset(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let wanted = p.get("profile").and_then(Value::as_str).unwrap_or_default();
    let (id, name) = match find_profile(&now(c), wanted) {
        Ok(found) => found,
        Err(problem) => return done(Err(problem)),
    };
    let work = match c.crawler_reset(&id) {
        Ok(work) => work,
        Err(problem) => return done(Err(refused(format!("{name} wasn't reset: {problem}")))),
    };
    later(c, done, async move {
        work.await
            .unwrap_or_else(|_| Err("the reset stopped".into()))
            .map_err(|problem| failed(format!("{name} wasn't reset: {problem}")))
    });
}

fn set_profile(c: &AppCoordinator, _: u64, _: &Value) -> Result<Value, ControlError> {
    Err(refused(if c.crawler_instance() {
        crate::crawler::INSTANCE_REFUSAL
    } else {
        crate::crawler::EVERYDAY_REFUSAL
    }))
}

fn test(c: &AppCoordinator, _: u64, p: &Value) -> Result<Value, ControlError> {
    let action = p.get("action").and_then(Value::as_str).unwrap_or_default();
    let seconds = p.get("seconds").and_then(Value::as_i64);
    c.crawler_test(action, seconds).map_err(refused)
}

pub const METHODS: &[SocketMethod] = &[
    SocketMethod {
        name: "crawler.state",
        mutates: false,
        description: "Crawler mode: whether this instance runs it, its rules version, and each crawler profile's readiness, header, Shopify signatures (domains and expiry only) and blocked counts",
        params: || json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false}),
        result: "{instanceMode, rulesVersion, profiles: [{profileId, name, engineProfile, source, ready, reason, detail, readySince, navigationHeader, shopify, blocked}]}",
        run: Run::Now(state),
        wait: None,
    },
    SocketMethod {
        name: "crawler.profile",
        mutates: false,
        description: "A crawler profile found by its id or name, and whether it's ready",
        params: || json!({"type": "object", "properties": {"profile": profile_param()}, "required": ["profile"], "additionalProperties": false}),
        result: "{id, name, engineProfile, ready, reason}",
        run: Run::Now(profile),
        wait: None,
    },
    SocketMethod {
        name: "crawler.reset",
        mutates: true,
        description: "Clears a crawler profile between runs: blocks everything, closes its pages, clears its site data, then checks crawler mode again",
        params: || json!({"type": "object", "properties": {"profile": profile_param()}, "required": ["profile"], "additionalProperties": false}),
        result: "{ok, profile, name, engineProfile}",
        run: Run::Later(reset),
        wait: Some(std::time::Duration::from_secs(60)),
    },
    SocketMethod {
        name: "crawler.setProfile",
        mutates: true,
        description: "Turns crawler mode on or off for a profile of the everyday browser; refused in a crawler instance, where every profile is one",
        params: || {
            json!({"type": "object", "properties": {
                "profileId": {"type": "string", "description": "A profile id from profiles.list"},
                "enabled": {"type": "boolean"},
                "name": {"type": "string"},
            }, "required": ["profileId", "enabled"], "additionalProperties": false})
        },
        result: "never answers: refused",
        run: Run::Now(set_profile),
        wait: None,
    },
    SocketMethod {
        name: "crawler.test",
        mutates: true,
        description: "Test seams of a crawler test instance: fail or delay the next bridge call, fail every profile, reconfigure, move the clock forward, log the session rules",
        params: || {
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": TEST_ACTIONS},
                "seconds": {"type": "integer", "minimum": 0, "maximum": 315_360_000},
            }, "required": ["action"], "additionalProperties": false})
        },
        result: "{ok, action}",
        run: Run::Now(test),
        wait: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_schema_refuses_unknown_fields() {
        for method in METHODS {
            assert!(
                method.checked(&json!({"nope": 1})).is_err(),
                "{} took an unknown field",
                method.name
            );
        }
        let reset = METHODS
            .iter()
            .find(|m| m.name == "crawler.reset")
            .expect("reset");
        assert!(reset.checked(&json!({})).is_err());
        assert!(reset.checked(&json!({"profile": 3})).is_err());
        assert!(reset.checked(&json!({"profile": "Personal"})).is_ok());
        let test = METHODS
            .iter()
            .find(|m| m.name == "crawler.test")
            .expect("test");
        assert!(test.checked(&json!({"action": "rm -rf"})).is_err());
        assert!(
            test.checked(&json!({"action": "clock", "seconds": -1}))
                .is_err()
        );
        assert!(
            test.checked(&json!({"action": "clock", "seconds": 90}))
                .is_ok()
        );
    }
}
