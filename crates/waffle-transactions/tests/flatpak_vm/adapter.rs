// SPDX-License-Identifier: Apache-2.0
//! Test-only bridge to the fixed libflatpak worker in the disposable guest.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io, process::Stdio};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use waffle_core::{ErrorCode, WaffleError};
use waffle_transactions::{ApplyOutcome, Backend, Effect, Intent, Plan, Task};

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
    Refused,
    TransferFailed,
    Applied,
    Unchanged,
    Unknown,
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
        .kill_on_drop(matches!(mode, "plan" | "verify" | "inventory"));
    if std::env::var("WAFFLE_DISPOSABLE_FLATPAK_TESTS").as_deref() == Ok("1") {
        command.env("WAFFLE_DISPOSABLE_FLATPAK_TESTS", "1");
    }
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let mut output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    if script == WORKER {
        input.write_all(&bytes).await?;
    }
    drop(input);
    let mut reply = Vec::new();
    let max = LIMIT + 4096;
    (&mut output)
        .take(max as u64 + 1)
        .read_to_end(&mut reply)
        .await?;
    drop(output);
    if !child.wait().await?.success() || reply.len() > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(serde_json::from_slice(&reply)?)
}

pub(super) type Inventory = std::collections::BTreeMap<String, (String, Vec<String>)>;

pub(super) async fn fixture(action: &str) -> io::Result<Inventory> {
    invoke(FIXTURE, action, &()).await
}

async fn worker(mode: &str, payload: &impl Serialize) -> io::Result<Response> {
    invoke(WORKER, mode, payload).await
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

    fn apply<'a>(&'a self, approved: &'a Plan) -> Task<'a, ApplyOutcome> {
        Box::pin(async move {
            if approved.clone().normalize(&approved.intent).as_ref() != Ok(approved) {
                return ApplyOutcome::Refused(fault());
            }
            match worker("apply", approved).await {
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
                Ok(Response::Refused) => ApplyOutcome::Refused(fault()),
                Ok(Response::TransferFailed) => {
                    println!("Flatpak payload refused by fixture");
                    ApplyOutcome::Uncertain(fault())
                }
                // A dead worker or malformed response cannot establish absence of changes.
                _ => ApplyOutcome::Uncertain(fault()),
            }
        })
    }

    fn verify<'a>(&'a self, approved: &'a Plan) -> Task<'a, Option<Effect>> {
        Box::pin(async move {
            if approved.clone().normalize(&approved.intent).as_ref() != Ok(approved) {
                return None;
            }
            match worker("verify", approved).await {
                Ok(Response::Applied) => Some(Effect::Applied),
                Ok(Response::Unchanged) => Some(Effect::Unchanged),
                _ => None,
            }
        })
    }
}
