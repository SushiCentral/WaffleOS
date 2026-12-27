// SPDX-License-Identifier: Apache-2.0
//! Durable transaction contract for simulated backends and the isolated Flatpak guest.
//!
//! No production backend, IPC operation, native write command or elevation path
//! is registered. Approval represents product consent, never OS authorization.
pub mod journal;
pub mod model;
mod progress;
mod repair;
mod review;
pub use progress::{Progress, Reporter};
pub use review::{DownloadSummary, PermissionDelta, Review};

use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;
use waffle_core::{ErrorCode, WaffleError};
use waffle_system_api::packages::valid_component;

use journal::Journal;
pub use model::{Action, Change, Effect, Intent, Observation, Plan, Record, State, TransactionId};

/// Stable internal errors. These do not change the version-two wire protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Malformed request/retry key.
    InvalidInput,
    /// Provider or installation scope is deliberately unsupported.
    Unsupported,
    /// The backend returned an incomplete or invalid plan.
    InvalidPlan,
    /// Unknown coordinator-generated ID.
    NotFound,
    /// Retry key or review revision conflicts with existing work.
    Conflict,
    /// Operation is not allowed in this phase.
    InvalidState,
    /// Another prepare/execute operation owns this coordinator's slot.
    Busy,
    /// Bounded journal capacity reached; no automatic deletion of history.
    Capacity,
    /// Storage is unavailable, corrupt or poisoned after an uncertain write.
    Storage,
    /// Read-only planning failed; no execution was started.
    Planning,
    /// Earlier execution has no verified outcome; reconciliation is mandatory.
    ReconciliationRequired,
}

/// Contract result independent of transport and native backends.
pub type Result<T> = std::result::Result<T, Error>;
/// Object-safe asynchronous backend work.
pub type Task<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Backend result must distinguish refusal from possibly partial changes.
pub enum ApplyOutcome {
    /// All resulting installed state was verified.
    Verified,
    /// No change occurred, including no metadata/repository configuration change.
    Refused(WaffleError),
    /// The atomic pre-commit resolver found a different plan; no change occurred.
    Changed(Plan),
    /// Work may have changed state. The caller must reconcile, never auto-retry.
    Uncertain(WaffleError),
}

/// Trusted adapter boundary, not implemented by any production native provider.
pub trait Backend: Send + Sync + 'static {
    /// Read-only complete resolution, including installation/configuration state.
    fn plan<'a>(&'a self, intent: &'a Intent) -> Task<'a, waffle_core::Result<Plan>>;
    /// Re-resolve the missing app against the exact partially deployed parent.
    /// Check original trust, unchanged inventory and every already deployed
    /// dependency under the same coordination used to compute the new basis.
    /// Other backends must decline until they support this check.
    fn plan_repair<'a>(&'a self, _parent: &'a Plan) -> Task<'a, waffle_core::Result<Plan>> {
        Box::pin(async {
            Err(WaffleError::new(
                ErrorCode::UnsupportedOperation,
                "Repair unavailable.",
            ))
        })
    }
    /// Independently validate identities/scope, acquire backend coordination, then
    /// re-resolve and compare the complete approved plan at the commit boundary.
    /// If it differs, return Changed before making *any* change. Never translate
    /// this into an unconstrained CLI auto-accept command. OS authorization must
    /// be established independently; a Record/Approved value grants none.
    fn apply<'a>(&'a self, approved: &'a Plan) -> Task<'a, ApplyOutcome>;

    /// Apply with a bounded live reporter. Existing backends may omit progress.
    fn apply_with_progress<'a>(
        &'a self,
        approved: &'a Plan,
        _reporter: Reporter,
    ) -> Task<'a, ApplyOutcome> {
        self.apply(approved)
    }

    /// Read-only recovery under backend coordination. Return evidence only
    /// after checking the complete approved plan, installation and trust
    /// configuration with no writer still active. Return one exact comparison
    /// per approved ref in review order. A mixture is useful for inspection but
    /// can never end quarantine. Return None if a comparison cannot be made.
    fn verify<'a>(&'a self, _approved: &'a Plan) -> Task<'a, Option<Vec<Observation>>> {
        Box::pin(async { None })
    }
}

const MAX_TRANSACTIONS: usize = 256;

struct Store {
    journal: Box<dyn Journal>,
    records: BTreeMap<TransactionId, Record>,
    poisoned: bool,
    progress: Option<Reporter>,
}

impl Store {
    fn create(
        &mut self,
        key: &str,
        plan: Plan,
        repair_of: Option<TransactionId>,
    ) -> Result<Record> {
        let id = TransactionId(self.records.len() as u64 + 1);
        self.save(Record {
            id,
            repair_of,
            key: key.into(),
            revision: 1,
            event: 1,
            plan,
            state: State::AwaitingReview,
        })
    }

    fn save(&mut self, record: Record) -> Result<Record> {
        if self.poisoned {
            return Err(Error::Storage);
        }
        validate_entry(&self.records, &record)?;
        if let Err(error) = self.journal.append(&record) {
            // Even an apparently failed write may have reached disk. Do not
            // continue based on an in-memory view that might now be stale.
            self.poisoned = true;
            return Err(error);
        }
        self.records.insert(record.id, record.clone());
        Ok(record)
    }
}

/// One per-user coordinator with one prepare/execute slot and at most 256 IDs.
/// Keep a single instance for the whole daemon; native backend locking remains
/// mandatory to coordinate external tools and other daemon processes.
pub struct Coordinator {
    backend: Arc<dyn Backend>,
    store: Mutex<Store>,
    gate: Arc<Semaphore>,
    planning_timeout: Duration,
}

impl Coordinator {
    /// Replay the journal before accepting work. Executing records become
    /// uncertain; pending reviews/approvals are invalidated by a restart.
    pub fn open(backend: Arc<dyn Backend>, mut journal: Box<dyn Journal>) -> Result<Arc<Self>> {
        let mut records = BTreeMap::<TransactionId, Record>::new();
        for record in journal.load()? {
            validate_entry(&records, &record)?;
            records.insert(record.id, record);
        }
        let mut store = Store {
            journal,
            records,
            poisoned: false,
            progress: None,
        };
        for mut record in store.records.values().cloned().collect::<Vec<_>>() {
            match record.state {
                State::Executing => record.state = uncertain(),
                State::AwaitingReview | State::Approved | State::Validating => {
                    record.state = State::AwaitingReview;
                    record.revision = record.revision.checked_add(1).ok_or(Error::Storage)?;
                }
                _ => continue,
            }
            record.event = record.event.checked_add(1).ok_or(Error::Storage)?;
            store.save(record)?;
        }
        Ok(Arc::new(Self {
            backend,
            store: Mutex::new(store),
            gate: Arc::new(Semaphore::new(1)),
            planning_timeout: Duration::from_secs(30),
        }))
    }

    fn store(&self) -> Result<std::sync::MutexGuard<'_, Store>> {
        let store = self.store.lock().map_err(|_| Error::Storage)?;
        if store.poisoned {
            return Err(Error::Storage);
        }
        Ok(store)
    }

    /// Resolve a reviewable plan without mutations. A repeated key returns the
    /// same transaction; reusing that key for another intent is a conflict.
    pub async fn prepare(&self, key: &str, intent: Intent) -> Result<Record> {
        intent.validate()?;
        if !valid_component(key) {
            return Err(Error::InvalidInput);
        }
        // Reserve the slot before releasing the store lock. A second caller
        // could otherwise pass the same key/capacity checks, get descheduled,
        // then acquire the slot after the first caller committed its record.
        let _permit = {
            let store = self.store()?;
            if let Some(record) = store.records.values().find(|r| r.key == key) {
                return same_intent(record, &intent);
            }
            require_reconciled(&store)?;
            if store.records.len() >= MAX_TRANSACTIONS {
                return Err(Error::Capacity);
            }
            self.gate.try_acquire().map_err(|_| Error::Busy)?
        };
        let plan = tokio::time::timeout(self.planning_timeout, self.backend.plan(&intent))
            .await
            .map_err(|_| Error::Planning)?
            .map_err(|_| Error::Planning)?
            .normalize(&intent)?;
        self.store()?.create(key, plan, None)
    }

    /// Read a durable phase/outcome after reconnecting. A storage fault fails
    /// closed instead of advertising an old status as a final outcome.
    pub fn status(&self, id: TransactionId) -> Result<Record> {
        self.store()?
            .records
            .get(&id)
            .cloned()
            .ok_or(Error::NotFound)
    }

    /// Get the latest in-memory observation for an executing record, if any.
    /// Terminal, restarted, or unrelated transactions never show stale progress.
    pub fn progress(&self, id: TransactionId) -> Result<Option<Progress>> {
        let store = self.store()?;
        let record = store.records.get(&id).ok_or(Error::NotFound)?;
        if record.state != State::Executing {
            return Ok(None);
        }
        Ok(store
            .progress
            .as_ref()
            .and_then(Reporter::latest)
            .filter(|p| p.id == id && p.revision == record.revision))
    }

    async fn observations(&self, plan: &Plan) -> Result<Vec<Observation>> {
        tokio::time::timeout(self.planning_timeout, self.backend.verify(plan))
            .await
            .ok()
            .flatten()
            .filter(|items| plan.covers(items))
            .ok_or(Error::ReconciliationRequired)
    }

    /// Inspect a blocked transaction without persisting a decision. A mixed
    /// result identifies the refs that still require attention. This snapshot
    /// is advisory and cannot authorize reconciliation or a subsequent write.
    pub async fn inspect(&self, id: TransactionId) -> Result<(Record, Vec<Observation>)> {
        let _permit = self.gate.try_acquire().map_err(|_| Error::Busy)?;
        let record = self.status(id)?;
        if !matches!(record.state, State::OutcomeUnknown { .. }) {
            return Err(Error::InvalidState);
        }
        let items = self.observations(&record.plan).await?;
        Ok((self.status(id)?, items))
    }

    /// Recheck an uncertain transaction without ever reapplying it. The caller
    /// supplies an ID, never an outcome. A timeout, cancellation or incomplete
    /// comparison keeps subsequent mutations blocked. Success is durable.
    pub async fn reconcile(&self, id: TransactionId) -> Result<Record> {
        let _permit = self.gate.try_acquire().map_err(|_| Error::Busy)?;
        let mut record = self.status(id)?;
        match record.state {
            State::Reconciled { .. } => return Ok(record),
            State::OutcomeUnknown { .. } => {}
            _ => return Err(Error::InvalidState),
        }
        if repair::has_pending(&self.store()?.records, id) {
            return Err(Error::ReconciliationRequired);
        }
        let observations = self.observations(&record.plan).await?;
        let effect = observations
            .first()
            .ok_or(Error::ReconciliationRequired)?
            .effect;
        if !observations.iter().all(|item| item.effect == effect) {
            return Err(Error::ReconciliationRequired);
        }
        record.state = State::Reconciled { effect };
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        self.store()?.save(record)
    }

    /// Compare everything displayed to the caller under the journal mutex.
    /// Never use a client-supplied plan to build, replace or execute a record.
    pub fn approve(&self, reviewed: &Review) -> Result<Record> {
        let mut store = self.store()?;
        let mut record = selected(&store, reviewed.id, reviewed.revision)?;
        if &record.review()? != reviewed {
            return Err(Error::Conflict);
        }
        match record.state {
            State::Approved => return Ok(record),
            State::AwaitingReview => record.state = State::Approved,
            _ => return Err(Error::InvalidState),
        }
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        store.save(record)
    }

    /// Cancel only while no execution can have started. Never kill a package
    /// subprocess and describe that as recovery. Executing work cannot cancel.
    pub fn cancel(&self, id: TransactionId, revision: u64) -> Result<Record> {
        let mut store = self.store()?;
        let mut record = selected(&store, id, revision)?;
        match record.state {
            State::Cancelled => return Ok(record),
            State::AwaitingReview | State::Approved | State::Validating => {
                record.state = State::Cancelled
            }
            _ => return Err(Error::InvalidState),
        }
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        store.save(record)
    }

    /// Start a coordinator-owned worker. Dropping a client/request future cannot
    /// abort it. Repeated execution of the same ID/revision returns its status.
    /// Requires an active Tokio runtime; runtime shutdown leaves durable evidence.
    pub fn execute(self: &Arc<Self>, id: TransactionId, revision: u64) -> Result<Record> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| Error::InvalidState)?;
        let mut store = self.store()?;
        let mut record = selected(&store, id, revision)?;
        match record.state {
            State::Approved => {}
            State::AwaitingReview | State::Cancelled => return Err(Error::InvalidState),
            _ => return Ok(record),
        }
        let permit = self
            .gate
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy)?;
        repair::allow_execution(&store, &record)?;
        record.state = State::Validating;
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        let record = store.save(record)?;
        let coordinator = self.clone();
        runtime.spawn(async move {
            let _permit = permit;
            let worker = coordinator.clone();
            // Supervise panic/cancellation separately, retaining the gate until
            // an uncertain/refused outcome is recorded or storage fails closed.
            if !matches!(
                tokio::spawn(async move { worker.run(id, revision).await }).await,
                Ok(Ok(()))
            ) {
                let _ = coordinator.worker_lost(id, revision);
            }
        });
        Ok(record)
    }

    async fn run(&self, id: TransactionId, revision: u64) -> Result<()> {
        let original = self.status(id)?;
        let fresh = if let Some(parent) = original.repair_of {
            self.resolve_repair(&self.status(parent)?).await
        } else {
            tokio::time::timeout(
                self.planning_timeout,
                self.backend.plan(&original.plan.intent),
            )
            .await
            .map_err(|_| Error::Planning)
            .and_then(|result| result.map_err(|_| Error::Planning))
        };
        let reporter = {
            let mut store = self.store()?;
            let mut record = selected(&store, id, revision)?;
            if record.state != State::Validating {
                return Ok(());
            }
            match fresh {
                Ok(plan) => match plan.normalize(&record.plan.intent) {
                    Ok(plan) if plan == record.plan => record.state = State::Executing,
                    Ok(_) if original.repair_of.is_some() => {
                        record.state =
                            refused("The repair changed. Review the blocked install again.");
                    }
                    Ok(plan) => {
                        review_again(&mut record, plan)?;
                    }
                    Err(_) => {
                        record.state = refused("The backend returned an invalid review plan.")
                    }
                },
                Err(_) => {
                    record.state =
                        refused("The plan could not be revalidated. No changes were started.")
                }
            }
            record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
            let proceeding = record.state == State::Executing;
            store.save(record)?;
            if !proceeding {
                return Ok(());
            }
            let reporter = Reporter::new(id, revision, &original.plan);
            store.progress = Some(reporter.clone());
            reporter
        };
        let outcome = self
            .backend
            .apply_with_progress(&original.plan, reporter)
            .await;
        let mut store = self.store()?;
        let mut record = selected(&store, id, revision)?;
        store.progress = None;
        record.state = match outcome {
            ApplyOutcome::Verified => State::Succeeded,
            ApplyOutcome::Refused(error) => State::Refused {
                error: safe_error(error),
            },
            ApplyOutcome::Uncertain(error) => State::OutcomeUnknown {
                error: safe_error(error),
            },
            ApplyOutcome::Changed(_) if original.repair_of.is_some() => {
                refused("The repair changed at execution. Review the blocked install again.")
            }
            ApplyOutcome::Changed(plan) => match plan.normalize(&record.plan.intent) {
                Ok(plan) => {
                    review_again(&mut record, plan)?;
                    State::AwaitingReview
                }
                Err(_) => refused(
                    "The backend refused an invalid replacement plan before making changes.",
                ),
            },
        };
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        store.save(record)?;
        Ok(())
    }

    fn worker_lost(&self, id: TransactionId, revision: u64) -> Result<()> {
        let mut store = self.store()?;
        let mut record = selected(&store, id, revision)?;
        store.progress = None;
        record.state = match record.state {
            State::Executing => uncertain(),
            State::Validating => refused("Planning stopped before any changes were started."),
            _ => return Ok(()),
        };
        record.event = record.event.checked_add(1).ok_or(Error::Capacity)?;
        store.save(record)?;
        Ok(())
    }
}

fn selected(store: &Store, id: TransactionId, revision: u64) -> Result<Record> {
    let record = store.records.get(&id).ok_or(Error::NotFound)?;
    if record.revision != revision {
        return Err(Error::Conflict);
    }
    Ok(record.clone())
}

// Check invariants across IDs as well as each transaction's state machine.
// Restart can invalidate pending approvals while another record is uncertain.
// It can never start new work while a worker or quarantine owns the slot.
fn validate_entry(records: &BTreeMap<TransactionId, Record>, next: &Record) -> Result<()> {
    next.validate()?;
    let previous = records.get(&next.id);
    validate_transition(previous, next)?;
    repair::validate_link(records, next)?;
    if previous.is_none() {
        if records.len() >= MAX_TRANSACTIONS {
            return Err(Error::Capacity);
        }
        if next.id.0 != records.len() as u64 + 1
            || records.values().any(|other| other.key == next.key)
        {
            return Err(Error::Storage);
        }
    }
    if next.repair_of.is_none()
        && (previous.is_none() || next.state == State::Validating)
        && records.values().any(|other| {
            matches!(
                other.state,
                State::Validating | State::Executing | State::OutcomeUnknown { .. }
            )
        })
    {
        return Err(Error::Storage);
    }
    Ok(())
}

fn validate_transition(previous: Option<&Record>, next: &Record) -> Result<()> {
    let Some(previous) = previous else {
        return if next.event == 1 && next.revision == 1 && next.state == State::AwaitingReview {
            Ok(())
        } else {
            Err(Error::Storage)
        };
    };
    if previous.repair_of != next.repair_of
        || (previous.repair_of.is_some() && previous.plan != next.plan)
        || previous.key != next.key
        || previous.plan.intent != next.plan.intent
        || next.event != previous.event.checked_add(1).ok_or(Error::Storage)?
    {
        return Err(Error::Storage);
    }
    if next.revision == previous.revision.checked_add(1).ok_or(Error::Storage)? {
        let can_review = match previous.state {
            State::AwaitingReview | State::Approved => next.plan == previous.plan,
            State::Validating => true,
            // A repair cannot accept a replacement plan at commit time.
            // A crash after Executing must instead recover as uncertain.
            State::Executing => previous.repair_of.is_none(),
            _ => false,
        };
        return if can_review && next.state == State::AwaitingReview {
            Ok(())
        } else {
            Err(Error::Storage)
        };
    }
    if previous.revision != next.revision || previous.plan != next.plan {
        return Err(Error::Storage);
    }
    let valid = matches!(
        (&previous.state, &next.state),
        (State::AwaitingReview, State::Approved | State::Cancelled)
            | (State::Approved, State::Validating | State::Cancelled)
            | (
                State::Validating,
                State::Executing | State::Cancelled | State::Refused { .. }
            )
            | (State::OutcomeUnknown { .. }, State::Reconciled { .. })
            | (
                State::Executing,
                State::Succeeded | State::Refused { .. } | State::OutcomeUnknown { .. }
            )
    );
    if valid { Ok(()) } else { Err(Error::Storage) }
}
fn same_intent(record: &Record, intent: &Intent) -> Result<Record> {
    if record.repair_of.is_some() || record.plan.intent != *intent {
        return Err(Error::Conflict);
    }
    Ok(record.clone())
}
fn require_reconciled(store: &Store) -> Result<()> {
    if store
        .records
        .values()
        .any(|r| matches!(r.state, State::OutcomeUnknown { .. }))
    {
        return Err(Error::ReconciliationRequired);
    }
    Ok(())
}
fn review_again(record: &mut Record, plan: Plan) -> Result<()> {
    record.plan = plan;
    record.revision = record.revision.checked_add(1).ok_or(Error::Capacity)?;
    record.state = State::AwaitingReview;
    Ok(())
}
fn safe_error(error: WaffleError) -> WaffleError {
    // Backend diagnostics are never copied into persistent client-facing state.
    WaffleError::new(
        error.code,
        "The backend could not complete the reviewed operation. Inspect transaction status before trying another operation.",
    )
}
fn refused(message: &str) -> State {
    State::Refused {
        error: WaffleError::new(ErrorCode::BackendFailure, message),
    }
}
fn uncertain() -> State {
    State::OutcomeUnknown {
        error: WaffleError::new(
            ErrorCode::BackendFailure,
            "Execution stopped without a verified result. Reconcile installed state before attempting another transaction.",
        ),
    }
}

#[cfg(test)]
mod tests;
