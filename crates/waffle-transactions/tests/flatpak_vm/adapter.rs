// SPDX-License-Identifier: Apache-2.0
//! Test-only bridge to the fixed libflatpak worker in the disposable guest.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use waffle_core::{ErrorCode, WaffleError};
use waffle_transactions::{ApplyOutcome, Backend, Intent, Observation, Plan, Reporter, Task};

const WORKER: &str = "/opt/waffle-tests/flatpak_vm.py";
const FIXTURE: &str = "/opt/waffle-tests/flatpak_vm_fixture.py";
const LIMIT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
enum Response {
    Plan {
        plan: Plan,
    },
    Changed {
        plan: Plan,
    },
    Verified {
        operations: Vec<String>,
        transferred_bytes: u64,
        payload_bytes: u64,
    },
    // Empty struct variants enforce deny_unknown_fields for tagged messages.
    Refused {},
    TransferFailed {},
    StagedDrift {
        payload_bytes: u64,
    },
    Observed {
        items: Vec<Observation>,
    },
    Unknown {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    reference: String,
    bytes: u64,
}

// Bound the entire stream as well as each message. A malformed stream cannot
// become success even if its last line looks valid.
async fn read_result<T: DeserializeOwned>(
    output: impl tokio::io::AsyncRead + Unpin,
    progress: Option<&Reporter>,
) -> io::Result<T> {
    let mut reader = BufReader::new(output);
    let mut line = Vec::new();
    let mut reply = None;
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    for _ in 0..=256 {
        line.clear();
        let count = (&mut reader)
            .take((LIMIT + 4097) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 || line.pop() != Some(b'\n') || count > LIMIT + 4096 {
            return Err(invalid());
        }
        if let Some(data) = line.strip_prefix(b"progress ") {
            if data.len() > 1024 {
                return Err(invalid());
            }
            let sample: Sample = serde_json::from_slice(data)?;
            if !progress.is_some_and(|r| r.observe(&sample.reference, sample.bytes)) {
                return Err(invalid());
            }
        } else {
            reply = Some(serde_json::from_slice(&line)?);
            break;
        }
    }
    let mut extra = [0];
    if reader.read(&mut extra).await? != 0 {
        return Err(invalid());
    }
    reply.ok_or_else(invalid)
}

fn fault() -> WaffleError {
    WaffleError::new(ErrorCode::BackendFailure, "Flatpak fixture unavailable.")
}

// The child imports only system Python packages and the fixed adjacent module.
// The outer VM unit owns its whole cgroup. Do not kill a mutation on drop.
async fn invoke<T: DeserializeOwned>(
    script: &str,
    mode: &str,
    payload: &impl Serialize,
    progress: Option<&Reporter>,
) -> io::Result<T> {
    let bytes = serde_json::to_vec(payload)?;
    if bytes.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut command = Command::new("/usr/bin/python");
    command
        .args(["-I", script, mode])
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(matches!(mode, "plan" | "repair" | "verify" | "inventory"));
    if std::env::var("WAFFLE_FLATPAK_TRANSACTION_TESTS").as_deref() == Ok("1") {
        command.env("WAFFLE_FLATPAK_TRANSACTION_TESTS", "1");
    }
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    if script == WORKER {
        input.write_all(&bytes).await?;
    }
    drop(input);
    let reply = read_result(output, progress).await;
    let status = child.wait().await?;
    if !status.success() {
        if script == WORKER && mode == "apply" && status.code() == Some(86) && reply.is_err() {
            println!("Flatpak worker interrupted after runtime deployment");
        }
        return Err(io::ErrorKind::InvalidData.into());
    }
    reply
}

pub(super) type Inventory = std::collections::BTreeMap<String, (String, Vec<String>)>;

pub(super) async fn fixture(action: &str) -> io::Result<Inventory> {
    invoke(FIXTURE, action, &(), None).await
}

pub(super) async fn change_settings(action: &str) -> io::Result<()> {
    match invoke::<bool>(FIXTURE, action, &(), None).await? {
        true => Ok(()),
        false => Err(io::ErrorKind::InvalidData.into()),
    }
}

async fn worker(mode: &str, payload: &impl Serialize) -> io::Result<Response> {
    invoke(WORKER, mode, payload, None).await
}

pub(super) struct UserFlatpak;

impl Backend for UserFlatpak {
    fn plan<'a>(&'a self, intent: &'a Intent) -> Task<'a, waffle_core::Result<Plan>> {
        Box::pin(async move {
            intent.validate().map_err(|_| fault())?;
            match worker("plan", intent).await {
                Ok(Response::Plan { plan }) => plan.normalize(intent).map_err(|_| fault()),
                _ => Err(fault()),
            }
        })
    }

    fn plan_repair<'a>(&'a self, parent: &'a Plan) -> Task<'a, waffle_core::Result<Plan>> {
        Box::pin(async move {
            if parent.clone().normalize(&parent.intent).as_ref() != Ok(parent) {
                return Err(fault());
            }
            match worker("repair", parent).await {
                Ok(Response::Plan { plan }) => plan.normalize(&parent.intent).map_err(|_| fault()),
                _ => Err(fault()),
            }
        })
    }

    fn apply<'a>(&'a self, approved: &'a Plan) -> Task<'a, ApplyOutcome> {
        Self::execute(approved, None)
    }

    fn apply_with_progress<'a>(
        &'a self,
        approved: &'a Plan,
        reporter: Reporter,
    ) -> Task<'a, ApplyOutcome> {
        Self::execute(approved, Some(reporter))
    }

    fn verify<'a>(&'a self, approved: &'a Plan) -> Task<'a, Option<Vec<Observation>>> {
        Box::pin(async move {
            if approved.clone().normalize(&approved.intent).as_ref() != Ok(approved) {
                return None;
            }
            match worker("verify", approved).await {
                Ok(Response::Observed { items }) if approved.covers(&items) => Some(items),
                _ => None,
            }
        })
    }
}

impl UserFlatpak {
    fn execute(approved: &Plan, reporter: Option<Reporter>) -> Task<'_, ApplyOutcome> {
        Box::pin(async move {
            if approved.clone().normalize(&approved.intent).as_ref() != Ok(approved) {
                return ApplyOutcome::Refused(fault());
            }
            match invoke::<Response>(WORKER, "apply", approved, reporter.as_ref()).await {
                Ok(Response::Verified {
                    mut operations,
                    transferred_bytes,
                    payload_bytes,
                }) => {
                    operations.sort();
                    if !operations
                        .iter()
                        .eq(approved.changes.iter().map(|c| &c.reference))
                    {
                        return ApplyOutcome::Uncertain(fault());
                    }
                    println!(
                        "Flatpak completed {} operations, reported {transferred_bytes} bytes, served {payload_bytes} bytes",
                        operations.len()
                    );
                    ApplyOutcome::Verified
                }
                Ok(Response::Changed { plan }) => ApplyOutcome::Changed(plan),
                Ok(Response::Refused {}) => ApplyOutcome::Refused(fault()),
                Ok(Response::StagedDrift { payload_bytes }) if payload_bytes >= 384 * 1024 => {
                    println!("Flatpak staged {payload_bytes} bytes before override refusal");
                    ApplyOutcome::Uncertain(fault())
                }
                Ok(Response::TransferFailed {}) => {
                    println!("Flatpak payload refused by fixture");
                    ApplyOutcome::Uncertain(fault())
                }
                // A dead worker or malformed response cannot establish absence of changes.
                _ => ApplyOutcome::Uncertain(fault()),
            }
        })
    }
}

#[tokio::test]
async fn reject_truncated_extra_or_unsolicited_worker_messages() {
    for input in [
        b"".as_slice(),
        b"{\"result\":\"refused\"}",
        b"{\"result\":\"refused\"}\nextra",
        b"progress {\"reference\":\"unknown\",\"bytes\":9}\n{\"result\":\"refused\"}\n",
        b"{\"result\":\"refused\",\"junk\":0}\n",
        b"{\"result\":\"observed\",\"items\":[{\"reference\":\"runtime\",\"effect\":\"mixed\"}]}\n",
    ] {
        assert!(
            read_result::<Response>(input, None).await.is_err(),
            "unexpectedly accepted: {input:?}"
        );
    }
    let huge = vec![b'x'; LIMIT + 4097];
    assert!(
        read_result::<Response>(huge.as_slice(), None)
            .await
            .is_err()
    );
    assert!(matches!(
        read_result::<Response>(b"{\"result\":\"refused\"}\n".as_slice(), None).await,
        Ok(Response::Refused {})
    ));
}
