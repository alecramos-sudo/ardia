use super::*;

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }
}

fn args(list: &[&str]) -> Vec<OsString> {
    std::iter::once("ardia")
        .chain(list.iter().copied())
        .map(OsString::from)
        .collect()
}

const HOME: &str = "/Users/someone";

fn installed() -> PathBuf {
    Path::new(HOME)
        .join("Library/Application Support")
        .join(FORK_BUNDLE_ID)
}

#[test]
fn a_scratch_launch_never_imports_without_an_explicit_fixture_source() {
    let none = env_of(&[]);
    let scratch = Path::new("/scratch/data");
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            scratch,
            true,
            true,
            true,
            Some(Path::new(HOME)),
            &none
        ),
        None
    );
    let named = env_of(&[(TEST_SOURCE_ENV, "/scratch/old")]);
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            scratch,
            true,
            true,
            false,
            Some(Path::new(HOME)),
            &named
        ),
        None
    );
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            scratch,
            true,
            true,
            true,
            Some(Path::new(HOME)),
            &named
        ),
        Some(Route {
            source: PathBuf::from("/scratch/old"),
            destination: scratch.to_path_buf(),
            fixture: true,
        })
    );
}

#[test]
fn a_named_data_dir_never_imports_even_at_the_installed_path() {
    let at_installed = installed().to_string_lossy().into_owned();
    let env = env_of(&[(crate::cli::DATA_DIR_ENV, &at_installed)]);
    assert!(names_data_dir(&args(&[]), &env));
    assert!(names_data_dir(
        &args(&["--data-dir", &at_installed]),
        &env_of(&[])
    ));
    assert!(names_data_dir(
        &args(&[&format!("--data-dir={at_installed}")]),
        &env_of(&[])
    ));
    assert!(!names_data_dir(
        &args(&["--", "--data-dir", "x"]),
        &env_of(&[])
    ));
    assert!(!names_data_dir(
        &args(&["https://example.com/"]),
        &env_of(&[(crate::cli::DATA_DIR_ENV, "")])
    ));
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            &installed(),
            false,
            true,
            true,
            Some(Path::new(HOME)),
            &env
        ),
        None
    );
}

#[test]
fn only_a_production_launch_of_the_fork_reads_the_old_folder() {
    let none = env_of(&[]);
    let expected = cfg!(target_os = "macos").then(|| Route {
        source: Path::new(HOME)
            .join("Library/Application Support")
            .join(OLD_FOLDER),
        destination: installed(),
        fixture: false,
    });
    let home = Some(Path::new(HOME));
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            &installed(),
            false,
            false,
            false,
            home,
            &none
        ),
        expected
    );
    assert_eq!(
        route(
            Some(crate::cli::RELEASE_BUNDLE_ID),
            &installed(),
            false,
            false,
            false,
            home,
            &none
        ),
        None
    );
    assert_eq!(
        route(None, &installed(), false, false, false, home, &none),
        None
    );
    let fixture_only = env_of(&[(TEST_SOURCE_ENV, "/scratch/old")]);
    assert_eq!(
        route(
            Some(FORK_BUNDLE_ID),
            &installed(),
            false,
            false,
            true,
            home,
            &fixture_only
        ),
        expected
    );
}

#[test]
fn an_existing_empty_destination_means_no_import() {
    let home = tempfile::tempdir().unwrap();
    let source = home.path().join(OLD_FOLDER);
    let destination = home.path().join(FORK_BUNDLE_ID);
    std::fs::create_dir_all(source.join("Chromium")).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let route = Route {
        source,
        destination,
        fixture: false,
    };
    assert_eq!(preconditions(&route).unwrap(), Err(Skip::DestinationExists));
}

#[test]
fn overlapping_roots_are_refused() {
    let home = tempfile::tempdir().unwrap();
    let source = home.path().join(OLD_FOLDER);
    std::fs::create_dir_all(&source).unwrap();
    let inside = Route {
        source: source.clone(),
        destination: source.join(FORK_BUNDLE_ID),
        fixture: true,
    };
    assert_eq!(preconditions(&inside).unwrap(), Err(Skip::Overlap));
    let missing = Route {
        source: home.path().join("gone"),
        destination: home.path().join(FORK_BUNDLE_ID),
        fixture: true,
    };
    assert_eq!(preconditions(&missing).unwrap(), Err(Skip::NoSource));
}

#[test]
fn each_failure_has_its_own_message_and_the_same_two_choices() {
    let failures = [
        Failure::OldAppOpen { pid: 1 },
        Failure::DiskFull("no space".to_owned()),
        Failure::Unreadable("denied".to_owned()),
        Failure::Other("odd".to_owned()),
    ];
    let titles: std::collections::BTreeSet<String> = failures
        .iter()
        .map(|failure| failure_dialog(failure).title)
        .collect();
    assert_eq!(titles.len(), failures.len());
    assert_eq!(failure_dialog(&Failure::SourceChanged).title, BUSY_TITLE);
    for failure in &failures {
        let dialog = failure_dialog(failure);
        assert!(dialog.detail.ends_with(START_EMPTY_NOTE), "{dialog:?}");
        assert_eq!(
            dialog.buttons,
            vec![
                (crate::adopt::QUIT_BUTTON, crate::adopt::Choice::Quit),
                (
                    START_EMPTY_BUTTON,
                    crate::adopt::Choice::ContinueWithoutBackup
                ),
            ]
        );
    }
    assert!(!failure_dialog(&failures[2]).detail.contains("space"));
    assert!(!failure_dialog(&failures[0]).detail.contains("space"));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod unix;
