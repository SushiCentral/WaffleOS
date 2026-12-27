// SPDX-License-Identifier: Apache-2.0
//! Allowlisted process commands with fixed executable paths and bounded lifetime/output.
use crate::{FlatpakKind, Task};
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use waffle_config::valid_remote;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{InstallationScope, PackageQuery, PackageSource, validate_id};

#[cfg(target_os = "linux")]
mod cgroup;
#[cfg(target_os = "linux")]
mod launcher;
#[cfg(target_os = "linux")]
pub use launcher::run_delegated_read;

/// Narrow backend command set; no executable or arbitrary option can arrive over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(target_os = "linux", serde(deny_unknown_fields))]
pub enum ReadCommand {
    /// List installed packages from pacman's local database.
    PacmanInstalled,
    /// Compare installed packages with existing sync databases; never refresh them.
    PacmanUpdates,
    /// Search cached pacman sync databases; never refresh them.
    PacmanSearch {
        /// Literal validated text, escaped as a POSIX extended regex.
        literal: String,
    },
    /// Inspect repository/name in the current sync databases.
    PacmanMetadata {
        /// Validated exact identifier.
        id: String,
    },
    /// List cached references from one existing remote in a selected scope.
    FlatpakCatalog {
        /// Configured remote name, never a path or URL.
        remote: String,
        /// Explicit system or daemon-owner user namespace.
        scope: InstallationScope,
    },
    /// Ask Flatpak which updates it sees in one configured catalog.
    FlatpakUpdates {
        /// Only the selected ref kind may be returned.
        kind: FlatpakKind,
        /// Configured remote, validated again by the launcher.
        remote: String,
        /// Explicit system or daemon-owner user namespace.
        scope: InstallationScope,
    },
    /// Read the exact identity, origin and commit of one deployed ref.
    FlatpakDeployment {
        /// Only the selected ref kind may be returned.
        kind: FlatpakKind,
        /// Validated name/architecture/branch.
        id: String,
        /// Configured installation scope.
        scope: InstallationScope,
    },
    /// Read the selected catalog commit only after the local origin matches.
    FlatpakCatalogCommit {
        /// Only the selected ref kind may be returned.
        kind: FlatpakKind,
        /// Validated name/architecture/branch.
        id: String,
        /// Configured remote name.
        remote: String,
        /// Configured installation scope.
        scope: InstallationScope,
    },
    /// Read active commits for comparison with pending updates.
    FlatpakActive {
        /// Only the selected ref kind may be returned.
        kind: FlatpakKind,
        /// Same installation used by the cached listing.
        scope: InstallationScope,
    },
    /// Read all direct runtime declarations locally. No caller input is passed to Flatpak.
    FlatpakRuntimeApps {
        /// Application installation scope fixed by the daemon.
        scope: InstallationScope,
    },
    /// Enumerate applications in one local Flatpak installation, without a catalog.
    FlatpakInstalled {
        /// Explicit system or daemon-owner user namespace.
        scope: InstallationScope,
    },
}

impl ReadCommand {
    /// Produce a fixed binary and argument array after independent validation.
    pub fn invocation(&self) -> Result<(&'static str, Vec<String>)> {
        match self {
            Self::PacmanInstalled => Ok((
                "/usr/bin/pacman",
                vec!["-Q".into(), "--color".into(), "never".into()],
            )),
            Self::PacmanUpdates => Ok(("/usr/bin/pacman", vec!["-Qu".into()])),
            Self::PacmanSearch { literal } => {
                PackageQuery {
                    query: literal.clone(),
                    source: Some(PackageSource::System),
                }
                .validate()?;
                let mut escaped = String::new();
                for ch in literal.chars() {
                    if ".^$*+?()[]{}|\\".contains(ch) {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                // pacman treats a lone '-' target as stdin, even after '--'.
                if escaped == "-" {
                    escaped = "[-]".into();
                }
                Ok((
                    "/usr/bin/pacman",
                    vec![
                        "--sync".into(),
                        "--search".into(),
                        "--color".into(),
                        "never".into(),
                        "--".into(),
                        escaped,
                    ],
                ))
            }
            Self::PacmanMetadata { id } => {
                validate_id(PackageSource::System, id)?;
                Ok((
                    "/usr/bin/pacman",
                    vec![
                        "--sync".into(),
                        "--info".into(),
                        "--color".into(),
                        "never".into(),
                        "--".into(),
                        id.clone(),
                    ],
                ))
            }
            Self::FlatpakCatalog { remote, scope } => {
                if !valid_remote(remote) {
                    return Err(WaffleError::new(
                        ErrorCode::InvalidInput,
                        "Invalid configured Flatpak remote.",
                    ));
                }
                Ok((
                    "/usr/bin/flatpak",
                    vec![
                        scope_arg(*scope).into(),
                        "remote-ls".into(),
                        "--cached".into(),
                        "--app".into(),
                        "--columns=application:full,name:full,description:full,version:full,arch:full,branch:full".into(),
                        "--".into(),
                        remote.clone(),
                    ],
                ))
            }
            Self::FlatpakUpdates { remote, scope, kind } => {
                if !valid_remote(remote) {
                    return Err(WaffleError::new(
                        ErrorCode::InvalidInput,
                        "Invalid configured Flatpak remote.",
                    ));
                }
                Ok(("/usr/bin/flatpak", vec![
                    scope_arg(*scope).into(),
                    "remote-ls".into(),
                    "--cached".into(),
                    "--updates".into(),
                    kind.filter().into(),
                    "--all".into(),
                    "--columns=ref:full,origin:full,commit:full".into(),
                    "--".into(),
                    remote.clone(),
                ]))
            }
            Self::FlatpakDeployment {id, scope, kind} => {
                validate_id(PackageSource::Flatpak,id)?;
                Ok(("/usr/bin/flatpak", vec![
                    scope_arg(*scope).into(), "info".into(), "--show-ref".into(),
                    "--show-origin".into(), "--show-commit".into(), "--".into(), format!("{}{id}", kind.prefix()),
                ]))
            }
            Self::FlatpakCatalogCommit {id, remote, scope, kind} => {
                validate_id(PackageSource::Flatpak,id)?;
                if !valid_remote(remote) {
                    return Err(WaffleError::new(ErrorCode::InvalidInput, "Invalid configured Flatpak remote."));
                }
                Ok(("/usr/bin/flatpak", vec![
                    scope_arg(*scope).into(), "remote-info".into(), "--cached".into(),
                    "--show-ref".into(), "--show-commit".into(), "--".into(), remote.clone(), format!("{}{id}", kind.prefix()),
                ]))
            }
            Self::FlatpakActive { scope, kind } => Ok(("/usr/bin/flatpak", vec![
                scope_arg(*scope).into(),
                "list".into(),
                kind.filter().into(),
                "--all".into(),
                "--columns=ref:full,origin:full,active:full".into(),
            ])),
            Self::FlatpakRuntimeApps { scope } => Ok((
                "/usr/bin/flatpak",
                vec![
                    scope_arg(*scope).into(), "list".into(), "--app".into(), "--all".into(),
                    "--columns=ref:full,runtime:full".into(),
                ],
            )),
            Self::FlatpakInstalled { scope } => Ok((
                "/usr/bin/flatpak",
                vec![
                    scope_arg(*scope).into(),
                    "list".into(),
                    "--app".into(),
                    "--columns=application:full,name:full,version:full,arch:full,branch:full,origin:full".into(),
                ],
            )),
        }
    }
}

fn scope_arg(scope: InstallationScope) -> &'static str {
    match scope {
        InstallationScope::System => "--system",
        InstallationScope::User => "--user",
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn operation() -> ReadCommand {
        ReadCommand::PacmanMetadata {
            id: "core/bash".into(),
        }
    }

    const PACMAN_UPDATES_FIXTURE_SCRIPT: &str = "import sys; sys.stdout.write(sys.argv[1]); sys.stderr.write(sys.argv[2]); sys.exit(int(sys.argv[3]))";

    async fn pacman_updates_fixture(stdout: &str, stderr: &str, status: i32) -> Result<String> {
        run_process(
            "/usr/bin/python3",
            &[
                "-c".into(),
                PACMAN_UPDATES_FIXTURE_SCRIPT.into(),
                stdout.into(),
                stderr.into(),
                status.to_string(),
            ],
            &ReadCommand::PacmanUpdates,
            Duration::from_secs(2),
        )
        .await
    }

    #[tokio::test]
    async fn flatpak_update_warning_never_looks_like_success() {
        for operation in [
            ReadCommand::FlatpakRuntimeApps {
                scope: InstallationScope::User,
            },
            ReadCommand::FlatpakUpdates {
                kind: FlatpakKind::App,
                remote: "example".into(),
                scope: InstallationScope::User,
            },
            ReadCommand::FlatpakActive {
                kind: FlatpakKind::App,
                scope: InstallationScope::System,
            },
            ReadCommand::FlatpakDeployment {
                kind: FlatpakKind::App,
                id: "org.example.Test/x86_64/stable".into(),
                scope: InstallationScope::User,
            },
            ReadCommand::FlatpakCatalogCommit {
                kind: FlatpakKind::App,
                id: "org.example.Test/x86_64/stable".into(),
                remote: "example".into(),
                scope: InstallationScope::System,
            },
        ] {
            let result = run_process(
                "/usr/bin/python3",
                &[
                    "-c".into(),
                    PACMAN_UPDATES_FIXTURE_SCRIPT.into(),
                    String::new(),
                    "warning: unavailable".into(),
                    "0".into(),
                ],
                &operation,
                Duration::from_secs(2),
            )
            .await;
            assert_eq!(
                result.err().map(|error| error.code),
                Some(ErrorCode::BackendFailure)
            );
        }
    }

    const PREVIEW_FIXTURE_SCRIPT: &str = "import sys; sys.stdout.write(sys.argv[1]); sys.stderr.write(sys.argv[2]); sys.exit(int(sys.argv[3]))";

    async fn preview_fixture(stdout: &str, stderr: &str, status: i32) -> Result<String> {
        run_preview_process(
            Path::new("/usr/bin/python3"),
            &[
                "-c".into(),
                PREVIEW_FIXTURE_SCRIPT.into(),
                stdout.into(),
                stderr.into(),
                status.to_string(),
            ],
            Duration::from_secs(2),
        )
        .await
    }

    #[tokio::test]
    async fn process_deadline_exit_status_and_execution_failures() {
        let timeout = run_process(
            "/usr/bin/sleep",
            &["5".into()],
            &operation(),
            Duration::from_millis(30),
        )
        .await;
        assert_eq!(timeout.err().map(|e| e.code), Some(ErrorCode::Timeout));
        let failure =
            run_process("/usr/bin/false", &[], &operation(), Duration::from_secs(2)).await;
        assert_eq!(
            failure.err().map(|e| e.code),
            Some(ErrorCode::BackendFailure)
        );
        let missing = run_process(
            "/waffle-test-missing-executable",
            &[],
            &operation(),
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(
            missing.err().map(|e| e.code),
            Some(ErrorCode::BackendUnavailable)
        );
        let denied = run_process("/dev/null", &[], &operation(), Duration::from_secs(2)).await;
        assert_eq!(
            denied.err().map(|e| e.code),
            Some(ErrorCode::BackendFailure)
        );
    }

    #[tokio::test]
    async fn pacman_updates_empty_and_missing_database_statuses_are_distinct() -> Result<()> {
        assert_eq!(pacman_updates_fixture("", "", 1).await?, "");
        assert_eq!(
            pacman_updates_fixture("", "error: no usable package repositories configured.\n", 1)
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendUnavailable)
        );
        assert_eq!(
            pacman_updates_fixture(
                "",
                "warning: database file for 'core' does not exist (use '-Sy' to download)\nwarning: database file for 'extra' does not exist (use '-Sy' to download)\n",
                1
            )
            .await
            .err()
            .map(|error| error.code),
            Some(ErrorCode::BackendUnavailable)
        );
        assert_eq!(
            pacman_updates_fixture("", "error: invalid or corrupted database\n", 1)
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendFailure)
        );
        assert_eq!(
            pacman_updates_fixture(
                "bash 5.3-1 -> 5.4-1\n",
                "warning: database file for 'core' does not exist (use '-Sy' to download)\n",
                0
            )
            .await
            .err()
            .map(|error| error.code),
            Some(ErrorCode::BackendUnavailable)
        );
        assert_eq!(
            pacman_updates_fixture(
                "",
                "warning: database file for 'core' does not exist (use '-Sy' to download)\nerror: database 'extra' is invalid or corrupted\n",
                1
            )
            .await
            .err()
            .map(|error| error.code),
            Some(ErrorCode::BackendFailure)
        );
        assert_eq!(pacman_updates_fixture("", "", 0).await?, "");
        assert_eq!(
            pacman_updates_fixture("update row\n", "warning: unexpected\n", 0)
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendFailure)
        );
        Ok(())
    }

    #[tokio::test]
    async fn upgrade_preview_exit_statuses_and_stderr_are_strict() {
        assert_eq!(preview_fixture("plan", "", 0).await.as_deref(), Ok("plan"));
        for (status, expected) in [
            (20, ErrorCode::Busy),
            (21, ErrorCode::BackendUnavailable),
            (22, ErrorCode::ResolutionFailed),
            (23, ErrorCode::BackendFailure),
            (24, ErrorCode::BackendFailure),
        ] {
            assert_eq!(
                preview_fixture("", "", status)
                    .await
                    .err()
                    .map(|error| error.code),
                Some(expected),
                "unexpected mapping for helper exit {status}"
            );
        }
        for (stdout, stderr, status) in [("plan", "warning", 0), ("", "diagnostic", 22)] {
            assert_eq!(
                preview_fixture(stdout, stderr, status)
                    .await
                    .err()
                    .map(|error| error.code),
                Some(ErrorCode::BackendFailure)
            );
        }
    }

    #[tokio::test]
    async fn native_output_limit_and_utf8_validation() {
        let overflow = run_process(
            "/usr/bin/head",
            &["-c".into(), "4194305".into(), "/dev/zero".into()],
            &operation(),
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(
            overflow.err().map(|e| e.code),
            Some(ErrorCode::BackendFailure)
        );
        let invalid = run_process(
            "/usr/bin/printf",
            &["\\377".into()],
            &operation(),
            Duration::from_secs(2),
        )
        .await;
        assert_eq!(
            invalid.err().map(|e| e.code),
            Some(ErrorCode::BackendFailure)
        );
    }

    #[tokio::test]
    async fn timeout_overflow_and_cancellation_stop_backend_descendants()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Python is a native-test prerequisite only; IPC cannot select this
        // executable or these arguments. Both processes retain the new group.
        const SCRIPT: &str = "import os,pathlib,subprocess,sys,time\nchild=subprocess.Popen(['/usr/bin/sleep','30'])\npathlib.Path(sys.argv[1]).write_text(str(os.getpid())+' '+str(child.pid))\nif sys.argv[2]=='overflow':\n sys.stdout.buffer.write(b'x'*4194305); sys.stdout.buffer.flush()\ntime.sleep(30)\n";
        for mode in ["timeout", "overflow", "cancel"] {
            let directory = tempfile::tempdir()?;
            let record = directory.path().join("pids");
            let args = vec![
                "-c".into(),
                SCRIPT.into(),
                record.to_string_lossy().into_owned(),
                mode.into(),
            ];
            let deadline = if mode == "timeout" { 2 } else { 20 };
            let task = tokio::spawn(async move {
                run_process(
                    "/usr/bin/python3",
                    &args,
                    &operation(),
                    Duration::from_secs(deadline),
                )
                .await
            });
            let pids = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if let Ok(text) = std::fs::read_to_string(&record) {
                        let pids: Vec<u32> = text
                            .split_whitespace()
                            .filter_map(|value| value.parse().ok())
                            .collect();
                        if pids.len() == 2 {
                            break pids;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await?;
            if mode == "cancel" {
                task.abort();
                assert!(task.await.is_err_and(|error| error.is_cancelled()));
            } else {
                let result = task.await?;
                assert_eq!(
                    result.err().map(|error| error.code),
                    Some(if mode == "timeout" {
                        ErrorCode::Timeout
                    } else {
                        ErrorCode::BackendFailure
                    })
                );
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    // An exited orphan can briefly be a zombie until PID 1
                    // reaps it; it is no longer executing backend work.
                    let live = pids.iter().any(|pid| {
                        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|text| {
                            text.rsplit_once(") ")
                                .is_some_and(|(_, state)| !state.starts_with('Z'))
                        })
                    });
                    if !live {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await?;
        }
        Ok(())
    }

    fn delegated_cgroup_fixture_root() -> Option<PathBuf> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let effective_uid = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u32>()
            .ok()?;
        if effective_uid == 0 {
            return None;
        }
        let command_line = std::fs::read_to_string("/proc/cmdline").ok()?;
        if !command_line
            .split_ascii_whitespace()
            .any(|argument| argument == "waffle.backend-cgroup=1")
        {
            return None;
        }
        let own_cgroups = std::fs::read_to_string("/proc/self/cgroup").ok()?;
        let cgroup_path = own_cgroups
            .lines()
            .find_map(|line| line.strip_prefix("0::"))?;
        let relative = Path::new(cgroup_path).strip_prefix("/").ok()?;
        let mount = Path::new("/sys/fs/cgroup").canonicalize().ok()?;
        let current = mount.join(relative).canonicalize().ok()?;
        if current.file_name()? != "waffle-backend-cgroup-test.service"
            || current == mount
            || !current.starts_with(&mount)
            || ![
                "cgroup.controllers",
                "cgroup.procs",
                "cgroup.events",
                "cgroup.kill",
            ]
            .iter()
            .all(|interface| current.join(interface).is_file())
        {
            return None;
        }
        Some(current)
    }

    fn backend_cgroup_children(parent: &Path) -> std::io::Result<Vec<PathBuf>> {
        let own_prefix = format!("waffle-backend-{}-", std::process::id());
        let mut children = std::fs::read_dir(parent)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&own_prefix))
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        children.sort();
        Ok(children)
    }

    async fn recorded_descendant_pid(record: &Path) -> std::io::Result<u32> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(text) = std::fs::read_to_string(record)
                    && let Ok(pid) = text.trim().parse::<u32>()
                {
                    return Ok(pid);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "descendant did not start")
        })?
    }

    async fn assert_pid_stopped(pid: u32) -> std::io::Result<()> {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                // A zombie has exited and can only be reaped by its new parent.
                let running =
                    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                        stat.rsplit_once(") ")
                            .is_some_and(|(_, state)| !state.starts_with('Z'))
                    });
                if !running {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "descendant stayed alive"))
    }

    fn fixture_args(mode: &str, record: &Path) -> Vec<String> {
        const SCRIPT: &str = r#"
mode=$1
record=$2
/usr/bin/setsid /bin/sh -c 'printf "%s\n" "$$" > "$1"; exec /usr/bin/sleep 30' waffle-cgroup-descendant "$record" </dev/null >/dev/null 2>&1 &
i=0
while [ ! -s "$record" ] && [ "$i" -lt 100 ]; do
    /usr/bin/sleep 0.01
    i=$((i + 1))
done
[ -s "$record" ] || exit 91
case "$mode" in
    success) exit 0 ;;
    timeout|cancel) exec /usr/bin/sleep 30 ;;
    overflow) exec /usr/bin/head -c 4194305 /dev/zero ;;
esac
"#;
        vec![
            "-c".into(),
            SCRIPT.into(),
            "waffle-cgroup-fixture".into(),
            mode.into(),
            record.to_string_lossy().into_owned(),
        ]
    }

    async fn run_cgroup_fixture(
        parent: &Path,
        mode: &str,
        record: &Path,
        timeout: Duration,
    ) -> Result<std::process::Output> {
        supervise_process_in_cgroup(
            Path::new("/bin/sh"),
            &fixture_args(mode, record),
            timeout,
            BackendEnvironment::Fixture,
            parent,
        )
        .await
    }

    #[tokio::test]
    #[ignore = "requires the delegated cgroup-v2 VM fixture"]
    async fn delegated_cgroup_stops_detached_backend_descendants()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let parent = delegated_cgroup_fixture_root().ok_or(
            "required VM gate failed: expected non-root UID, exact boot marker, and delegated unit cgroup",
        )?;
        let original_children = backend_cgroup_children(&parent)?;
        assert!(
            original_children.is_empty(),
            "the test unit already contains an owned-looking backend cgroup"
        );
        let temporary = tempfile::tempdir()?;

        for (mode, timeout, expected_code) in [
            ("success", Duration::from_secs(10), None),
            ("timeout", Duration::from_secs(2), Some(ErrorCode::Timeout)),
            (
                "overflow",
                Duration::from_secs(10),
                Some(ErrorCode::BackendFailure),
            ),
        ] {
            let record = temporary.path().join(format!("{mode}.pid"));
            let output = run_cgroup_fixture(&parent, mode, &record, timeout).await;
            let pid = recorded_descendant_pid(&record).await?;
            match expected_code {
                None => assert!(output?.status.success()),
                Some(code) => assert_eq!(output.err().map(|error| error.code), Some(code)),
            }
            assert_pid_stopped(pid).await?;
            assert_eq!(
                backend_cgroup_children(&parent)?,
                original_children,
                "a per-command cgroup remained after the {mode} path"
            );
            println!("delegated cgroup fixture verified mode={mode} pid={pid}");
        }

        let record = temporary.path().join("cancel.pid");
        let cancel_parent = parent.clone();
        let cancel_record = record.clone();
        let task = tokio::spawn(async move {
            run_cgroup_fixture(
                &cancel_parent,
                "cancel",
                &cancel_record,
                Duration::from_secs(20),
            )
            .await
        });
        let pid = recorded_descendant_pid(&record).await?;
        task.abort();
        assert!(task.await.is_err_and(|error| error.is_cancelled()));
        assert_pid_stopped(pid).await?;
        assert_eq!(
            backend_cgroup_children(&parent)?,
            original_children,
            "a per-command cgroup remained after cancellation"
        );
        println!("delegated cgroup fixture verified mode=cancel pid={pid}");
        println!("delegated_cgroup_stops_detached_backend_descendants: PASS");
        Ok(())
    }
}

/// Injectable boundary for fixture testing without executing native tools.
pub trait CommandRunner: Send + Sync {
    /// Run one allowlisted command. Implementations must never invoke a shell.
    fn run(&self, command: ReadCommand) -> Task<'_, String>;

    /// Run the separately-built complete-upgrade resolver, with no caller input.
    fn run_upgrade_preview(&self) -> Task<'_, String> {
        Box::pin(async {
            Err(WaffleError::new(
                ErrorCode::BackendUnavailable,
                "The upgrade preview helper is unavailable.",
            ))
        })
    }
}

/// Native runner, disabled outside Linux.
pub struct NativeRunner {
    /// Entire subprocess deadline, including pipes and exit.
    pub timeout: std::time::Duration,
}

/// Own a dedicated backend process group until its leader has been reaped.
/// Cancellation drops this guard before Tokio drops/reaps the leader. Detached
/// descendants that deliberately leave the group require cgroup supervision.
#[cfg(target_os = "linux")]
struct BackendProcess {
    child: tokio::process::Child,
    cgroup: Option<cgroup::CgroupScope>,
}

#[cfg(target_os = "linux")]
impl BackendProcess {
    fn kill_group(&self) {
        if let Some(id) = self.child.id()
            && let Ok(id) = i32::try_from(id)
        {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(id),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }

    fn cleanup_cgroup(&mut self) -> std::io::Result<()> {
        if let Some(cgroup) = self.cgroup.take() {
            let mut cgroup = cgroup;
            cgroup.cleanup()
        } else {
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for BackendProcess {
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.cleanup_cgroup();
    }
}

impl CommandRunner for NativeRunner {
    fn run(&self, command: ReadCommand) -> Task<'_, String> {
        Box::pin(async move {
            let (program, args) = command.invocation()?;
            #[cfg(target_os = "linux")]
            {
                if !arch_host_available() {
                    return Err(WaffleError::new(
                        ErrorCode::BackendUnavailable,
                        "Native package adapters are enabled only on Arch Linux.",
                    ));
                }
                run_process(program, &args, &command, self.timeout).await
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (program, args);
                Err(WaffleError::new(
                    ErrorCode::BackendUnavailable,
                    "Native package tools require an Arch Linux development VM.",
                ))
            }
        })
    }

    fn run_upgrade_preview(&self) -> Task<'_, String> {
        Box::pin(async move {
            #[cfg(target_os = "linux")]
            {
                if !arch_host_available() {
                    return Err(WaffleError::new(
                        ErrorCode::BackendUnavailable,
                        "The native upgrade preview is enabled only on Arch Linux.",
                    ));
                }
                let program = preview_helper_path()?;
                run_preview_process(&program, &[], self.timeout).await
            }
            #[cfg(not(target_os = "linux"))]
            {
                Err(WaffleError::new(
                    ErrorCode::BackendUnavailable,
                    "The native upgrade preview requires an Arch Linux development VM.",
                ))
            }
        })
    }
}

#[cfg(target_os = "linux")]
fn arch_host_available() -> bool {
    std::fs::read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
}

#[cfg(target_os = "linux")]
fn preview_helper_path() -> Result<PathBuf> {
    let executable = std::env::current_exe().ok();
    if let Some(executable) = executable.as_ref()
        && executable.file_name().is_some_and(|name| name == "waffled")
    {
        let directory = executable.parent().ok_or_else(preview_helper_unavailable)?;
        let sibling = directory.join("waffle-upgrade-preview");
        if sibling.is_file() {
            return Ok(sibling);
        }
        // A packaged daemon must never fall back to a helper embedded from a
        // builder's OUT_DIR, which may remain writable by a different user.
        if executable == Path::new("/usr/bin/waffled") {
            return Err(preview_helper_unavailable());
        }
    }

    option_env!("WAFFLE_BUILT_PREVIEW_HELPER")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .ok_or_else(preview_helper_unavailable)
}

#[cfg(target_os = "linux")]
fn preview_helper_unavailable() -> WaffleError {
    WaffleError::new(
        ErrorCode::BackendUnavailable,
        "The native upgrade preview helper is unavailable.",
    )
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum BackendEnvironment<'a> {
    PackageTools(&'a ReadCommand),
    UpgradePreview,
    #[cfg(test)]
    Fixture,
}

#[cfg(all(test, target_os = "linux"))]
fn fixture_command(
    scope: &cgroup::CgroupScope,
    program: &Path,
    args: &[String],
) -> tokio::process::Command {
    use std::ffi::OsString;

    let mut launcher_args = vec![
        OsString::from("-c"),
        OsString::from(
            "printf '%s\\n' \"$$\" > \"$1/cgroup.procs\" || exit 125; shift; exec \"$@\"",
        ),
        OsString::from("waffle-cgroup-launcher"),
        scope.directory().as_os_str().to_os_string(),
        program.as_os_str().to_os_string(),
    ];
    launcher_args.extend(args.iter().map(|arg| OsString::from(arg.as_str())));
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(launcher_args);
    command
}

#[cfg(target_os = "linux")]
const PACKAGE_ENV: [&str; 5] = [
    "HOME",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
];

#[cfg(target_os = "linux")]
async fn supervise_process(
    program: &Path,
    args: &[String],
    timeout: std::time::Duration,
    environment: BackendEnvironment<'_>,
) -> Result<std::process::Output> {
    let parent = launcher::placement()?;
    supervise_process_with_placement(program, args, timeout, environment, parent.as_deref()).await
}

#[cfg(target_os = "linux")]
async fn supervise_process_with_placement(
    program: &Path,
    args: &[String],
    timeout: std::time::Duration,
    environment: BackendEnvironment<'_>,
    parent: Option<&Path>,
) -> Result<std::process::Output> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let (stdout_limit, spawn_message, timeout_message) = match environment {
        #[cfg(test)]
        BackendEnvironment::Fixture => {
            (4 * 1024 * 1024, "Cannot start fixture.", "Fixture timeout.")
        }
        BackendEnvironment::PackageTools(_) => (
            4 * 1024 * 1024,
            "Cannot start the package source tool.",
            "The package source took too long to respond.",
        ),
        BackendEnvironment::UpgradePreview => (
            1024 * 1024,
            "Cannot start the upgrade preview helper.",
            "The package resolver took too long to respond.",
        ),
    };
    let cgroup = parent
        .map(cgroup::CgroupScope::create)
        .transpose()
        .map_err(|_| launcher::unavailable())?;
    let mut command = if let Some(scope) = cgroup.as_ref() {
        #[cfg(test)]
        if matches!(environment, BackendEnvironment::Fixture) {
            fixture_command(scope, program, args)
        } else {
            launcher::command(scope, environment)?
        }
        #[cfg(not(test))]
        launcher::command(scope, environment)?
    } else {
        let mut command = tokio::process::Command::new(program);
        command.args(args);
        command
    };
    command
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if matches!(environment, BackendEnvironment::PackageTools(_)) {
        command.env("PATH", "/usr/bin:/bin");
        for name in PACKAGE_ENV {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    let child = command.spawn().map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            ErrorCode::BackendUnavailable
        } else {
            ErrorCode::BackendFailure
        };
        WaffleError::new(code, spawn_message)
    })?;
    let mut process = BackendProcess { child, cgroup };
    let stdout = process
        .child
        .stdout
        .take()
        .ok_or_else(crate::backend_failure)?;
    let stderr = process
        .child
        .stderr
        .take()
        .ok_or_else(crate::backend_failure)?;
    async fn bounded<R: tokio::io::AsyncRead + Unpin>(reader: R, limit: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        reader
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| crate::backend_failure())?;
        if bytes.len() as u64 > limit {
            return Err(crate::backend_failure());
        }
        Ok(bytes)
    }
    let result = tokio::time::timeout(timeout, async {
        let (stdout, stderr) =
            tokio::try_join!(bounded(stdout, stdout_limit), bounded(stderr, 65_536))?;
        let status = process
            .child
            .wait()
            .await
            .map_err(|_| crate::backend_failure())?;
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    })
    .await;
    match result {
        Ok(Ok(output)) => {
            if process.cleanup_cgroup().is_err() {
                return Err(WaffleError::new(
                    ErrorCode::BackendFailure,
                    "The delegated backend cgroup could not be cleaned up.",
                ));
            }
            Ok(output)
        }
        outcome => {
            process.kill_group();
            let cleanup_error = process.cleanup_cgroup().err();
            let _ = process.child.kill().await;
            let _ = process.child.wait().await;
            if cleanup_error.is_some() {
                return Err(WaffleError::new(
                    ErrorCode::BackendFailure,
                    "The delegated backend cgroup could not be cleaned up.",
                ));
            }
            match outcome {
                Ok(Err(error)) => Err(error),
                Err(_) => Err(WaffleError::new(ErrorCode::Timeout, timeout_message)),
                Ok(Ok(_)) => unreachable!(),
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
async fn supervise_process_in_cgroup(
    program: &Path,
    args: &[String],
    timeout: std::time::Duration,
    environment: BackendEnvironment<'_>,
    delegated_parent: &Path,
) -> Result<std::process::Output> {
    supervise_process_with_placement(program, args, timeout, environment, Some(delegated_parent))
        .await
}

#[cfg(target_os = "linux")]
async fn run_preview_process(
    program: &Path,
    args: &[String],
    timeout: std::time::Duration,
) -> Result<String> {
    let output =
        supervise_process(program, args, timeout, BackendEnvironment::UpgradePreview).await?;
    if !output.stderr.is_empty() {
        return Err(crate::backend_failure());
    }
    match output.status.code() {
        Some(0) => String::from_utf8(output.stdout).map_err(|_| crate::backend_failure()),
        Some(20) => Err(WaffleError::new(
            ErrorCode::Busy,
            "The package resolver is busy. Try again shortly.",
        )),
        Some(21) => Err(WaffleError::new(
            ErrorCode::BackendUnavailable,
            "Cached package metadata is unavailable.",
        )),
        Some(22) => Err(WaffleError::new(
            ErrorCode::ResolutionFailed,
            "A complete upgrade plan could not be resolved.",
        )),
        _ => Err(crate::backend_failure()),
    }
}

#[cfg(target_os = "linux")]
async fn run_process(
    program: &str,
    args: &[String],
    operation: &ReadCommand,
    timeout: std::time::Duration,
) -> Result<String> {
    let output = supervise_process(
        Path::new(program),
        args,
        timeout,
        BackendEnvironment::PackageTools(operation),
    )
    .await?;
    let std::process::Output {
        status,
        stdout,
        stderr,
    } = output;
    // pacman reports no search matches with exit 1. Do not hide other errors.
    let empty_search = matches!(operation, ReadCommand::PacmanSearch { .. })
        && status.code() == Some(1)
        && stdout.is_empty()
        && stderr.is_empty();
    // pacman -Qu also uses exit 1 for an empty result set. Missing cached
    // repositories produce stderr diagnostics instead and remain errors.
    let empty_updates = matches!(operation, ReadCommand::PacmanUpdates)
        && status.code() == Some(1)
        && stdout.is_empty()
        && stderr.is_empty();
    if matches!(operation, ReadCommand::PacmanUpdates) && !stderr.is_empty() {
        if pacman_updates_unavailable_diagnostics(&stderr) {
            return Err(WaffleError::new(
                ErrorCode::BackendUnavailable,
                "Pacman repository data is unavailable.",
            ));
        }
        return Err(crate::backend_failure());
    }
    // A warning about an unavailable summary must not look like an empty
    // successful update check. Never send raw native diagnostics over IPC.
    if matches!(
        operation,
        ReadCommand::FlatpakUpdates { .. }
            | ReadCommand::FlatpakActive { .. }
            | ReadCommand::FlatpakDeployment { .. }
            | ReadCommand::FlatpakCatalogCommit { .. }
            | ReadCommand::FlatpakRuntimeApps { .. }
    ) && !stderr.is_empty()
    {
        return Err(crate::backend_failure());
    }
    if !status.success() && !empty_search && !empty_updates {
        return Err(crate::backend_failure());
    }
    String::from_utf8(stdout).map_err(|_| crate::backend_failure())
}

#[cfg(target_os = "linux")]
fn pacman_updates_unavailable_diagnostics(stderr: &[u8]) -> bool {
    let Ok(stderr) = std::str::from_utf8(stderr) else {
        return false;
    };
    let mut lines = stderr.lines();
    let Some(first) = lines.next() else {
        return false;
    };
    std::iter::once(first).chain(lines).all(|line| {
        line == "error: no usable package repositories configured."
            || missing_sync_database_warning(line)
    })
}

#[cfg(target_os = "linux")]
fn missing_sync_database_warning(line: &str) -> bool {
    const PREFIX: &str = "warning: database file for '";
    const SUFFIX: &str = "' does not exist (use '-Sy' to download)";
    let Some(repository) = line
        .strip_prefix(PREFIX)
        .and_then(|line| line.strip_suffix(SUFFIX))
    else {
        return false;
    };
    !repository.is_empty()
        && !repository
            .chars()
            .any(|character| character == '\'' || character.is_control())
}
