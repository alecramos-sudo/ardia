use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const SITE_STORAGE: [&str; 42] = [
    "Service Worker",
    "IndexedDB",
    "Local Storage",
    "Session Storage",
    "Sessions",
    "Cookies",
    "Network",
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "Shared Storage",
    "SharedStorage",
    "Shared Dictionary",
    "File System",
    "WebStorage",
    "blob_storage",
    "databases",
    "Storage",
    "Trust Tokens",
    "DIPS",
    "Platform Notifications",
    "Reporting and NEL",
    "TransportSecurity",
    "Network Persistent State",
    "Site Characteristics Database",
    "BudgetDatabase",
    "Download Service",
    "PersistentOriginTrials",
    "SCT Auditing Pending Reports",
    "Interest Groups",
    "Attribution Reporting",
    "Aggregation Service",
    "Conversions",
    "Private Aggregation",
    "Federated Credential Management",
    "Background Fetch",
    "Background Sync",
    "Sessions_Encrypted",
    "heavy_ad_intervention_opt_out.db",
    "Network Action Predictor",
];

fn base_name(name: &str) -> &str {
    ["-journal", "-wal", "-shm"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name)
}

pub fn is_site_storage(name: &str) -> bool {
    SITE_STORAGE.contains(&base_name(name))
}

pub fn is_profile_folder(name: &str) -> bool {
    name == "Default" || name.starts_with("Profile ")
}

fn single_component(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', ':', '\0'])
}

fn is_plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn resolves_inside(directory: &Path, root: &Path, rest: &str) -> bool {
    match (fs::canonicalize(root), fs::canonicalize(directory)) {
        (Ok(root), Ok(directory)) => directory == root.join(rest),
        _ => false,
    }
}

fn wipe_directory(directory: &Path) -> Result<usize, String> {
    let entries = fs::read_dir(directory).map_err(|problem| {
        format!(
            "can't list {} ({problem})",
            directory.file_name().map_or_else(
                || directory.display().to_string(),
                |name| name.to_string_lossy().into_owned()
            )
        )
    })?;
    let mut removed = 0;
    for entry in entries {
        let entry = entry.map_err(|problem| format!("can't list a folder ({problem})"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_site_storage(&name) {
            continue;
        }
        let path = entry.path();
        let gone = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(problem) if problem.kind() == ErrorKind::NotFound => Ok(()),
            Err(problem) => Err(problem),
        };
        match gone {
            Ok(()) => removed += 1,
            Err(_) if !exists(&path) => removed += 1,
            Err(problem) => return Err(format!("can't remove {name} ({problem})")),
        }
    }
    Ok(removed)
}

pub fn cache_twin(directory: &Path, home: Option<&Path>) -> Option<(PathBuf, PathBuf)> {
    let home = home?;
    let support = home.join("Library/Application Support");
    let suffix = directory.strip_prefix(&support).ok()?;
    let caches = home.join("Library/Caches");
    Some((caches.join(suffix), caches))
}

pub fn wipe_profile(chromium: &Path, name: &str, home: Option<&Path>) -> Result<usize, String> {
    if !single_component(name) {
        return Err(format!("\"{name}\" isn't a profile folder name"));
    }
    if !is_plain_directory(chromium) {
        return Err("the data folder isn't a plain directory".into());
    }
    let directory = chromium.join(name);
    if !exists(&directory) {
        return Ok(0);
    }
    if !is_plain_directory(&directory) || !resolves_inside(&directory, chromium, name) {
        return Err(format!(
            "{name} isn't a plain directory inside the data folder"
        ));
    }
    let mut removed = wipe_directory(&directory)?;
    if let Some((twin, caches)) = cache_twin(&directory, home)
        && exists(&twin)
    {
        let suffix = twin
            .strip_prefix(&caches)
            .map(|rest| rest.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !is_plain_directory(&twin) || !resolves_inside(&twin, &caches, &suffix) {
            return Err(format!(
                "the cache folder of {name} isn't a plain directory"
            ));
        }
        removed += wipe_directory(&twin)?;
    }
    Ok(removed)
}

pub fn wipe_before_launch(chromium: &Path, home: Option<&Path>) -> Result<usize, String> {
    if !exists(chromium) {
        return Ok(0);
    }
    if !is_plain_directory(chromium) {
        return Err("the data folder isn't a plain directory".into());
    }
    let entries = fs::read_dir(chromium)
        .map_err(|problem| format!("can't list the data folder ({problem})"))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|problem| format!("can't list the data folder ({problem})"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_profile_folder(&name) {
            names.push(name);
        }
    }
    names.sort();
    let mut removed = 0;
    for name in names {
        let wiped = wipe_profile(chromium, &name, home)?;
        if wiped > 0 {
            log::info!(
                "[crawler] crawler instance profile \"{name}\": {wiped} site storage items wiped before the engine loads it"
            );
        }
        removed += wiped;
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(profile: &Path) {
        fs::create_dir_all(profile.join("Service Worker/CacheStorage")).expect("sw");
        fs::create_dir_all(profile.join("IndexedDB")).expect("idb");
        fs::write(profile.join("Cookies"), b"c").expect("cookies");
        fs::write(profile.join("Cookies-journal"), b"j").expect("journal");
        fs::write(profile.join("Preferences"), b"{}").expect("prefs");
        fs::create_dir_all(profile.join("Extensions")).expect("extensions");
    }

    #[test]
    fn every_profile_folder_loses_its_site_storage_and_keeps_the_rest() {
        let dir = tempfile::tempdir().expect("scratch");
        let chromium = dir.path().join("Chromium");
        for name in ["Default", "Profile 1"] {
            seed(&chromium.join(name));
        }
        seed(&chromium.join("System Profile"));
        let removed = wipe_before_launch(&chromium, None).expect("wiped");
        assert_eq!(removed, 8);
        for name in ["Default", "Profile 1"] {
            let profile = chromium.join(name);
            for gone in ["Service Worker", "IndexedDB", "Cookies", "Cookies-journal"] {
                assert!(!profile.join(gone).exists(), "{name}/{gone}");
            }
            assert!(profile.join("Preferences").exists());
            assert!(profile.join("Extensions").exists());
        }
        assert!(chromium.join("System Profile/Cookies").exists());
    }

    #[test]
    fn a_fresh_data_folder_has_nothing_to_wipe() {
        let dir = tempfile::tempdir().expect("scratch");
        assert_eq!(
            wipe_before_launch(&dir.path().join("Chromium"), None),
            Ok(0)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_folder_that_is_a_link_refuses_the_launch() {
        let dir = tempfile::tempdir().expect("scratch");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        seed(elsewhere.path());
        let chromium = dir.path().join("Chromium");
        fs::create_dir_all(&chromium).expect("chromium");
        std::os::unix::fs::symlink(elsewhere.path(), chromium.join("Default")).expect("link");
        let problem = wipe_before_launch(&chromium, None).expect_err("refused");
        assert!(problem.contains("isn't a plain directory"), "{problem}");
        assert!(elsewhere.path().join("Cookies").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_data_folder_that_is_a_link_refuses_the_launch() {
        let dir = tempfile::tempdir().expect("scratch");
        let elsewhere = tempfile::tempdir().expect("elsewhere");
        seed(&elsewhere.path().join("Default"));
        let chromium = dir.path().join("Chromium");
        std::os::unix::fs::symlink(elsewhere.path(), &chromium).expect("link");
        assert!(wipe_before_launch(&chromium, None).is_err());
        assert!(elsewhere.path().join("Default/Cookies").exists());
    }

    #[test]
    fn names_that_are_not_one_path_component_are_refused() {
        let dir = tempfile::tempdir().expect("scratch");
        for bad in ["", ".", "..", "a/b", "a:b"] {
            assert!(wipe_profile(dir.path(), bad, None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_cache_twin_is_only_for_folders_under_application_support() {
        let home = Path::new("/Users/someone");
        let inside = home.join("Library/Application Support/Ardia/Chromium/Default");
        assert_eq!(
            cache_twin(&inside, Some(home)).map(|(twin, _)| twin),
            Some(home.join("Library/Caches/Ardia/Chromium/Default"))
        );
        assert_eq!(
            cache_twin(Path::new("/tmp/scratch/Default"), Some(home)),
            None
        );
        assert_eq!(cache_twin(&inside, None), None);
    }
}
