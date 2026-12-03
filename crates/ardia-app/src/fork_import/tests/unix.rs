use super::super::*;
use crate::sync_engine::keys::FileKeyStore;
use crate::sync_engine::store::durable::RealFs;
use serde_json::Value;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

const SESSION: &[u8] = include_bytes!("../../../../ardia-state/tests/fixtures/session-v11.json");
const SYNC_KEY: [u8; 32] = [7; 32];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    Dir(u32),
    File(Vec<u8>, u32),
    Link(PathBuf),
}

fn snapshot(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let mode = meta.permissions().mode() & 0o7777;
            if meta.file_type().is_symlink() {
                out.insert(relative, Node::Link(std::fs::read_link(&path).unwrap()));
            } else if meta.is_dir() {
                out.insert(relative, Node::Dir(mode));
                walk(root, &path, out);
            } else {
                out.insert(relative, Node::File(std::fs::read(&path).unwrap(), mode));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut out);
    }
    out
}

fn put(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn old_fork_folder(home: &Path) -> PathBuf {
    let old = home.join(OLD_FOLDER);
    put(&old, "session.json", SESSION);
    put(
        &old,
        "air-traffic.json",
        br#"{"version":2,"rules":[{"id":"rule-docs","enabled":true,"from":null,"when":{"kind":"site","host":"docs.example"},"profileId":"p-mwur3ykub40s-av","open":"tab"}],"fallback":null}"#,
    );
    put(
        &old,
        "link-habits.json",
        br#"{"version":1,"sites":{"example.com":{"profileId":"default","times":1}}}"#,
    );
    put(
        &old,
        "client-sites.json",
        br#"{"version":1,"groups":[{"id":"sample","name":"Sample Client","sites":[{"name":"Sample Shop","domain":"shop.example","shop":"sample-shop.example","dev":false}]}]}"#,
    );
    put(
        &old,
        "Connected Accounts.json",
        br#"{"settingGrants":"{\"cliControl\":true}","live:calendar":"token-one"}"#,
    );
    put(&old, "sync-key-device-1", &SYNC_KEY);
    put(&old, "config/hooks.json", br#"{"version":1,"hooks":[]}"#);
    put(&old, "Chromium/Local State", br#"{"profile":{}}"#);
    put(
        &old,
        "Chromium/Default/Preferences",
        br#"{"profile":{"name":"Personal"}}"#,
    );
    put(
        &old,
        "Chromium/Default/Bookmarks",
        br#"{"roots":{},"version":1}"#,
    );
    put(
        &old,
        "Chromium/Default/Cookies",
        b"SQLite format 3\0cookies",
    );
    put(
        &old,
        "Chromium/Default/Login Data",
        b"SQLite format 3\0logins",
    );
    put(
        &old,
        "Chromium/Default/Extensions/abcdefghijklmnopabcdefghijklmnop/1.0_0/Cache/asset.js",
        b"extension asset",
    );
    put(&old, "Chromium/Default/Cache/Cache_Data/data_0", b"cache");
    std::fs::set_permissions(
        old.join("Chromium/Default/Login Data"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::os::unix::fs::symlink("elsewhere-99999", old.join("Chromium/SingletonLock")).unwrap();
    std::os::unix::fs::symlink("/tmp", old.join("Chromium/Default/outside")).unwrap();
    put(
        &old,
        "Chromium/Default/Extensions/locked/1.0/manifest.json",
        b"{}",
    );
    std::fs::set_permissions(
        old.join("Chromium/Default/Extensions/locked/1.0"),
        std::fs::Permissions::from_mode(0o555),
    )
    .unwrap();
    old
}

fn route_in(home: &Path) -> Route {
    Route {
        source: home.join(OLD_FOLDER),
        destination: home.join(FORK_BUNDLE_ID),
        fixture: false,
    }
}

struct NoOldApp;

impl OldApp for NoOldApp {
    fn running(&self, _: &Path) -> Option<u32> {
        None
    }
}

struct OldAppAt(u32);

impl OldApp for OldAppAt {
    fn running(&self, _: &Path) -> Option<u32> {
        Some(self.0)
    }
}

struct Stores {
    dir: tempfile::TempDir,
}

impl Stores {
    fn new() -> Stores {
        Stores {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn accounts(&self) -> SecretStore {
        SecretStore::isolated(self.dir.path().to_path_buf())
    }

    fn keys(&self) -> FileKeyStore {
        FileKeyStore::new(self.dir.path())
    }
}

fn run(route: &Route, stores: &Stores) -> Result<Outcome, Failure> {
    run_with(route, stores, &NoOldApp)
}

fn run_with(route: &Route, stores: &Stores, old_app: &dyn OldApp) -> Result<Outcome, Failure> {
    let (accounts, keys) = (stores.accounts(), stores.keys());
    import(
        route,
        &Secrets {
            accounts: &accounts,
            sync_keys: &keys,
            in_place: false,
        },
        &RealFs,
        old_app,
        "mock",
    )
}

fn unlock(root: &Path) {
    let locked = root.join("Chromium/Default/Extensions/locked/1.0");
    if locked.exists() {
        std::fs::set_permissions(locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn siblings(home: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn case_a_the_ad_hoc_folder_is_cloned_whole_and_the_new_app_reads_it() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());
    let stores = Stores::new();
    let before = snapshot(&source);

    let Ok(Outcome::Imported(report)) = run(&route, &stores) else {
        panic!("the old folder wasn't imported");
    };

    assert_eq!(snapshot(&source), before, "the old folder changed");
    let after = snapshot(&route.destination);
    let plaintext = ["Connected Accounts.json", "sync-key-device-1"];
    for (relative, node) in &before {
        if plaintext.contains(&relative.as_str()) {
            assert!(
                !after.contains_key(relative),
                "{relative} stayed in plaintext"
            );
        } else {
            assert_eq!(
                after.get(relative),
                Some(node),
                "{relative} wasn't copied as it was"
            );
        }
    }
    assert_eq!(
        std::fs::symlink_metadata(&route.destination)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(report.secrets.accounts_added, 2);
    assert_eq!(report.secrets.keys_added, 1);
    assert!(report.secrets.failed.is_empty() && report.secrets.skipped.is_empty());
    assert!(report.marker_written);
    assert_eq!(report.cloned, cfg!(target_os = "macos"));
    assert_eq!(
        stores.accounts().get("live:calendar").as_deref(),
        Some("token-one")
    );
    assert_eq!(
        stores.keys().load("device-1").as_deref().map(Vec::as_slice),
        Some(&SYNC_KEY[..])
    );
    let marker = read_marker(&route.destination).unwrap();
    assert_eq!(marker["outcome"], "imported");
    assert_eq!(
        marker["inventory"]["files"].as_u64(),
        Some(report.totals.files as u64)
    );
    assert_eq!(
        siblings(home.path())
            .iter()
            .filter(|name| name.contains(".import-"))
            .count(),
        0
    );

    let data = ardia_state::persistence::DataDir::new(&route.destination);
    let (state, loaded, _) = ardia_state::store::load_state(
        &data,
        ardia_state::persistence::session::LoadOptions::default(),
        1_800_000_000_000,
    );
    let fixture: Value = serde_json::from_slice(SESSION).unwrap();
    assert_eq!(
        loaded.source,
        ardia_state::persistence::session::SessionSource::Primary
    );
    assert_eq!(state.tabs.len(), fixture["tabs"].as_array().unwrap().len());
    assert_eq!(state.profiles.len(), 4);
    assert_eq!(state.air_traffic.rules.len(), 1);
    assert!(state.link_habits.habit("example.com").is_some());
    assert!(matches!(
        ardia_state::client_sites::read_client_sites(&route.destination),
        ardia_state::client_sites::ClientSitesRead::Groups(groups) if groups.len() == 1
    ));
    let crate::adopt::Prepared::Needed(adoption) =
        crate::adopt::decide_with(&route.destination, true, crate::adopt::Startup::default())
    else {
        panic!("upstream's adoption didn't take the imported folder");
    };
    adoption.take(&RealFs, &route.destination).unwrap();
    assert!(crate::adopt::adopted(&route.destination));
    unlock(&source);
    unlock(&route.destination);
}

#[test]
fn a_second_launch_does_nothing() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());
    let stores = Stores::new();
    assert!(matches!(run(&route, &stores), Ok(Outcome::Imported(_))));
    let (source_before, destination_before) = (snapshot(&source), snapshot(&route.destination));

    assert_eq!(
        run(&route, &stores),
        Ok(Outcome::Skipped(Skip::DestinationExists))
    );

    assert_eq!(snapshot(&route.destination), destination_before);
    assert_eq!(snapshot(&source), source_before);
    unlock(&source);
    unlock(&route.destination);
}

#[test]
fn case_b_a_bundle_id_folder_is_used_in_place() {
    let home = tempfile::tempdir().unwrap();
    let route = route_in(home.path());
    put(&route.destination, "session.json", SESSION);
    put(&route.destination, "Chromium/Local State", b"{}");
    let before = snapshot(&route.destination);

    assert_eq!(
        run(&route, &Stores::new()),
        Ok(Outcome::Skipped(Skip::DestinationExists))
    );

    assert_eq!(snapshot(&route.destination), before);
    assert!(!route.source.exists());
    assert!(matches!(
        crate::adopt::decide_with(&route.destination, true, crate::adopt::Startup::default()),
        crate::adopt::Prepared::Needed(_)
    ));
}

#[test]
fn case_c_with_both_folders_neither_changes() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());
    put(&route.destination, "session.json", br#"{"version":11}"#);
    let (source_before, destination_before) = (snapshot(&source), snapshot(&route.destination));
    let stores = Stores::new();

    assert_eq!(
        run(&route, &stores),
        Ok(Outcome::Skipped(Skip::DestinationExists))
    );

    assert_eq!(snapshot(&source), source_before);
    assert_eq!(snapshot(&route.destination), destination_before);
    assert_eq!(stores.accounts().get("live:calendar"), None);
    unlock(&source);
}

#[test]
fn a_source_that_is_a_link_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let real = home.path().join("real");
    put(&real, "session.json", SESSION);
    std::os::unix::fs::symlink(&real, home.path().join(OLD_FOLDER)).unwrap();
    let route = route_in(home.path());

    assert_eq!(
        run(&route, &Stores::new()),
        Ok(Outcome::Skipped(Skip::SourceNotAFolder))
    );
    assert!(!route.destination.exists());
}

#[test]
fn an_old_app_still_open_stops_the_import_before_any_write() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());
    let before = siblings(home.path());

    assert_eq!(
        run_with(&route, &Stores::new(), &OldAppAt(4242)),
        Err(Failure::OldAppOpen { pid: 4242 })
    );

    assert!(!route.destination.exists());
    let lock = lock_path(&route).unwrap();
    let after: Vec<String> = siblings(home.path())
        .into_iter()
        .filter(|name| Some(name.as_str()) != lock.file_name().and_then(|n| n.to_str()))
        .collect();
    assert_eq!(after, before);
    unlock(&source);
}

#[test]
fn a_source_that_changes_during_the_copy_is_refused_and_leaves_nothing() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());

    let staged = stage(&route, &RealFs, &|| {
        put(&source, "session.json", br#"{"version":11,"tabs":[]}"#);
    });

    assert_eq!(staged.unwrap_err(), Failure::SourceChanged);
    assert!(!route.destination.exists());
    assert_eq!(
        siblings(home.path()),
        vec![OLD_FOLDER.to_owned()],
        "a temp copy was left behind"
    );
    unlock(&source);
}

#[test]
fn a_crash_before_the_rename_leaves_no_destination_and_the_next_launch_imports() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let route = route_in(home.path());

    let staged = stage(&route, &RealFs, &|| {}).unwrap();
    let crashed_with = staged.temp.clone();
    drop(staged);

    assert!(!route.destination.exists());
    assert!(crashed_with.exists());
    assert!(preconditions(&route).unwrap().is_ok());
    assert!(matches!(
        run(&route, &Stores::new()),
        Ok(Outcome::Imported(_))
    ));
    assert!(!crashed_with.exists());
    assert!(route.destination.join("session.json").is_file());
    unlock(&source);
    unlock(&route.destination);
}

#[test]
fn secrets_come_from_the_clone_and_a_wrong_length_key_is_skipped() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    put(&source, "sync-key-short", &[1; 16]);
    put(&source, ".sync-key-0b7c", &[2; 32]);
    let route = route_in(home.path());
    let stores = Stores::new();
    assert_eq!(
        stores.accounts().insert("live:calendar", "token-kept"),
        crate::secrets::Inserted::Added
    );
    let before = snapshot(&source);

    let Ok(Outcome::Imported(report)) = run(&route, &stores) else {
        panic!("the old folder wasn't imported");
    };

    assert_eq!(snapshot(&source), before);
    assert_eq!(report.secrets.accounts_added, 1);
    assert_eq!(report.secrets.accounts_present, 1);
    assert_eq!(
        stores.accounts().get("live:calendar").as_deref(),
        Some("token-kept")
    );
    assert_eq!(report.secrets.keys_added, 1);
    assert_eq!(
        report.secrets.skipped,
        vec!["sync-key-short: 16 bytes, not 32".to_owned()]
    );
    assert_eq!(stores.keys().load("short"), None);
    assert!(route.destination.join("sync-key-short").is_file());
    assert!(!route.destination.join(".sync-key-0b7c").exists());
    assert!(!route.destination.join("sync-key-device-1").exists());
    assert!(!route.destination.join("Connected Accounts.json").exists());
    let marker = read_marker(&route.destination).unwrap();
    assert_eq!(
        marker["secrets"]["skipped"],
        serde_json::json!(["sync-key-short: 16 bytes, not 32"])
    );
    unlock(&source);
    unlock(&route.destination);
}

#[test]
fn copied_marker_links_are_never_followed() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let outside = home.path().join("outside.txt");
    std::fs::write(&outside, b"untouched").unwrap();
    std::os::unix::fs::symlink(&outside, source.join(".fork-imported.json.partial")).unwrap();
    std::os::unix::fs::symlink(&outside, source.join(MARKER_FILE)).unwrap();
    let route = route_in(home.path());

    let Ok(Outcome::Imported(report)) = run(&route, &Stores::new()) else {
        panic!("the old folder wasn't imported");
    };

    assert!(report.marker_written);
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
    let marker = route.destination.join(MARKER_FILE);
    let meta = std::fs::symlink_metadata(&marker).unwrap();
    assert!(meta.file_type().is_file());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert!(
        std::fs::symlink_metadata(route.destination.join(".fork-imported.json.partial"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    std::fs::remove_file(&marker).unwrap();
    std::os::unix::fs::symlink(&outside, &marker).unwrap();
    assert_eq!(read_marker(&route.destination), None);
    unlock(&source);
    unlock(&route.destination);
}

#[test]
fn the_fallback_copy_keeps_the_same_shape_and_modes() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let copy = home.path().join("copy");

    tree::copy_tree(&source, &copy).unwrap();

    let (from, to) = (
        tree::inventory(&source).unwrap(),
        tree::inventory(&copy).unwrap(),
    );
    assert!(tree::same_shape(&from, &to));
    assert_eq!(
        std::fs::symlink_metadata(copy.join("Chromium/Default/Login Data"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    tree::remove_tree(&copy).unwrap();
    assert!(!copy.exists());
    unlock(&source);
}

#[test]
fn the_rename_refuses_an_existing_destination() {
    let home = tempfile::tempdir().unwrap();
    let (from, to) = (home.path().join("from"), home.path().join("to"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    let refused = tree::rename_exclusive(&from, &to).unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
    assert!(from.exists());
}

#[test]
fn a_second_importer_waits_for_the_lock() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join(".lock");
    let _held = tree::lock(&path, std::time::Duration::ZERO).unwrap();
    let waited = tree::lock(&path, std::time::Duration::ZERO).unwrap_err();
    assert_eq!(waited.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn a_full_disk_and_an_unreadable_file_are_told_apart() {
    assert!(matches!(
        failure_from(&io::Error::from_raw_os_error(libc::ENOSPC)),
        Failure::DiskFull(_)
    ));
    assert!(matches!(
        failure_from(&io::Error::from_raw_os_error(libc::EACCES)),
        Failure::Unreadable(_)
    ));
    assert!(matches!(
        failure_from(&io::Error::from_raw_os_error(libc::EINVAL)),
        Failure::Other(_)
    ));
}
