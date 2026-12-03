pub mod bridge;
pub mod launch;
mod lifecycle;
pub mod queue;
pub mod selftest;
pub mod signatures;
pub mod staging;
pub mod status;
pub mod storage;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ardia_engine::{EngineProfileId, EngineTabId, EngineWindowId};
use ardia_state::ProfileId;
use futures::channel::oneshot;
use serde_json::{Value, json};

pub use launch::{CrawlerLaunch, NOT_READY_EXIT};

pub const EXTENSION_ID: &str = "jphbnffonbejilmcbfhnpjfmblejpcgc";
pub const EXTENSION_FOLDER: &str = "ardia-crawler";
pub const INSTANCE_REFUSAL: &str =
    "every profile is a crawler profile in this instance (ARDIA_INSTANCE crawler=on)";
pub const EVERYDAY_REFUSAL: &str = "crawler profiles in the everyday browser aren't in this build; start a scratch instance with ARDIA_INSTANCE crawler=on";
pub const SOURCE_INSTANCE: &str = "instance";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    SelftestFailed,
    ConfigureFailed,
    Timeout,
    Other,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::SelftestFailed => "selftest_failed",
            Reason::ConfigureFailed => "configure_failed",
            Reason::Timeout => "timeout",
            Reason::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShopifyStatus {
    pub domain: String,
    pub expires: Option<i64>,
    pub sent: bool,
    pub detail: Option<String>,
}

impl ShopifyStatus {
    pub fn entry(&self) -> Value {
        json!({
            "domain": self.domain,
            "expires": self.expires.map(status::iso),
            "sent": self.sent,
            "detail": self.detail,
        })
    }

    pub fn withheld(&self, detail: &str) -> Self {
        Self {
            sent: false,
            detail: Some(self.detail.clone().unwrap_or_else(|| detail.to_owned())),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProfileState {
    pub engine: EngineProfileId,
    pub name: String,
    pub engine_folder: String,
    pub ready: bool,
    pub reason: Option<Reason>,
    pub detail: Option<String>,
    pub ready_since: Option<i64>,
    pub navigation_header: bool,
    pub shopify: Vec<ShopifyStatus>,
    pub blocked: BTreeMap<String, u64>,
    pub extension_loaded: bool,
    pub held: bool,
    pub block_all: bool,
    pub containing: bool,
    pub expiry_timer: u64,
}

impl ProfileState {
    pub fn new(engine: EngineProfileId, name: String, engine_folder: String) -> Self {
        Self {
            engine,
            name,
            engine_folder,
            ready: false,
            reason: None,
            detail: Some("starting".into()),
            ready_since: None,
            navigation_header: false,
            shopify: Vec::new(),
            blocked: BTreeMap::new(),
            extension_loaded: false,
            held: false,
            block_all: false,
            containing: false,
            expiry_timer: 0,
        }
    }

    pub fn not_ready(&mut self, reason: Option<Reason>, detail: &str, withheld: &str) {
        self.ready = false;
        self.reason = reason;
        self.detail = Some(detail.to_owned());
        self.ready_since = None;
        self.navigation_header = false;
        self.shopify = self.shopify.iter().map(|s| s.withheld(withheld)).collect();
    }

    pub fn status_entry(&self) -> Value {
        json!({
            "name": self.name,
            "source": SOURCE_INSTANCE,
            "ready": self.ready,
            "reason": if self.ready { None } else { self.reason.map(Reason::as_str) },
            "readySince": if self.ready { self.ready_since.map(status::iso) } else { None },
            "navigationHeader": self.navigation_header,
            "shopify": self.shopify.iter().map(ShopifyStatus::entry).collect::<Vec<_>>(),
            "blocked": self.blocked,
        })
    }

    pub fn state_entry(&self, profile: &ProfileId) -> Value {
        let mut entry = self.status_entry();
        if let Some(object) = entry.as_object_mut() {
            object.insert("profileId".into(), json!(profile.as_str()));
            object.insert("engineProfile".into(), json!(self.engine_folder));
            object.insert(
                "detail".into(),
                json!(if self.ready {
                    None
                } else {
                    self.detail.clone()
                }),
            );
        }
        entry
    }
}

type Exit = Arc<dyn Fn(i32) + Send + Sync>;

#[derive(Default)]
pub struct CrawlerBook {
    pub(crate) profiles: BTreeMap<ProfileId, ProfileState>,
    pub(crate) queues: queue::Queues,
    pub(crate) pages: HashMap<ProfileId, (EngineWindowId, EngineTabId)>,
    pub(crate) selftests: HashMap<EngineTabId, (ProfileId, oneshot::Sender<selftest::Outcome>)>,
    pub(crate) fail_next_bridge: bool,
    pub(crate) retry_next_bridge: bool,
    pub(crate) clock_offset: i64,
    pub(crate) polling: bool,
    pub(crate) last_written: Option<Vec<u8>>,
    pub(crate) extension: Option<Option<(PathBuf, String)>>,
    pub(crate) rules_version: Option<String>,
    pub(crate) exit: Option<Exit>,
    pub(crate) start_budget: Option<Duration>,
    pub(crate) terminated: Option<String>,
}

impl CrawlerBook {
    pub fn profile(&self, profile: &ProfileId) -> Option<&ProfileState> {
        self.profiles.get(profile)
    }
}

pub fn bundled_extension_in(resources: &Path) -> Option<PathBuf> {
    let path = resources.join("Extensions").join(EXTENSION_FOLDER);
    path.join("manifest.json").is_file().then_some(path)
}

pub fn bundled_extension() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    bundled_extension_in(&contents.join("Resources"))
}

pub fn rules_version_of(extension: Option<&Path>) -> String {
    extension
        .and_then(|path| std::fs::read_to_string(path.join("rules/vendors.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|table| {
            table
                .get("rulesVersion")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

pub fn is_net_log_page(url: &str) -> bool {
    let mut rest = url.trim();
    loop {
        let lower = rest.get(..12).map(str::to_ascii_lowercase);
        if lower.as_deref() == Some("view-source:") {
            rest = rest[12..].trim();
        } else {
            break;
        }
    }
    let Some((scheme, after)) = rest.split_once(':') else {
        return false;
    };
    if !matches!(
        scheme.to_ascii_lowercase().as_str(),
        "chrome" | "chrome-untrusted" | "ardia" | "about"
    ) {
        return false;
    }
    let after = after.trim_start_matches(['/', '\\']);
    let end = after
        .find(['/', '?', '#', '\\', ':'])
        .unwrap_or(after.len());
    let host = &after[..end];
    let decoded = percent_decoded(host).to_ascii_lowercase();
    let name = decoded.trim_end_matches('.');
    name == "net-export" || name == "net-internals"
}

fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(hex) = text.get(at + 1..at + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            at += 3;
            continue;
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn net_log_pages_are_found_under_every_spelling() {
        for url in [
            "chrome://net-export/",
            "chrome://net-internals/#events",
            "CHROME://NET-EXPORT",
            "chrome-untrusted://net-export/",
            "ardia://net-internals",
            "about:net-internals",
            "view-source:chrome://net-export/",
            "view-source: view-source:chrome://net-export/",
            "chrome:\\\\net-export",
            "chrome://net%2Dexport/",
            "chrome://net-export./",
            "chrome://net-internals?x=1",
        ] {
            assert!(is_net_log_page(url), "{url}");
        }
        for url in [
            "https://net-export.example.com/",
            "chrome://settings/",
            "chrome://net-exports/",
            "about:blank",
            "",
        ] {
            assert!(!is_net_log_page(url), "{url}");
        }
    }

    #[test]
    fn the_status_entry_says_why_only_while_not_ready() {
        let mut state = ProfileState::new(
            EngineProfileId::from_raw(1).expect("id"),
            "Personal".into(),
            "Default".into(),
        );
        state.shopify = vec![ShopifyStatus {
            domain: "shop.example.com".into(),
            expires: Some(1_795_000_000),
            sent: true,
            detail: None,
        }];
        state.not_ready(Some(Reason::Timeout), "late", "crawler mode isn't ready");
        let entry = state.status_entry();
        assert_eq!(entry["ready"], json!(false));
        assert_eq!(entry["reason"], json!("timeout"));
        assert_eq!(entry["readySince"], Value::Null);
        assert_eq!(entry["shopify"][0]["sent"], json!(false));
        assert_eq!(
            entry["shopify"][0]["detail"],
            json!("crawler mode isn't ready")
        );
        assert_eq!(
            entry["shopify"][0]["expires"],
            json!("2026-11-18T11:06:40Z")
        );
        state.ready = true;
        state.reason = None;
        state.ready_since = Some(0);
        let ready = state.state_entry(&ProfileId::from("default"));
        assert_eq!(ready["reason"], Value::Null);
        assert_eq!(ready["detail"], Value::Null);
        assert_eq!(ready["readySince"], json!("1970-01-01T00:00:00Z"));
        assert_eq!(ready["profileId"], json!("default"));
        assert_eq!(ready["engineProfile"], json!("Default"));
    }

    #[test]
    fn the_bundled_extension_is_found_under_resources() {
        let root = tempfile::tempdir().expect("scratch");
        let ext = root.path().join("Extensions").join(EXTENSION_FOLDER);
        std::fs::create_dir_all(ext.join("rules")).expect("dirs");
        assert_eq!(bundled_extension_in(root.path()), None);
        std::fs::write(ext.join("manifest.json"), "{}").expect("manifest");
        std::fs::write(
            ext.join("rules/vendors.json"),
            r#"{"rulesVersion": "2026-12-02.1"}"#,
        )
        .expect("vendors");
        assert_eq!(bundled_extension_in(root.path()), Some(ext.clone()));
        assert_eq!(rules_version_of(Some(&ext)), "2026-12-02.1");
        assert_eq!(rules_version_of(None), "");
    }
}
