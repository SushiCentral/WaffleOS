// SPDX-License-Identifier: Apache-2.0
//! Allowlisted process commands with fixed executable paths and bounded lifetime/output.
use crate::Task;
use waffle_config::valid_remote;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{InstallationScope, PackageQuery, PackageSource, validate_id};

/// Narrow backend command set; no executable or arbitrary option can arrive over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadCommand {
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
    /// List name/version pairs from pacman's local installed database.
    PacmanInstalled,
    /// List cached references from one existing remote in a selected scope.
    FlatpakCatalog {
        /// Configured remote name, never a path or URL.
        remote: String,
        /// Explicit system or daemon-owner user namespace.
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
            Self::PacmanInstalled => Ok(("/usr/bin/pacman", vec!["--query".into(), "--color".into(), "never".into()])),
            Self::FlatpakCatalog { remote, scope } => {
                if !valid_remote(remote) {
                    return Err(WaffleError::new(
                        ErrorCode::InvalidInput,
                        "Invalid configured Flatpak remote.",
                    ));
                }
                Ok(("/usr/bin/flatpak", vec![scope_arg(*scope).into(), "remote-ls".into(), "--cached".into(), "--app".into(), "--columns=application:full,name:full,description:full,version:full,arch:full,branch:full".into(), "--".into(), remote.clone()]))
            }
            Self::FlatpakInstalled { scope } => Ok(("/usr/bin/flatpak", vec![scope_arg(*scope).into(), "list".into(), "--app".into(), "--columns=application:full,name:full,version:full,arch:full,branch:full,origin:full".into()])),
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
}

/// Injectable boundary for fixture testing without executing native tools.
pub trait CommandRunner: Send + Sync {
    /// Run one allowlisted command. Implementations must never invoke a shell.
    fn run(&self, command: ReadCommand) -> Task<'_, String>;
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
struct BackendProcess(tokio::process::Child);

#[cfg(target_os = "linux")]
impl BackendProcess {
    fn kill_group(&self) {
        if let Some(id) = self.0.id()
            && let Ok(id) = i32::try_from(id)
        {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(id),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for BackendProcess {
    fn drop(&mut self) {
        self.kill_group();
    }
}

impl CommandRunner for NativeRunner {
    fn run(&self, command: ReadCommand) -> Task<'_, String> {
        Box::pin(async move {
            let (program, args) = command.invocation()?;
            #[cfg(target_os = "linux")]
            {
                let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
                if !release
                    .lines()
                    .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
                {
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
}

#[cfg(target_os = "linux")]
async fn run_process(
    program: &str,
    args: &[String],
    operation: &ReadCommand,
    timeout: std::time::Duration,
) -> Result<String> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    for name in [
        "HOME",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let child = command.spawn().map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::NotFound {
            ErrorCode::BackendUnavailable
        } else {
            ErrorCode::BackendFailure
        };
        WaffleError::new(code, "Cannot start the package source tool.")
    })?;
    let mut process = BackendProcess(child);
    let stdout = process.0.stdout.take().ok_or_else(crate::backend_failure)?;
    let stderr = process.0.stderr.take().ok_or_else(crate::backend_failure)?;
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
            tokio::try_join!(bounded(stdout, 4 * 1024 * 1024), bounded(stderr, 65536))?;
        let status = process
            .0
            .wait()
            .await
            .map_err(|_| crate::backend_failure())?;
        // pacman reports no search matches with exit 1. Do not hide other errors.
        let empty_search = matches!(operation, ReadCommand::PacmanSearch { .. })
            && status.code() == Some(1)
            && stdout.is_empty()
            && stderr.is_empty();
        if !status.success() && !empty_search {
            return Err(crate::backend_failure());
        }
        String::from_utf8(stdout).map_err(|_| crate::backend_failure())
    })
    .await;
    match result {
        Ok(Ok(output)) => Ok(output),
        outcome => {
            process.kill_group();
            let _ = process.0.kill().await;
            let _ = process.0.wait().await;
            match outcome {
                Ok(Err(error)) => Err(error),
                Err(_) => Err(WaffleError::new(
                    ErrorCode::Timeout,
                    "The package source took too long to respond.",
                )),
                Ok(Ok(_)) => unreachable!(),
            }
        }
    }
}
