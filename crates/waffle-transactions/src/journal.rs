// SPDX-License-Identifier: Apache-2.0
//! Append-only, bounded, exclusive Linux journal. No silent truncation/repair.
use crate::{Record, Result};

/// Durable storage boundary. append must commit before returning success.
/// Implementations must exclusively own their storage for their full lifetime.
pub trait Journal: Send {
    /// Replay bounded complete records, refusing malformed or torn writes.
    fn load(&mut self) -> Result<Vec<Record>>;
    /// Append one complete transition and synchronously persist it.
    fn append(&mut self, record: &Record) -> Result<()>;
}

/// Journal size limit. Reaching it refuses new work, never drops history.
pub const MAX_JOURNAL_BYTES: u64 = 16 * 1024 * 1024;
/// Single serialized transition including newline must fit this bound.
pub const MAX_RECORD_BYTES: usize = 128 * 1024;

#[cfg(target_os = "linux")]
pub use linux::FileJournal;

#[cfg(target_os = "linux")]
mod linux {
    use super::{Journal, MAX_JOURNAL_BYTES, MAX_RECORD_BYTES};
    use crate::{Error, Record, Result};
    use nix::{
        errno::Errno,
        fcntl::{OFlag, openat},
        libc::{O_DIRECTORY, O_NOFOLLOW},
        sys::stat::Mode,
        unistd::{getegid, geteuid, getgid, getuid},
    };
    use std::{
        fs::{self, File, Metadata, OpenOptions},
        io::{BufRead, BufReader, Seek, SeekFrom, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::{Path, PathBuf},
    };

    const NAME: &str = "transactions.jsonl";

    fn identity(info: &Metadata) -> (u64, u64) {
        (info.dev(), info.ino())
    }

    fn changed(info: &Metadata) -> (i64, i64) {
        (info.ctime(), info.ctime_nsec())
    }

    fn valid_directory(info: &Metadata) -> bool {
        info.is_dir() && info.uid() == geteuid().as_raw() && info.mode() & 0o7777 == 0o700
    }

    fn valid_file(info: &Metadata) -> bool {
        info.is_file()
            && info.uid() == geteuid().as_raw()
            && info.mode() & 0o7777 == 0o600
            && info.nlink() == 1
            && info.len() <= MAX_JOURNAL_BYTES
    }

    /// Ordinary-user-only private journal, held under an exclusive OS file lock.
    /// Directory must already exist with mode 0700, owned by this non-root UID.
    /// There is no caller-selected journal filename, compaction or delete API.
    pub struct FileJournal {
        file: File,
        directory: PathBuf,
        directory_identity: (u64, u64),
        last_change: (i64, i64),
        bytes: u64,
        poisoned: bool,
    }

    impl FileJournal {
        /// Validate directory and file without following a final-component link.
        /// The parent of the supplied private directory must be trusted by the
        /// caller, as with XDG_STATE_HOME; no world-writable ancestor is safe.
        pub fn open(directory: &Path) -> Result<Self> {
            let uid = geteuid();
            if uid.is_root()
                || uid != getuid()
                || getgid() != getegid()
                || !directory.is_absolute()
                || fs::canonicalize(directory).map_err(|_| Error::Storage)? != directory
            {
                return Err(Error::Storage);
            }
            let directory_file = OpenOptions::new()
                .read(true)
                .custom_flags(O_NOFOLLOW | O_DIRECTORY)
                .open(directory)
                .map_err(|_| Error::Storage)?;
            let parent = directory_file.metadata().map_err(|_| Error::Storage)?;
            if !valid_directory(&parent) {
                return Err(Error::Storage);
            }
            // Bind the fixed name to the directory already inspected. Avoid
            // following a final link or blocking on a non-regular file.
            let flags = OFlag::O_RDWR
                | OFlag::O_APPEND
                | OFlag::O_NOFOLLOW
                | OFlag::O_NONBLOCK
                | OFlag::O_CLOEXEC
                | OFlag::O_NOCTTY;
            let opened = openat(
                &directory_file,
                NAME,
                flags | OFlag::O_CREAT | OFlag::O_EXCL,
                Mode::from_bits_truncate(0o600),
            );
            let fd = match opened {
                Ok(fd) => fd,
                Err(Errno::EEXIST) => openat(&directory_file, NAME, flags, Mode::empty())
                    .map_err(|_| Error::Storage)?,
                Err(_) => return Err(Error::Storage),
            };
            let file = File::from(fd);
            file.try_lock().map_err(|error| match error {
                std::fs::TryLockError::WouldBlock => Error::Busy,
                std::fs::TryLockError::Error(_) => Error::Storage,
            })?;
            let metadata = file.metadata().map_err(|_| Error::Storage)?;
            if !valid_file(&metadata) {
                return Err(Error::Storage);
            }
            // Sync on reopen too. A previous creator might have stopped
            // between creating the name and making its directory durable.
            file.sync_all().map_err(|_| Error::Storage)?;
            directory_file.sync_all().map_err(|_| Error::Storage)?;
            let mut journal = Self {
                file,
                directory: directory.to_owned(),
                directory_identity: identity(&parent),
                last_change: changed(&metadata),
                bytes: metadata.len(),
                poisoned: false,
            };
            journal.check_binding(false)?;
            Ok(journal)
        }

        // Detect accidental replacement, length changes and metadata drift
        // while the advisory lock is held. A successful local write is the
        // only time we expect the file change timestamp to advance.
        fn check_binding(&mut self, just_wrote: bool) -> Result<()> {
            if self.poisoned {
                return Err(Error::Storage);
            }
            self.poisoned = true;
            let parent = fs::symlink_metadata(&self.directory).map_err(|_| Error::Storage)?;
            let current =
                fs::symlink_metadata(self.directory.join(NAME)).map_err(|_| Error::Storage)?;
            let held = self.file.metadata().map_err(|_| Error::Storage)?;
            if !valid_directory(&parent)
                || identity(&parent) != self.directory_identity
                || !valid_file(&current)
                || identity(&current) != identity(&held)
                || held.len() != self.bytes
                || (!just_wrote && self.last_change != changed(&held))
            {
                return Err(Error::Storage);
            }
            self.last_change = changed(&held);
            self.poisoned = false;
            Ok(())
        }
    }

    impl Journal for FileJournal {
        fn load(&mut self) -> Result<Vec<Record>> {
            self.check_binding(false)?;
            // A failed replay must not leave the same handle usable for appends.
            self.poisoned = true;
            self.file
                .seek(SeekFrom::Start(0))
                .map_err(|_| Error::Storage)?;
            let mut reader = BufReader::new(&mut self.file);
            let mut records = Vec::new();
            let mut total = 0_u64;
            // Take at most one bounded line at a time, never read_to_end on
            // untrusted/corrupt storage. Detect a missing final newline.
            loop {
                let mut line = Vec::new();
                let mut bounded = std::io::Read::take(&mut reader, MAX_RECORD_BYTES as u64 + 1);
                let count = bounded
                    .read_until(b'\n', &mut line)
                    .map_err(|_| Error::Storage)?;
                if count == 0 {
                    break;
                }
                total += count as u64;
                if total > MAX_JOURNAL_BYTES {
                    return Err(Error::Storage);
                }
                if count > MAX_RECORD_BYTES || line.last() != Some(&b'\n') {
                    return Err(Error::Storage);
                }
                let record: Record = serde_json::from_slice(&line).map_err(|_| Error::Storage)?;
                record.validate()?;
                records.push(record);
            }
            if total != self.bytes {
                return Err(Error::Storage);
            }
            self.poisoned = false;
            self.check_binding(false)?;
            Ok(records)
        }

        fn append(&mut self, record: &Record) -> Result<()> {
            self.check_binding(false)?;
            record.validate()?;
            let mut line = serde_json::to_vec(record).map_err(|_| Error::Storage)?;
            line.push(b'\n');
            if line.len() > MAX_RECORD_BYTES {
                return Err(Error::InvalidPlan);
            }
            let next = self
                .bytes
                .checked_add(line.len() as u64)
                .ok_or(Error::Capacity)?;
            if next > MAX_JOURNAL_BYTES {
                return Err(Error::Capacity);
            }
            if self
                .file
                .write_all(&line)
                .and_then(|_| self.file.sync_all())
                .is_err()
            {
                self.poisoned = true;
                return Err(Error::Storage);
            }
            self.bytes = next;
            self.check_binding(true)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        fn private() -> std::result::Result<tempfile::TempDir, Box<dyn std::error::Error>> {
            let directory = tempfile::tempdir()?;
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
            Ok(directory)
        }

        #[test]
        fn rejects_root_links_modes_and_duplicate_owners()
        -> std::result::Result<(), Box<dyn std::error::Error>> {
            let directory = private()?;
            if geteuid().as_raw() == 0 {
                assert!(matches!(
                    FileJournal::open(directory.path()),
                    Err(Error::Storage)
                ));
                return Ok(());
            }
            let first = FileJournal::open(directory.path());
            assert!(first.is_ok());
            assert!(matches!(
                FileJournal::open(directory.path()),
                Err(Error::Busy)
            ));
            drop(first);
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755))?;
            assert!(matches!(
                FileJournal::open(directory.path()),
                Err(Error::Storage)
            ));
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
            let alias = directory.path().join("alias");
            symlink(directory.path(), &alias)?;
            assert!(matches!(FileJournal::open(&alias), Err(Error::Storage)));
            let path = directory.path().join("transactions.jsonl");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(matches!(
                FileJournal::open(directory.path()),
                Err(Error::Storage)
            ));
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            fs::hard_link(&path, directory.path().join("hardlink"))?;
            assert!(matches!(
                FileJournal::open(directory.path()),
                Err(Error::Storage)
            ));
            Ok(())
        }

        #[test]
        fn torn_and_oversized_records_fail_closed()
        -> std::result::Result<(), Box<dyn std::error::Error>> {
            if geteuid().as_raw() == 0 {
                return Ok(());
            }
            for body in [
                b"{\"torn\":".to_vec(),
                vec![b' '; MAX_RECORD_BYTES + 1],
                b"{}\n".to_vec(),
            ] {
                let directory = private()?;
                let mut first = FileJournal::open(directory.path()).map_err(|_| "open")?;
                first.file.write_all(&body)?;
                drop(first);
                let mut reopened = FileJournal::open(directory.path()).map_err(|_| "reopen")?;
                assert!(!reopened.poisoned);
                assert_eq!(reopened.load().err(), Some(Error::Storage));
                assert!(reopened.poisoned);
                assert_eq!(fs::read(directory.path().join(NAME))?, body);
            }
            Ok(())
        }

        #[test]
        fn changed_journal_or_directory_fails_closed_until_reopen()
        -> std::result::Result<(), Box<dyn std::error::Error>> {
            if geteuid().is_root() {
                return Ok(());
            }
            for case in 0..6 {
                let base = private()?;
                let dir = base.path().join("state");
                fs::create_dir(&dir)?;
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
                let mut journal = FileJournal::open(&dir).map_err(|_| "open")?;
                let path = dir.join(NAME);
                let saved = base.path().join("saved");
                match case {
                    0 => fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?,
                    1 => fs::set_permissions(&dir, fs::Permissions::from_mode(0o750))?,
                    2 => fs::hard_link(&path, &saved)?,
                    3 => {
                        fs::rename(&path, &saved)?;
                        fs::write(&path, b"")?;
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
                    }
                    4 => {
                        fs::rename(&dir, &saved)?;
                        fs::create_dir(&dir)?;
                        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
                        fs::rename(saved.join(NAME), &path)?;
                    }
                    _ => OpenOptions::new()
                        .append(true)
                        .open(&path)?
                        .write_all(b" ")?,
                }
                assert_eq!(journal.load().err(), Some(Error::Storage), "case {case}");
                assert!(journal.poisoned);
                if case == 1 {
                    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
                    assert_eq!(journal.load().err(), Some(Error::Storage));
                }
            }
            Ok(())
        }

        #[test]
        fn non_regular_and_aliased_paths_never_become_journals()
        -> std::result::Result<(), Box<dyn std::error::Error>> {
            if geteuid().is_root() {
                return Ok(());
            }
            let directory = private()?;
            let pipe = directory.path().join(NAME);
            nix::unistd::mkfifo(&pipe, Mode::from_bits_truncate(0o600))?;
            assert!(matches!(FileJournal::open(&pipe), Err(Error::Storage)));
            assert!(matches!(
                FileJournal::open(directory.path()),
                Err(Error::Storage)
            ));
            let second = private()?;
            let alias = directory.path().join("indirect");
            symlink(second.path(), &alias)?;
            let child = second.path().join("child");
            fs::create_dir(&child)?;
            fs::set_permissions(&child, fs::Permissions::from_mode(0o700))?;
            assert!(matches!(
                FileJournal::open(&alias.join("child")),
                Err(Error::Storage)
            ));
            assert!(!child.join(NAME).exists());
            Ok(())
        }
    }
}
