use std::path::{Path, PathBuf};

use super::signatures::{self, Signature};
use crate::cli::LaunchConfig;

pub const INSTANCE_KEY: &str = "crawler";
pub const HEADER_KEY: &str = "crawlerHeader";
pub const SIGNATURES_KEY: &str = "crawlerShopifySignatures";
pub const RULES_FAIL_TEST_KEY: &str = "crawlerRulesFail";
pub const NOT_READY_EXIT: i32 = 78;
pub const SCRATCH_REFUSAL: &str =
    "crawler mode can't start: it needs ARDIA_DATA_DIR set to a scratch data dir";

#[derive(Clone, PartialEq, Eq)]
pub struct CrawlerLaunch {
    pub header: Option<String>,
    pub signatures_path: Option<PathBuf>,
    pub rules_fail_asked: bool,
    pub rules_fail: bool,
    pub net_log: bool,
    pub signatures: Result<Vec<Signature>, String>,
    pub run_id: String,
    pub extension: Option<PathBuf>,
}

impl std::fmt::Debug for CrawlerLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CrawlerLaunch")
            .field("header", &self.header.is_some())
            .field("signatures_path", &self.signatures_path)
            .field("rules_fail", &self.rules_fail)
            .field("net_log", &self.net_log)
            .field(
                "signatures",
                &self
                    .signatures
                    .as_ref()
                    .map(|list| list.iter().map(|s| s.domain.as_str()).collect::<Vec<_>>()),
            )
            .finish_non_exhaustive()
    }
}

impl CrawlerLaunch {
    pub fn navigation_header(&self) -> String {
        self.header
            .clone()
            .unwrap_or_else(|| format!("qa; run={}", self.run_id))
    }

    pub fn shopify_domains(&self) -> Vec<String> {
        self.signatures
            .as_ref()
            .map(|list| list.iter().map(|s| s.domain.clone()).collect())
            .unwrap_or_default()
    }
}

pub fn requested(instance: Option<&str>, test: Option<&str>) -> Option<CrawlerLaunch> {
    if !ardia_engine::launch::instance_flag(instance, INSTANCE_KEY) {
        return None;
    }
    let value =
        |key: &str| instance.and_then(|text| crate::plugins::official::instance_value(text, key));
    let rules_fail_asked = test
        .and_then(|text| crate::control_peer::test_value(text, RULES_FAIL_TEST_KEY))
        .is_some_and(|value| crate::control_peer::truthy(&value));
    let run_id = uuid::Uuid::new_v4().simple().to_string()[..12].to_owned();
    Some(CrawlerLaunch {
        header: value(HEADER_KEY),
        signatures_path: value(SIGNATURES_KEY).map(|path| expand_home(&path)),
        rules_fail_asked,
        rules_fail: false,
        net_log: false,
        signatures: Ok(Vec::new()),
        run_id,
        extension: None,
    })
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => PathBuf::from(path),
    }
}

pub fn scratch_refusal(config: &LaunchConfig) -> Option<&'static str> {
    (config.crawler.is_some() && !config.scratch).then_some(SCRATCH_REFUSAL)
}

pub fn names_net_log(word: &str) -> bool {
    let name = word
        .split('=')
        .next()
        .unwrap_or_default()
        .trim_start_matches('-')
        .to_ascii_lowercase();
    name.starts_with("net-log") || name.starts_with("log-net-log")
}

pub fn net_log_on(switches: &[String], instance: Option<&str>) -> bool {
    let instance_switches = instance
        .and_then(|text| crate::plugins::official::instance_value(text, "chromiumSwitches"))
        .unwrap_or_default();
    switches
        .iter()
        .map(String::as_str)
        .chain(instance_switches.split_whitespace())
        .any(names_net_log)
}

pub fn prepare(
    config: &mut LaunchConfig,
    test_hooks: bool,
    instance: Option<&str>,
    home: Option<&Path>,
) -> Result<(), String> {
    let net_log = net_log_on(&config.switches, instance);
    let chromium = config.chromium_data_dir();
    let data_dir = config.data_dir.clone();
    let Some(launch) = config.crawler.as_mut() else {
        return Ok(());
    };
    if !config.scratch {
        return Err(SCRATCH_REFUSAL.into());
    }
    launch.rules_fail = launch.rules_fail_asked && test_hooks;
    launch.net_log = net_log;
    launch.signatures = match &launch.signatures_path {
        None => Ok(Vec::new()),
        Some(path) => signatures::read_file(path),
    };
    if let Err(problem) = &launch.signatures {
        log::error!("[crawler] {problem}");
    }
    super::storage::wipe_before_launch(&chromium, home)
        .map_err(|problem| format!("crawler mode can't start: {problem}"))?;
    launch.extension = match super::bundled_extension() {
        Some(bundled) => Some(
            super::staging::stage(&bundled, &data_dir)
                .map_err(|problem| format!("crawler mode can't start: {problem}"))?,
        ),
        None => None,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crawler_on_reads_its_keys_and_keeps_commas_in_the_header() {
        let launch = requested(
            Some("downloadsDir=/tmp/d,crawler=on,crawlerHeader=qa; run=a, b,crawlerShopifySignatures=~/sig.json"),
            Some("crawlerRulesFail"),
        )
        .expect("crawler mode");
        assert_eq!(launch.header.as_deref(), Some("qa; run=a, b"));
        assert!(
            launch
                .signatures_path
                .as_deref()
                .is_some_and(|p| p.ends_with("sig.json"))
        );
        assert!(launch.rules_fail_asked);
        assert!(!launch.rules_fail);
        assert_eq!(launch.run_id.len(), 12);
        assert!(launch.navigation_header().starts_with("qa; run=a"));
        assert!(requested(Some("crawler=off"), None).is_none());
        assert!(requested(Some("allowAudio"), None).is_none());
        assert!(requested(None, None).is_none());
        let plain = requested(Some("crawler"), None).expect("bare key");
        assert_eq!(
            plain.navigation_header(),
            format!("qa; run={}", plain.run_id)
        );
    }

    #[test]
    fn a_net_log_switch_is_seen_in_any_spelling() {
        for word in [
            "--log-net-log=/tmp/n.json",
            "log-net-log",
            "--net-log-capture-mode=Everything",
            "-NET-LOG-MAX-SIZE=1",
        ] {
            assert!(names_net_log(word), "{word}");
        }
        assert!(!names_net_log("--enable-logging"));
        assert!(net_log_on(
            &[],
            Some("crawler=on,chromiumSwitches=--foo --log-net-log=/tmp/x")
        ));
        assert!(net_log_on(&["--net-log-capture-mode=x".into()], None));
        assert!(!net_log_on(
            &["--foo".into()],
            Some("chromiumSwitches=--bar")
        ));
    }
}
