// SPDX-License-Identifier: Apache-2.0
//! Opt-in command for applying an approved plan inside the disposable VM.

use std::io::{self, Read, Write};
use std::process::{Command, ExitCode, ExitStatus, Stdio};

const SUDO: &str = "/usr/bin/sudo";
const HELPER: &str = "/opt/waffle-tests/waffle-vm-upgrade";

const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_STALE: u8 = 3;
const EXIT_REJECTED: u8 = 4;
const EXIT_RECOVERY_REQUIRED: u8 = 5;

const PROGRESS_START: &[u8] = br#"{"version":1,"event":"commit_started"}"#;
const PROGRESS_APPLYING: &[u8] = br#"{"version":1,"event":"applying"}"#;
const PROGRESS_COMMITTED: &[u8] = br#"{"version":1,"event":"committed"}"#;
const PROGRESS_RECOVERY_REQUIRED: &[u8] = br#"{"version":1,"event":"recovery_required"}"#;
const MAX_PROGRESS_LINE_BYTES: usize = PROGRESS_RECOVERY_REQUIRED.len();
const MAX_PROGRESS_STREAM_BYTES: usize = (MAX_PROGRESS_LINE_BYTES + 1) * 3;
const MAX_STATUS_OUTPUT_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProgressEvent {
    CommitStarted,
    Applying,
    Committed,
    RecoveryRequired,
}

impl ProgressEvent {
    fn from_record(record: &[u8]) -> Option<Self> {
        match record {
            PROGRESS_START => Some(Self::CommitStarted),
            PROGRESS_APPLYING => Some(Self::Applying),
            PROGRESS_COMMITTED => Some(Self::Committed),
            PROGRESS_RECOVERY_REQUIRED => Some(Self::RecoveryRequired),
            _ => None,
        }
    }

    fn progress_message(self) -> Option<&'static str> {
        match self {
            Self::CommitStarted => Some("VM upgrade: starting commit."),
            Self::Applying => Some("VM upgrade: applying packages."),
            Self::Committed => None,
            Self::RecoveryRequired => Some("VM upgrade: recovery required."),
        }
    }
}

#[derive(Default)]
struct ProgressParser {
    events: Vec<ProgressEvent>,
    line: Vec<u8>,
    line_overflow: bool,
    total_bytes: usize,
    malformed: bool,
}

impl ProgressParser {
    fn push(&mut self, byte: u8) -> Option<ProgressEvent> {
        if self.malformed {
            return None;
        }

        self.total_bytes += 1;
        if self.total_bytes > MAX_PROGRESS_STREAM_BYTES {
            self.mark_malformed();
            return None;
        }

        if byte == b'\n' {
            if self.line_overflow {
                self.mark_malformed();
                return None;
            }
            let Some(event) = ProgressEvent::from_record(&self.line) else {
                self.mark_malformed();
                return None;
            };
            if !self.accepts(event) {
                self.mark_malformed();
                return None;
            }
            self.events.push(event);
            self.line.clear();
            return Some(event);
        }

        if self.line.len() >= MAX_PROGRESS_LINE_BYTES {
            self.line_overflow = true;
            self.line.clear();
        } else if !self.line_overflow {
            self.line.push(byte);
        }
        None
    }

    fn accepts(&self, event: ProgressEvent) -> bool {
        match self.events.as_slice() {
            [] => event == ProgressEvent::CommitStarted,
            [ProgressEvent::CommitStarted] => {
                matches!(
                    event,
                    ProgressEvent::Applying | ProgressEvent::RecoveryRequired
                )
            }
            [ProgressEvent::CommitStarted, ProgressEvent::Applying] => {
                matches!(
                    event,
                    ProgressEvent::Committed | ProgressEvent::RecoveryRequired
                )
            }
            _ => false,
        }
    }

    fn finish(&mut self) {
        if !self.line.is_empty() || self.line_overflow {
            self.mark_malformed();
        }
    }

    fn mark_malformed(&mut self) {
        self.malformed = true;
        self.line.clear();
        self.line_overflow = false;
    }

    fn is_success_sequence(&self) -> bool {
        !self.malformed
            && self.events
                == [
                    ProgressEvent::CommitStarted,
                    ProgressEvent::Applying,
                    ProgressEvent::Committed,
                ]
    }

    fn reports_recovery(&self) -> bool {
        self.events.last() == Some(&ProgressEvent::RecoveryRequired)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct TransactionStatus {
    status: String,
    journal: String,
    lock_present: bool,
}

fn parse_status_output(bytes: &[u8]) -> Result<TransactionStatus, &'static str> {
    if bytes.len() > MAX_STATUS_OUTPUT_BYTES
        || !bytes.ends_with(b"\n")
        || bytes[..bytes.len().saturating_sub(1)].contains(&b'\n')
    {
        return Err("status output was not one bounded JSON line");
    }

    let value: serde_json::Value = serde_json::from_slice(&bytes[..bytes.len() - 1])
        .map_err(|_| "status output was not valid JSON")?;
    let Some(object) = value.as_object() else {
        return Err("status output was not a JSON object");
    };
    if object.len() != 4 {
        return Err("status output had an unexpected field set");
    }

    let status = object
        .get("status")
        .and_then(serde_json::Value::as_str)
        .ok_or("status field was missing or invalid")?;
    let journal = object
        .get("journal")
        .and_then(serde_json::Value::as_str)
        .ok_or("journal field was missing or invalid")?;
    let lock_present = object
        .get("lock_present")
        .and_then(serde_json::Value::as_bool)
        .ok_or("lock_present field was missing or invalid")?;
    let guidance = object
        .get("guidance")
        .and_then(serde_json::Value::as_str)
        .ok_or("guidance field was missing or invalid")?;
    if !matches!(status, "idle" | "committed" | "busy" | "recovery_required")
        || !matches!(
            journal,
            "none" | "committed" | "in_progress" | "failed" | "uncertain"
        )
        || guidance.is_empty()
    {
        return Err("status output contained an unknown value");
    }

    Ok(TransactionStatus {
        status: status.to_owned(),
        journal: journal.to_owned(),
        lock_present,
    })
}

fn read_bounded<R: Read>(reader: &mut R, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::with_capacity(limit.min(512));
    let mut overflowed = false;
    let mut buffer = [0_u8; 512];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok((bytes, overflowed));
        }
        if !overflowed {
            let remaining = limit.saturating_sub(bytes.len());
            bytes.extend_from_slice(&buffer[..count.min(remaining)]);
            if count > remaining {
                overflowed = true;
            }
        }
    }
}

fn inspect_transaction_status() -> Result<TransactionStatus, String> {
    let mut child = Command::new(SUDO)
        .args(["-n", "--", HELPER, "--transaction-status"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("could not start status inspection: {error}"))?;

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.wait();
        return Err("status inspection stdout was unavailable".to_owned());
    };
    let read_result = read_bounded(&mut stdout, MAX_STATUS_OUTPUT_BYTES);
    drop(stdout);
    let child_status = child
        .wait()
        .map_err(|error| format!("could not wait for status inspection: {error}"))?;
    let (bytes, overflowed) =
        read_result.map_err(|error| format!("could not read status inspection: {error}"))?;
    if !child_status.success() {
        return Err(format!(
            "status inspection exited with {}",
            exit_description(&child_status)
        ));
    }
    if overflowed {
        return Err("status inspection output exceeded its limit".to_owned());
    }
    parse_status_output(&bytes).map_err(str::to_owned)
}

fn write_line(writer: &mut impl Write, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn stderr_line(stderr: &mut impl Write, line: &str) {
    let _ = write_line(stderr, line);
}

fn exit_description(status: &ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit {code}"),
        None => "signal termination".to_owned(),
    }
}

fn failure_class(code: Option<i32>) -> (&'static str, u8) {
    match code {
        Some(24) => ("rejected as stale", EXIT_STALE),
        Some(22) => (
            "rejected: plan requires an unsupported resolution choice",
            EXIT_REJECTED,
        ),
        Some(23) => ("helper rejected the request or failed", EXIT_REJECTED),
        Some(20) => ("transaction is busy", EXIT_FAILURE),
        Some(21) => ("upgrade is unavailable", EXIT_FAILURE),
        Some(25) => ("recovery is required", EXIT_RECOVERY_REQUIRED),
        Some(code) if (1..20).contains(&code) => (
            "sudo denied the request or could not execute the helper",
            EXIT_FAILURE,
        ),
        _ => ("helper did not confirm a successful commit", EXIT_FAILURE),
    }
}

fn print_status_snapshot(stderr: &mut impl Write) -> bool {
    match inspect_transaction_status() {
        Ok(status) => {
            stderr_line(
                stderr,
                &format!(
                    "VM upgrade: status snapshot: {} (journal: {}, database lock {}).",
                    status.status,
                    status.journal,
                    if status.lock_present {
                        "present"
                    } else {
                        "absent"
                    },
                ),
            );
            status.status == "recovery_required"
        }
        Err(error) => {
            stderr_line(
                stderr,
                &format!("VM upgrade: transaction status unavailable: {error}."),
            );
            false
        }
    }
}

fn failure_outcome(
    code: Option<i32>,
    progress_recovery: bool,
    snapshot_recovery: bool,
) -> (&'static str, u8) {
    // The helper can return a general error after it started committing.
    // Either recovery signal takes precedence over the ordinary exit class.
    if progress_recovery || snapshot_recovery {
        ("recovery is required", EXIT_RECOVERY_REQUIRED)
    } else {
        failure_class(code)
    }
}

fn report_failure(
    stderr: &mut impl Write,
    description: &str,
    child_status: Option<&ExitStatus>,
    progress_recovery: bool,
) -> u8 {
    let code = child_status.and_then(ExitStatus::code);
    let snapshot_recovery = print_status_snapshot(stderr);
    let (class, exit_code) = failure_outcome(code, progress_recovery, snapshot_recovery);
    let exit_text = child_status.map_or_else(String::new, |status| {
        format!(" (helper {})", exit_description(status))
    });
    stderr_line(
        stderr,
        &format!("VM upgrade: {class}{exit_text}. {description}"),
    );
    if exit_code == EXIT_RECOVERY_REQUIRED {
        stderr_line(
            stderr,
            "VM upgrade: recovery required. Preserve the journal and lock for inspection.",
        );
    }
    exit_code
}

fn drain_progress<R: Read, W: Write>(
    stdout_pipe: &mut R,
    stdout: &mut W,
) -> (ProgressParser, bool, Option<String>) {
    let mut parser = ProgressParser::default();
    let mut output_failed = false;
    let mut read_error = None;
    let mut byte = [0_u8; 1];
    loop {
        match stdout_pipe.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                if let Some(event) = parser.push(byte[0])
                    && !output_failed
                    && let Some(message) = event.progress_message()
                    && write_line(stdout, message).is_err()
                {
                    output_failed = true;
                }
            }
            Err(error) => {
                read_error = Some(error.to_string());
                break;
            }
        }
    }
    parser.finish();
    (parser, output_failed, read_error)
}

fn run_upgrade(stdout: &mut impl Write, stderr: &mut impl Write) -> u8 {
    let mut child = match Command::new(SUDO)
        .args(["-n", "--", HELPER, "--apply-approved-with-progress"])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return report_failure(
                stderr,
                &format!("could not start the fixed VM upgrade helper: {error}"),
                None,
                false,
            );
        }
    };

    let Some(mut progress_pipe) = child.stdout.take() else {
        let child_status = child.wait().ok();
        return report_failure(
            stderr,
            "helper progress stream was unavailable",
            child_status.as_ref(),
            false,
        );
    };
    let (parser, output_failed, read_error) = drain_progress(&mut progress_pipe, stdout);
    drop(progress_pipe);
    let mut fail = |description: &str, status: Option<&ExitStatus>| {
        report_failure(stderr, description, status, parser.reports_recovery())
    };
    let child_status = match child.wait() {
        Ok(status) => status,
        Err(error) => return fail(&format!("could not reap helper: {error}"), None),
    };
    let mut failed = |description: &str| fail(description, Some(&child_status));
    if output_failed {
        return failed("could not write progress to stdout; helper output was drained and reaped");
    }
    if let Some(error) = read_error {
        return failed(&format!("could not read the progress stream: {error}"));
    }
    if parser.malformed {
        return failed("progress stream was malformed or out of order");
    }
    if parser.reports_recovery() {
        return failed("helper emitted a recovery_required terminal phase");
    }
    if !parser.is_success_sequence() {
        return failed(if parser.events.is_empty() {
            "progress stream ended without a terminal phase"
        } else {
            "progress stream ended before the required committed terminal phase"
        });
    }
    if !child_status.success() {
        return failed(
            "the committed event was not accepted because the helper did not exit successfully",
        );
    }
    if write_line(stdout, "VM upgrade: committed.").is_err() {
        return failed("could not write the completion message to stdout");
    }
    0
}

fn usage(stderr: &mut impl Write) -> u8 {
    stderr_line(stderr, "Usage: wafflectl vm-upgrade < approved.tsv");
    EXIT_USAGE
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != "vm-upgrade" {
        let code = usage(&mut io::stderr().lock());
        return ExitCode::from(code);
    }

    if cfg!(target_os = "linux") {
        let code = run_upgrade(&mut io::stdout().lock(), &mut io::stderr().lock());
        ExitCode::from(code)
    } else {
        stderr_line(
            &mut io::stderr().lock(),
            "wafflectl vm-upgrade is supported only on Linux.",
        );
        ExitCode::from(EXIT_FAILURE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_events(bytes: &[u8]) -> ProgressParser {
        let mut parser = ProgressParser::default();
        for byte in bytes {
            parser.push(*byte);
        }
        parser.finish();
        parser
    }

    #[test]
    fn accepts_only_the_complete_success_sequence() {
        let parser = parse_events(
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"applying\"}\n{\"version\":1,\"event\":\"committed\"}\n",
        );
        assert!(parser.is_success_sequence());
        assert!(!parser.malformed);
    }

    #[test]
    fn accepts_recovery_after_commit_start_with_or_without_applying() {
        for stream in [
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"recovery_required\"}\n".as_slice(),
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"applying\"}\n{\"version\":1,\"event\":\"recovery_required\"}\n".as_slice(),
        ] {
            let parser = parse_events(stream);
            assert!(!parser.malformed);
            assert!(parser.reports_recovery());
            assert!(!parser.is_success_sequence());
        }
    }

    #[test]
    fn rejects_missing_phases_reordering_duplicates_and_extra_fields() {
        for stream in [
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"committed\"}\n".as_slice(),
            b"{\"version\":1,\"event\":\"applying\"}\n".as_slice(),
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"commit_started\"}\n".as_slice(),
            b"{\"version\":1,\"event\":\"commit_started\",\"extra\":true}\n".as_slice(),
            b"{\"version\":1,\"event\":\"commit_started\"}".as_slice(),
        ] {
            let parser = parse_events(stream);
            assert!(!parser.is_success_sequence());
            assert!(parser.malformed || parser.events.last() != Some(&ProgressEvent::Committed));
        }
    }

    #[test]
    fn bounds_the_progress_stream_and_drains_past_the_limit() {
        let input = [b'x'; MAX_PROGRESS_STREAM_BYTES + 1];
        let mut remaining = input.as_slice();
        let (parser, output_failed, read_error) = drain_progress(&mut remaining, &mut io::sink());
        assert!(parser.malformed);
        assert!(!output_failed && read_error.is_none() && remaining.is_empty());
    }

    #[test]
    fn parses_only_the_bounded_status_shape() {
        let parsed = parse_status_output(
            b"{\"status\":\"recovery_required\",\"journal\":\"in_progress\",\"lock_present\":true,\"guidance\":\"Preserve state.\"}\n",
        );
        assert_eq!(
            parsed,
            Ok(TransactionStatus {
                status: "recovery_required".to_owned(),
                journal: "in_progress".to_owned(),
                lock_present: true,
            })
        );
        assert!(parse_status_output(b"{}\n").is_err());
        assert!(parse_status_output(b"{}\nextra\n").is_err());
    }

    #[test]
    fn distinguishes_stale_denied_and_recovery_helper_codes() {
        assert_eq!(failure_class(Some(24)), ("rejected as stale", EXIT_STALE));
        assert_eq!(failure_class(Some(22)).1, EXIT_REJECTED);
        assert_eq!(failure_class(Some(23)).1, EXIT_REJECTED);
        assert_eq!(failure_class(Some(25)).1, EXIT_RECOVERY_REQUIRED);
    }

    #[test]
    fn progress_or_journal_recovery_overrides_ordinary_rejection() {
        let parser = parse_events(
            b"{\"version\":1,\"event\":\"commit_started\"}\n{\"version\":1,\"event\":\"recovery_required\"}\n",
        );
        for code in [Some(22), Some(23), Some(24), None] {
            assert_eq!(
                failure_outcome(code, parser.reports_recovery(), false).1,
                EXIT_RECOVERY_REQUIRED,
            );
            assert_eq!(failure_outcome(code, false, true).1, EXIT_RECOVERY_REQUIRED);
            assert_eq!(failure_outcome(code, false, false), failure_class(code));
        }
    }

    #[test]
    fn stdout_write_errors_are_returned_without_panicking() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
        }

        assert!(write_line(&mut Closed, "progress").is_err());
    }
}
