// SPDX-License-Identifier: Apache-2.0
//! Own one delegated cgroup-v2 child for a read-only command.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static NEXT_CGROUP_ID: AtomicU64 = AtomicU64::new(1);
pub(super) const CHILD_PREFIX: &str = "waffle-backend-";
const CLEANUP_LIMIT: Duration = Duration::from_secs(2);

/// One uniquely created child cgroup. Its parent is never a cleanup target.
pub(super) struct CgroupScope {
    parent: PathBuf,
    directory: PathBuf,
    inode: u64,
    kill_file: File,
    cleanup_attempted: bool,
}

impl CgroupScope {
    /// Create a direct child under the caller's delegated cgroup-v2 directory.
    pub(super) fn create(parent: &Path) -> io::Result<Self> {
        let cgroup_mount = Path::new("/sys/fs/cgroup").canonicalize()?;
        let parent = parent.canonicalize()?;
        if parent == cgroup_mount || !parent.starts_with(&cgroup_mount) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to create a backend cgroup outside a delegated subtree",
            ));
        }
        for interface in [
            "cgroup.controllers",
            "cgroup.procs",
            "cgroup.events",
            "cgroup.kill",
        ] {
            if !parent.join(interface).is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the delegated directory lacks a required cgroup-v2 interface",
                ));
            }
        }

        for _ in 0..64 {
            let id = NEXT_CGROUP_ID.fetch_add(1, Ordering::Relaxed);
            let directory = parent.join(format!("{CHILD_PREFIX}{}-{id}", std::process::id()));
            match fs::create_dir(&directory) {
                Ok(()) => {
                    let resolved = match directory.canonicalize() {
                        Ok(path) if path.parent() == Some(parent.as_path()) => path,
                        Ok(_) => {
                            let _ = fs::remove_dir(&directory);
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "created cgroup escaped its delegated parent",
                            ));
                        }
                        Err(error) => {
                            let _ = fs::remove_dir(&directory);
                            return Err(error);
                        }
                    };
                    // Pin cgroup.kill before spawning. Never re-open a name that
                    // another process may have replaced while this command ran.
                    let opened = (|| {
                        let owned = File::open(&resolved)?;
                        let inode = owned.metadata()?.ino();
                        let kill = interface(&owned, "cgroup.kill")?;
                        verify_inode(&resolved, inode)?;
                        Ok((inode, kill))
                    })();
                    let (inode, kill_file) = match opened {
                        Ok(owned) => owned,
                        Err(error) => {
                            let _ = fs::remove_dir(&resolved);
                            return Err(error);
                        }
                    };
                    return Ok(Self {
                        parent,
                        directory: resolved,
                        inode,
                        kill_file,
                        cleanup_attempted: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate a unique backend cgroup child",
        ))
    }

    pub(super) fn inode(&self) -> u64 {
        self.inode
    }

    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Kill every process in this owned subtree, then remove only its child dir.
    pub(super) fn cleanup(&mut self) -> io::Result<()> {
        if self.cleanup_attempted {
            return if self.directory.exists() {
                Err(io::Error::other(
                    "owned backend cgroup cleanup previously failed",
                ))
            } else {
                Ok(())
            };
        }
        if self.directory.parent() != Some(self.parent.as_path())
            || self.directory == Path::new("/sys/fs/cgroup")
            || self
                .directory
                .file_name()
                .and_then(|s| s.to_str())
                .is_none_or(|name| !name.starts_with(CHILD_PREFIX))
        {
            self.cleanup_attempted = true;
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to clean a cgroup outside the owned child",
            ));
        }
        let deadline = Instant::now() + CLEANUP_LIMIT;
        let mut last_error = None;
        loop {
            match verify_inode(&self.directory, self.inode) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.cleanup_attempted = true;
                    return Ok(());
                }
                Err(error) => {
                    self.cleanup_attempted = true;
                    return Err(error);
                }
            }
            if let Err(error) = self.kill_file.write_all(b"1") {
                last_error = Some(error);
            }
            match self.populated() {
                Ok(false) => match fs::remove_dir(&self.directory) {
                    Ok(()) => {
                        self.cleanup_attempted = true;
                        return Ok(());
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        self.cleanup_attempted = true;
                        return Ok(());
                    }
                    Err(error) => last_error = Some(error),
                },
                Ok(true) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    self.cleanup_attempted = true;
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
            if Instant::now() >= deadline {
                self.cleanup_attempted = true;
                return Err(last_error.unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "backend cgroup remained populated")
                }));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn populated(&self) -> io::Result<bool> {
        let events = fs::read_to_string(self.directory.join("cgroup.events"))?;
        events
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(' ')?;
                match (key, value) {
                    ("populated", "0") => Some(false),
                    ("populated", "1") => Some(true),
                    _ => None,
                }
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing populated field"))
    }
}

fn interface(directory: &File, name: &str) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .open(format!("/proc/self/fd/{}/{name}", directory.as_raw_fd()))
}

fn verify_inode(directory: &Path, inode: u64) -> io::Result<()> {
    let entry = directory.symlink_metadata()?;
    if !entry.is_dir() || entry.ino() != inode {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "delegated child changed",
        ));
    }
    Ok(())
}

/// Only the child process calls this, before executing any backend code.
pub(super) fn join(directory: &Path, inode: u64) -> io::Result<()> {
    let pinned = File::open(directory)?;
    verify_inode(directory, inode)?;
    if pinned.metadata()?.ino() != inode {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "wrong cgroup"));
    }
    interface(&pinned, "cgroup.procs")?.write_all(b"0")?;
    let relative = directory
        .strip_prefix("/sys/fs/cgroup")
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let membership = fs::read_to_string("/proc/self/cgroup")?;
    if membership.trim_end() != format!("0::/{}", relative.display()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "placement failed",
        ));
    }
    verify_inode(directory, inode)
}

impl Drop for CgroupScope {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
