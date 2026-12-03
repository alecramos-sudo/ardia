use super::*;
use crate::sync_engine::store::durable::RealFs;
use std::collections::BTreeMap;

const SESSION: &[u8] = include_bytes!("../../../ardia-state/tests/fixtures/session-v11.json");
const SYNC_KEY: [u8; 32] = [7; 32];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    Dir(u32),
    File(Vec<u8>, u32),
    Link(PathBuf),
}

fn snapshot(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        use std::os::unix::fs::PermissionsExt;
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            let mode = meta.permissions().mode();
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
    walk(root, root, &mut out);
    out
}

fn put(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn old_fork_folder(root: &Path) -> PathBuf {
    let old = root.join(OLD_FOLDER);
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
    put(&old, "sync.json", br#"{"version":1}"#);
    put(
        &old,
        "Connected Accounts.json",
        br#"{"settingGrants":"grant-one","live:calendar":"token-one"}"#,
    );
    put(&old, "sync-key-device-1", &SYNC_KEY);
    put(&old, "config/hooks.json", br#"{"version":1,"hooks":[]}"#);
    put(
        &old,
        "Preferences/com.alecramos.ardiafork.plist",
        b"bplist00",
    );
    put(
        &old,
        "Chromium/Local State",
        br#"{"profile":{"info_cache":{"Default":{"name":"Personal"}}}}"#,
    );
    put(&old, "Chromium/Last Version", b"158.0.0.0");
    put(
        &old,
        "Chromium/Default/Preferences",
        br#"{"profile":{"name":"Personal"}}"#,
    );
    put(
        &old,
        "Chromium/Default/Secure Preferences",
        br#"{"protection":{}}"#,
    );
    put(
        &old,
        "Chromium/Default/Bookmarks",
        br#"{"roots":{"bookmark_bar":{"children":[{"id":"4","name":"Docs","type":"url","url":"https://docs.example/"}],"id":"1","name":"Bookmarks bar","type":"folder"},"other":{"children":[],"id":"2","name":"Other bookmarks","type":"folder"},"synced":{"children":[],"id":"3","name":"Mobile bookmarks","type":"folder"}},"version":1}"#,
    );
    put(
        &old,
        "Chromium/Default/History",
        b"SQLite format 3\0history",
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
        "Chromium/Default/Extensions/abcdefghijklmnopabcdefghijklmnop/1.0_0/manifest.json",
        br#"{"manifest_version":3,"name":"Sample","version":"1.0"}"#,
    );
    put(
        &old,
        "Chromium/Profile p-mwur3ykub40s-av/Preferences",
        b"{}",
    );
    put(&old, "Chromium/Default/Cache/Cache_Data/data_0", b"cache");
    put(&old, "Chromium/Default/Code Cache/js/index", b"cache");
    put(&old, "Chromium/GrShaderCache/data_0", b"cache");
    std::os::unix::fs::symlink("elsewhere-99999", old.join("Chromium/SingletonLock")).unwrap();
    std::os::unix::fs::symlink("/tmp", old.join("Chromium/Default/outside")).unwrap();
    old
}

fn new_folder(root: &Path) -> PathBuf {
    let new = root.join(FORK_BUNDLE_ID);
    std::fs::create_dir_all(&new).unwrap();
    new
}

fn run(source: &Path, target: &Path) -> Result<Outcome, Problem> {
    let accounts = SecretStore::isolated(target.to_path_buf());
    let keys = FileKeyStore::new(target);
    import(
        source,
        target,
        &Secrets {
            accounts: &accounts,
            sync_keys: &keys,
        },
        &RealFs,
        "mock",
    )
}

fn copied_from_source(relative: &str) -> bool {
    let top = relative.split('/').next().unwrap();
    let engine_cache = relative.starts_with("Chromium/")
        && relative
            .split('/')
            .any(|part| ENGINE_CACHES.contains(&part));
    !(top == crate::secrets::ISOLATED_FILE || top.starts_with(SYNC_KEY_PREFIX) || engine_cache)
}

#[test]
fn an_ad_hoc_fork_folder_is_copied_and_the_new_app_reads_it() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    let before = snapshot(&source);

    let Ok(Outcome::Imported(imported)) = run(&source, &target) else {
        panic!("the old folder wasn't imported");
    };

    assert_eq!(snapshot(&source), before, "the old folder changed");
    let after = snapshot(&target);
    for (relative, node) in &before {
        match node {
            Node::File(..) | Node::Dir(_) if copied_from_source(relative) => {
                assert_eq!(
                    after.get(relative),
                    Some(node),
                    "{relative} wasn't copied as it was"
                );
            }
            _ => assert!(
                !after.contains_key(relative)
                    || relative == crate::secrets::ISOLATED_FILE
                    || relative.starts_with(SYNC_KEY_PREFIX),
                "{relative} was copied"
            ),
        }
    }
    assert!(!target.join(STAGING_DIR).exists());
    assert_eq!(imported.accounts, 2);
    assert_eq!(imported.sync_keys, 1);
    assert!(imported.kept_in_target.is_empty());
    assert_eq!(
        imported.files,
        before
            .iter()
            .filter(
                |(relative, node)| matches!(node, Node::File(..)) && copied_from_source(relative)
            )
            .count()
    );
    let accounts = SecretStore::isolated(target.clone());
    assert_eq!(accounts.get("settingGrants").as_deref(), Some("grant-one"));
    assert_eq!(accounts.get("live:calendar").as_deref(), Some("token-one"));
    assert_eq!(
        FileKeyStore::new(&target)
            .load("device-1")
            .as_deref()
            .map(Vec::as_slice),
        Some(&SYNC_KEY[..])
    );
    assert_eq!(marker_phase(&target), Some(Phase::Done));

    let data = ardia_state::persistence::DataDir::new(&target);
    let (state, report, _) = ardia_state::store::load_state(
        &data,
        ardia_state::persistence::session::LoadOptions::default(),
        1_800_000_000_000,
    );
    let fixture: Value = serde_json::from_slice(SESSION).unwrap();
    assert_eq!(
        report.source,
        ardia_state::persistence::session::SessionSource::Primary
    );
    assert_eq!(state.tabs.len(), fixture["tabs"].as_array().unwrap().len());
    assert_eq!(state.profiles.len(), 4);
    assert_eq!(
        state.tabs.values().filter(|tab| tab.pin.is_some()).count(),
        fixture["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|tab| !tab["pin"].is_null())
            .count()
    );
    assert_eq!(
        state.to_session_value()["settings"]["cliControl"],
        Value::Bool(true)
    );
    assert_eq!(state.air_traffic.rules.len(), 1);
    assert!(state.link_habits.habit("example.com").is_some());
    assert!(matches!(
        ardia_state::client_sites::read_client_sites(&target),
        ardia_state::client_sites::ClientSitesRead::Groups(groups) if groups.len() == 1
    ));

    let crate::adopt::Prepared::Needed(adoption) =
        crate::adopt::decide_with(&target, true, crate::adopt::Startup::default())
    else {
        panic!("upstream's adoption didn't take the imported folder");
    };
    let adopted = adoption.take(&RealFs, &target).unwrap();
    assert!(adopted.backup.join("session.json").is_file());
    assert!(crate::adopt::adopted(&target));
    assert_eq!(snapshot(&source), before, "the old folder changed");
}

#[test]
fn a_second_launch_does_nothing() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    let before = snapshot(&source);
    assert!(matches!(run(&source, &target), Ok(Outcome::Imported(_))));
    let imported = snapshot(&target);

    assert_eq!(run(&source, &target), Ok(Outcome::AlreadyDone));

    assert_eq!(snapshot(&target), imported);
    assert_eq!(snapshot(&source), before);
}

#[test]
fn a_bundle_id_folder_with_old_app_data_is_used_in_place() {
    let home = tempfile::tempdir().unwrap();
    let target = new_folder(home.path());
    put(&target, "session.json", SESSION);
    put(&target, "air-traffic.json", br#"{"version":2,"rules":[]}"#);
    put(&target, "Chromium/Local State", b"{}");
    put(
        &target,
        "Chromium/Default/Cookies",
        b"SQLite format 3\0cookies",
    );
    let before = snapshot(&target);

    assert_eq!(
        run(&home.path().join(OLD_FOLDER), &target),
        Ok(Outcome::OwnDataKept)
    );

    let mut after = snapshot(&target);
    assert!(after.remove(MARKER_FILE).is_some());
    assert_eq!(after, before);
    assert!(!home.path().join(OLD_FOLDER).exists());
    assert!(matches!(
        crate::adopt::decide_with(&target, true, crate::adopt::Startup::default()),
        crate::adopt::Prepared::Needed(_)
    ));
    assert_eq!(
        run(&home.path().join(OLD_FOLDER), &target),
        Ok(Outcome::AlreadyDone)
    );
}

#[test]
fn with_both_folders_the_bundle_id_folder_wins_and_neither_changes() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    put(&target, "session.json", br#"{"version":11}"#);
    put(&target, "Chromium/Local State", b"{}");
    let source_before = snapshot(&source);
    let target_before = snapshot(&target);

    assert_eq!(run(&source, &target), Ok(Outcome::OwnDataKept));

    let mut after = snapshot(&target);
    assert!(after.remove(MARKER_FILE).is_some());
    assert_eq!(after, target_before);
    assert_eq!(snapshot(&source), source_before);
    assert!(!target.join("client-sites.json").exists());
    assert_eq!(
        SecretStore::isolated(target.clone()).get("settingGrants"),
        None
    );
}

#[test]
fn a_folder_with_no_old_data_records_that_once() {
    let home = tempfile::tempdir().unwrap();
    let target = new_folder(home.path());

    assert_eq!(
        run(&home.path().join(OLD_FOLDER), &target),
        Ok(Outcome::NothingToImport)
    );
    assert_eq!(marker_phase(&target), Some(Phase::Done));
    old_fork_folder(home.path());
    assert_eq!(
        run(&home.path().join(OLD_FOLDER), &target),
        Ok(Outcome::AlreadyDone)
    );
    assert!(!target.join("session.json").exists());
}

#[test]
fn what_the_new_app_made_before_the_import_is_kept() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    put(&source, "launch-look.json", br#"{"old":true}"#);
    let target = new_folder(home.path());
    std::fs::create_dir(target.join("Chromium")).unwrap();
    put(&target, crate::instance::LOCK_FILE, b"");
    put(&target, "launch-look.json", br#"{"new":true}"#);

    let Ok(Outcome::Imported(imported)) = run(&source, &target) else {
        panic!("the old folder wasn't imported");
    };

    assert_eq!(imported.kept_in_target, vec!["launch-look.json".to_owned()]);
    assert_eq!(
        std::fs::read(target.join("launch-look.json")).unwrap(),
        br#"{"new":true}"#
    );
    assert!(target.join("Chromium/Local State").is_file());
    assert!(target.join("Chromium/Default/Bookmarks").is_file());
}

#[test]
fn a_cut_off_import_finishes_after_the_old_folder_is_gone() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    stage(&source, &target.join(STAGING_DIR), &RealFs).unwrap();
    write_marker(
        &RealFs,
        &target,
        &json!({"version": MARKER_VERSION, "phase": "publishing"}),
    )
    .unwrap();
    std::fs::remove_dir_all(&source).unwrap();

    let Ok(Outcome::Imported(imported)) = run(&source, &target) else {
        panic!("the cut-off import didn't finish");
    };

    assert_eq!((imported.accounts, imported.sync_keys), (0, 0));
    assert_eq!(std::fs::read(target.join("session.json")).unwrap(), SESSION);
    assert_eq!(marker_phase(&target), Some(Phase::Done));
}

#[test]
fn an_import_cut_off_while_publishing_finishes_on_the_next_launch() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    let files = stage(&source, &target.join(STAGING_DIR), &RealFs).unwrap();
    write_marker(
        &RealFs,
        &target,
        &json!({"version": MARKER_VERSION, "phase": "publishing", "files": files}),
    )
    .unwrap();
    std::fs::rename(
        target.join(STAGING_DIR).join("session.json"),
        target.join("session.json"),
    )
    .unwrap();

    let Ok(Outcome::Imported(imported)) = run(&source, &target) else {
        panic!("the cut-off import didn't finish");
    };

    assert!(imported.resumed);
    assert!(imported.kept_in_target.is_empty());
    assert!(!target.join(STAGING_DIR).exists());
    assert_eq!(std::fs::read(target.join("session.json")).unwrap(), SESSION);
    assert!(target.join("Chromium/Default/Bookmarks").is_file());
    assert_eq!(marker_phase(&target), Some(Phase::Done));
    assert_eq!(run(&source, &target), Ok(Outcome::AlreadyDone));
}

#[test]
fn a_copy_that_fails_leaves_the_new_folder_fresh_and_a_retry_works() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    let history = source.join("Chromium/Default/History");
    let mode = std::fs::metadata(&history).unwrap().permissions().mode();
    let before = snapshot(&source);
    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o000)).unwrap();

    let failed = run(&source, &target);

    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(mode)).unwrap();
    assert!(matches!(failed, Err(Problem::Failed(_))), "{failed:?}");
    assert!(!target.join(STAGING_DIR).exists());
    assert!(!target.join(MARKER_FILE).exists());
    assert!(!holds_own_data(&target).unwrap());
    assert_eq!(snapshot(&source), before);
    assert!(matches!(run(&source, &target), Ok(Outcome::Imported(_))));
}

#[test]
fn secrets_the_new_app_already_holds_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let source = old_fork_folder(home.path());
    let target = new_folder(home.path());
    assert!(SecretStore::isolated(target.clone()).set("settingGrants", "grant-new"));
    assert!(FileKeyStore::new(&target).save(&[9; 32], "device-1"));

    let Ok(Outcome::Imported(imported)) = run(&source, &target) else {
        panic!("the old folder wasn't imported");
    };

    assert_eq!(imported.accounts, 1);
    assert_eq!(imported.sync_keys, 0);
    assert_eq!(
        SecretStore::isolated(target.clone())
            .get("settingGrants")
            .as_deref(),
        Some("grant-new")
    );
    assert_eq!(
        FileKeyStore::new(&target)
            .load("device-1")
            .as_deref()
            .map(Vec::as_slice),
        Some(&[9u8; 32][..])
    );
}

#[test]
fn only_the_fork_reads_the_old_folder_and_only_outside_scratch_folders() {
    let home = Path::new("/Users/someone");
    let none = |_: &str| None;
    let old = home.join("Library/Application Support").join(OLD_FOLDER);
    let expected = cfg!(target_os = "macos").then(|| old.clone());
    assert_eq!(
        source_for(Some(FORK_BUNDLE_ID), true, false, Some(home), &none),
        expected
    );
    assert_eq!(
        source_for(
            Some(crate::cli::RELEASE_BUNDLE_ID),
            true,
            false,
            Some(home),
            &none
        ),
        None
    );
    assert_eq!(source_for(None, true, false, Some(home), &none), None);
    assert_eq!(
        source_for(Some(FORK_BUNDLE_ID), false, true, Some(home), &none),
        None
    );
    let named = |name: &str| (name == TEST_SOURCE_ENV).then(|| "/scratch/old".to_owned());
    assert_eq!(
        source_for(Some(FORK_BUNDLE_ID), true, true, Some(home), &named),
        Some(PathBuf::from("/scratch/old"))
    );
    assert_eq!(
        source_for(Some(FORK_BUNDLE_ID), true, false, Some(home), &named),
        expected
    );
}
