use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub const VERSION: u64 = 1;
pub const FOLDER: &str = "crawler";
pub const FILE: &str = "status.json";

pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER).join(FILE)
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn iso(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

pub fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

pub fn status_file(pid: u32, started_at: &str, rules_version: &str, profiles: Value) -> Value {
    json!({
        "version": VERSION,
        "pid": pid,
        "startedAt": started_at,
        "rulesVersion": rules_version,
        "profiles": profiles,
    })
}

#[cfg(unix)]
pub fn write_atomically(data_dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
    let folder = data_dir.join(FOLDER);
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Ok(()) => {}
        Err(problem) if problem.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(problem) => return Err(problem),
    }
    let meta = std::fs::symlink_metadata(&folder)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other(
            "the crawler status folder isn't a plain folder",
        ));
    }
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
    let target = folder.join(FILE);
    let staged = folder.join(format!("{FILE}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&staged)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&staged, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

#[cfg(not(unix))]
pub fn write_atomically(data_dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let folder = data_dir.join(FOLDER);
    std::fs::create_dir_all(&folder)?;
    let staged = folder.join(format!("{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, folder.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_utc_iso_8601() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_795_000_000), "2026-11-18T11:06:40Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[cfg(unix)]
    #[test]
    fn the_status_file_is_private_and_replaced_whole() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("scratch");
        write_atomically(dir.path(), b"{\"a\":1}").expect("first");
        write_atomically(dir.path(), b"{\"b\":2}").expect("second");
        let path = path_in(dir.path());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{\"b\":2}");
        let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&dir.path().join(FOLDER)), 0o700);
        let leftovers: Vec<_> = std::fs::read_dir(dir.path().join(FOLDER))
            .expect("list")
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_status_folder_is_refused() {
        let dir = tempfile::tempdir().expect("scratch");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join(FOLDER)).expect("link");
        assert!(write_atomically(dir.path(), b"{}").is_err());
        assert!(!elsewhere.path().join(FILE).exists());
    }
}
