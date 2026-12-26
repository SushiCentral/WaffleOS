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
    use nix::{libc::O_NOFOLLOW, unistd::geteuid};
    use std::{
        fs::{File, OpenOptions},
        io::{BufRead, BufReader, Seek, SeekFrom, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };

    /// Ordinary-user-only private journal, held under an exclusive OS file lock.
    /// Directory must already exist with mode 0700, owned by this non-root UID.
    /// There is no caller-selected journal filename, compaction or delete API.
    pub struct FileJournal {
        file: File,
        bytes: u64,
        poisoned: bool,
    }

    impl FileJournal {
        /// Validate directory and file without following a final-component link.
        /// The parent of the supplied private directory must be trusted by the
        /// caller, as with XDG_STATE_HOME; no world-writable ancestor is safe.
        pub fn open(directory: &Path) -> Result<Self> {
            let uid = geteuid().as_raw();
            if uid == 0 {
                return Err(Error::Storage);
            }
            let directory_file = OpenOptions::new()
                .read(true)
                .custom_flags(O_NOFOLLOW)
                .open(directory)
                .map_err(|_| Error::Storage)?;
            let metadata = directory_file.metadata().map_err(|_| Error::Storage)?;
            if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o7777 != 0o700 {
                return Err(Error::Storage);
            }
            let path = directory.join("transactions.jsonl");
            // O_NOFOLLOW and regular-file/nlink checks reject links. The private
            // directory and trusted parent prevent replacement by other UIDs.
            let opened = OpenOptions::new()
                .read(true)
                .append(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(O_NOFOLLOW)
                .open(&path);
            let (file, created) = match opened {
                Ok(file) => (file, true),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
                    OpenOptions::new()
                        .read(true)
                        .append(true)
                        .custom_flags(O_NOFOLLOW)
                        .open(&path)
                        .map_err(|_| Error::Storage)?,
                    false,
                ),
                Err(_) => return Err(Error::Storage),
            };
            let metadata = file.metadata().map_err(|_| Error::Storage)?;
            if !metadata.is_file()
                || metadata.uid() != uid
                || metadata.mode() & 0o7777 != 0o600
                || metadata.nlink() != 1
                || metadata.len() > MAX_JOURNAL_BYTES
            {
                return Err(Error::Storage);
            }
            file.try_lock().map_err(|_| Error::Busy)?;
            // Persist directory entry creation before any work is accepted.
            if created {
                file.sync_all().map_err(|_| Error::Storage)?;
                directory_file.sync_all().map_err(|_| Error::Storage)?;
            }
            Ok(Self {
                file,
                bytes: metadata.len(),
                poisoned: false,
            })
        }
    }

    impl Journal for FileJournal {
        fn load(&mut self) -> Result<Vec<Record>> {
            if self.poisoned {
                return Err(Error::Storage);
            }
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
            Ok(records)
        }

        fn append(&mut self, record: &Record) -> Result<()> {
            if self.poisoned {
                return Err(Error::Storage);
            }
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
            Ok(())
        }
    }

    // Keep fs only in the tests below.
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;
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
            let directory = private()?;
            let mut journal = FileJournal::open(directory.path()).map_err(|_| "open")?;
            journal.file.write_all(b"{\"torn\":")?;
            assert_eq!(journal.load().err(), Some(Error::Storage));
            journal.file.set_len(0)?;
            journal.file.write_all(&vec![b' '; MAX_RECORD_BYTES + 1])?;
            assert_eq!(journal.load().err(), Some(Error::Storage));
            Ok(())
        }
    }
}
