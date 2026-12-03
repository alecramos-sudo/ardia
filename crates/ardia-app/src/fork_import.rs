use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use crate::secrets::{Inserted, SecretStore};
#[cfg(unix)]
use crate::sync_engine::keys::{ENTROPY_BYTES, KeyStore, plain_account};
#[cfg(unix)]
use crate::sync_engine::store::durable::Durable;

#[cfg(unix)]
pub mod tree;

pub const FORK_BUNDLE_ID: &str = "com.alecramos.ardiafork";
pub const OLD_FOLDER: &str = "Ardia Fork";
pub const MARKER_FILE: &str = "fork-imported.json";
pub const TEST_SOURCE_ENV: &str = "ARDIA_TEST_FORK_SOURCE";
pub const MARKER_VERSION: u64 = 1;
pub const MAX_MARKER: u64 = 64 * 1024;
pub const MAX_ACCOUNTS_FILE: u64 = 1024 * 1024;
pub const MAX_KEY_FILE: u64 = 4096;
pub const SYNC_KEY_PREFIX: &str = "sync-key-";
pub const SYNC_KEY_STAGING_PREFIX: &str = ".sync-key-";
pub const REFUSED_EXIT: i32 = 6;
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);
pub const START_EMPTY_BUTTON: &str = "Start Without Importing";

pub const BUSY_TITLE: &str = "Close the old Ardia Fork first";
pub const BUSY_DETAIL: &str = "The old Ardia Fork is open, or its data changed while it was being copied, so nothing was brought over. Close the old Ardia Fork, then open this one again.";
pub const DISK_TITLE: &str = "There isn't enough disk space to bring your data over";
pub const DISK_DETAIL: &str = "Copying your old Ardia Fork data needs more free space than this Mac has. Nothing was brought over. Free up some space, then open Ardia Fork again.";
pub const UNREADABLE_TITLE: &str = "Ardia Fork couldn't read your old data";
pub const UNREADABLE_DETAIL: &str = "Some files in the old \u{201c}Ardia Fork\u{201d} folder couldn't be read, so nothing was brought over. Check that the folder and its files belong to you, then open Ardia Fork again.";
pub const FAILED_TITLE: &str = "Ardia Fork couldn't bring your data over";
pub const FAILED_DETAIL: &str = "Nothing was brought over.";
pub const START_EMPTY_NOTE: &str = "Start Without Importing opens Ardia Fork empty and makes its new data folder, so your old data won't be brought over later. The old \u{201c}Ardia Fork\u{201d} folder stays as it is.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub fixture: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    DestinationExists,
    NoSource,
    SourceNotAFolder,
    Overlap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    OldAppOpen { pid: u32 },
    SourceChanged,
    DiskFull(String),
    Unreadable(String),
    Other(String),
}

pub fn names_data_dir(args: &[OsString], env: &dyn Fn(&str) -> Option<String>) -> bool {
    env(crate::cli::DATA_DIR_ENV).is_some_and(|dir| !dir.is_empty())
        || args
            .iter()
            .skip(1)
            .map(|arg| arg.to_string_lossy())
            .take_while(|arg| arg != "--")
            .any(|arg| arg == "--data-dir" || arg.starts_with("--data-dir="))
}

pub fn route(
    bundle_id: Option<&str>,
    data_dir: &Path,
    scratch: bool,
    data_dir_named: bool,
    test_hooks: bool,
    home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<Route> {
    if scratch {
        let source = env(TEST_SOURCE_ENV).filter(|path| !path.is_empty() && test_hooks)?;
        return Some(Route {
            source: PathBuf::from(source),
            destination: data_dir.to_path_buf(),
            fixture: true,
        });
    }
    if data_dir_named || !cfg!(target_os = "macos") || bundle_id != Some(FORK_BUNDLE_ID) {
        return None;
    }
    Some(Route {
        source: home?.join("Library/Application Support").join(OLD_FOLDER),
        destination: data_dir.to_path_buf(),
        fixture: false,
    })
}

fn folded(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(target_os = "macos") {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

fn within(inner: &Path, outer: &Path) -> bool {
    let (inner, outer) = (folded(inner), folded(outer));
    inner == outer || inner.starts_with(&format!("{}/", outer.trim_end_matches('/')))
}

pub fn preconditions(route: &Route) -> io::Result<Result<(), Skip>> {
    match std::fs::symlink_metadata(&route.destination) {
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => {}
        Err(problem) => return Err(problem),
        Ok(_) => return Ok(Err(Skip::DestinationExists)),
    }
    match std::fs::symlink_metadata(&route.source) {
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => {
            return Ok(Err(Skip::NoSource));
        }
        Err(problem) => return Err(problem),
        Ok(meta) if !meta.file_type().is_dir() => return Ok(Err(Skip::SourceNotAFolder)),
        Ok(_) => {}
    }
    let (Some(parent), Some(name)) = (route.destination.parent(), route.destination.file_name())
    else {
        return Ok(Err(Skip::Overlap));
    };
    let source = std::fs::canonicalize(&route.source)?;
    let destination = std::fs::canonicalize(parent)?.join(name);
    if within(&source, &destination) || within(&destination, &source) {
        return Ok(Err(Skip::Overlap));
    }
    Ok(Ok(()))
}

pub fn failure_from(problem: &io::Error) -> Failure {
    let shown = problem.to_string();
    #[cfg(unix)]
    match problem.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => return Failure::DiskFull(shown),
        Some(libc::EACCES | libc::EPERM | libc::EIO | libc::ELOOP) => {
            return Failure::Unreadable(shown);
        }
        _ => {}
    }
    Failure::Other(shown)
}

pub fn failure_dialog(failure: &Failure) -> crate::adopt::Dialog {
    let (title, detail) = match failure {
        Failure::OldAppOpen { .. } | Failure::SourceChanged => (BUSY_TITLE, BUSY_DETAIL.to_owned()),
        Failure::DiskFull(_) => (DISK_TITLE, DISK_DETAIL.to_owned()),
        Failure::Unreadable(problem) => (
            UNREADABLE_TITLE,
            format!("{problem}\n\n{UNREADABLE_DETAIL}"),
        ),
        Failure::Other(problem) => (FAILED_TITLE, format!("{problem}\n\n{FAILED_DETAIL}")),
    };
    crate::adopt::Dialog {
        title: title.to_owned(),
        detail: format!("{detail}\n\n{START_EMPTY_NOTE}"),
        buttons: vec![
            (crate::adopt::QUIT_BUTTON, crate::adopt::Choice::Quit),
            (
                START_EMPTY_BUTTON,
                crate::adopt::Choice::ContinueWithoutBackup,
            ),
        ],
    }
}

#[cfg(unix)]
pub trait OldApp {
    fn running(&self, source: &Path) -> Option<u32>;
}

#[cfg(unix)]
pub struct LiveOldApp {
    pub scan_processes: bool,
}

#[cfg(unix)]
impl OldApp for LiveOldApp {
    fn running(&self, source: &Path) -> Option<u32> {
        crate::adopt::engine_lock_holder(source)
            .or_else(|| self.scan_processes.then(fork_process).flatten())
    }
}

#[cfg(target_os = "macos")]
fn fork_process() -> Option<u32> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    let own = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    let mut pids = vec![0 as libc::pid_t; 8192];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(listed).unwrap_or(0));
    let me = std::process::id() as libc::pid_t;
    for pid in pids.into_iter().filter(|pid| *pid > 0 && *pid != me) {
        let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let written =
            unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        if written <= 0 {
            continue;
        }
        buffer.truncate(written as usize);
        let Ok(path) = String::from_utf8(buffer) else {
            continue;
        };
        if own.as_deref() == Some(Path::new(&path)) {
            continue;
        }
        let Some(at) = path.find(".app/Contents/MacOS/") else {
            continue;
        };
        let bundle_path = NSString::from_str(&path[..at + 4]);
        let id: Option<String> = unsafe {
            let bundle: Option<Retained<AnyObject>> =
                msg_send![class!(NSBundle), bundleWithPath: &*bundle_path];
            bundle.and_then(|bundle| {
                let id: Option<Retained<NSString>> = msg_send![&*bundle, bundleIdentifier];
                id.map(|id| id.to_string())
            })
        };
        if id.as_deref() == Some(FORK_BUNDLE_ID) {
            return Some(pid as u32);
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn fork_process() -> Option<u32> {
    None
}

#[cfg(unix)]
pub struct Secrets<'a> {
    pub accounts: &'a SecretStore,
    pub sync_keys: &'a dyn KeyStore,
    pub in_place: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretReport {
    pub accounts_added: usize,
    pub accounts_present: usize,
    pub keys_added: usize,
    pub keys_present: usize,
    pub skipped: Vec<String>,
    pub failed: Vec<String>,
    pub removed: Vec<String>,
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub totals: tree::Totals,
    pub cloned: bool,
    pub secrets: SecretReport,
    pub marker_written: bool,
}

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Skipped(Skip),
    Imported(Report),
}

#[cfg(unix)]
#[derive(Debug)]
pub struct Staged {
    pub temp: PathBuf,
    pub totals: tree::Totals,
    pub cloned: bool,
}

#[cfg(unix)]
fn sibling(route: &Route, suffix: &str) -> io::Result<PathBuf> {
    let (Some(parent), Some(name)) = (route.destination.parent(), route.destination.file_name())
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent folder", route.destination.display()),
        ));
    };
    Ok(parent.join(format!("{}{suffix}", name.to_string_lossy())))
}

#[cfg(unix)]
pub fn lock_path(route: &Route) -> io::Result<PathBuf> {
    let path = sibling(route, ".import.lock")?;
    let name = path
        .file_name()
        .map(|name| format!(".{}", name.to_string_lossy()));
    Ok(path.with_file_name(name.unwrap_or_default()))
}

#[cfg(unix)]
pub fn temp_prefix(route: &Route) -> io::Result<String> {
    Ok(sibling(route, ".import-")?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default())
}

#[cfg(unix)]
fn clear_stale_temps(route: &Route) -> io::Result<()> {
    let prefix = temp_prefix(route)?;
    let Some(parent) = route.destination.parent() else {
        return Ok(());
    };
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            tree::remove_tree(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn import(
    route: &Route,
    secrets: &Secrets,
    fs: &dyn Durable,
    old_app: &dyn OldApp,
    engine_keychain: &str,
) -> Result<Outcome, Failure> {
    let failed = |problem: io::Error| failure_from(&problem);
    if let Err(skip) = preconditions(route).map_err(failed)? {
        return Ok(Outcome::Skipped(skip));
    }
    let _lock = tree::lock(&lock_path(route).map_err(failed)?, LOCK_WAIT).map_err(failed)?;
    if let Err(skip) = preconditions(route).map_err(failed)? {
        return Ok(Outcome::Skipped(skip));
    }
    if let Some(pid) = old_app.running(&route.source) {
        return Err(Failure::OldAppOpen { pid });
    }
    clear_stale_temps(route).map_err(failed)?;
    let staged = stage(route, fs, &|| {})?;
    publish(route, staged, secrets, fs, engine_keychain)
}

#[cfg(unix)]
pub fn stage(route: &Route, fs: &dyn Durable, after_copy: &dyn Fn()) -> Result<Staged, Failure> {
    let failed = |problem: io::Error| failure_from(&problem);
    let before = tree::inventory(&route.source).map_err(failed)?;
    let temp = sibling(
        route,
        &format!(
            ".import-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ),
    )
    .map_err(failed)?;
    let cloned = match tree::clone_tree(&route.source, &temp) {
        Ok(cloned) => cloned,
        Err(problem) => {
            let _ = tree::remove_tree(&temp);
            return Err(failed(problem));
        }
    };
    after_copy();
    let checked = (|| {
        let after = tree::inventory(&route.source).map_err(failed)?;
        if after != before {
            return Err(Failure::SourceChanged);
        }
        let copy = tree::inventory(&temp).map_err(failed)?;
        if !tree::same_shape(&before, &copy) {
            return Err(Failure::Other(
                "the copy doesn't match the old folder".to_owned(),
            ));
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
        tree::fsync_tree(&temp, fs).map_err(failed)
    })();
    if let Err(failure) = checked {
        let _ = tree::remove_tree(&temp);
        return Err(failure);
    }
    Ok(Staged {
        temp,
        totals: tree::Totals::of(&before),
        cloned,
    })
}

#[cfg(unix)]
pub fn publish(
    route: &Route,
    staged: Staged,
    secrets: &Secrets,
    fs: &dyn Durable,
    engine_keychain: &str,
) -> Result<Outcome, Failure> {
    match tree::rename_exclusive(&staged.temp, &route.destination) {
        Ok(()) => {}
        Err(problem) => {
            let _ = tree::remove_tree(&staged.temp);
            if problem.kind() == io::ErrorKind::AlreadyExists {
                return Ok(Outcome::Skipped(Skip::DestinationExists));
            }
            return Err(failure_from(&problem));
        }
    }
    if let Some(parent) = route.destination.parent()
        && let Err(problem) = fs.fsync_dir(parent)
    {
        log::warn!("couldn't flush {}: {problem}", parent.display());
    }
    let secrets = migrate_secrets(&route.destination, secrets);
    let report = Report {
        totals: staged.totals,
        cloned: staged.cloned,
        marker_written: false,
        secrets,
    };
    let marker_written = match write_marker(route, &report, engine_keychain) {
        Ok(()) => true,
        Err(problem) => {
            log::warn!("couldn't write {MARKER_FILE}: {problem}");
            false
        }
    };
    Ok(Outcome::Imported(Report {
        marker_written,
        ..report
    }))
}

#[cfg(unix)]
fn migrate_secrets(destination: &Path, secrets: &Secrets) -> SecretReport {
    let mut report = SecretReport::default();
    migrate_accounts(destination, secrets, &mut report);
    let keys_ok = migrate_sync_keys(destination, secrets, &mut report);
    if keys_ok {
        remove_key_staging(destination, &mut report);
    }
    report
}

#[cfg(unix)]
fn migrate_accounts(destination: &Path, secrets: &Secrets, report: &mut SecretReport) {
    let file = crate::secrets::ISOLATED_FILE;
    let path = destination.join(file);
    let bytes = match tree::read_small(&path, MAX_ACCOUNTS_FILE) {
        Ok(None) => return,
        Ok(Some(bytes)) => bytes,
        Err(problem) => {
            report.failed.push(format!("{file}: {problem}"));
            return;
        }
    };
    let Ok(serde_json::Value::Object(saved)) = serde_json::from_slice(&bytes) else {
        report.skipped.push(format!("{file}: not a JSON object"));
        return;
    };
    let mut clean = true;
    for (account, secret) in &saved {
        let Some(secret) = secret.as_str().filter(|secret| !secret.is_empty()) else {
            report.skipped.push(format!("{file}: {account}"));
            clean = false;
            continue;
        };
        if secrets.in_place {
            report.accounts_present += 1;
            continue;
        }
        match secrets.accounts.insert(account, secret) {
            Inserted::Added => report.accounts_added += 1,
            Inserted::Present => report.accounts_present += 1,
            Inserted::Failed(problem) => {
                report.failed.push(format!("{file}: {account}: {problem}"));
                clean = false;
            }
        }
    }
    if clean && !secrets.in_place {
        remove_plaintext(&path, file, report);
    }
}

#[cfg(unix)]
fn migrate_sync_keys(destination: &Path, secrets: &Secrets, report: &mut SecretReport) -> bool {
    let entries = match std::fs::read_dir(destination) {
        Ok(entries) => entries,
        Err(problem) => {
            report.failed.push(format!("sync keys: {problem}"));
            return false;
        }
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(SYNC_KEY_PREFIX))
        .collect();
    names.sort();
    let mut ok = true;
    for name in names {
        let account = &name[SYNC_KEY_PREFIX.len()..];
        if !plain_account(account) {
            report
                .skipped
                .push(format!("{name}: not a plain account name"));
            continue;
        }
        let path = destination.join(&name);
        let key = match tree::read_small(&path, MAX_KEY_FILE) {
            Ok(Some(key)) => zeroize::Zeroizing::new(key),
            Ok(None) => continue,
            Err(problem) => {
                report.skipped.push(format!("{name}: {problem}"));
                continue;
            }
        };
        if key.len() != ENTROPY_BYTES {
            report
                .skipped
                .push(format!("{name}: {} bytes, not {ENTROPY_BYTES}", key.len()));
            continue;
        }
        if secrets.in_place {
            report.keys_present += 1;
            continue;
        }
        match secrets.sync_keys.insert(&key, account) {
            Inserted::Added => report.keys_added += 1,
            Inserted::Present => report.keys_present += 1,
            Inserted::Failed(problem) => {
                report.failed.push(format!("{name}: {problem}"));
                ok = false;
                continue;
            }
        }
        remove_plaintext(&path, &name, report);
    }
    ok
}

#[cfg(unix)]
fn remove_key_staging(destination: &Path, report: &mut SecretReport) {
    let Ok(entries) = std::fs::read_dir(destination) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(SYNC_KEY_STAGING_PREFIX)
            && entry.file_type().is_ok_and(|kind| !kind.is_dir())
        {
            remove_plaintext(&entry.path(), &name, report);
        }
    }
}

#[cfg(unix)]
fn remove_plaintext(path: &Path, name: &str, report: &mut SecretReport) {
    match std::fs::remove_file(path) {
        Ok(()) => report.removed.push(name.to_owned()),
        Err(problem) => report
            .failed
            .push(format!("{name}: not removed: {problem}")),
    }
}

#[cfg(unix)]
fn write_marker(route: &Route, report: &Report, engine_keychain: &str) -> io::Result<()> {
    let totals = report.totals;
    let secrets = &report.secrets;
    let marker = serde_json::json!({
        "version": MARKER_VERSION,
        "outcome": "imported",
        "at": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or_default(),
        "app": crate::cli::current_app_version(),
        "source": route.source.to_string_lossy(),
        "copy": if report.cloned { "clonefile" } else { "copy" },
        "inventory": {
            "files": totals.files,
            "dirs": totals.dirs,
            "links": totals.links,
            "other": totals.other,
            "bytes": totals.bytes,
        },
        "secrets": {
            "accountsAdded": secrets.accounts_added,
            "accountsPresent": secrets.accounts_present,
            "syncKeysAdded": secrets.keys_added,
            "syncKeysPresent": secrets.keys_present,
            "skipped": secrets.skipped,
            "failed": secrets.failed,
            "removed": secrets.removed,
        },
        "engineKeychain": { "old": "mock", "new": engine_keychain },
    });
    tree::create_private(
        &route.destination.join(MARKER_FILE),
        &serde_json::to_vec_pretty(&marker)?,
    )
}

#[cfg(unix)]
pub fn read_marker(destination: &Path) -> Option<serde_json::Value> {
    let bytes = tree::read_small(&destination.join(MARKER_FILE), MAX_MARKER).ok()??;
    serde_json::from_slice(&bytes).ok()
}

pub fn run_at_launch(config: &crate::cli::LaunchConfig, data_dir_named: bool) -> Option<i32> {
    let env = |name: &str| std::env::var(name).ok();
    let home = env("HOME").map(PathBuf::from);
    let route = route(
        crate::cli::main_bundle_id().as_deref(),
        &config.data_dir,
        config.scratch,
        data_dir_named,
        crate::cli::test_hooks_allowed(config.scratch),
        home.as_deref(),
        &env,
    )?;
    run_route(config, &route)
}

#[cfg(not(unix))]
fn run_route(_: &crate::cli::LaunchConfig, _: &Route) -> Option<i32> {
    None
}

#[cfg(unix)]
fn run_route(config: &crate::cli::LaunchConfig, route: &Route) -> Option<i32> {
    let accounts = if route.fixture {
        SecretStore::isolated(route.destination.clone())
    } else {
        SecretStore::keychain()
    };
    let sync_keys: Box<dyn KeyStore> = if route.fixture {
        Box::new(crate::sync_engine::keys::FileKeyStore::new(
            &route.destination,
        ))
    } else {
        crate::sync_engine::keys::store_for(&route.destination, false)
    };
    let secrets = Secrets {
        accounts: &accounts,
        sync_keys: sync_keys.as_ref(),
        in_place: route.fixture,
    };
    let engine_keychain = if config.launch_options().mock_keychain {
        "mock"
    } else {
        "login"
    };
    let old_app = LiveOldApp {
        scan_processes: !route.fixture,
    };
    match import(
        route,
        &secrets,
        &crate::sync_engine::store::durable::RealFs,
        &old_app,
        engine_keychain,
    ) {
        Ok(Outcome::Skipped(skip)) => {
            log::info!("{} not brought over: {skip:?}", route.source.display());
            None
        }
        Ok(Outcome::Imported(report)) => {
            log::info!(
                "brought {} over into {}: {:?}",
                route.source.display(),
                route.destination.display(),
                report
            );
            if engine_keychain != "mock" {
                log::warn!(
                    "the old folder's cookies and saved passwords were sealed with the mock keychain, which this signed build doesn't use"
                );
            }
            None
        }
        Err(failure) => {
            log::error!(
                "couldn't bring {} over: {failure:?}",
                route.source.display()
            );
            let dialog = failure_dialog(&failure);
            crate::adopt::note_start_failure(&dialog.title, &dialog.detail);
            if config.background {
                return Some(REFUSED_EXIT);
            }
            match crate::adopt::ask(&dialog) {
                crate::adopt::Choice::ContinueWithoutBackup => {
                    if let Err(problem) = tree::make_private_dir(&route.destination) {
                        log::warn!("couldn't make {}: {problem}", route.destination.display());
                    }
                    None
                }
                _ => Some(REFUSED_EXIT),
            }
        }
    }
}

#[cfg(test)]
mod tests;
