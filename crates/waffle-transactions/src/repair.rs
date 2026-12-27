// SPDX-License-Identifier: Apache-2.0
//! Explicit completion of a missing app when all its approved runtimes are
//! already installed. The original record stays blocked until verified again.
use super::{
    Action, Coordinator, Effect, Error, Observation, Plan, Record, Result, State, Store,
    TransactionId, valid_component,
};
use std::collections::BTreeMap;

fn app(plan: &Plan) -> Result<&super::Change> {
    let Some((app, dependencies)) = plan.changes.split_first() else {
        return Err(Error::ReconciliationRequired);
    };
    // Normalized plans sort app refs before runtime refs. Never repair
    // updates, removals, additional apps, or a missing runtime.
    if plan.intent.action != Action::Install
        || app.reference != format!("app/{}", plan.intent.id)
        || dependencies.is_empty()
        || !dependencies
            .iter()
            .all(|item| item.reference.starts_with("runtime/") && item.action == Action::Install)
    {
        return Err(Error::ReconciliationRequired);
    }
    Ok(app)
}

fn matches_original(original: &Plan, remaining: &Plan) -> bool {
    let Ok(expected) = app(original) else {
        return false;
    };
    let [change] = remaining.changes.as_slice() else {
        return false;
    };
    // A failed transfer can warm the cache. Show the new size for explicit
    // review, but never accept a different commit, origin or permission.
    let mut expected = expected.clone();
    expected.download_bytes = change.download_bytes;
    original.intent == remaining.intent && original.basis != remaining.basis && expected == *change
}

fn pending(record: &Record) -> bool {
    matches!(
        record.state,
        State::AwaitingReview
            | State::Approved
            | State::Validating
            | State::Executing
            | State::OutcomeUnknown { .. }
    )
}

pub(super) fn has_pending(
    records: &BTreeMap<TransactionId, Record>,
    parent: TransactionId,
) -> bool {
    records
        .values()
        .any(|item| item.repair_of == Some(parent) && pending(item))
}

fn parent_for_repair(
    records: &BTreeMap<TransactionId, Record>,
    id: TransactionId,
    child: Option<TransactionId>,
) -> Result<&Record> {
    let parent = records.get(&id).ok_or(Error::NotFound)?;
    if parent.repair_of.is_some() || !matches!(parent.state, State::OutcomeUnknown { .. }) {
        return Err(Error::InvalidState);
    }
    app(&parent.plan)?;
    for other in records
        .values()
        .filter(|item| Some(item.id) != child && item.id != id)
    {
        if matches!(
            other.state,
            State::Validating | State::Executing | State::OutcomeUnknown { .. }
        ) || (other.repair_of == Some(id)
            && !matches!(
                other.state,
                State::Cancelled
                    | State::Refused { .. }
                    | State::Reconciled {
                        effect: Effect::Unchanged
                    }
            ))
        {
            return Err(Error::ReconciliationRequired);
        }
    }
    Ok(parent)
}

pub(super) fn validate_link(
    records: &BTreeMap<TransactionId, Record>,
    next: &Record,
) -> Result<()> {
    if let Some(id) = next.repair_of {
        let parent = parent_for_repair(records, id, Some(next.id)).map_err(|_| Error::Storage)?;
        if id >= next.id || !matches_original(&parent.plan, &next.plan) {
            return Err(Error::Storage);
        }
    } else if matches!(next.state, State::Reconciled { .. }) && has_pending(records, next.id) {
        return Err(Error::Storage);
    }
    Ok(())
}

pub(super) fn allow_execution(store: &Store, record: &Record) -> Result<()> {
    match record.repair_of {
        Some(id) => parent_for_repair(&store.records, id, Some(record.id)).map(|_| ()),
        None => super::require_reconciled(store),
    }
}

impl Coordinator {
    pub(super) async fn resolve_repair(&self, parent: &Record) -> Result<Plan> {
        // Two independent reads, both bounded. A slow inventory probe must
        // not consume the resolver's time budget. The backend still checks
        // the parent under its own lock at resolution and again on apply.
        let observed = self.observations(&parent.plan).await?;
        if !matches!(
            observed.first(),
            Some(Observation {
                effect: Effect::Unchanged,
                ..
            })
        ) || !observed
            .iter()
            .skip(1)
            .all(|item| item.effect == Effect::Applied)
        {
            return Err(Error::ReconciliationRequired);
        }
        let candidate = tokio::time::timeout(
            self.planning_timeout,
            self.backend.plan_repair(&parent.plan),
        )
        .await
        .map_err(|_| Error::Planning)?
        .map_err(|_| Error::Planning)?
        .normalize(&parent.plan.intent)?;
        if !matches_original(&parent.plan, &candidate) {
            return Err(Error::ReconciliationRequired);
        }
        Ok(candidate)
    }

    /// Create a separate unapproved plan for a verified missing application.
    /// The caller provides only a retry key and the blocked transaction ID.
    /// No mutation, rollback or approval is implied by preparing a repair.
    pub async fn prepare_repair(&self, key: &str, id: TransactionId) -> Result<Record> {
        if !valid_component(key) {
            return Err(Error::InvalidInput);
        }
        let (_permit, parent) = {
            let store = self.store()?;
            if let Some(existing) = store.records.values().find(|item| item.key == key) {
                return if existing.repair_of == Some(id) {
                    Ok(existing.clone())
                } else {
                    Err(Error::Conflict)
                };
            }
            let permit = self.gate.try_acquire().map_err(|_| Error::Busy)?;
            let parent = parent_for_repair(&store.records, id, None)?.clone();
            if store.records.len() >= super::MAX_TRANSACTIONS {
                return Err(Error::Capacity);
            }
            (permit, parent)
        };
        let plan = self.resolve_repair(&parent).await?;
        self.store()?.create(key, plan, Some(id))
    }
}
