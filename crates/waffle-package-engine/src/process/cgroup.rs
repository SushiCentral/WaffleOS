// SPDX-License-Identifier: Apache-2.0
//! Test-only ownership of one child in a delegated cgroup-v2 subtree.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static NEXT_CGROUP_ID: AtomicU64 = AtomicU64::new(1);
const CHILD_PREFIX: &str = "waffle-backend-";
const CLEANUP_LIMIT: Duration = Duration::from_secs(2);

/// One uniquely created child cgroup. Its parent is never a cleanup target.
pub(super) struct CgroupScope {
    parent: PathBuf,
    directory: PathBuf,
    kill_file: PathBuf,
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
                    let kill_file = match resolved.join("cgroup.kill").canonicalize() {
                        Ok(path)
                            if path.parent() == Some(resolved.as_path())
                                && path.file_name().is_some_and(|name| name == "cgroup.kill") =>
                        {
                            path
                        }
                        Ok(_) => {
                            let _ = fs::remove_dir(&resolved);
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "resolved cgroup.kill path escaped its owned child",
                            ));
                        }
                        Err(error) => {
                            let _ = fs::remove_dir(&resolved);
                            return Err(error);
                        }
                    };
                    return Ok(Self {
                        parent,
                        directory: resolved,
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
            || self.kill_file.parent() != Some(self.directory.as_path())
            || self
                .kill_file
                .file_name()
                .is_none_or(|name| name != "cgroup.kill")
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
            match OpenOptions::new().write(true).open(&self.kill_file) {
                Ok(mut kill) => {
                    if let Err(error) = kill.write_all(b"1") {
                        last_error = Some(error);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if !self.directory.exists() {
                        self.cleanup_attempted = true;
                        return Ok(());
                    }
                    last_error = Some(error);
                }
                Err(error) => last_error = Some(error),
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
                (key == "populated").then(|| value == "1")
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing populated field"))
    }
}

impl Drop for CgroupScope {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
