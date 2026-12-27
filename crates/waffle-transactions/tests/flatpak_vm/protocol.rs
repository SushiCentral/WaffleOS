// SPDX-License-Identifier: Apache-2.0
//! Experimental private protocol used only by the disposable Flatpak test.
//! The released API 2 daemon neither listens here nor recognizes these messages.
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use waffle_transactions::{
    Coordinator, Error, Intent, Observation, Progress, Record, Review, State, TransactionId,
};

pub(super) const VERSION: u16 = 2;
// A complete 64 KiB plan plus the bounded review envelope and identifiers.
// Public API 2 keeps its own, smaller request limit.
pub(super) const MAX_REQUEST_BYTES: usize = 64 * 1024 + 2048;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub version: u16,
    pub sequence: u64,
    pub command: Command,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Prepare { key: String, intent: Intent },
    PrepareRepair { key: String, id: TransactionId },
    Approve { reviewed: Box<Review> },
    Execute { id: TransactionId, revision: u64 },
    Cancel { id: TransactionId, revision: u64 },
    Status { id: TransactionId },
    Inspect { id: TransactionId },
    Reconcile { id: TransactionId },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Failure {
    Malformed,
    Transport,
    UnsupportedVersion,
    Unauthorized,
    InvalidInput,
    Unsupported,
    IncompletePlan,
    NotFound,
    Conflict,
    InvalidState,
    Busy,
    Capacity,
    Storage,
    Planning,
    ReconciliationRequired,
}

impl From<Error> for Failure {
    fn from(value: Error) -> Self {
        match value {
            Error::InvalidInput => Self::InvalidInput,
            Error::Unsupported => Self::Unsupported,
            Error::InvalidPlan => Self::IncompletePlan,
            Error::NotFound => Self::NotFound,
            Error::Conflict => Self::Conflict,
            Error::InvalidState => Self::InvalidState,
            Error::Busy => Self::Busy,
            Error::Capacity => Self::Capacity,
            Error::Storage => Self::Storage,
            Error::Planning => Self::Planning,
            Error::ReconciliationRequired => Self::ReconciliationRequired,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply {
    pub version: u16,
    pub sequence: Option<u64>,
    pub result: Result<Box<Record>, Failure>,
    pub progress: Option<Progress>,
    pub observations: Option<Vec<Observation>>,
}

pub(super) fn authorized(owner: u32, peer: Option<u32>) -> bool {
    owner != 0 && peer == Some(owner)
}

pub(super) async fn dispatch(
    service: &Arc<Coordinator>,
    owner: u32,
    peer: Option<u32>,
    frame: &[u8],
) -> Reply {
    let mut reply = Reply {
        version: VERSION,
        sequence: None,
        result: Err(Failure::Unauthorized),
        progress: None,
        observations: None,
    };
    if !authorized(owner, peer) {
        return reply;
    }
    let Ok(request) = serde_json::from_slice::<Request>(frame) else {
        reply.result = Err(Failure::Malformed);
        return reply;
    };
    reply.sequence = Some(request.sequence);
    if request.version != VERSION {
        reply.result = Err(Failure::UnsupportedVersion);
        return reply;
    }
    let result = match request.command {
        Command::Prepare { key, intent } => service.prepare(&key, intent).await,
        Command::PrepareRepair { key, id } => service.prepare_repair(&key, id).await,
        Command::Approve { reviewed } => service.approve(&reviewed),
        Command::Execute { id, revision } => service.execute(id, revision),
        Command::Status { id } => service.status(id),
        Command::Cancel { id, revision } => service.cancel(id, revision),
        Command::Inspect { id } => service.inspect(id).await.map(|(record, items)| {
            reply.observations = Some(items);
            record
        }),
        Command::Reconcile { id } => service.reconcile(id).await,
    };
    if let Ok(record) = &result
        && record.state == State::Executing
    {
        reply.progress = service.progress(record.id).ok().flatten();
    }
    reply.result = result.map(Box::new).map_err(Into::into);
    reply
}
