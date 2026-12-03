use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::secrets::{SecretRead, SecretStore};
use crate::sync_engine::keys::{FileKeyStore, KeyStore, plain_account};
use crate::sync_engine::store::durable::Durable;

pub const FORK_BUNDLE_ID: &str = "com.alecramos.ardiafork";
pub const OLD_FOLDER: &str = "Ardia Fork";
pub const MARKER_FILE: &str = "fork-imported.json";
pub const STAGING_DIR: &str = ".partial-fork-import";
pub const TEST_SOURCE_ENV: &str = "ARDIA_TEST_FORK_SOURCE";
pub const MARKER_VERSION: u64 = 1;
pub const REFUSED_EXIT: i32 = 6;
pub const SYNC_KEY_PREFIX: &str = "sync-key-";
pub const MAX_DEPTH: usize = 64;
pub const MAX_ACCOUNTS_FILE: u64 = 1024 * 1024;
pub const ENGINE_CACHES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "GrShaderCache",
    "GraphiteDawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
];

pub const BUSY_TITLE: &str = "Quit the old Ardia Fork first";
pub const BUSY_DETAIL: &str = "The old Ardia Fork is still open, so its tabs, profiles and settings can't be brought over yet. Quit it, then open Ardia Fork again. Nothing was changed.";
pub const FAILED_TITLE: &str = "Ardia Fork couldn't bring over your data";
pub const FAILED_DETAIL: &str = "Your old data in the \u{201c}Ardia Fork\u{201d} folder wasn't changed. Check that your disk has free space, then open Ardia Fork again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Publishing,
    Done,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub files: usize,
    pub kept_in_target: Vec<String>,
    pub accounts: usize,
    pub sync_keys: usize,
    pub resumed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    AlreadyDone,
    OwnDataKept,
    NothingToImport,
    Imported(Imported),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    OldAppOpen { pid: u32 },
    Failed(String),
}

pub struct Secrets<'a> {
    pub accounts: &'a SecretStore,
    pub sync_keys: &'a dyn KeyStore,
}

pub fn source_for(
    bundle_id: Option<&str>,
    adopts: bool,
    test_hooks: bool,
    home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    if !adopts {
        return None;
    }
    if test_hooks && let Some(named) = env(TEST_SOURCE_ENV).filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(named));
    }
    if !cfg!(target_os = "macos") || bundle_id != Some(FORK_BUNDLE_ID) {
        return None;
    }
    Some(home?.join("Library/Application Support").join(OLD_FOLDER))
}

pub fn holds_own_data(target: &Path) -> io::Result<bool> {
    Ok(crate::adopt::holds_a_session(target)?
        || is_file(&target.join(crate::adopt::ADOPTED_FILE))?
        || is_file(&target.join(crate::adopt::ENGINE_DIR).join("Local State"))?)
}

pub fn marker_phase(target: &Path) -> Option<Phase> {
    let bytes = std::fs::read(target.join(MARKER_FILE)).ok()?;
    let marker: Value = serde_json::from_slice(&bytes).ok()?;
    if marker["version"].as_u64() != Some(MARKER_VERSION) {
        return None;
    }
    match marker["phase"].as_str()? {
        "publishing" => Some(Phase::Publishing),
        "done" => Some(Phase::Done),
        _ => None,
    }
}

pub fn import(
    source: &Path,
    target: &Path,
    secrets: &Secrets,
    fs: &dyn Durable,
    engine_keychain: &str,
) -> Result<Outcome, Problem> {
    let failed = |problem: io::Error| Problem::Failed(problem.to_string());
    match marker_phase(target) {
        Some(Phase::Done) => return Ok(Outcome::AlreadyDone),
        Some(Phase::Publishing) => {
            return publish(source, target, secrets, fs, engine_keychain, 0, true).map_err(failed);
        }
        None => {}
    }
    if holds_own_data(target).map_err(failed)? {
        finish(fs, target, source, "ownDataKept", None, engine_keychain).map_err(failed)?;
        return Ok(Outcome::OwnDataKept);
    }
    if !is_dir(source).map_err(failed)? {
        finish(fs, target, source, "nothing", None, engine_keychain).map_err(failed)?;
        return Ok(Outcome::NothingToImport);
    }
    if let Some(pid) = crate::adopt::engine_lock_holder(source) {
        return Err(Problem::OldAppOpen { pid });
    }
    let staging = target.join(STAGING_DIR);
    let copied = stage(source, &staging, fs).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&staging);
    });
    let files = copied.map_err(failed)?;
    write_marker(
        fs,
        target,
        &json!({
            "version": MARKER_VERSION,
            "phase": "publishing",
            "source": source.to_string_lossy(),
            "files": files,
        }),
    )
    .map_err(failed)?;
    publish(source, target, secrets, fs, engine_keychain, files, false).map_err(failed)
}

fn stage(source: &Path, staging: &Path, fs: &dyn Durable) -> io::Result<usize> {
    match std::fs::symlink_metadata(staging) {
        Ok(_) => std::fs::remove_dir_all(staging)?,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => {}
        Err(problem) => return Err(problem),
    }
    std::fs::create_dir(staging)?;
    let mut files = 0;
    copy_tree(source, staging, 0, false, &mut files)?;
    fs.fsync_dir(staging)?;
    Ok(files)
}

fn left_behind(name: &str, depth: usize, in_engine: bool, is_dir: bool) -> bool {
    if depth == 0
        && (name == crate::secrets::ISOLATED_FILE
            || name.starts_with(SYNC_KEY_PREFIX)
            || name == MARKER_FILE
            || name == STAGING_DIR
            || name == crate::instance::LOCK_FILE)
    {
        return true;
    }
    in_engine && is_dir && ENGINE_CACHES.contains(&name)
}

fn copy_tree(
    from: &Path,
    to: &Path,
    depth: usize,
    in_engine: bool,
    files: &mut usize,
) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(io::Error::other(format!(
            "{} is more than {MAX_DEPTH} folders deep",
            from.display()
        )));
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let shown = name.to_string_lossy();
        if left_behind(&shown, depth, in_engine, kind.is_dir()) {
            continue;
        }
        let into = to.join(&name);
        if kind.is_dir() {
            std::fs::create_dir(&into)?;
            std::fs::set_permissions(&into, entry.metadata()?.permissions())?;
            let engine = in_engine || (depth == 0 && name == crate::adopt::ENGINE_DIR);
            copy_tree(&entry.path(), &into, depth + 1, engine, files)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &into)?;
            *files += 1;
        }
    }
    Ok(())
}

fn publish(
    source: &Path,
    target: &Path,
    secrets: &Secrets,
    fs: &dyn Durable,
    engine_keychain: &str,
    files: usize,
    resumed: bool,
) -> io::Result<Outcome> {
    let staging = target.join(STAGING_DIR);
    let mut kept_in_target = Vec::new();
    if is_dir(&staging)? {
        merge(&staging, target, Path::new(""), &mut kept_in_target)?;
        fs.fsync_dir(target)?;
        std::fs::remove_dir_all(&staging)?;
    }
    let accounts = import_accounts(source, secrets.accounts)?;
    let sync_keys = import_sync_keys(source, secrets.sync_keys)?;
    let imported = Imported {
        files,
        kept_in_target,
        accounts,
        sync_keys,
        resumed,
    };
    finish(
        fs,
        target,
        source,
        "imported",
        Some(&imported),
        engine_keychain,
    )?;
    Ok(Outcome::Imported(imported))
}

fn merge(
    staged: &Path,
    target: &Path,
    relative: &Path,
    kept_in_target: &mut Vec<String>,
) -> io::Result<()> {
    for entry in std::fs::read_dir(staged)? {
        let entry = entry?;
        let name = entry.file_name();
        let into = target.join(&name);
        match std::fs::symlink_metadata(&into) {
            Err(problem) if problem.kind() == io::ErrorKind::NotFound => {
                std::fs::rename(entry.path(), &into)?;
            }
            Err(problem) => return Err(problem),
            Ok(meta) if meta.file_type().is_dir() && entry.file_type()?.is_dir() => {
                merge(&entry.path(), &into, &relative.join(&name), kept_in_target)?;
            }
            Ok(_) => kept_in_target.push(relative.join(&name).to_string_lossy().into_owned()),
        }
    }
    Ok(())
}

fn import_accounts(source: &Path, accounts: &SecretStore) -> io::Result<usize> {
    let path = source.join(crate::secrets::ISOLATED_FILE);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_file() => meta,
        Ok(_) => return Ok(0),
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(problem) => return Err(problem),
    };
    if meta.len() > MAX_ACCOUNTS_FILE {
        return Err(io::Error::other(format!(
            "{} is over {MAX_ACCOUNTS_FILE} bytes",
            path.display()
        )));
    }
    let saved: BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(&path)?).map_err(|problem| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} isn't readable: {problem}", path.display()),
            )
        })?;
    let mut imported = 0;
    for (account, secret) in &saved {
        match accounts.read(account) {
            SecretRead::Found(_) => {}
            SecretRead::Missing if accounts.set(account, secret) => imported += 1,
            _ => {
                return Err(io::Error::other(format!(
                    "couldn't keep the connected account {account}"
                )));
            }
        }
    }
    Ok(imported)
}

fn import_sync_keys(source: &Path, keys: &dyn KeyStore) -> io::Result<usize> {
    let old = FileKeyStore::new(source);
    let mut imported = 0;
    let entries = match std::fs::read_dir(source) {
        Ok(entries) => entries,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(problem) => return Err(problem),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(account) = name
            .to_str()
            .and_then(|name| name.strip_prefix(SYNC_KEY_PREFIX))
            .filter(|account| plain_account(account))
        else {
            continue;
        };
        if !entry.file_type()?.is_file() || keys.load(account).is_some() {
            continue;
        }
        let Some(secret) = old.load(account) else {
            return Err(io::Error::other(format!(
                "couldn't read the sync key {account}"
            )));
        };
        if !keys.save(&secret, account) {
            return Err(io::Error::other(format!(
                "couldn't keep the sync key {account}"
            )));
        }
        imported += 1;
    }
    Ok(imported)
}

fn finish(
    fs: &dyn Durable,
    target: &Path,
    source: &Path,
    outcome: &str,
    imported: Option<&Imported>,
    engine_keychain: &str,
) -> io::Result<()> {
    let mut marker = json!({
        "version": MARKER_VERSION,
        "phase": "done",
        "outcome": outcome,
        "source": source.to_string_lossy(),
        "at": now_ms(),
        "app": crate::cli::current_app_version(),
    });
    if let Some(imported) = imported {
        marker["files"] = imported.files.into();
        marker["keptInTarget"] = imported.kept_in_target.clone().into();
        marker["accounts"] = imported.accounts.into();
        marker["syncKeys"] = imported.sync_keys.into();
        marker["resumed"] = imported.resumed.into();
        marker["engineKeychain"] = json!({ "old": "mock", "new": engine_keychain });
    }
    write_marker(fs, target, &marker)
}

fn write_marker(fs: &dyn Durable, target: &Path, marker: &Value) -> io::Result<()> {
    let staging = target.join(format!(".{MARKER_FILE}.partial"));
    std::fs::write(&staging, serde_json::to_vec_pretty(marker)?)?;
    fs.fsync(&staging)?;
    std::fs::rename(&staging, target.join(MARKER_FILE))?;
    fs.fsync_dir(target)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

fn is_dir(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_dir()),
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(problem) => Err(problem),
    }
}

fn is_file(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_file()),
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(problem) => Err(problem),
    }
}

pub fn run_at_launch(
    config: &crate::cli::LaunchConfig,
    adopts: bool,
    test_hooks: bool,
) -> Option<i32> {
    let env = |name: &str| std::env::var(name).ok();
    let home = env("HOME").map(PathBuf::from);
    let source = source_for(
        crate::cli::main_bundle_id().as_deref(),
        adopts,
        test_hooks,
        home.as_deref(),
        &env,
    )?;
    let accounts = SecretStore::for_instance(Some(&config.data_dir), config.scratch);
    let sync_keys = crate::sync_engine::keys::store_for(&config.data_dir, config.scratch);
    let engine_keychain = if config.launch_options().mock_keychain {
        "mock"
    } else {
        "login"
    };
    let secrets = Secrets {
        accounts: &accounts,
        sync_keys: sync_keys.as_ref(),
    };
    match import(
        &source,
        &config.data_dir,
        &secrets,
        &crate::sync_engine::store::durable::RealFs,
        engine_keychain,
    ) {
        Ok(Outcome::Imported(imported)) => {
            log::info!(
                "brought {} files, {} connected accounts and {} sync keys over from {} (left {:?} as they were here){}",
                imported.files,
                imported.accounts,
                imported.sync_keys,
                source.display(),
                imported.kept_in_target,
                if engine_keychain == "mock" {
                    ""
                } else {
                    "; the old folder's cookies and saved passwords were sealed with the mock keychain, which this signed build doesn't use"
                }
            );
            None
        }
        Ok(outcome) => {
            log::info!("{} not brought over: {outcome:?}", source.display());
            None
        }
        Err(Problem::OldAppOpen { pid }) => {
            log::error!(
                "the old app (pid {pid}) still holds {}; not starting",
                source.display()
            );
            Some(refuse(BUSY_TITLE, BUSY_DETAIL, config.background))
        }
        Err(Problem::Failed(problem)) => {
            log::error!("couldn't bring {} over: {problem}", source.display());
            Some(refuse(
                FAILED_TITLE,
                &format!("{problem}\n\n{FAILED_DETAIL}"),
                config.background,
            ))
        }
    }
}

fn refuse(title: &str, detail: &str, background: bool) -> i32 {
    crate::adopt::note_start_failure(title, detail);
    if !background {
        crate::adopt::alert(title, detail);
    }
    REFUSED_EXIT
}

#[cfg(test)]
mod tests;
