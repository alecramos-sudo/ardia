use std::collections::HashSet;
use std::io::Read as _;
use std::path::Path;
use std::sync::LazyLock;

use serde_json::Value;

pub const MAX_SIGNATURES: usize = 64;
pub const MAX_HEADER_VALUE: usize = 4096;
pub const MAX_FILE_BYTES: u64 = 1 << 20;
pub const EXPIRY_MARGIN_SECONDS: i64 = 60;
pub const ENTRY_KEYS: [&str; 3] = ["domain", "signatureInput", "signature"];

#[derive(Clone, PartialEq, Eq)]
pub struct Signature {
    pub domain: String,
    pub signature_input: String,
    pub signature: String,
}

impl std::fmt::Debug for Signature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Signature")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

static HOST: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]{0,62}$")
        .expect("the host pattern compiles")
});

static QUOTED: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r#""(?:[^"\\]|\\.)*""#).expect("the quoted-string pattern compiles")
});

static EXPIRES: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r";\s*expires=([^;,\s]*)").expect("the expires pattern compiles")
});

pub fn host(value: &str) -> Option<String> {
    let host = value.to_ascii_lowercase();
    (!host.is_empty() && host.len() <= 253 && HOST.is_match(&host)).then_some(host)
}

pub fn header_value_problem(value: &str, what: &str) -> Option<String> {
    let printable = !value.is_empty()
        && value.len() <= MAX_HEADER_VALUE
        && value.bytes().all(|b| (0x20..=0x7e).contains(&b));
    if printable && value.trim() == value {
        return None;
    }
    Some(format!(
        "{what} isn't a valid header value (printable ASCII, no CR or LF, no surrounding spaces, 1 to {MAX_HEADER_VALUE} characters)"
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnreadableExpiry;

pub fn expiry(signature_input: &str) -> Result<Option<i64>, UnreadableExpiry> {
    let outside = QUOTED.replace_all(signature_input, "\"\"");
    let mut earliest: Option<i64> = None;
    for found in EXPIRES.captures_iter(&outside) {
        let seconds = found.get(1).map_or("", |m| m.as_str());
        if seconds.is_empty() || seconds.len() > 12 || !seconds.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(UnreadableExpiry);
        }
        let at: i64 = seconds.parse().map_err(|_| UnreadableExpiry)?;
        earliest = Some(earliest.map_or(at, |known| known.min(at)));
    }
    Ok(earliest)
}

pub fn withheld_because(
    signature: &Signature,
    now_seconds: i64,
    net_log_on: bool,
    net_log_page_open: bool,
) -> Option<&'static str> {
    match expiry(&signature.signature_input) {
        Err(UnreadableExpiry) => return Some("its expiry can't be read"),
        Ok(Some(expires)) if expires - now_seconds <= EXPIRY_MARGIN_SECONDS => {
            return Some("expired");
        }
        Ok(_) => {}
    }
    if net_log_on {
        return Some("NetLog is on");
    }
    if net_log_page_open {
        return Some("NetLog may be recording");
    }
    None
}

pub fn parse_entries(parsed: &Value) -> Result<Vec<Signature>, String> {
    let Some(list) = parsed.as_array() else {
        return Err("the Shopify signatures file isn't a JSON list".into());
    };
    if list.len() > MAX_SIGNATURES {
        return Err(format!(
            "the Shopify signatures file has more than {MAX_SIGNATURES} entries"
        ));
    }
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(list.len());
    for (index, entry) in list.iter().enumerate() {
        let shape = || {
            format!(
                "the Shopify signatures file's entry {index} isn't {{domain, signatureInput, signature}}"
            )
        };
        let Some(object) = entry.as_object() else {
            return Err(shape());
        };
        if object.len() != ENTRY_KEYS.len()
            || !object.keys().all(|k| ENTRY_KEYS.contains(&k.as_str()))
        {
            return Err(shape());
        }
        let text = |key: &str| object.get(key).and_then(Value::as_str);
        let (Some(domain), Some(input), Some(signature)) = (
            text("domain").and_then(host),
            text("signatureInput"),
            text("signature"),
        ) else {
            return Err(shape());
        };
        if header_value_problem(input, "signatureInput").is_some()
            || header_value_problem(signature, "signature").is_some()
        {
            return Err(shape());
        }
        if !seen.insert(domain.clone()) {
            return Err(format!("the Shopify signatures file lists {domain} twice"));
        }
        entries.push(Signature {
            domain,
            signature_input: input.to_owned(),
            signature: signature.to_owned(),
        });
    }
    Ok(entries)
}

#[cfg(unix)]
pub fn read_file(path: &Path) -> Result<Vec<Signature>, String> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| {
            "the Shopify signatures file can't be opened (missing, or a symbolic link)".to_owned()
        })?;
    let meta = file
        .metadata()
        .map_err(|_| "the Shopify signatures file can't be read".to_owned())?;
    if !meta.is_file() {
        return Err("the Shopify signatures file isn't a regular file".into());
    }
    if meta.uid() != unsafe { libc::getuid() } {
        return Err("the Shopify signatures file isn't owned by this user".into());
    }
    if meta.mode() & 0o777 != 0o600 {
        return Err("the Shopify signatures file's mode isn't 0600".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("the Shopify signatures file is too large".into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.by_ref()
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "the Shopify signatures file can't be read".to_owned())?;
    if bytes.len() as u64 != meta.len() {
        return Err("the Shopify signatures file changed while it was read".into());
    }
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "the Shopify signatures file isn't JSON".to_owned())?;
    parse_entries(&parsed)
}

#[cfg(not(unix))]
pub fn read_file(_: &Path) -> Result<Vec<Signature>, String> {
    Err("Shopify signatures need a Mac or Linux scratch instance".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(domain: &str, input: &str) -> Value {
        json!({"domain": domain, "signatureInput": input, "signature": "sig1=:SECRET=:"})
    }

    #[test]
    fn hosts_are_bare_lowercase_names() {
        assert_eq!(
            host("Shop.Example.com").as_deref(),
            Some("shop.example.com")
        );
        for bad in [
            "shop.example.com/path",
            "shop.example.com:443",
            "localhost",
            "-a.example.com",
            "a..example.com",
            "https://shop.example.com",
            "shop.example.com.",
            "",
        ] {
            assert_eq!(host(bad), None, "{bad}");
        }
    }

    #[test]
    fn header_values_are_printable_ascii_without_line_breaks() {
        assert!(header_value_problem("qa; run=abc", "h").is_none());
        for bad in ["", " qa", "qa ", "qa\r\nX-Evil: 1", "qa\tx", "caf\u{e9}"] {
            assert!(header_value_problem(bad, "h").is_some(), "{bad:?}");
        }
        assert!(header_value_problem(&"x".repeat(MAX_HEADER_VALUE + 1), "h").is_some());
    }

    #[test]
    fn the_expiry_is_the_earliest_outside_quoted_strings() {
        assert_eq!(
            expiry("sig1=();expires=1795000000"),
            Ok(Some(1_795_000_000))
        );
        assert_eq!(
            expiry("sig1=();expires=1795000000;x, sig2=();expires=1700000000"),
            Ok(Some(1_700_000_000))
        );
        assert_eq!(expiry("sig1=();keyid=\"x;expires=1\""), Ok(None));
        assert_eq!(expiry("sig1=();expires=soon"), Err(UnreadableExpiry));
        assert_eq!(expiry("sig1=();expires="), Err(UnreadableExpiry));
        assert_eq!(
            expiry("sig1=();expires=1234567890123"),
            Err(UnreadableExpiry)
        );
    }

    #[test]
    fn a_signature_is_withheld_when_expired_unreadable_or_a_net_log_could_record_it() {
        let live = Signature {
            domain: "shop.example.com".into(),
            signature_input: "sig1=();expires=2000".into(),
            signature: "s".into(),
        };
        assert_eq!(withheld_because(&live, 1000, false, false), None);
        assert_eq!(withheld_because(&live, 1940, false, false), Some("expired"));
        assert_eq!(
            withheld_because(&live, 1000, true, false),
            Some("NetLog is on")
        );
        assert_eq!(
            withheld_because(&live, 1000, false, true),
            Some("NetLog may be recording")
        );
        let unreadable = Signature {
            signature_input: "sig1=();expires=x".into(),
            ..live
        };
        assert_eq!(
            withheld_because(&unreadable, 0, false, false),
            Some("its expiry can't be read")
        );
    }

    #[test]
    fn entries_must_have_exactly_the_three_keys_and_valid_values() {
        let good = json!([entry("a.example.com", "sig1=();expires=1")]);
        assert_eq!(parse_entries(&good).expect("parses").len(), 1);
        for bad in [
            json!({}),
            json!([{"domain": "a.example.com", "signatureInput": "x"}]),
            json!([{"domain": "a.example.com", "signatureInput": "x", "signature": "y", "extra": 1}]),
            json!([entry("a.example.com/x", "x")]),
            json!([{"domain": "a.example.com", "signatureInput": "x\r\n", "signature": "y"}]),
            json!([entry("a.example.com", "x"), entry("A.example.com", "y")]),
        ] {
            let problem = parse_entries(&bad).expect_err("refused");
            assert!(!problem.contains("SECRET"), "{problem}");
        }
        let many: Vec<Value> = (0..=MAX_SIGNATURES)
            .map(|n| entry(&format!("s{n}.example.com"), "x"))
            .collect();
        assert!(parse_entries(&Value::Array(many)).is_err());
    }

    #[test]
    fn a_signature_never_prints_its_secret_values() {
        let signature = Signature {
            domain: "shop.example.com".into(),
            signature_input: "INPUT-SECRET".into(),
            signature: "SIG-SECRET".into(),
        };
        let shown = format!("{signature:?}");
        assert!(shown.contains("shop.example.com"));
        assert!(!shown.contains("SECRET"));
    }

    #[cfg(unix)]
    #[test]
    fn the_signatures_file_must_be_a_private_regular_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("scratch");
        let file = dir.path().join("signatures.json");
        std::fs::write(
            &file,
            serde_json::to_vec(&json!([entry("shop.example.com", "sig1=();expires=1")]))
                .expect("json"),
        )
        .expect("write");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(
            read_file(&file).expect_err("refused"),
            "the Shopify signatures file's mode isn't 0600"
        );
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        assert_eq!(read_file(&file).expect("reads").len(), 1);
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        assert!(
            read_file(&link)
                .expect_err("refused")
                .contains("symbolic link")
        );
        assert!(read_file(dir.path()).is_err());
        assert!(read_file(&dir.path().join("missing.json")).is_err());
    }
}
