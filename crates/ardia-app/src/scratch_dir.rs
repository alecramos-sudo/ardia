use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::cli::LaunchConfig;

pub const LINK_DEPTH: usize = 3;
pub const ENTRIES_CHECKED: usize = 4096;
pub const REFUSED_EXIT: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    InsideInstalled,
    NotCreated,
    NotAFolder,
    ResolvesInsideInstalled,
    HoldsEscapingLink,
    ChromiumEscapes,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::InsideInstalled => "it is this app's own data folder or inside it",
            Refusal::NotCreated => "it couldn't be created",
            Refusal::NotAFolder => "it isn't a folder",
            Refusal::ResolvesInsideInstalled => {
                "it resolves to this app's own data folder or inside it"
            }
            Refusal::HoldsEscapingLink => {
                "it holds a symlink into this app's own data folder or to a folder outside the scratch folder"
            }
            Refusal::ChromiumEscapes => {
                "its Chromium folder now leads into this app's own data folder or to a folder outside the scratch folder"
            }
        }
    }
}

pub fn refusal_message(requested: &Path, refusal: Refusal) -> String {
    format!(
        "Ardia won't use {} as a scratch data folder: {}. Give it a folder of its own, outside the app's data folder.",
        requested.display(),
        refusal.reason()
    )
}

pub fn installed_data_dir() -> PathBuf {
    let env = |name: &str| std::env::var(name).ok();
    crate::cli::default_data_dir(env("HOME").map(PathBuf::from).as_deref(), &env)
}

pub fn claim_launch(mut config: LaunchConfig, installed: &Path) -> Result<LaunchConfig, String> {
    if !config.scratch {
        return Ok(config);
    }
    match claim(&config.data_dir, installed) {
        Ok(claimed) => {
            config.data_dir = claimed;
            Ok(config)
        }
        Err(refusal) => Err(refusal_message(&config.data_dir, refusal)),
    }
}

pub fn chromium_refusal(config: &LaunchConfig, installed: &Path) -> Option<String> {
    let chromium = config.chromium_data_dir();
    (config.scratch && escapes(&chromium, &config.data_dir, installed))
        .then(|| refusal_message(&config.data_dir, Refusal::ChromiumEscapes))
}

pub fn claim(requested: &Path, installed: &Path) -> Result<PathBuf, Refusal> {
    if at_or_inside(requested, installed) {
        return Err(Refusal::InsideInstalled);
    }
    if !create_missing_folders(requested) {
        return Err(Refusal::NotCreated);
    }
    let claimed = fs::canonicalize(requested).map_err(|_| Refusal::NotAFolder)?;
    if !fs::metadata(&claimed).is_ok_and(|meta| meta.is_dir()) {
        return Err(Refusal::NotAFolder);
    }
    if at_or_inside(&claimed, installed) {
        return Err(Refusal::ResolvesInsideInstalled);
    }
    if holds_escaping_link(&claimed, installed) {
        return Err(Refusal::HoldsEscapingLink);
    }
    Ok(claimed)
}

pub fn escapes(entry: &Path, root: &Path, installed: &Path) -> bool {
    if at_or_inside(entry, installed) {
        return true;
    }
    if !fs::symlink_metadata(entry).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return false;
    }
    linked_folder(entry).is_some_and(|linked| !at_or_inside(&linked, root))
}

fn physical_path(path: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(path).ok()?;
    let components: Vec<Component> = absolute.components().collect();
    for split in (1..=components.len()).rev() {
        let existing: PathBuf = components[..split].iter().collect();
        match fs::canonicalize(&existing) {
            Ok(mut physical) => {
                for component in &components[split..] {
                    match component {
                        Component::ParentDir => {
                            physical.pop();
                        }
                        Component::Normal(name) => physical.push(name),
                        _ => {}
                    }
                }
                return Some(physical);
            }
            Err(problem) if problem.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        }
    }
    None
}

fn same_name(a: &Path, b: &Path) -> bool {
    if ardia_platform::OsKind::current().is_mac() {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[cfg(unix)]
fn same_file(path: &Path, target: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).is_ok_and(|meta| meta.dev() == target.dev() && meta.ino() == target.ino())
}

#[cfg(not(unix))]
fn same_file(_path: &Path, _target: &fs::Metadata) -> bool {
    false
}

fn at_or_inside(path: &Path, directory: &Path) -> bool {
    let Some(physical) = physical_path(path) else {
        return true;
    };
    let physical_directory = physical_path(directory).unwrap_or_else(|| directory.to_path_buf());
    let target = fs::metadata(directory).ok();
    physical.ancestors().any(|ancestor| {
        same_name(ancestor, &physical_directory)
            || target
                .as_ref()
                .is_some_and(|target| same_file(ancestor, target))
    })
}

fn link_reaches(link: &Path, directory: &Path) -> bool {
    let Ok(target) = fs::read_link(link) else {
        return true;
    };
    let destination = if target.is_absolute() {
        target
    } else {
        link.parent()
            .map_or(target.clone(), |parent| parent.join(&target))
    };
    at_or_inside(&destination, directory)
}

fn linked_folder(link: &Path) -> Option<PathBuf> {
    fs::metadata(link)
        .ok()
        .filter(fs::Metadata::is_dir)
        .and_then(|_| fs::canonicalize(link).ok())
}

fn holds_escaping_link(root: &Path, installed: &Path) -> bool {
    let mut level = vec![root.to_path_buf()];
    let mut listed: HashSet<PathBuf> = HashSet::from([root.to_path_buf()]);
    let mut checked = 0usize;
    for _ in 0..LINK_DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            let Ok(listing) = fs::read_dir(folder) else {
                continue;
            };
            for entry in listing.flatten() {
                checked += 1;
                if checked > ENTRIES_CHECKED {
                    return false;
                }
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.is_dir() {
                    if listed.insert(path.clone()) {
                        next.push(path);
                    }
                } else if meta.file_type().is_symlink() {
                    if link_reaches(&path, installed) {
                        return true;
                    }
                    if let Some(linked) = linked_folder(&path) {
                        if !at_or_inside(&linked, root) {
                            return true;
                        }
                        if listed.insert(linked.clone()) {
                            next.push(linked);
                        }
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    false
}

fn create_folder(path: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn create_missing_folders(path: &Path) -> bool {
    let Ok(absolute) = std::path::absolute(path) else {
        return false;
    };
    let components: Vec<Component> = absolute.components().collect();
    let mut first_missing = components.len();
    while first_missing > 0 {
        let existing: PathBuf = components[..first_missing].iter().collect();
        match fs::symlink_metadata(&existing) {
            Ok(_) => break,
            Err(problem) if problem.kind() == ErrorKind::NotFound => first_missing -= 1,
            Err(_) => return false,
        }
    }
    let mut existing: PathBuf = components[..first_missing].iter().collect();
    for component in &components[first_missing..] {
        existing.push(component);
        match create_folder(&existing) {
            Ok(()) => {}
            Err(problem) if problem.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return false,
        }
    }
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        installed: PathBuf,
    }

    impl Fixture {
        fn new() -> Fixture {
            let temp = tempfile::tempdir().expect("temp");
            let root = fs::canonicalize(temp.path()).expect("root");
            let installed = root.join("Application Support/com.example.browser");
            let fixture = Fixture {
                _temp: temp,
                root,
                installed,
            };
            fixture.dir(&fixture.installed("Chromium/Default"));
            fixture.file(&fixture.installed("Chromium/Default/Cookies"));
            fixture.file(&fixture.installed("session.json"));
            fixture.file(&fixture.installed("Connected Accounts.json"));
            fixture.dir(&fixture.path("scratch"));
            fixture.dir(&fixture.path("elsewhere/Chromium/Default"));
            fixture.link(&fixture.path("to-installed"), &fixture.installed);
            fixture.link(&fixture.path("to-chromium"), &fixture.installed("Chromium"));
            fixture.link(
                &fixture.path("to-application-support"),
                &fixture.path("Application Support"),
            );
            fixture.link(
                &fixture.path("hop/back-out"),
                &fixture.path("Application Support"),
            );
            fixture
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.root.join(relative)
        }

        fn installed(&self, relative: &str) -> PathBuf {
            self.installed.join(relative)
        }

        fn dir(&self, path: &Path) {
            fs::create_dir_all(path).expect("dir");
        }

        fn file(&self, path: &Path) {
            self.dir(path.parent().expect("parent"));
            fs::write(path, b"").expect("file");
        }

        fn link(&self, link: &Path, target: &Path) {
            self.dir(link.parent().expect("parent"));
            symlink(target, link).expect("link");
        }

        fn scratch_with_link(&self, name: &str, inside: &str, target: &Path) -> PathBuf {
            let scratch = self.path("linked").join(name);
            self.dir(&scratch);
            self.link(&scratch.join(inside), target);
            scratch
        }

        fn refused(&self, requested: &Path) -> bool {
            claim(requested, &self.installed).is_err()
        }

        fn accepted(&self, requested: &Path) -> bool {
            claim(requested, &self.installed).is_ok()
        }
    }

    #[test]
    fn the_installed_folder_and_anything_inside_it_are_refused() {
        let f = Fixture::new();
        assert_eq!(
            claim(&f.installed, &f.installed),
            Err(Refusal::InsideInstalled)
        );
        let mut slashed = f.installed.clone().into_os_string();
        slashed.push("/");
        assert!(f.refused(Path::new(&slashed)));
        assert!(f.refused(&f.installed("Chromium")));
        assert!(f.refused(&f.installed("not/made/yet")));
        assert!(
            !f.installed("not").exists(),
            "a refused folder is never made"
        );
        assert!(f.refused(&f.path("to-installed")));
        assert!(f.refused(&f.path("to-chromium")));
        assert!(f.refused(&f.path("to-application-support/com.example.browser")));
        assert!(f.refused(&f.path("to-application-support/com.example.browser/scratch")));
        assert!(f.refused(&f.path("hop/back-out/com.example.browser")));
        assert!(f.refused(&f.path("scratch/../Application Support/com.example.browser")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn case_and_the_data_volume_firmlink_do_not_hide_the_installed_folder() {
        let f = Fixture::new();
        let upper = PathBuf::from(f.installed.to_string_lossy().to_uppercase());
        assert!(f.refused(&upper));
        let firmlinked = Path::new("/System/Volumes/Data").join(
            f.installed
                .strip_prefix("/")
                .expect("absolute installed folder"),
        );
        if firmlinked.exists() {
            assert!(f.refused(&firmlinked));
        }
    }

    #[test]
    fn links_into_the_installed_folder_are_refused_at_every_level() {
        let f = Fixture::new();
        for (name, inside, target) in [
            ("chromium", "Chromium", f.installed("Chromium")),
            (
                "profile",
                "Chromium/Default",
                f.installed("Chromium/Default"),
            ),
            (
                "cookies",
                "Chromium/Default/Cookies",
                f.installed("Chromium/Default/Cookies"),
            ),
            ("session", "session.json", f.installed("session.json")),
            (
                "secrets",
                "Connected Accounts.json",
                f.installed("Connected Accounts.json"),
            ),
            ("dangling", "Chromium", f.installed("Chromium/Profile 9")),
            (
                "relative",
                "Chromium",
                PathBuf::from("../../Application Support/com.example.browser/Chromium"),
            ),
            (
                "through-parent",
                "Chromium",
                PathBuf::from("../../to-application-support/com.example.browser/Chromium"),
            ),
        ] {
            let scratch = f.scratch_with_link(name, inside, &target);
            assert_eq!(
                claim(&scratch, &f.installed),
                Err(Refusal::HoldsEscapingLink),
                "{name}"
            );
        }
    }

    #[test]
    fn a_folder_link_that_leaves_the_scratch_folder_is_refused() {
        let f = Fixture::new();
        assert!(f.refused(&f.scratch_with_link(
            "elsewhere",
            "Chromium",
            &f.path("elsewhere/Chromium")
        )));
        assert!(f.refused(&f.scratch_with_link(
            "to-parent",
            "Chromium/Default",
            &f.path("Application Support")
        )));
        let external = f.path("external/Chromium");
        f.dir(&external);
        f.link(&external.join("Default"), &f.installed("Chromium/Default"));
        assert!(f.refused(&f.scratch_with_link("chained", "Chromium", &external)));
        let deep = f.path("linked/deep");
        let buried = deep.join("a/b/c/Chromium");
        f.dir(&buried);
        f.link(&buried.join("Default"), &f.installed("Chromium/Default"));
        f.link(&deep.join("Chromium"), &buried);
        assert!(f.refused(&deep));
    }

    #[test]
    fn links_inside_the_scratch_folder_and_to_files_elsewhere_are_accepted() {
        let f = Fixture::new();
        let inside = f.path("linked/inside");
        f.dir(&inside.join("copies/Chromium/Default"));
        f.link(&inside.join("Chromium"), &inside.join("copies/Chromium"));
        f.link(&inside.join("loop"), &inside);
        f.file(&f.path("elsewhere/session.json"));
        f.link(
            &inside.join("session.json"),
            &f.path("elsewhere/session.json"),
        );
        assert!(f.accepted(&inside));
    }

    #[test]
    fn chromium_singleton_links_are_accepted_running_or_crashed() {
        let f = Fixture::new();
        let sockets = tempfile::Builder::new()
            .prefix("ardia-sd-")
            .tempdir_in("/tmp")
            .expect("socket folder");
        let socket = sockets.path().join("SingletonSocket");
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("socket");
        let scratch_with_singletons = |name: &str, socket_target: &Path| {
            let scratch = f.path("singleton").join(name);
            let chromium = scratch.join("Chromium");
            f.dir(&chromium.join("Default"));
            f.link(
                &chromium.join("SingletonLock"),
                Path::new("build-host.local-4242"),
            );
            f.link(
                &chromium.join("SingletonCookie"),
                Path::new("8231093497245364093"),
            );
            f.link(&chromium.join("SingletonSocket"), socket_target);
            scratch
        };
        let running = scratch_with_singletons("left-running", &socket);
        let claimed = claim(&running, &f.installed).expect("running singleton accepted");
        assert!(!escapes(&claimed.join("Chromium"), &claimed, &f.installed));
        let gone = Path::new("/tmp/ardia-sd-gone-folder/SingletonSocket");
        assert!(f.accepted(&scratch_with_singletons("crashed", gone)));
        drop(listener);
        drop(sockets);
        assert!(f.accepted(&running));
    }

    #[test]
    fn the_walk_stops_at_its_depth_and_entry_bounds() {
        let f = Fixture::new();
        assert_eq!(LINK_DEPTH, 3);
        assert!(f.accepted(&f.scratch_with_link(
            "past-depth",
            "Chromium/Default/Local Storage/leveldb",
            &f.installed("Chromium/Default")
        )));
        let crowded = f.path("crowded");
        f.dir(&crowded);
        for index in 0..ENTRIES_CHECKED {
            fs::write(crowded.join(format!("file-{index}")), b"").expect("file");
        }
        f.link(
            &crowded.join("Chromium/Default"),
            &f.installed("Chromium/Default"),
        );
        assert!(f.accepted(&crowded));
    }

    #[test]
    fn ordinary_scratch_folders_and_neighbours_are_accepted() {
        let f = Fixture::new();
        assert!(f.accepted(&f.path("scratch")));
        assert!(f.accepted(&f.path("scratch/data")));
        assert!(f.accepted(&f.path("elsewhere/not/made/yet")));
        assert!(f.accepted(&f.path("Application Support")));
        assert!(f.accepted(&f.path("Application Support/com.example.browser-other")));
        assert!(f.accepted(&f.path("Application Support/com.example")));
    }

    #[test]
    fn a_new_root_is_made_private_and_resolved_once() {
        let f = Fixture::new();
        let fresh = f.path("fresh/data");
        let claimed = claim(&fresh, &f.installed).expect("fresh");
        assert_eq!(claimed, fs::canonicalize(&fresh).expect("made"));
        for made in [&fresh, &f.path("fresh")] {
            let meta = fs::symlink_metadata(made).expect("made");
            assert!(meta.is_dir());
            assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        }
        f.link(&f.path("alias"), &f.path("elsewhere"));
        let claimed = claim(&f.path("alias"), &f.installed).expect("alias");
        assert_eq!(claimed, f.path("elsewhere"));
        fs::remove_file(f.path("alias")).expect("unlink");
        f.link(&f.path("alias"), &f.installed);
        assert_eq!(
            claimed,
            f.path("elsewhere"),
            "swapping the alias later changes nothing"
        );
    }

    #[test]
    fn a_file_is_not_a_scratch_folder() {
        let f = Fixture::new();
        f.file(&f.path("a-file"));
        assert_eq!(
            claim(&f.path("a-file"), &f.installed),
            Err(Refusal::NotAFolder)
        );
    }

    #[test]
    fn chromium_is_checked_again_just_before_launch() {
        let f = Fixture::new();
        let late = claim(&f.path("late"), &f.installed).expect("late");
        let chromium = late.join("Chromium");
        assert!(!escapes(&chromium, &late, &f.installed));
        symlink(f.installed("Chromium"), &chromium).expect("link");
        assert!(escapes(&chromium, &late, &f.installed));
        fs::remove_file(&chromium).expect("unlink");
        f.dir(&f.path("external/Chromium"));
        symlink(f.path("external/Chromium"), &chromium).expect("link");
        assert!(escapes(&chromium, &late, &f.installed));
        fs::remove_file(&chromium).expect("unlink");
        f.dir(&late.join("copies/Chromium"));
        symlink(late.join("copies/Chromium"), &chromium).expect("link");
        assert!(!escapes(&chromium, &late, &f.installed));
        fs::remove_file(&chromium).expect("unlink");
        symlink("nowhere-yet", &chromium).expect("link");
        assert!(!escapes(&chromium, &late, &f.installed));
    }

    #[test]
    fn a_missing_installed_folder_is_still_kept_apart() {
        let f = Fixture::new();
        let before_install =
            f.scratch_with_link("before-install", "Chromium", &f.installed("Chromium"));
        fs::remove_dir_all(&f.installed).expect("uninstall");
        assert!(f.refused(&f.installed));
        assert!(f.refused(&f.installed("Chromium")));
        assert!(f.refused(&before_install));
        assert!(f.accepted(&f.path("scratch")));
    }

    fn parsed(data_dir: &Path, home: &Path) -> LaunchConfig {
        let home = home.to_string_lossy().into_owned();
        let dir = data_dir.to_string_lossy().into_owned();
        let env = move |name: &str| match name {
            "HOME" => Some(home.clone()),
            crate::cli::DATA_DIR_ENV => Some(dir.clone()),
            _ => None,
        };
        match crate::cli::parse([std::ffi::OsString::from("ardia")], &env) {
            crate::cli::CliOutcome::Run(config) => *config,
            crate::cli::CliOutcome::Exit { message, .. } => panic!("{message}"),
        }
    }

    #[test]
    fn a_launch_takes_the_resolved_scratch_folder_or_refuses_it() {
        let f = Fixture::new();
        f.link(&f.path("alias"), &f.path("elsewhere"));
        let config = parsed(&f.path("alias"), &f.root);
        assert!(config.scratch);
        let claimed = claim_launch(config, &f.installed).expect("claimed");
        assert_eq!(claimed.data_dir, f.path("elsewhere"));
        let linked = f.scratch_with_link("launch", "Chromium", &f.installed("Chromium"));
        let refused = claim_launch(parsed(&linked, &f.root), &f.installed).expect_err("refused");
        assert!(refused.contains(Refusal::HoldsEscapingLink.reason()));
        let late =
            claim_launch(parsed(&f.path("late-launch"), &f.root), &f.installed).expect("late");
        assert!(chromium_refusal(&late, &f.installed).is_none());
        symlink(f.installed("Chromium"), late.chromium_data_dir()).expect("link");
        assert!(chromium_refusal(&late, &f.installed).is_some());
    }
}
