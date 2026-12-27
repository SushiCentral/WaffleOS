// SPDX-License-Identifier: Apache-2.0
//! Private, unprivileged launcher for read-only commands in the packaged unit.
//! A separate process avoids unsafe pre-exec callbacks in the threaded daemon.
use super::{BackendEnvironment, ReadCommand, cgroup, preview_helper_path};
use nix::unistd::{getegid, geteuid, getgid, getppid, getuid};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    os::unix::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::{Command, ExitCode},
};

const FLAG: &str = "WAFFLE_DELEGATE_READS";
const SERVICE: &str = "waffled.service";
const DAEMON: &str = "/usr/bin/waffled";
const PREVIEW: &str = "/usr/bin/waffle-upgrade-preview";
const MAX_REQUEST: usize = 4096;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Request {
    Read(ReadCommand),
    Preview,
}

fn unit_path(raw: &str, uid: u32) -> Option<PathBuf> {
    let mut lines = raw.lines();
    let path = lines.next()?.strip_prefix("0::/")?;
    if lines.next().is_some() || uid == 0 || path.is_empty() || path.len() > 4096 {
        return None;
    }
    let mut parts = path.split('/');
    if parts.next()? != "user.slice"
        || parts.next()? != format!("user-{uid}.slice")
        || parts.next()? != format!("user@{uid}.service")
    {
        return None;
    }
    let mut rest = parts.peekable();
    while let Some(part) = rest.next() {
        if part.is_empty()
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"@.-_".contains(&b))
        {
            return None;
        }
        if rest.peek().is_none() {
            return (part == SERVICE).then(|| Path::new("/sys/fs/cgroup").join(path));
        }
        if !part.ends_with(".slice") {
            return None;
        }
    }
    None
}

fn current() -> Option<PathBuf> {
    let uid = getuid();
    if uid.is_root()
        || uid != geteuid()
        || getgid() != getegid()
        || std::env::current_exe().ok()? != Path::new(DAEMON)
    {
        return None;
    }
    let path = unit_path(&fs::read_to_string("/proc/self/cgroup").ok()?, uid.as_raw())?;
    (path.canonicalize().ok()? == path).then_some(path)
}

pub(super) fn placement() -> super::Result<Option<PathBuf>> {
    match std::env::var_os(FLAG).as_deref() {
        None => Ok(None),
        Some(flag) if flag == "1" => current().map(Some).ok_or_else(unavailable),
        Some(_) => Err(unavailable()),
    }
}

pub(super) fn unavailable() -> waffle_core::WaffleError {
    waffle_core::WaffleError::new(
        waffle_core::ErrorCode::BackendUnavailable,
        "The delegated package reader is unavailable.",
    )
}

pub(super) fn command(
    scope: &cgroup::CgroupScope,
    environment: BackendEnvironment<'_>,
) -> super::Result<tokio::process::Command> {
    let request = match environment {
        BackendEnvironment::PackageTools(operation) => Request::Read(operation.clone()),
        BackendEnvironment::UpgradePreview => Request::Preview,
        #[cfg(test)]
        BackendEnvironment::Fixture => return Err(unavailable()),
    };
    let encoded = serde_json::to_string(&request).map_err(|_| unavailable())?;
    if encoded.len() > MAX_REQUEST {
        return Err(unavailable());
    }
    let mut command = tokio::process::Command::new("/proc/self/exe");
    command
        .arg("--delegated-read")
        .arg(scope.directory().file_name().ok_or_else(unavailable)?)
        .arg(scope.inode().to_string())
        .arg(encoded);
    Ok(command)
}

fn decode(encoded: &str) -> Option<Command> {
    if encoded.len() > MAX_REQUEST {
        return None;
    }
    let (program, args, package_tools) = match serde_json::from_str(encoded).ok()? {
        Request::Read(operation) => {
            let (program, args) = operation.invocation().ok()?;
            (program, args, true)
        }
        Request::Preview => (PREVIEW, Vec::new(), false),
    };
    let mut command = Command::new(program);
    command.args(args).env_clear().env("LC_ALL", "C");
    if package_tools {
        command.env("PATH", "/usr/bin:/bin");
        for name in super::PACKAGE_ENV {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    Some(command)
}

fn parse_child(name: &str, parent: i32) -> Option<&str> {
    if parent <= 1
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        return None;
    }
    let suffix = name.strip_prefix(&format!("{}{}-", cgroup::CHILD_PREFIX, parent))?;
    let id = suffix.parse::<u64>().ok()?;
    (id != 0 && id.to_string() == suffix).then_some(name)
}

fn launch(args: Vec<OsString>) -> Option<()> {
    let [name, inode, request] = args.as_slice() else {
        return None;
    };
    let parent = getppid().as_raw();
    let name = parse_child(name.to_str()?, parent)?;
    let inode = inode.to_str()?.parse::<u64>().ok()?;
    let scope = current()?.join(name);
    let mut command = decode(request.to_str()?)?;
    if command.get_program() == PREVIEW && preview_helper_path().ok()? != Path::new(PREVIEW) {
        return None;
    }
    cgroup::join(&scope, inode).ok()?;
    if getppid().as_raw() != parent {
        return None;
    }
    // Successful exec replaces this process, preserving its group, pipes
    // and credentials. The parent owns cleanup regardless of the exit path.
    let _ = command.exec();
    None
}

/// Internal packaged-service entry point. Errors return a fixed nonzero
/// status without revealing arguments, environment or local paths.
pub fn run_delegated_read() -> ExitCode {
    let _ = launch(std::env::args_os().skip(2).take(4).collect());
    ExitCode::from(125)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_path_is_the_current_users_unit_only() {
        let good = "0::/user.slice/user-1234.slice/user@1234.service/app.slice/waffled.service\n";
        assert!(unit_path(good, 1234).is_some());
        for raw in [
            "0::/".to_owned(),
            "0::/system.slice/waffled.service".to_owned(),
            good.replace("app.slice", ".."),
            good.replace("app.slice", "unsafe.service"),
            good.replace("waffled.service", "other.service"),
            good.replace("waffled.service", "waffled.service/child"),
            format!("{good}{good}"),
        ] {
            assert!(unit_path(&raw, 1234).is_none());
        }
        assert!(unit_path(good, 1235).is_none());
        assert!(unit_path(good, 0).is_none());
    }

    #[test]
    fn only_parent_owned_child_names_are_accepted() {
        assert_eq!(
            parse_child("waffle-backend-777-2", 777),
            Some("waffle-backend-777-2")
        );
        for name in [
            "",
            "waffle-backend-778-2",
            "waffle-backend-777-0",
            "waffle-backend-777-+2",
            "../waffle-backend-777-2",
            "waffle-backend-777-2/..",
            "waffle-backend-777-02",
        ] {
            assert!(parse_child(name, 777).is_none());
        }
    }

    #[test]
    fn typed_launcher_revalidates_the_read_and_cannot_accept_a_program() {
        let request = Request::Read(ReadCommand::PacmanMetadata {
            id: "core/bash".into(),
        });
        let args = serde_json::to_string(&request)
            .ok()
            .and_then(|e| decode(&e));
        assert!(
            args.is_some_and(|cmd| cmd.get_program() == "/usr/bin/pacman"
                && cmd.get_args().last().is_some_and(|arg| arg == "core/bash"))
        );
        assert!(
            decode(r#""Preview""#)
                .is_some_and(|cmd| cmd.get_program() == PREVIEW && cmd.get_args().len() == 0)
        );
        for invalid in [
            r#"{"Read":{"PacmanMetadata":{"id":"--sync"}}}"#,
            r#"{"Read":{"PacmanMetadata":{"id":"core/bash","exec":"test"}}}"#,
            r#"{"Read":{"FlatpakCatalog":{"scope":"user","remote":"../other"}}}"#,
            r#"{"Read":{"FlatpakUpdates":{"kind":"runtime","scope":"user","remote":"--refresh"}}}"#,
            r#"{"Read":{"FlatpakActive":{"kind":"runtime","scope":"system","apply":true}}}"#,
            r#"{"Read":{"FlatpakDeployment":{"kind":"runtime","scope":"user","id":"--help"}}}"#,
            r#"{"Read":{"FlatpakCatalogCommit":{"kind":"runtime","scope":"system","id":"org.example.Test/x86_64/stable","remote":"--unsafe"}}}"#,
            r#"{"Read":{"FlatpakActive":{"kind":"--refresh","scope":"system"}}}"#,
            r#"{"Read":{"FlatpakActive":{"scope":"system"}}}"#,
            r#"{"Read":{"FlatpakRuntimeApps":{"scope":"user","id":"--unsafe"}}}"#,
            r#"{"Read":{"FlatpakRuntimeApps":{"scope":"user","remote":"other"}}}"#,
            r#"{"Read":{"PacmanInstall":"bash"}}"#,
            r#"{"Preview":{"path":"/bin/other"}}"#,
            r#"{"exec":"/usr/bin/pacman"}"#,
            &"X".repeat(MAX_REQUEST + 1),
        ] {
            assert!(decode(invalid).is_none());
        }
    }
}
