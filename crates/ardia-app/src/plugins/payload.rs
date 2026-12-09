use std::io::Read;
use std::os::unix::fs::MetadataExt;

use sha2::{Digest, Sha256};

use super::beneath::Folder;

pub const RESERVED: [&str; 3] = [".leases", ".after-update", ".after-update-claim"];
pub const CACHES: &str = "__pycache__";
pub const FINDER_INFO: &str = ".DS_Store";
pub const MAX_ENTRIES: usize = 50_000;
pub const FILES_CHANGED: &str = "its files changed since you approved them";

pub fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn skipped_file(name: &str) -> bool {
    name == FINDER_INFO
}

pub fn folder_digest(folder: &Folder) -> Result<String, String> {
    let mut lines = Vec::new();
    collect(folder, "", &mut lines)?;
    Ok(super::official::digest_lines(lines))
}

pub fn path_signature(path: &std::path::Path) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut seen = 0;
    sign(path, "", &mut hasher, &mut seen)?;
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

fn sign(
    path: &std::path::Path,
    relative: &str,
    hasher: &mut Sha256,
    seen: &mut usize,
) -> Option<()> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    *seen += 1;
    if *seen > MAX_ENTRIES {
        return None;
    }
    hasher.update(
        format!(
            "{relative}\0{} {} {} {} {}.{} {}.{}\n",
            meta.mode(),
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec()
        )
        .as_bytes(),
    );
    if !meta.is_dir() {
        return Some(());
    }
    let mut names = std::fs::read_dir(path)
        .ok()?
        .map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect::<Option<Vec<String>>>()?;
    names.sort();
    for name in names {
        let child = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        sign(&path.join(&name), &child, hasher, seen)?;
    }
    Some(())
}

pub fn path_digest(path: &std::path::Path) -> Result<String, String> {
    let folder =
        Folder::open_read_only(path).map_err(|_| "its folder couldn't be read".to_owned())?;
    folder_digest(&folder)
}

fn content_digest(file: &mut std::fs::File) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

fn collect(
    folder: &Folder,
    relative: &str,
    lines: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let place = if relative.is_empty() {
        "its folder"
    } else {
        relative
    };
    let mut names = folder
        .all_names()
        .map_err(|_| format!("{place} couldn't be read"))?;
    names.sort();
    for name in names {
        if name.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f) {
            return Err(format!("a name in {place} has control characters"));
        }
        if relative.is_empty() && RESERVED.contains(&name.as_str()) {
            continue;
        }
        let shown = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        let info = folder
            .entry(&name)
            .ok()
            .flatten()
            .ok_or_else(|| format!("{shown} couldn't be read"))?;
        let kind = info.st_mode & libc::S_IFMT;
        if kind != libc::S_IFDIR && skipped_file(&name) {
            continue;
        }
        match kind {
            libc::S_IFDIR => {
                if name == CACHES {
                    continue;
                }
                let inner = folder
                    .folder_at(&name)
                    .map_err(|_| format!("{shown} couldn't be read"))?;
                lines.push((shown.clone(), format!("d {shown}\n")));
                if lines.len() > MAX_ENTRIES {
                    return Err(format!("it has more than {MAX_ENTRIES} files and folders"));
                }
                collect(&inner, &shown, lines)?;
            }
            libc::S_IFREG => {
                if info.st_nlink != 1 {
                    return Err(format!(
                        "{shown} is a hard link; a plugin's programs may not contain links"
                    ));
                }
                let mut file = folder
                    .open_regular(&name)
                    .map_err(|_| format!("{shown} couldn't be read"))?;
                let opened = file
                    .metadata()
                    .map_err(|_| format!("{shown} couldn't be read"))?;
                if opened.ino() != info.st_ino || opened.dev() as i64 != info.st_dev as i64 {
                    return Err(format!("{shown} changed while it was read"));
                }
                let content =
                    content_digest(&mut file).ok_or_else(|| format!("{shown} couldn't be read"))?;
                let mode = if opened.mode() & 0o111 != 0 {
                    "755"
                } else {
                    "644"
                };
                lines.push((shown.clone(), format!("f {mode} {content} {shown}\n")));
                if lines.len() > MAX_ENTRIES {
                    return Err(format!("it has more than {MAX_ENTRIES} files and folders"));
                }
            }
            libc::S_IFLNK => {
                return Err(format!(
                    "{shown} is a link; a plugin's programs may not contain links"
                ));
            }
            _ => return Err(format!("{shown} isn't a file or a folder")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn sample(root: &Path) {
        write(root, "plugin.json", r#"{"manifest":2,"name":"tools"}"#);
        write(root, "bin/tool", "#!/bin/sh\necho tool\n");
        std::fs::set_permissions(
            root.join("bin/tool"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        write(root, "lib/a b/notes.txt", "notes");
        write(root, "lib-x/z", "z");
        std::fs::create_dir_all(root.join("empty")).unwrap();
    }

    fn python_digest(root: &Path) -> Option<String> {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release/plugin-digest.py");
        let out = std::process::Command::new("python3")
            .arg("-I")
            .arg(script)
            .arg(root)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    #[test]
    fn the_digest_matches_plugin_digest_py_with_finder_and_cache_files_present() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        sample(&root);
        let clean = path_digest(&root).unwrap();
        assert!(is_digest(&clean));
        write(&root, ".DS_Store", "finder");
        write(&root, "bin/.DS_Store", "finder");
        write(&root, "lib/__pycache__/x.pyc", "cache");
        write(&root, ".leases/123", "");
        assert_eq!(
            path_digest(&root).unwrap(),
            clean,
            "skipped names change nothing"
        );
        let python = python_digest(&root).expect("python3 runs scripts/release/plugin-digest.py");
        assert_eq!(python, clean, "Rust and plugin-digest.py agree");
        write(&root, "lib/a b/notes.txt", "edited");
        assert_ne!(path_digest(&root).unwrap(), clean);
        assert_eq!(python_digest(&root).unwrap(), path_digest(&root).unwrap());
    }

    #[test]
    fn an_executable_bit_or_a_new_file_changes_the_digest() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        sample(&root);
        let before = path_digest(&root).unwrap();
        std::fs::set_permissions(root.join("lib-x/z"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        let executable = path_digest(&root).unwrap();
        assert_ne!(executable, before);
        write(&root, "bin/extra", "");
        assert_ne!(path_digest(&root).unwrap(), executable);
    }

    #[test]
    fn the_digest_refuses_what_the_copy_refuses() {
        let refused = |prepare: &dyn Fn(&Path)| {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            sample(&root);
            prepare(&root);
            path_digest(&root).expect_err("refused")
        };
        assert_eq!(
            refused(&|root| std::os::unix::fs::symlink("tool", root.join("bin/alias")).unwrap()),
            "bin/alias is a link; a plugin's programs may not contain links"
        );
        assert_eq!(
            refused(&|root| std::os::unix::fs::symlink("/tmp", root.join("lib/out")).unwrap()),
            "lib/out is a link; a plugin's programs may not contain links"
        );
        assert_eq!(
            refused(
                &|root| std::fs::hard_link(root.join("bin/tool"), root.join("bin/twin")).unwrap()
            ),
            "bin/tool is a hard link; a plugin's programs may not contain links"
        );
        assert_eq!(
            refused(&|root| write(root, "lib/bad\nname", "")),
            "a name in lib has control characters"
        );
        assert_eq!(
            refused(&|root| {
                let fifo = std::ffi::CString::new(root.join("pipe").as_os_str().as_encoded_bytes())
                    .unwrap();
                assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            }),
            "pipe isn't a file or a folder"
        );
    }

    #[test]
    fn digests_are_lowercase_hex_of_the_right_length() {
        assert!(is_digest(&"a".repeat(64)));
        assert!(!is_digest(&"A".repeat(64)));
        assert!(!is_digest(&"a".repeat(63)));
        assert!(!is_digest(&"g".repeat(64)));
    }
}
