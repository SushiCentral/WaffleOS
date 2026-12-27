// SPDX-License-Identifier: Apache-2.0
//! Bounded review values. These are internal contracts, not API 2 operations.
use serde::{Deserialize, Serialize};
use waffle_core::WaffleError;
use waffle_system_api::packages::{InstallationScope, PackageSource, valid_component, validate_id};

use crate::{Error, Result};

/// One coordinator-generated ID, retained across restarts in its journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TransactionId(pub u64);

/// Typed package action. No arbitrary command or repository setup action exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Install an absent application or dependency.
    Install,
    /// Update an installed application or dependency.
    Update,
    /// Remove an installed application or dependency.
    Remove,
}

/// Requested application identity. Initially limited to per-user Flatpak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// Selected provider; only Flatpak is supported by this contract slice.
    pub source: PackageSource,
    /// User consent cannot grant system-scope authority.
    pub scope: InstallationScope,
    /// Application/architecture/branch, without the app/ prefix.
    pub id: String,
    /// Existing configured remote. Creating or changing remotes is separate.
    pub remote: String,
    /// Desired action.
    pub action: Action,
}

impl Intent {
    /// Reject unsupported scope/provider and malformed identities before planning.
    pub fn validate(&self) -> Result<()> {
        if self.source != PackageSource::Flatpak || self.scope != InstallationScope::User {
            return Err(Error::Unsupported);
        }
        validate_id(PackageSource::Flatpak, &self.id).map_err(|_| Error::InvalidInput)?;
        if !valid_component(&self.remote) {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }
}

/// One exact application/runtime change, including dependencies.
/// A nullable value must appear explicitly. Omitting it makes the review
/// incomplete even where an explicit JSON null is permitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// Full app/ID/architecture/branch or runtime/ID/architecture/branch.
    pub reference: String,
    /// Existing configured origin for this individual change.
    pub remote: String,
    /// Exact action, including dependency removals.
    pub action: Action,
    /// Full lowercase 256-bit commit of installed content, or none if absent.
    #[serde(deserialize_with = "Option::deserialize")]
    pub from_commit: Option<String>,
    /// Full lowercase 256-bit commit to install, or none on removal.
    #[serde(deserialize_with = "Option::deserialize")]
    pub to_commit: Option<String>,
    /// Exact download size when known; unknown remains visible as null.
    #[serde(deserialize_with = "Option::deserialize")]
    pub download_bytes: Option<u64>,
    /// Complete canonical sandbox permission declarations before this change.
    pub permissions_before: Vec<String>,
    /// Complete canonical sandbox permission declarations after this change.
    pub permissions_after: Vec<String>,
}

/// Review everything a backend may change. Order is canonical, not commit order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Original validated selection.
    pub intent: Intent,
    /// Backend state token, including remote configuration and installation state.
    /// It is compared, never interpreted as authority or passed as a shell argument.
    pub basis: String,
    /// Complete set of application/runtime changes, at most 128.
    pub changes: Vec<Change>,
}

impl Plan {
    /// Validate and normalize without concealing duplicate or invalid operations.
    pub fn normalize(mut self, intent: &Intent) -> Result<Self> {
        self.intent.validate()?;
        if self.intent != *intent
            || self.basis.is_empty()
            || !safe_text(&self.basis, 256)
            || self.changes.is_empty()
            || self.changes.len() > 128
        {
            return Err(Error::InvalidPlan);
        }
        let requested = format!("app/{}", intent.id);
        let mut primary = false;
        let mut known_bytes = 0_u64;
        for change in &mut self.changes {
            if let Some(bytes) = change.download_bytes {
                known_bytes = known_bytes.checked_add(bytes).ok_or(Error::InvalidPlan)?;
            }
            let Some((kind, id)) = change.reference.split_once('/') else {
                return Err(Error::InvalidPlan);
            };
            if !matches!(kind, "app" | "runtime")
                || validate_id(PackageSource::Flatpak, id).is_err()
                || !valid_component(&change.remote)
                || change.from_commit.as_deref().is_some_and(|s| !commit(s))
                || change.to_commit.as_deref().is_some_and(|s| !commit(s))
            {
                return Err(Error::InvalidPlan);
            }
            let shape = match change.action {
                Action::Install => change.from_commit.is_none() && change.to_commit.is_some(),
                Action::Update => {
                    change.from_commit.is_some()
                        && change.to_commit.is_some()
                        && change.from_commit != change.to_commit
                }
                Action::Remove => change.from_commit.is_some() && change.to_commit.is_none(),
            };
            if !shape {
                return Err(Error::InvalidPlan);
            }
            for permissions in [
                &mut change.permissions_before,
                &mut change.permissions_after,
            ] {
                if permissions.len() > 64
                    || permissions
                        .iter()
                        .any(|s| s.is_empty() || !safe_text(s, 512))
                {
                    return Err(Error::InvalidPlan);
                }
                permissions.sort();
                if permissions.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(Error::InvalidPlan);
                }
            }
            if (change.from_commit.is_none() && !change.permissions_before.is_empty())
                || (change.to_commit.is_none() && !change.permissions_after.is_empty())
            {
                return Err(Error::InvalidPlan);
            }
            if change.reference == requested {
                if change.action != intent.action || change.remote != intent.remote {
                    return Err(Error::InvalidPlan);
                }
                primary = true;
            }
        }
        self.changes.sort_by(|a, b| a.reference.cmp(&b.reference));
        if !primary
            || self
                .changes
                .windows(2)
                .any(|pair| pair[0].reference == pair[1].reference)
        {
            return Err(Error::InvalidPlan);
        }
        if serde_json::to_vec(&self)
            .map_err(|_| Error::InvalidPlan)?
            .len()
            > 64 * 1024
        {
            return Err(Error::InvalidPlan);
        }
        Ok(self)
    }
}

fn commit(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn safe_text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}

/// Installed state observed after interrupted execution. This is evidence of
/// the current state, not a claim about which process wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// The entire reviewed result is present and verified.
    Applied,
    /// The complete installation still matches the pre-transaction state.
    Unchanged,
}

/// A read-only comparison against one approved change. Only exact prior or
/// desired states can be described. Unexpected commits or permissions make
/// the entire observation unavailable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    /// The exact approved app or runtime ref.
    pub reference: String,
    /// Which endpoint of this change the installed ref matches.
    pub effect: Effect,
}

impl Plan {
    /// Check for a complete observation in canonical review order. No missing,
    /// duplicate, reordered or additional refs are accepted.
    pub fn covers(&self, observations: &[Observation]) -> bool {
        !self.changes.is_empty()
            && self
                .changes
                .iter()
                .map(|change| &change.reference)
                .eq(observations.iter().map(|item| &item.reference))
    }
}

/// Durable phases double as bounded, reconnectable progress. No fake percentages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum State {
    /// Plan must be shown and explicitly approved at this revision.
    #[serde(deserialize_with = "empty_state")]
    AwaitingReview,
    /// Product consent only; never an OS authorization token.
    #[serde(deserialize_with = "empty_state")]
    Approved,
    /// Background worker is re-resolving the approved plan; no changes started.
    #[serde(deserialize_with = "empty_state")]
    Validating,
    /// Commit may have started. Cancellation/automatic retry is forbidden.
    #[serde(deserialize_with = "empty_state")]
    Executing,
    /// Backend verified the resulting installed state.
    #[serde(deserialize_with = "empty_state")]
    Succeeded,
    /// A later read verified the entire state after an uncertain outcome.
    /// This terminal record cannot execute again, even if nothing changed.
    Reconciled {
        /// Verified result of the read-only reconciliation.
        effect: Effect,
    },
    /// Backend guaranteed no changes occurred.
    Refused {
        /// Bounded, safe diagnostic, never raw subprocess output.
        error: WaffleError,
    },
    /// Explicit cancellation before the execution boundary.
    #[serde(deserialize_with = "empty_state")]
    Cancelled,
    /// Changes may have occurred. Reconciliation is required, never auto-retry.
    OutcomeUnknown {
        /// Safe explanation of uncertainty.
        error: WaffleError,
    },
}

// Internally tagged unit variants normally discard the remaining map.
// Enforce an empty payload without changing the public variants or saved JSON.
fn empty_state<'de, D: serde::Deserializer<'de>>(input: D) -> std::result::Result<(), D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    Empty::deserialize(input).map(|_| ())
}

/// Latest durable status for one transaction. Poll by ID after reconnecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// Server-generated ID, not a client-supplied path.
    pub id: TransactionId,
    /// An explicit repair references the original blocked install. Ordinary
    /// records keep their earlier JSON representation.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "parent_id"
    )]
    pub repair_of: Option<TransactionId>,
    /// Caller retry key, 1..=128 conservative identifier bytes.
    pub key: String,
    /// Review revision, incremented whenever a plan or restart invalidates consent.
    pub revision: u64,
    /// Monotonic per-transaction status revision, including progress phases.
    pub event: u64,
    /// Exact normalized plan.
    pub plan: Plan,
    /// Latest phase/outcome.
    pub state: State,
}

fn parent_id<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<TransactionId>, D::Error> {
    TransactionId::deserialize(input).map(Some)
}

impl Record {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.id.0 == 0
            || self.revision == 0
            || self.event == 0
            || !valid_component(&self.key)
            || self.plan.clone().normalize(&self.plan.intent).as_ref() != Ok(&self.plan)
        {
            return Err(Error::Storage);
        }
        if let State::Refused { error } | State::OutcomeUnknown { error } = &self.state
            && (error.message.is_empty() || !safe_text(&error.message, 512))
        {
            return Err(Error::Storage);
        }
        Ok(())
    }
}
