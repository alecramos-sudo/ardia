use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "extension";

fn plain_folder(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(format!("{} isn't a plain folder", path.display())),
        Err(problem) => Err(format!("{} can't be read ({problem})", path.display())),
    }
}

#[cfg(unix)]
fn make_private_folder(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(problem) if problem.kind() == ErrorKind::AlreadyExists => {}
        Err(problem) => {
            return Err(format!("{} can't be made ({problem})", path.display()));
        }
    }
    plain_folder(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|problem| format!("{} can't be made private ({problem})", path.display()))
}

#[cfg(not(unix))]
fn make_private_folder(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|problem| format!("{} can't be made ({problem})", path.display()))?;
    plain_folder(path)
}

fn copy_tree(from: &Path, to: &Path) -> Result<usize, String> {
    make_private_folder(to)?;
    let entries = fs::read_dir(from)
        .map_err(|problem| format!("{} can't be listed ({problem})", from.display()))?;
    let mut copied = 0;
    for entry in entries {
        let entry =
            entry.map_err(|problem| format!("{} can't be listed ({problem})", from.display()))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let meta = fs::symlink_metadata(&source)
            .map_err(|problem| format!("{} can't be read ({problem})", source.display()))?;
        if meta.is_dir() {
            copied += copy_tree(&source, &target)?;
        } else if meta.is_file() {
            fs::copy(&source, &target)
                .map_err(|problem| format!("{} can't be copied ({problem})", source.display()))?;
            copied += 1;
        } else {
            return Err(format!(
                "{} is neither a file nor a folder",
                source.display()
            ));
        }
    }
    Ok(copied)
}

pub fn stage(source: &Path, data_dir: &Path) -> Result<PathBuf, String> {
    plain_folder(source)?;
    let crawler = data_dir.join(super::status::FOLDER);
    make_private_folder(&crawler)?;
    let staged = crawler.join(FOLDER);
    match fs::symlink_metadata(&staged) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(&staged).map_err(|problem| {
            format!("the old copy of the crawler extension can't be removed ({problem})")
        })?,
        Ok(_) => {
            return Err(format!("{} isn't a plain folder", staged.display()));
        }
        Err(problem) if problem.kind() == ErrorKind::NotFound => {}
        Err(problem) => {
            return Err(format!("{} can't be read ({problem})", staged.display()));
        }
    }
    let copied = copy_tree(source, &staged)?;
    if !staged.join("manifest.json").is_file() {
        return Err("the crawler extension has no manifest.json".into());
    }
    log::info!(
        "[crawler] the crawler extension ({copied} files) is staged in the data folder, where Chromium can index its rulesets"
    );
    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled(root: &Path) -> PathBuf {
        let ext = root.join("bundle/ardia-crawler");
        fs::create_dir_all(ext.join("rules")).expect("dirs");
        fs::write(ext.join("manifest.json"), "{}").expect("manifest");
        fs::write(ext.join("rules/trackers.json"), "[]").expect("rules");
        ext
    }

    #[test]
    fn the_extension_is_copied_into_a_private_folder_and_a_stale_copy_goes() {
        let dir = tempfile::tempdir().expect("scratch");
        let source = bundled(dir.path());
        let data = dir.path().join("data");
        fs::create_dir_all(data.join("crawler/extension/_metadata")).expect("stale");
        fs::write(data.join("crawler/extension/_metadata/old"), "x").expect("stale file");
        let staged = stage(&source, &data).expect("staged");
        assert_eq!(staged, data.join("crawler/extension"));
        assert!(staged.join("manifest.json").is_file());
        assert!(staged.join("rules/trackers.json").is_file());
        assert!(!staged.join("_metadata").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&staged).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_refused_in_the_source_and_in_place_of_the_copy() {
        let dir = tempfile::tempdir().expect("scratch");
        let source = bundled(dir.path());
        std::os::unix::fs::symlink("/etc/hosts", source.join("rules/linked.json")).expect("link");
        let data = dir.path().join("data");
        assert!(stage(&source, &data).is_err());
        fs::remove_file(source.join("rules/linked.json")).expect("unlink");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        fs::create_dir_all(data.join("crawler")).expect("crawler");
        std::os::unix::fs::symlink(elsewhere.path(), data.join("crawler/extension")).expect("link");
        assert!(stage(&source, &data).is_err());
        assert!(
            fs::read_dir(elsewhere.path())
                .expect("list")
                .next()
                .is_none()
        );
    }
}
