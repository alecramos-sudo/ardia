use super::Reason;

pub const HOST: &str = "ardia-crawler-selftest.invalid";
pub const URL: &str = "https://ardia-crawler-selftest.invalid/";
pub const BLOCKED_BY_CLIENT: i32 = -20;
pub const ABORTED: i32 = -3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed(Reason, String),
}

pub fn on_load_failed(code: i32, description: &str) -> Option<Outcome> {
    match code {
        ABORTED => None,
        BLOCKED_BY_CLIENT => Some(Outcome::Passed),
        _ => Some(Outcome::Failed(
            Reason::SelftestFailed,
            format!(
                "the self-test page failed with {code} ({description}), not ERR_BLOCKED_BY_CLIENT"
            ),
        )),
    }
}

pub fn on_commit(url: &str, http_status: i32) -> Option<Outcome> {
    if url.is_empty() || url == "about:blank" || url.starts_with("chrome-error:") {
        return None;
    }
    (http_status > 0).then(|| {
        Outcome::Failed(
            Reason::SelftestFailed,
            "the self-test page loaded: the ruleset isn't blocking".into(),
        )
    })
}

pub fn on_closed() -> Outcome {
    Outcome::Failed(Reason::Other, "the self-test tab closed".into())
}

pub fn on_renderer_gone(status: &str) -> Outcome {
    Outcome::Failed(
        Reason::Other,
        format!("the self-test renderer went: {status}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_err_blocked_by_client_passes() {
        assert_eq!(
            on_load_failed(BLOCKED_BY_CLIENT, "x"),
            Some(Outcome::Passed)
        );
        assert_eq!(on_load_failed(ABORTED, "x"), None);
        assert!(matches!(
            on_load_failed(-105, "ERR_NAME_NOT_RESOLVED"),
            Some(Outcome::Failed(Reason::SelftestFailed, detail)) if detail.contains("-105")
        ));
    }

    #[test]
    fn a_committed_page_with_a_status_means_nothing_blocked_it() {
        assert!(matches!(
            on_commit(URL, 200),
            Some(Outcome::Failed(Reason::SelftestFailed, _))
        ));
        assert_eq!(on_commit("chrome-error://chromewebdata/", 0), None);
        assert_eq!(on_commit(URL, 0), None);
        assert_eq!(on_commit("about:blank", 200), None);
    }
}
