// SPDX-License-Identifier: Apache-2.0
//! Live, bounded observations for one executing transaction. A progress message
//! cannot authorize anything or change the durable phase or plan.
use super::{Action, Plan, TransactionId};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Snapshot of a native operation. No percentage is inferred from download sizes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    /// Journal identity, supplied by the coordinator.
    pub id: TransactionId,
    /// Revision whose exact plan was authorized.
    pub revision: u64,
    /// Monotonic progress event within this execution.
    pub sequence: u64,
    /// One-based execution order. This can differ from the sorted review order.
    pub operation: usize,
    /// Number of changes in the approved plan.
    pub total: usize,
    /// Approved ref that is currently being processed.
    pub reference: String,
    /// Action taken from the approved plan.
    pub action: Action,
    /// Cumulative bytes reported by the backend across observed operations.
    pub transferred_bytes: u64,
}

struct Observations {
    visited: Vec<usize>,
    current_bytes: u64,
    latest: Option<Progress>,
}

/// Execution-scoped capability issued to the backend. Only the latest sample
/// is retained. Backend-supplied text must name a ref in the approved plan.
#[derive(Clone)]
pub struct Reporter {
    id: TransactionId,
    revision: u64,
    changes: Arc<Vec<(String, Action)>>,
    observations: Arc<Mutex<Observations>>,
}

impl Reporter {
    pub(crate) fn new(id: TransactionId, revision: u64, plan: &Plan) -> Self {
        Self {
            id,
            revision,
            changes: Arc::new(
                plan.changes
                    .iter()
                    .map(|c| (c.reference.clone(), c.action))
                    .collect(),
            ),
            observations: Arc::new(Mutex::new(Observations {
                visited: Vec::new(),
                current_bytes: 0,
                latest: None,
            })),
        }
    }

    /// Accept a per-operation counter. Unknown refs, decreases, re-entering a
    /// finished ref or overflowing a cumulative count leave the sample intact.
    pub fn observe(&self, reference: &str, transferred: u64) -> bool {
        let Some(index) = self.changes.iter().position(|(r, _)| r == reference) else {
            return false;
        };
        let Ok(mut state) = self.observations.lock() else {
            return false;
        };
        let continuing = state.visited.last() == Some(&index);
        let previous = if continuing { state.current_bytes } else { 0 };
        if transferred < previous || (!continuing && state.visited.contains(&index)) {
            return false;
        }
        if continuing && transferred == previous {
            return true;
        }
        let (sequence, cumulative) = state
            .latest
            .as_ref()
            .map_or((0, 0), |p| (p.sequence, p.transferred_bytes));
        let Some(sequence) = sequence.checked_add(1) else {
            return false;
        };
        let Some(transferred_bytes) = cumulative.checked_add(transferred - previous) else {
            return false;
        };
        if !continuing {
            state.visited.push(index);
        }
        state.current_bytes = transferred;
        state.latest = Some(Progress {
            id: self.id,
            revision: self.revision,
            sequence,
            operation: state.visited.len(),
            total: self.changes.len(),
            reference: self.changes[index].0.clone(),
            action: self.changes[index].1,
            transferred_bytes,
        });
        true
    }

    pub(crate) fn latest(&self) -> Option<Progress> {
        self.observations.lock().ok()?.latest.clone()
    }
}
