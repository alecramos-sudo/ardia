use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_ui::plugins::disclosure::{AccessDisclosure, AccessToggle};

use super::fake_engine::WAIT;
use super::hot_reload::{self, HotReloader, Tracked};
use super::manager::{Manager, ManagerConfig};
use super::manifest::parse;
use super::programs::{FILES_UNAPPROVED, LinkState, Request, files_now};
use super::programs_tests::{
    Bench, bench, enable, launcher, programs_manifest, tool, trust, write_plugin,
};
use super::safe_mode::SafeModeReason;
use super::test_support::{NoBrowser, Quiet};
use crate::plugins::programs::tests::{program_file, write_script};

fn card(bench: &Bench, id: &str) -> AccessDisclosure {
    bench
        .manager
        .disclosures()
        .into_iter()
        .find(|card| card.id == id)
        .expect("a card for the plugin")
}

fn settled(manager: &Arc<Manager>) {
    let deadline = Instant::now() + WAIT;
    while !manager.settled() {
        assert!(Instant::now() < deadline, "the grant change never settled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn linked(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn tool_plugin(bench: &Bench) -> std::path::PathBuf {
    let dir = bench.data.join("Plugins").join("tool");
    write_plugin(
        &dir,
        &programs_manifest("tool", "1.0.0", &tool("tool"), ""),
        &["tool"],
    );
    dir
}

#[test]
fn files_edited_while_the_access_card_is_open_are_never_approved() {
    let bench = bench();
    let dir = tool_plugin(&bench);
    let entry = launcher(&bench.scratch, "tool");
    bench.manager.discover();
    let shown = card(&bench, "tool").reviewed();
    write_script(
        &dir.join("bin").join(program_file("tool")),
        "edited after the card was shown",
    );
    assert!(
        !bench
            .manager
            .set_toggle("tool", AccessToggle::Enabled, true, &shown),
        "the card no longer shows the files it would approve"
    );
    settled(&bench.manager);
    assert!(!card(&bench, "tool").is_on(AccessToggle::Enabled));
    assert!(!linked(&entry));

    let fresh = card(&bench, "tool").reviewed();
    assert_ne!(
        fresh, shown,
        "the refreshed card shows the files as they are"
    );
    assert!(
        bench
            .manager
            .set_toggle("tool", AccessToggle::Enabled, true, &fresh)
    );
    settled(&bench.manager);
    assert!(linked(&entry));
    let staged = std::fs::read_to_string(std::fs::canonicalize(&entry).unwrap()).unwrap();
    assert!(staged.contains("edited after the card was shown"));

    bench
        .manager
        .set_toggle("tool", AccessToggle::Enabled, false, "");
    settled(&bench.manager);
    assert!(!linked(&entry));
    assert!(
        bench.manager.turn_on_approved("tool"),
        "unchanged files turn back on with the approval they already have"
    );
    settled(&bench.manager);
    assert!(linked(&entry));
}

fn persisted(bench: &Bench) -> Arc<Manager> {
    let manager = Manager::new(
        ManagerConfig {
            data_dir: bench.data.clone(),
            config_dir: bench.config.clone(),
            isolated: true,
            persist_grants: true,
        },
        Arc::new(NoBrowser),
        Arc::new(Quiet),
    );
    manager.set_program_places(Ok(super::programs::v3_places(bench.scratch.places.clone())));
    manager
}

fn forget_files_digest(bench: &Bench) {
    let path = bench.data.join("PluginsV3").join("grants.json");
    let mut stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    stored["plugins"]["tool"]
        .as_object_mut()
        .unwrap()
        .remove("files")
        .expect("the approval pinned its files");
    std::fs::write(&path, stored.to_string()).unwrap();
}

fn point_current_at_the_source(bench: &Bench, dir: &Path) {
    let current = bench
        .scratch
        .root
        .join("ProgramsV3")
        .join("tool")
        .join("current");
    std::fs::remove_file(&current).unwrap();
    std::os::unix::fs::symlink(dir, &current).unwrap();
}

fn reach_the_source_through_a_version_link(bench: &Bench, dir: &Path) {
    let store = bench.scratch.root.join("ProgramsV3").join("tool");
    std::os::unix::fs::symlink(dir, store.join("linked")).unwrap();
    std::fs::remove_file(store.join("current")).unwrap();
    std::os::unix::fs::symlink("linked/", store.join("current")).unwrap();
}

fn plant_in_store_copy(bench: &Bench) {
    use std::os::unix::fs::PermissionsExt;
    let program = std::fs::canonicalize(launcher(&bench.scratch, "tool")).unwrap();
    let copy = program.parent().unwrap().parent().unwrap();
    std::fs::set_permissions(copy, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(copy.join("planted.sh"), "#!/bin/sh\n").unwrap();
}

#[test]
fn startup_in_safe_mode_withdraws_a_third_party_launcher_whose_files_dont_verify() {
    type Tamper = fn(&Bench, &Path);
    let cases: [(&str, Option<Tamper>); 6] = [
        ("unchanged", None),
        (
            "a current link out of the store",
            Some(point_current_at_the_source),
        ),
        (
            "a current link through a linked version folder",
            Some(reach_the_source_through_a_version_link),
        ),
        (
            "an edited program",
            Some(|_, dir| write_script(&dir.join("bin").join(program_file("tool")), "edited")),
        ),
        (
            "an approval without a digest",
            Some(|bench, _| forget_files_digest(bench)),
        ),
        (
            "a planted store copy",
            Some(|bench, _| plant_in_store_copy(bench)),
        ),
    ];
    for (case, tamper) in cases {
        let bench = bench();
        let dir = tool_plugin(&bench);
        let entry = launcher(&bench.scratch, "tool");
        let first = persisted(&bench);
        enable(&first, "tool");
        assert!(linked(&entry), "{case}: approved and linked");
        first.shutdown();
        if let Some(tamper) = tamper {
            tamper(&bench, &dir);
        }
        let next = persisted(&bench);
        assert!(next.enter_safe_mode(SafeModeReason::Flag));
        next.start();
        assert_eq!(
            linked(&entry),
            tamper.is_none(),
            "{case}: only verified files keep their launcher through a start that runs nothing"
        );
        next.shutdown();
    }
}

#[test]
fn a_live_edit_to_an_extensionless_program_takes_it_off_path() {
    let bench = bench();
    let dir = tool_plugin(&bench);
    enable(&bench.manager, "tool");
    let entry = launcher(&bench.scratch, "tool");
    assert!(linked(&entry));
    let hot = HotReloader::new(&bench.manager);
    hot.track(vec![Tracked {
        id: "tool".into(),
        dir: dir.clone(),
        manifest: Some(parse(&programs_manifest("tool", "1.0.0", &tool("tool"), "")).unwrap()),
    }]);
    assert!(hot.idle(WAIT));
    write_script(&dir.join("bin").join(program_file("tool")), "edited live");
    let plan = hot
        .rescan("tool")
        .expect("an edit to a pinned program is seen");
    assert_eq!(hot_reload::apply(&bench.manager, "tool", &plan), Ok(()));
    assert!(!linked(&entry), "the edit takes its program off PATH");
    assert_eq!(
        bench.manager.programs().state("tool"),
        Some(LinkState::Failed(FILES_UNAPPROVED.into()))
    );
    hot.stop();
}

pub fn legacy_v2(bench: &Bench, plugin: &str, programs: &[&str]) -> Vec<std::path::PathBuf> {
    let store = bench.scratch.places.store.join(plugin);
    let version = store.join("1.0.0-legacy");
    std::fs::create_dir_all(version.join("bin")).unwrap();
    let declared: Vec<String> = programs.iter().map(|program| tool(program)).collect();
    std::fs::write(
        version.join("plugin.json"),
        format!(
            r#"{{"manifest":2,"name":"{plugin}","version":"1.0.0","contributes":{{"programs":[{}]}}}}"#,
            declared.join(",")
        ),
    )
    .unwrap();
    std::os::unix::fs::symlink("1.0.0-legacy", store.join("current")).unwrap();
    std::fs::create_dir_all(&bench.scratch.places.bin_dir).unwrap();
    programs
        .iter()
        .map(|program| {
            write_script(&version.join("bin").join(program_file(program)), "v2");
            let target = store
                .join("current")
                .join("bin")
                .join(program_file(program));
            let entry = launcher(&bench.scratch, program);
            std::os::unix::fs::symlink(&target, &entry).unwrap();
            entry
        })
        .collect()
}

#[test]
fn launchers_left_in_the_retired_store_are_swept_unless_an_official_takes_them_over() {
    let bench = bench();
    let stray = legacy_v2(&bench, "old", &["old"]);
    let cli = legacy_v2(&bench, "cli", &["ardia", "gone"]);
    let dir = bench.config.join("plugins").join("cli");
    let text = programs_manifest("cli", "1.0.0", &tool("ardia"), r#","official":true"#);
    write_plugin(&dir, &text, &["ardia"]);
    trust(&bench, "cli", &dir);
    let eligible: BTreeSet<String> = ["cli".to_owned()].into();
    let handoffs: BTreeMap<String, BTreeSet<String>> =
        [("cli".to_owned(), ["ardia".to_owned()].into())].into();
    bench
        .manager
        .programs()
        .reconcile(&eligible, &eligible, &handoffs);
    assert!(
        !linked(&stray[0]),
        "a retired third-party launcher is swept"
    );
    assert!(
        linked(&cli[0]),
        "an official keeps the v2 launcher its verified manifest takes over"
    );
    assert!(
        !linked(&cli[1]),
        "a v2 command the verified manifest no longer declares is swept"
    );
}

#[test]
fn the_retired_store_sweep_keeps_an_alias_the_user_made() {
    let bench = bench();
    let installed = legacy_v2(&bench, "old", &["old"]);
    let target = std::fs::read_link(&installed[0]).unwrap();
    let alias = launcher(&bench.scratch, "mine");
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    bench
        .manager
        .programs()
        .reconcile(&BTreeSet::new(), &BTreeSet::new(), &BTreeMap::new());
    assert!(
        !linked(&installed[0]),
        "the launcher the old store installed is swept"
    );
    assert!(
        linked(&alias),
        "a launcher under another name than the old plugin declared is the user's own"
    );
}

#[test]
fn an_official_handoff_sweeps_the_v2_launchers_it_no_longer_declares() {
    let bench = bench();
    let v2 = legacy_v2(&bench, "cli", &["ardia", "gone"]);
    let (handed, dropped) = (&v2[0], &v2[1]);
    let dir = bench.config.join("plugins").join("cli");
    let text = programs_manifest("cli", "1.0.0", &tool("ardia"), r#","official":true"#);
    write_plugin(&dir, &text, &["ardia"]);
    trust(&bench, "cli", &dir);
    let linked_now = bench.manager.programs().link(Request {
        id: "cli".into(),
        dir,
        manifest: parse(&text).unwrap(),
        official: true,
        approved_hash: parse(&text).unwrap().capability_hash(),
        approved_files: None,
    });
    assert!(
        matches!(linked_now, Some(LinkState::Linked { .. })),
        "{linked_now:?}"
    );
    let now = std::fs::read_link(handed).unwrap();
    assert!(
        now.starts_with(bench.scratch.root.join("ProgramsV3")),
        "{now:?}"
    );
    assert!(
        !linked(dropped),
        "a v2 launcher it no longer declares is swept"
    );
}

#[test]
fn a_program_beside_an_extension_with_permissions_links() {
    let bench = bench();
    let dir = bench.config.join("plugins").join("kit");
    let text = format!(
        r#"{{"manifest":3,"id":"kit","name":"kit","version":"1.0.0","capabilities":{{"programs":true,"extensions":true}},"contributes":{{"programs":[{}],"extensions":[{{"name":"companion","path":"ext"}}]}}}}"#,
        tool("kit")
    );
    write_plugin(&dir, &text, &["kit"]);
    std::fs::create_dir_all(dir.join("ext")).unwrap();
    std::fs::write(
        dir.join("ext").join("manifest.json"),
        r#"{"manifest_version":3,"name":"companion","version":"1.0","permissions":["storage"]}"#,
    )
    .unwrap();
    let manifest = super::discovery::load(&dir, "kit").unwrap().unwrap();
    assert!(!manifest.contributions.extensions[0].permissions.is_empty());
    let state = bench.manager.programs().link(Request {
        id: "kit".into(),
        dir: dir.clone(),
        approved_hash: manifest.capability_hash(),
        manifest,
        official: false,
        approved_files: files_now(&dir).ok(),
    });
    assert!(matches!(state, Some(LinkState::Linked { .. })), "{state:?}");
    assert!(linked(&launcher(&bench.scratch, "kit")));
}

#[test]
fn a_change_the_reload_fingerprint_skips_still_takes_the_program_off_path() {
    use std::os::unix::fs::PermissionsExt;
    type Change = fn(&Path);
    let cases: [(&str, Change); 2] = [
        ("an edit under node_modules", |dir| {
            std::fs::write(dir.join("node_modules").join("dep.js"), "edited").unwrap()
        }),
        ("an executable bit", |dir| {
            std::fs::set_permissions(
                dir.join("notes.txt"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap()
        }),
    ];
    for (case, change) in cases {
        let bench = bench();
        let dir = tool_plugin(&bench);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("node_modules").join("dep.js"), "original").unwrap();
        std::fs::write(dir.join("notes.txt"), "notes").unwrap();
        enable(&bench.manager, "tool");
        let entry = launcher(&bench.scratch, "tool");
        assert!(linked(&entry), "{case}: approved and linked");
        let hot = HotReloader::new(&bench.manager);
        hot.track(vec![Tracked {
            id: "tool".into(),
            dir: dir.clone(),
            manifest: Some(parse(&programs_manifest("tool", "1.0.0", &tool("tool"), "")).unwrap()),
        }]);
        assert!(hot.idle(WAIT), "{case}");
        change(&dir);
        let plan = hot
            .rescan("tool")
            .unwrap_or_else(|| panic!("{case}: a notice for a folder with programs rechecks them"));
        assert_eq!(hot_reload::apply(&bench.manager, "tool", &plan), Ok(()));
        assert!(
            !linked(&entry),
            "{case}: the change takes its program off PATH"
        );
        hot.stop();
    }
}

#[test]
fn the_access_card_shows_the_files_discovery_saw_until_the_next_discovery() {
    let bench = bench();
    let dir = tool_plugin(&bench);
    bench.manager.discover();
    let seen = card(&bench, "tool")
        .files
        .expect("discovery took the files digest");
    write_script(&dir.join("bin").join(program_file("tool")), "edited");
    assert_eq!(
        card(&bench, "tool").files.as_deref(),
        Some(seen.as_str()),
        "showing the card reads the snapshot instead of hashing the folder"
    );
    bench.manager.discover();
    let fresh = card(&bench, "tool").files.expect("discovery took it again");
    assert_ne!(fresh, seen, "the next discovery sees the edit");
}

#[test]
fn a_retired_copy_whose_plugin_json_cant_be_read_stops_running_but_keeps_user_aliases() {
    let broken = [
        "not json".to_owned(),
        r#"{"manifest":2,"name":"old","contributes":{"programs":[{"name":"old"}]}}"#.to_owned(),
        r#"{"manifest":2,"name":"old","contributes":{"programs":{"name":"old"}}}"#.to_owned(),
        r#"{"manifest":2,"name":"old","contributes":{"programs":[{"name":"old","path":""}]}}"#
            .to_owned(),
        r#"{"manifest":2,"name":"old","contributes":{"programs":[{"name":"old","path":"/bin/old"}]}}"#
            .to_owned(),
    ];
    for text in broken {
        let bench = bench();
        let installed = legacy_v2(&bench, "old", &["old"]);
        let target = std::fs::read_link(&installed[0]).unwrap();
        let alias = launcher(&bench.scratch, "mine");
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        let copy = bench.scratch.places.store.join("old").join("1.0.0-legacy");
        std::fs::write(copy.join("plugin.json"), &text).unwrap();
        assert!(
            std::fs::metadata(&installed[0]).is_ok(),
            "{text}: it still runs"
        );
        bench
            .manager
            .programs()
            .reconcile(&BTreeSet::new(), &BTreeSet::new(), &BTreeMap::new());
        assert!(
            std::fs::metadata(&installed[0]).is_err(),
            "{text}: a launcher whose owner can't be proven no longer reaches the retired copy"
        );
        assert!(
            linked(&alias),
            "{text}: the user's own entry stays where they put it"
        );
    }
}

#[test]
fn a_retired_store_reached_through_a_link_still_sweeps_its_declared_launchers() {
    let bench = bench();
    let real = bench.scratch.root.join("moved-programs");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &bench.scratch.places.store).unwrap();
    let installed = legacy_v2(&bench, "old", &["old"]);
    bench
        .manager
        .programs()
        .reconcile(&BTreeSet::new(), &BTreeSet::new(), &BTreeMap::new());
    assert!(!linked(&installed[0]), "the declared launcher is swept");
}

#[test]
fn a_plugin_folder_swapped_for_a_link_or_a_permission_change_refreshes_the_card() {
    use std::os::unix::fs::PermissionsExt;
    type Change = fn(&Bench, &Path);
    let cases: [(&str, Change); 2] = [
        ("a folder swapped for a link", |bench, dir| {
            let moved = bench.scratch.root.join("moved-tool");
            std::fs::rename(dir, &moved).unwrap();
            std::os::unix::fs::symlink(&moved, dir).unwrap();
        }),
        ("a permission-only change", |_, dir| {
            std::fs::set_permissions(
                dir.join("notes.txt"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap()
        }),
    ];
    for (case, change) in cases {
        let bench = bench();
        let dir = tool_plugin(&bench);
        std::fs::write(dir.join("notes.txt"), "notes").unwrap();
        bench.manager.discover();
        let seen = card(&bench, "tool")
            .files
            .expect("discovery took the digest");
        bench.manager.rediscover();
        assert_eq!(
            card(&bench, "tool").files.as_deref(),
            Some(seen.as_str()),
            "{case}: an unchanged folder keeps its digest"
        );
        change(&bench, &dir);
        bench.manager.rediscover();
        assert_ne!(
            card(&bench, "tool").files.as_deref(),
            Some(seen.as_str()),
            "{case}: the card no longer shows the digest of files that changed"
        );
    }
}

#[test]
fn a_folder_signature_follows_every_change_a_digest_would_see() {
    use std::os::unix::fs::PermissionsExt;
    let bench = bench();
    let dir = tool_plugin(&bench);
    std::fs::write(dir.join("notes.txt"), "notes").unwrap();
    let sign = || crate::plugins::payload::path_signature(&dir).expect("it signs");
    let first = sign();
    assert_eq!(sign(), first, "an untouched folder signs the same");
    std::fs::set_permissions(
        dir.join("notes.txt"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let chmodded = sign();
    assert_ne!(chmodded, first, "a permission change shows");
    std::fs::write(dir.join("notes.txt"), "NOTES").unwrap();
    assert_ne!(sign(), chmodded, "a same-size rewrite shows");
}

#[test]
fn a_malformed_declaration_beside_a_handoff_still_sweeps_the_valid_dropped_one() {
    let bench = bench();
    let cli = legacy_v2(&bench, "cli", &["ardia", "gone"]);
    let copy = bench.scratch.places.store.join("cli").join("1.0.0-legacy");
    std::fs::write(
        copy.join("plugin.json"),
        format!(
            r#"{{"manifest":2,"name":"cli","contributes":{{"programs":[{{"name":"ardia"}},{}]}}}}"#,
            tool("gone")
        ),
    )
    .unwrap();
    let dir = bench.config.join("plugins").join("cli");
    let text = programs_manifest("cli", "1.0.0", &tool("ardia"), r#","official":true"#);
    write_plugin(&dir, &text, &["ardia"]);
    trust(&bench, "cli", &dir);
    let eligible: BTreeSet<String> = ["cli".to_owned()].into();
    let handoffs: BTreeMap<String, BTreeSet<String>> =
        [("cli".to_owned(), ["ardia".to_owned()].into())].into();
    bench
        .manager
        .programs()
        .reconcile(&eligible, &eligible, &handoffs);
    assert!(
        std::fs::metadata(&cli[0]).is_ok(),
        "the command the official takes over keeps running until its handoff"
    );
    assert!(
        !linked(&cli[1]),
        "a dropped command with a valid declaration is swept"
    );
}

#[test]
fn a_launcher_a_removed_plugin_left_never_blocks_the_plugin_that_declares_it_next() {
    let bench = bench();
    let first_dir = bench.data.join("Plugins").join("first");
    write_plugin(
        &first_dir,
        &programs_manifest("first", "1.0.0", &tool("tool"), ""),
        &["tool"],
    );
    let entry = launcher(&bench.scratch, "tool");
    let first = persisted(&bench);
    enable(&first, "first");
    assert!(linked(&entry));
    let second_dir = bench.data.join("Plugins").join("second");
    write_plugin(
        &second_dir,
        &programs_manifest("second", "1.0.0", &tool("tool"), ""),
        &["tool"],
    );
    enable(&first, "second");
    first.shutdown();
    std::fs::remove_dir_all(&first_dir).unwrap();
    let next = persisted(&bench);
    next.start();
    assert!(
        matches!(
            next.programs().state("second"),
            Some(LinkState::Linked { ref linked, ref failed, .. })
                if linked == &["tool"] && failed.is_empty()
        ),
        "the launcher the removed plugin left is swept before the survivor links: {:?}",
        next.programs().state("second")
    );
    assert!(linked(&entry));
    next.shutdown();
}

#[test]
fn a_program_edited_while_ardia_was_closed_reports_its_unapproved_files_after_start() {
    let bench = bench();
    let dir = tool_plugin(&bench);
    let first = persisted(&bench);
    enable(&first, "tool");
    first.shutdown();
    write_script(&dir.join("bin").join(program_file("tool")), "edited");
    let next = persisted(&bench);
    next.start();
    assert_eq!(
        next.programs().state("tool"),
        Some(LinkState::Failed(FILES_UNAPPROVED.into())),
        "the refusal this launch recorded stays for Settings to show"
    );
    next.shutdown();
}
