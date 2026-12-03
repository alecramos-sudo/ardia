use std::collections::BTreeMap;
use std::ffi::CString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::sync_engine::store::durable::Durable;

#[cfg(target_os = "macos")]
const CLONE_NOFOLLOW: u32 = 0x0001;
const LOCK_POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Link,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub size: u64,
    pub mtime: (i64, i64),
    pub mode: u32,
}

pub type Inventory = BTreeMap<PathBuf, Entry>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: usize,
    pub dirs: usize,
    pub links: usize,
    pub other: usize,
    pub bytes: u64,
}

impl Totals {
    pub fn of(inventory: &Inventory) -> Totals {
        let mut totals = Totals::default();
        for entry in inventory.values() {
            match entry.kind {
                Kind::Dir => totals.dirs += 1,
                Kind::File => {
                    totals.files += 1;
                    totals.bytes += entry.size;
                }
                Kind::Link => totals.links += 1,
                Kind::Other => totals.other += 1,
            }
        }
        totals
    }
}

fn kind_of(meta: &std::fs::Metadata) -> Kind {
    let kind = meta.file_type();
    if kind.is_symlink() {
        Kind::Link
    } else if kind.is_dir() {
        Kind::Dir
    } else if kind.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

pub fn inventory(root: &Path) -> io::Result<Inventory> {
    let mut out = BTreeMap::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(relative) = folders.pop() {
        for entry in std::fs::read_dir(root.join(&relative))? {
            let entry = entry?;
            let path = relative.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path())?;
            let kind = kind_of(&meta);
            if kind == Kind::Dir {
                folders.push(path.clone());
            }
            out.insert(
                path,
                Entry {
                    kind,
                    size: if kind == Kind::Dir { 0 } else { meta.len() },
                    mtime: (meta.mtime(), meta.mtime_nsec()),
                    mode: meta.mode() & 0o7777,
                },
            );
        }
    }
    Ok(out)
}

pub fn same_shape(source: &Inventory, copy: &Inventory) -> bool {
    let shape = |inventory: &Inventory| -> Vec<(PathBuf, Kind, u64, u32)> {
        inventory
            .iter()
            .filter(|(_, entry)| entry.kind != Kind::Other)
            .map(|(path, entry)| (path.clone(), entry.kind, entry.size, entry.mode))
            .collect()
    };
    shape(source) == shape(copy)
}

fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path holds a NUL byte"))
}

pub fn clone_tree(source: &Path, copy: &Path) -> io::Result<bool> {
    #[cfg(target_os = "macos")]
    {
        let (from, to) = (c_path(source)?, c_path(copy)?);
        if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), CLONE_NOFOLLOW) } == 0 {
            return Ok(true);
        }
        let problem = io::Error::last_os_error();
        if !matches!(problem.raw_os_error(), Some(libc::ENOTSUP | libc::EXDEV)) {
            return Err(problem);
        }
        remove_tree(copy)?;
    }
    copy_tree(source, copy)?;
    Ok(false)
}

pub fn copy_tree(source: &Path, copy: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new().mode(0o700).create(copy)?;
    copy_children(source, copy)
}

fn copy_children(source: &Path, copy: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = copy.join(entry.file_name());
        let meta = std::fs::symlink_metadata(&from)?;
        match kind_of(&meta) {
            Kind::Dir => {
                std::fs::DirBuilder::new().mode(0o700).create(&to)?;
                copy_children(&from, &to)?;
                std::fs::set_permissions(
                    &to,
                    std::fs::Permissions::from_mode(meta.mode() & 0o7777),
                )?;
            }
            Kind::File => {
                let mut reader = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(&from)?;
                let mut writer = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(&to)?;
                io::copy(&mut reader, &mut writer)?;
                writer.set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o7777))?;
            }
            Kind::Link => std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?,
            Kind::Other => {}
        }
    }
    Ok(())
}

pub fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(problem) => return Err(problem),
    };
    if !meta.file_type().is_dir() {
        return std::fs::remove_file(path);
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    for entry in std::fs::read_dir(path)? {
        remove_tree(&entry?.path())?;
    }
    std::fs::remove_dir(path)
}

pub fn fsync_tree(root: &Path, fs: &dyn Durable) -> io::Result<()> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fsync_tree(&entry.path(), fs)?;
        } else if kind.is_file() {
            fs.fsync(&entry.path())?;
        }
    }
    fs.fsync_dir(root)
}

pub fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    #[cfg(target_os = "macos")]
    let renamed = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let renamed = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let renamed: i32 = {
        let _ = (&from, &to);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this system has no rename that refuses an existing name",
        ));
    };
    if renamed == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn lock(path: &Path, wait: Duration) -> io::Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} isn't a regular file", path.display()),
        ));
    }
    let deadline = Instant::now() + wait;
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(file);
        }
        let problem = io::Error::last_os_error();
        if problem.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(problem);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("another copy of the app held {} too long", path.display()),
            ));
        }
        std::thread::sleep(LOCK_POLL);
    }
}

pub fn read_small(path: &Path, cap: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(problem) if problem.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is a link", path.display()),
            ));
        }
        Err(problem) => return Err(problem),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || meta.len() > cap {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} isn't a regular file of at most {cap} bytes",
                path.display()
            ),
        ));
    }
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} grew past {cap} bytes", path.display()),
        ));
    }
    Ok(Some(bytes))
}

pub fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is a folder", path.display()),
            ));
        }
        Ok(_) => std::fs::remove_file(path)?,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => {}
        Err(problem) => return Err(problem),
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub fn make_private_dir(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new().mode(0o700).create(path)
}
