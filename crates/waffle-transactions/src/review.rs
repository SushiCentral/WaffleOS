// SPDX-License-Identifier: Apache-2.0
//! A review binds the exact normalized plan the caller saw to its origin.
//! Summaries are derived locally and never accepted as a substitute for the plan.

use crate::{Change, Error, Plan, Record, Result, State, TransactionId};
use serde::{Deserialize, Serialize};

/// Values an approving client must return unchanged. This is consent, not authentication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    /// Coordinator-assigned transaction.
    pub id: TransactionId,
    /// Retry key distinguishes separately prepared work.
    pub key: String,
    /// Exact version of this review.
    pub revision: u64,
    /// Explicit null for ordinary work, or the interrupted install this review repairs.
    #[serde(deserialize_with = "Option::deserialize")]
    pub repair_of: Option<TransactionId>,
    /// Full validated set of references, origins, commits, sizes and permissions.
    pub plan: Plan,
}

/// Changes to declared access on one ref. Unchanged permissions remain in the full plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDelta<'a> {
    /// App or runtime to which the change belongs.
    pub change: &'a Change,
    /// Permission declarations absent from the previous version.
    pub added: Vec<&'a str>,
    /// Permission declarations absent from the proposed version.
    pub removed: Vec<&'a str>,
}

/// Download information for all operations. A subtotal alone is never an estimate
/// of the total when some refs have unknown sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadSummary<'a> {
    /// Sum of the individually known sizes.
    pub known_bytes: u64,
    /// Every ref whose download size the backend could not determine.
    pub unknown_refs: Vec<&'a str>,
}

impl Record {
    /// Build a canonical review for an open approval or an exact approval retry.
    pub fn review(&self) -> Result<Review> {
        self.validate().map_err(|_| Error::InvalidPlan)?;
        if !matches!(self.state, State::AwaitingReview | State::Approved) {
            return Err(Error::InvalidState);
        }
        if self
            .repair_of
            .is_some_and(|parent| parent.0 == 0 || parent >= self.id)
        {
            return Err(Error::InvalidPlan);
        }
        Ok(Review {
            id: self.id,
            key: self.key.clone(),
            revision: self.revision,
            repair_of: self.repair_of,
            plan: self.plan.clone(),
        })
    }
}

impl Review {
    /// Produce a per-ref diff without comparing permissions across different refs.
    pub fn permission_changes(&self) -> impl Iterator<Item = PermissionDelta<'_>> {
        fn difference<'a>(left: &'a [String], right: &[String]) -> Vec<&'a str> {
            left.iter()
                .filter(|item| !right.contains(item))
                .map(String::as_str)
                .collect()
        }
        self.plan.changes.iter().map(|change| PermissionDelta {
            change,
            added: difference(&change.permissions_after, &change.permissions_before),
            removed: difference(&change.permissions_before, &change.permissions_after),
        })
    }

    /// Compute a checked subtotal. Missing sizes are never silently counted as zero.
    pub fn downloads(&self) -> Result<DownloadSummary<'_>> {
        let mut known_bytes = 0_u64;
        let mut unknown_refs = Vec::new();
        for change in &self.plan.changes {
            match change.download_bytes {
                Some(bytes) => {
                    known_bytes = known_bytes.checked_add(bytes).ok_or(Error::InvalidPlan)?
                }
                None => unknown_refs.push(change.reference.as_str()),
            }
        }
        Ok(DownloadSummary {
            known_bytes,
            unknown_refs,
        })
    }
}
