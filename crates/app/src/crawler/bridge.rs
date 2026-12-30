use serde_json::{Value, json};

use super::EXTENSION_ID;

pub const BRIDGE_FILE: &str = "bridge.html";
pub const TRACKERS_RULESET: &str = "trackers";
pub const UNTIL_READY_RULESET: &str = "until-ready";
pub const FAIL_CLOSED_RULE_ID: u64 = 900_000;
pub const ALL_RESOURCE_TYPES: [&str; 15] = [
    "main_frame",
    "sub_frame",
    "stylesheet",
    "script",
    "image",
    "font",
    "object",
    "xmlhttprequest",
    "ping",
    "csp_report",
    "media",
    "websocket",
    "webtransport",
    "webbundle",
    "other",
];

const PRELUDE: &str = r#"const origin = %ORIGIN%;
const until = Date.now() + %LEFT%;
const bridge = () => new Promise((resolve, reject) => {
  const look = () => {
    if (location.origin !== origin) return reject(new Error(`not the extension page: ${location.href}`));
    if (globalThis.ardiaCrawler) return resolve(globalThis.ardiaCrawler);
    if (Date.now() > until) return reject(new Error('the crawler bridge never started'));
    setTimeout(look, 20);
  };
  look();
});
const dnr = chrome.declarativeNetRequest;
bridge().then((crawler) => (%EXPRESSION%))
.then((v) => post('result', JSON.stringify({value: v === undefined ? null : v})),
(e) => post('result', JSON.stringify({error: String(e && e.message || e)})))"#;

pub fn origin() -> String {
    format!("chrome-extension://{EXTENSION_ID}")
}

pub fn page_url() -> String {
    format!("{}/{BRIDGE_FILE}", origin())
}

fn js(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

pub fn script(left_ms: u64, expression: &str) -> String {
    PRELUDE
        .replace("%ORIGIN%", &js(&json!(origin())))
        .replace("%LEFT%", &left_ms.min(5_000).to_string())
        .replace("%EXPRESSION%", expression)
}

pub fn fail_closed_expression() -> String {
    let rule = json!({
        "id": FAIL_CLOSED_RULE_ID,
        "priority": 1,
        "action": {"type": "block"},
        "condition": {"resourceTypes": ALL_RESOURCE_TYPES},
    });
    format!(
        "dnr.updateSessionRules({{removeRuleIds: [{FAIL_CLOSED_RULE_ID}], addRules: [{}]}}).then(() => null)",
        js(&rule)
    )
}

pub fn rulesets_expression(rules_fail: bool) -> String {
    let update = if rules_fail {
        json!({"disableRulesetIds": [TRACKERS_RULESET], "enableRulesetIds": [UNTIL_READY_RULESET]})
    } else {
        json!({"enableRulesetIds": [TRACKERS_RULESET, UNTIL_READY_RULESET]})
    };
    format!(
        "dnr.updateEnabledRulesets({}).then(() => dnr.getEnabledRulesets())",
        js(&update)
    )
}

pub fn release_until_ready_expression() -> String {
    format!(
        "dnr.updateEnabledRulesets({}).then(() => dnr.getEnabledRulesets())",
        js(&json!({"disableRulesetIds": [UNTIL_READY_RULESET]}))
    )
}

pub fn remove_signature_rules_expression() -> &'static str {
    "dnr.getSessionRules().then((rules) => rules.filter((r) => ((r.action && r.action.requestHeaders) || []).some((h) => /^signature/i.test(h.header))).map((r) => r.id)).then((ids) => dnr.updateSessionRules({removeRuleIds: ids})).then(() => null)"
}

pub fn configure_expression(config: &Value) -> String {
    format!(
        "crawler.configure({}).then((reply) => dnr.getSessionRules().then((rules) => ({{ok: reply.ok, sessionRules: reply.sessionRules, signed: [...new Set(rules.filter((r) => ((r.action && r.action.requestHeaders) || []).some((h) => h.header === 'Signature')).flatMap((r) => (r.condition && r.condition.requestDomains) || []))]}})))",
        js(config)
    )
}

pub const STATS_EXPRESSION: &str = "crawler.stats()";

pub const LOG_RULES_EXPRESSION: &str = "dnr.getSessionRules().then((rules) => rules.map((r) => [r.id, (((r.action || {}).requestHeaders || []).find((h) => h.header === 'X-Ardia-Crawler') || {}).value || null]))";

pub fn enabled_rulesets(reply: &Value) -> Vec<String> {
    reply
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn released_until_ready(reply: &Value) -> Result<(), String> {
    let enabled = enabled_rulesets(reply);
    if enabled.iter().any(|id| id == UNTIL_READY_RULESET) {
        return Err("the until-ready ruleset is still on".into());
    }
    if !enabled.iter().any(|id| id == TRACKERS_RULESET) {
        return Err("the trackers ruleset isn't on".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configured {
    pub session_rules: i64,
    pub signed: Vec<String>,
}

pub fn configured(reply: &Value) -> Result<Configured, String> {
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err("configure didn't answer ok".into());
    }
    let session_rules = reply
        .get("sessionRules")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let mut signed: Vec<String> = reply
        .get("signed")
        .and_then(Value::as_array)
        .map(|domains| {
            domains
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    signed.sort();
    signed.dedup();
    Ok(Configured {
        session_rules,
        signed,
    })
}

pub fn blocked_counts(stats: &Value) -> Option<std::collections::BTreeMap<String, u64>> {
    let blocked = stats.get("blocked")?.as_object()?;
    Some(
        blocked
            .iter()
            .filter(|(vendor, _)| vendor.as_str() != "selftest")
            .filter_map(|(vendor, count)| Some((vendor.clone(), count.as_u64()?)))
            .collect(),
    )
}

pub const RETRIABLE: [&str; 6] = [
    "no answer",
    "not the extension page",
    "renderer ",
    "closed",
    "never started",
    "context invalidated",
];

pub fn retriable(error: &str) -> bool {
    RETRIABLE.iter().any(|sign| error.contains(sign))
}

pub fn redact(message: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(message.to_owned(), |text, secret| {
            text.replace(secret, "[redacted]")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_script_posts_its_result_as_text() {
        for expression in [
            fail_closed_expression(),
            rulesets_expression(false),
            release_until_ready_expression(),
            configure_expression(&json!({"navigationHeader": null, "shopify": []})),
            STATS_EXPRESSION.to_owned(),
        ] {
            let body = script(5_000, &expression);
            assert!(crate::page_script::posts_its_result(&body), "{expression}");
            assert!(
                crate::page_script::posts_only_strings(&body),
                "{expression}"
            );
            assert!(body.contains(&format!("\"chrome-extension://{EXTENSION_ID}\"")));
        }
    }

    #[test]
    fn the_fail_closed_rule_blocks_every_resource_type() {
        let expression = fail_closed_expression();
        for kind in ALL_RESOURCE_TYPES {
            assert!(expression.contains(&format!("\"{kind}\"")), "{kind}");
        }
        assert!(expression.contains("removeRuleIds: [900000]"));
        assert!(expression.contains("\"type\":\"block\""));
    }

    #[test]
    fn the_rulesets_step_keeps_until_ready_on_and_the_failure_test_turns_trackers_off() {
        let normal = rulesets_expression(false);
        assert!(normal.contains(r#"{"enableRulesetIds":["trackers","until-ready"]}"#));
        let failing = rulesets_expression(true);
        assert!(failing.contains(r#""disableRulesetIds":["trackers"]"#));
        assert!(failing.contains(r#""enableRulesetIds":["until-ready"]"#));
    }

    #[test]
    fn until_ready_counts_as_released_only_with_trackers_left_on() {
        assert!(released_until_ready(&json!(["trackers"])).is_ok());
        assert!(released_until_ready(&json!(["trackers", "until-ready"])).is_err());
        assert!(released_until_ready(&json!([])).is_err());
        assert!(released_until_ready(&json!(null)).is_err());
    }

    #[test]
    fn configure_replies_are_read_strictly() {
        assert_eq!(
            configured(
                &json!({"ok": true, "sessionRules": 2, "signed": ["b.example.com", "a.example.com", "a.example.com", 3]})
            ),
            Ok(Configured {
                session_rules: 2,
                signed: vec!["a.example.com".into(), "b.example.com".into()],
            })
        );
        assert!(configured(&json!({"ok": false})).is_err());
        assert!(configured(&json!(null)).is_err());
        assert_eq!(
            configured(&json!({"ok": true})).map(|c| c.session_rules),
            Ok(-1)
        );
    }

    #[test]
    fn blocked_counts_drop_the_self_test_and_non_numbers() {
        let counts = blocked_counts(
            &json!({"blocked": {"google": 3, "selftest": 1, "meta": "x"}, "rulesVersion": "1"}),
        )
        .expect("counts");
        assert_eq!(
            counts.into_iter().collect::<Vec<_>>(),
            vec![("google".to_owned(), 3)]
        );
        assert_eq!(blocked_counts(&json!({})), None);
    }

    #[test]
    fn retriable_errors_are_the_page_going_away_not_rule_failures() {
        assert!(retriable("not the extension page: about:blank"));
        assert!(retriable("no answer"));
        assert!(!retriable("session rules: expected 2, found 1"));
    }

    #[test]
    fn secrets_are_redacted_from_messages() {
        assert_eq!(
            redact("bad SECRET and SECRET", &["SECRET", ""]),
            "bad [redacted] and [redacted]"
        );
    }
}
