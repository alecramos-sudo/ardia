use std::sync::Arc;

use ardia_ui::host::UpdateChannel;
use parking_lot::Mutex;

#[derive(Clone, Default)]
pub(super) struct SharedChannel(Arc<Mutex<Option<UpdateChannel>>>);

impl SharedChannel {
    pub(super) fn set(&self, channel: UpdateChannel) {
        *self.0.lock() = Some(channel);
    }

    pub(super) fn get(&self) -> Option<UpdateChannel> {
        *self.0.lock()
    }
}

pub(crate) fn channel_for_reports() -> impl Fn() -> Option<&'static str> + Send + 'static {
    let channel = super::CHANNEL.with(Clone::clone);
    move || channel.get().map(channel_name)
}

pub(super) fn saved_channel() -> UpdateChannel {
    chosen_channel(
        super::platform::default_string(super::CHANNEL_DEFAULTS_KEY).as_deref(),
        super::platform::build_channel,
    )
}

pub fn display_version(version: &str) -> String {
    let Some(at) = version.rfind("-nightly.") else {
        return version.to_owned();
    };
    let number = &version[at + "-nightly.".len()..];
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return version.to_owned();
    }
    format!("{} Nightly {number}", &version[..at])
}

pub fn channel_of_version(version: &str) -> UpdateChannel {
    match version.rsplit_once("-nightly.") {
        Some((_, number)) if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) => {
            UpdateChannel::Nightly
        }
        _ => UpdateChannel::Stable,
    }
}

pub fn chosen_channel(saved: Option<&str>, build: impl FnOnce() -> UpdateChannel) -> UpdateChannel {
    saved.and_then(channel_named).unwrap_or_else(build)
}

pub fn remember_build_channel(
    build: UpdateChannel,
    saved: impl Fn(&str) -> Option<String>,
    save: impl Fn(&str, &str),
) {
    if saved(super::CHANNEL_DEFAULTS_KEY).is_none() {
        save(super::CHANNEL_DEFAULTS_KEY, channel_name(build));
    }
}

pub fn channel_named(name: &str) -> Option<UpdateChannel> {
    match name {
        "stable" => Some(UpdateChannel::Stable),
        "nightly" => Some(UpdateChannel::Nightly),
        _ => None,
    }
}

pub fn channel_name(channel: UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Nightly => "nightly",
    }
}

pub fn feed_configured(feed: &str, key: &str) -> bool {
    is_safe_feed(feed) && !key.trim().is_empty()
}

pub fn is_safe_feed(feed: &str) -> bool {
    url::Url::parse(feed.trim()).is_ok_and(|feed| match feed.scheme() {
        "https" => feed.host().is_some(),
        "http" => feed.host().is_some_and(|host| match host {
            url::Host::Domain(name) => name == "localhost",
            url::Host::Ipv4(address) => address.is_loopback(),
            url::Host::Ipv6(address) => address.is_loopback(),
        }),
        _ => false,
    })
}

pub fn accepted_test_feed(feed: &str, test_copy: bool) -> Option<String> {
    let feed = feed.trim();
    (test_copy && is_safe_feed(feed)).then(|| feed.to_owned())
}

pub fn is_test_copy(scratch: bool, debug: bool, bundle_id: Option<&str>) -> bool {
    scratch || debug || bundle_id.is_some_and(|id| id != crate::cli::RELEASE_BUNDLE_ID)
}

static TEST_COPY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn note_test_copy(scratch: bool) {
    let bundle_id = crate::cli::main_bundle_id();
    let is_test = is_test_copy(scratch, cfg!(debug_assertions), bundle_id.as_deref());
    TEST_COPY.store(is_test, std::sync::atomic::Ordering::Release);
}

pub(super) fn runs_as_test_copy() -> bool {
    TEST_COPY.load(std::sync::atomic::Ordering::Acquire)
}

pub const FEED_ENV: &str = "ARDIA_UPDATE_FEED";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedOverride {
    Unset,
    Accepted(String),
    Refused,
}

pub fn feed_override_for(raw: Option<&str>, distribution: bool) -> FeedOverride {
    let Some(raw) = raw.map(str::trim).filter(|raw| !raw.is_empty()) else {
        return FeedOverride::Unset;
    };
    if feed_override_accepted(raw, distribution) {
        FeedOverride::Accepted(raw.to_owned())
    } else {
        FeedOverride::Refused
    }
}

fn feed_override_accepted(raw: &str, distribution: bool) -> bool {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if rest.is_empty()
        || rest.starts_with(['/', '\\'])
        || raw
            .chars()
            .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let named_host = url.host_str().is_some_and(|host| !host.is_empty());
    let no_credentials = url.username().is_empty() && url.password().is_none();
    if !named_host || !no_credentials {
        return false;
    }
    match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => !distribution && loopback_host(&url),
        _ => false,
    }
}

fn loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

fn distribution_signed() -> bool {
    static SIGNED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SIGNED.get_or_init(crate::control_peer::signed_for_distribution)
}

pub(super) fn feed_override_state() -> FeedOverride {
    let state = match feed_override_for(
        std::env::var(FEED_ENV).ok().as_deref(),
        distribution_signed(),
    ) {
        FeedOverride::Accepted(feed) => match accepted_test_feed(&feed, runs_as_test_copy()) {
            Some(feed) => FeedOverride::Accepted(feed),
            None => FeedOverride::Unset,
        },
        other => other,
    };
    if state == FeedOverride::Refused {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| {
            log::warn!(
                "[updater] {FEED_ENV} isn't an https feed with a host and no credentials (plain http only on loopback, in a build not signed for distribution), so updates are off"
            )
        });
    }
    state
}

pub fn allowed_channels(channel: UpdateChannel) -> &'static [&'static str] {
    match channel {
        UpdateChannel::Nightly => &["nightly"],
        UpdateChannel::Stable => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_and_this_computer_can_serve_a_feed() {
        for (feed, safe) in [
            ("https://ardia.dev/appcast.xml", true),
            (" https://ardia.dev/appcast.xml ", true),
            ("http://127.0.0.1:4390/appcast.xml", true),
            ("http://localhost/appcast.xml", true),
            ("http://[::1]:4390/", true),
            ("http://ardia.dev/appcast.xml", false),
            ("http://127.0.0.1@ardia.dev/appcast.xml", false),
            ("http://localhost.ardia.dev/appcast.xml", false),
            ("http://192.168.0.2/appcast.xml", false),
            ("file:///appcast.xml", false),
            ("ardia.dev/appcast.xml", false),
            ("", false),
        ] {
            assert_eq!(is_safe_feed(feed), safe, "{feed:?}");
        }
    }

    #[test]
    fn an_accepted_test_feed_is_handed_on_without_the_spaces_around_it() {
        let feed = "http://127.0.0.1:4390/";
        for given in [feed, " http://127.0.0.1:4390/", "http://127.0.0.1:4390/ \n"] {
            assert_eq!(accepted_test_feed(given, true).as_deref(), Some(feed));
            assert_eq!(accepted_test_feed(given, false), None);
        }
        assert_eq!(accepted_test_feed(" http://ardia.dev/ ", true), None);
        assert_eq!(accepted_test_feed(" ", true), None);
    }

    #[test]
    fn an_installed_release_is_never_a_test_copy() {
        let release = Some(crate::cli::RELEASE_BUNDLE_ID);
        let carry_over = Some("com.ardia.browser.carryover");
        for (scratch, debug, bundle_id, test_copy) in [
            (false, false, release, false),
            (false, false, None, false),
            (true, false, release, true),
            (true, false, None, true),
            (false, true, release, true),
            (false, false, carry_over, true),
        ] {
            assert_eq!(
                is_test_copy(scratch, debug, bundle_id),
                test_copy,
                "{scratch} {debug} {bundle_id:?}"
            );
        }
    }

    #[test]
    fn reports_wait_for_the_saved_channel_and_follow_switches_across_threads() {
        let report = channel_for_reports();
        assert_eq!(report(), None);
        super::super::CHANNEL.with(|current| {
            current.set(chosen_channel(Some("nightly"), || UpdateChannel::Stable));
            std::thread::scope(|scope| {
                assert_eq!(scope.spawn(&report).join().unwrap(), Some("nightly"));
                current.set(UpdateChannel::Stable);
                assert_eq!(scope.spawn(&report).join().unwrap(), Some("stable"));
            });
        });
    }

    #[test]
    fn an_https_feed_override_is_taken_in_every_build() {
        for distribution in [true, false] {
            for feed in [
                "https://ardia.dev/appcast.xml",
                "https://ardia.mini/fork/appcast.xml",
                " HTTPS://ardia.dev/appcast.xml ",
                "https://127.0.0.1:8443/appcast.xml",
            ] {
                assert_eq!(
                    feed_override_for(Some(feed), distribution),
                    FeedOverride::Accepted(feed.trim().to_owned()),
                    "{feed} distribution={distribution}"
                );
            }
        }
    }

    #[test]
    fn plain_http_is_taken_only_on_loopback_outside_a_distribution_build() {
        for feed in [
            "http://127.0.0.1:8000/appcast.xml",
            "http://localhost:8000/appcast.xml",
            "http://[::1]:8000/appcast.xml",
        ] {
            assert_eq!(
                feed_override_for(Some(feed), false),
                FeedOverride::Accepted(feed.to_owned())
            );
            assert_eq!(feed_override_for(Some(feed), true), FeedOverride::Refused);
        }
        for distribution in [true, false] {
            assert_eq!(
                feed_override_for(Some("http://ardia.dev/appcast.xml"), distribution),
                FeedOverride::Refused
            );
            assert_eq!(
                feed_override_for(
                    Some("http://127.0.0.1.evil.example/appcast.xml"),
                    distribution
                ),
                FeedOverride::Refused
            );
        }
    }

    #[test]
    fn any_other_feed_override_is_refused_and_an_empty_one_is_unset() {
        for feed in [
            "appcast.xml",
            "file:///tmp/appcast.xml",
            "ftp://ardia.dev/appcast.xml",
            "https://",
            "https:///appcast.xml",
            "https:\\\\evil.example/appcast.xml",
            "https://user:secret@ardia.dev/appcast.xml",
            "https://user@ardia.dev/appcast.xml",
            "https://ardia.dev/app cast.xml",
            "javascript:alert(1)",
        ] {
            for distribution in [true, false] {
                assert_eq!(
                    feed_override_for(Some(feed), distribution),
                    FeedOverride::Refused,
                    "{feed} distribution={distribution}"
                );
            }
        }
        assert_eq!(feed_override_for(None, true), FeedOverride::Unset);
        assert_eq!(feed_override_for(Some("  "), true), FeedOverride::Unset);
    }
}
