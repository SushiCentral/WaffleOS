// SPDX-License-Identifier: Apache-2.0
//! Linux per-user service discovery. Root and set-ID execution are refused.
use crate::{ErrorCode, Result, WaffleError};
use nix::unistd::{getegid, geteuid, getgid, getuid};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

/// Name beneath the verified XDG runtime directory.
pub const SOCKET_NAME: &str = "waffled.sock";

/// Require a real directory, owned by this user, with mode 0700.
pub fn verify_private_directory(path: &Path, uid: u32) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| WaffleError::new(ErrorCode::Io, "Cannot inspect the runtime directory."))?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != uid
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(WaffleError::new(
            ErrorCode::Unauthorized,
            "Runtime directories must be owned by you with permissions 0700.",
        ));
    }
    Ok(())
}

/// Find or create the private Waffle runtime directory without replacing files.
pub fn runtime_directory(create: bool) -> Result<PathBuf> {
    let uid = geteuid().as_raw();
    if uid == 0 || getuid() != geteuid() || getgid() != getegid() {
        return Err(WaffleError::new(
            ErrorCode::Unauthorized,
            "Run Waffle as an ordinary user, without privilege elevation.",
        ));
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| {
            WaffleError::new(
                ErrorCode::InvalidInput,
                "XDG_RUNTIME_DIR must be set by your login session.",
            )
        })?;
    if !base.is_absolute() || fs::canonicalize(&base).ok().as_ref() != Some(&base) {
        return Err(WaffleError::new(
            ErrorCode::Unauthorized,
            "The runtime path must be absolute and contain no symlinks or traversal.",
        ));
    }
    verify_private_directory(&base, uid)?;
    let directory = base.join("waffle");
    if create {
        match fs::DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(_) => {
                return Err(WaffleError::new(
                    ErrorCode::Io,
                    "Cannot create the Waffle runtime directory.",
                ));
            }
        }
    }
    verify_private_directory(&directory, uid)?;
    Ok(directory)
}
