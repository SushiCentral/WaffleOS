// SPDX-License-Identifier: Apache-2.0
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use tokio::sync::Notify;
use waffle_system_api::packages::{InstallationScope, PackageSource};

#[derive(Clone, Default)]
struct MemoryJournal {
    rows: Arc<Mutex<Vec<Record>>>,
    fail_next: Arc<AtomicBool>,
}
impl Journal for MemoryJournal {
    fn load(&mut self) -> Result<Vec<Record>> {
        Ok(self.rows.lock().map_err(|_| Error::Storage)?.clone())
    }
    fn append(&mut self, record: &Record) -> Result<()> {
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return Err(Error::Storage);
        }
        self.rows
            .lock()
            .map_err(|_| Error::Storage)?
            .push(record.clone());
        Ok(())
    }
}

struct Mock {
    current: Mutex<Plan>,
    plans: AtomicUsize,
    applies: AtomicUsize,
    verifications: AtomicUsize,
    mode: AtomicU8,
    pause_plan: AtomicBool,
    pause_apply: AtomicBool,
    planning: Notify,
    applying: Notify,
    release: Notify,
}
impl Mock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(plan()),
            plans: AtomicUsize::new(0),
            applies: AtomicUsize::new(0),
            verifications: AtomicUsize::new(0),
            mode: AtomicU8::new(0),
            pause_plan: AtomicBool::new(false),
            pause_apply: AtomicBool::new(false),
            planning: Notify::new(),
            applying: Notify::new(),
            release: Notify::new(),
        })
    }
}
impl Backend for Mock {
    fn plan<'a>(&'a self, _: &'a Intent) -> Task<'a, waffle_core::Result<Plan>> {
        Box::pin(async move {
            let call = self.plans.fetch_add(1, Ordering::SeqCst);
            if self.mode.load(Ordering::SeqCst) == 5 {
                return Err(WaffleError::new(
                    ErrorCode::BackendUnavailable,
                    "private planning diagnostic",
                ));
            }
            if call > 0 && self.pause_plan.load(Ordering::SeqCst) {
                self.planning.notify_one();
                self.release.notified().await;
            }
            Ok(self
                .current
                .lock()
                .map_err(|_| WaffleError::new(ErrorCode::BackendFailure, "fixture"))?
                .clone())
        })
    }
    fn plan_repair<'a>(&'a self, parent: &'a Plan) -> Task<'a, waffle_core::Result<Plan>> {
        assert_eq!(parent, &plan());
        self.plan(&parent.intent)
    }

    fn apply_with_progress<'a>(
        &'a self,
        approved: &'a Plan,
        reporter: Reporter,
    ) -> Task<'a, ApplyOutcome> {
        if self.mode.load(Ordering::SeqCst) == 9 {
            assert!(reporter.observe(&approved.changes[1].reference, 12));
            assert!(reporter.observe(&approved.changes[0].reference, 7));
        }
        self.apply(approved)
    }

    fn verify<'a>(&'a self, approved: &'a Plan) -> Task<'a, Option<Vec<Observation>>> {
        Box::pin(async move {
            assert_eq!(approved.intent, intent());
            self.verifications.fetch_add(1, Ordering::SeqCst);
            let mut observed: Vec<_> = approved
                .changes
                .iter()
                .map(|change| Observation {
                    reference: change.reference.clone(),
                    effect: Effect::Applied,
                })
                .collect();
            match self.mode.load(Ordering::SeqCst) {
                6 => {}
                7 => observed
                    .iter_mut()
                    .for_each(|item| item.effect = Effect::Unchanged),
                8 => return std::future::pending().await,
                10 | 16 | 17 => observed[0].effect = Effect::Unchanged,
                11 => observed.truncate(1),
                12 => observed.reverse(),
                13 => observed[0] = observed[1].clone(),
                14 => observed[0].reference = "unapproved".into(),
                15 => observed.push(observed[1].clone()),
                _ => return None,
            }
            Some(observed)
        })
    }
    fn apply<'a>(&'a self, _: &'a Plan) -> Task<'a, ApplyOutcome> {
        Box::pin(async move {
            self.applies.fetch_add(1, Ordering::SeqCst);
            self.applying.notify_one();
            if self.pause_apply.load(Ordering::SeqCst) {
                self.release.notified().await;
            }
            let diagnostic = || {
                WaffleError::new(
                    ErrorCode::BackendFailure,
                    "secret backend stderr /home/private",
                )
            };
            match self.mode.load(Ordering::SeqCst) {
                1 => ApplyOutcome::Refused(diagnostic()),
                2 | 16 => ApplyOutcome::Uncertain(diagnostic()),
                3 | 17 => {
                    let mut changed = plan();
                    changed.basis = "new-state-at-commit".into();
                    ApplyOutcome::Changed(changed)
                }
                4 => panic!("simulated backend worker panic"),
                _ => ApplyOutcome::Verified,
            }
        })
    }
}
fn intent() -> Intent {
    Intent {
        source: PackageSource::Flatpak,
        scope: InstallationScope::User,
        id: "org.example.WaffleTest/x86_64/stable".into(),
        remote: "fixture".into(),
        action: Action::Install,
    }
}
fn plan() -> Plan {
    Plan {
        intent: intent(),
        basis: "installation-and-remote-state-1".into(),
        changes: vec![
            Change {
                reference: "app/org.example.WaffleTest/x86_64/stable".into(),
                remote: "fixture".into(),
                action: Action::Install,
                from_commit: None,
                to_commit: Some("a".repeat(64)),
                download_bytes: Some(10),
                permissions_before: vec![],
                permissions_after: vec!["shared=network".into()],
            },
            Change {
                reference: "runtime/org.example.Runtime/x86_64/stable".into(),
                remote: "fixture".into(),
                action: Action::Install,
                from_commit: None,
                to_commit: Some("b".repeat(64)),
                download_bytes: None,
                permissions_before: vec![],
                permissions_after: vec![],
            },
        ],
    }
}
async fn settled(coordinator: &Coordinator, id: TransactionId) -> Result<Record> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let record = coordinator.status(id)?;
            if !matches!(record.state, State::Validating | State::Executing) {
                return Ok(record);
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    })
    .await
    .map_err(|_| Error::Busy)?
}
async fn approved(coordinator: &Coordinator) -> Result<Record> {
    let record = coordinator.prepare("request-1", intent()).await?;
    coordinator.approve(&record.review()?)
}

#[tokio::test]
async fn success_reconnect_and_duplicate_requests_apply_once() -> Result<()> {
    let backend = Mock::new();
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    let record = coordinator.prepare("request-1", intent()).await?;
    assert_eq!(record.plan.changes.len(), 2);
    assert_eq!(
        coordinator.execute(record.id, 1).err(),
        Some(Error::InvalidState)
    );
    let again = coordinator.prepare("request-1", intent()).await?;
    assert_eq!(again, record);
    let mut other = intent();
    other.action = Action::Remove;
    assert_eq!(
        coordinator.prepare("request-1", other).await.err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        coordinator
            .approve(&crate::Review {
                revision: 2,
                ..record.review()?
            })
            .err(),
        Some(Error::Conflict)
    );
    coordinator.approve(&record.review()?)?;
    let approved = coordinator.approve(&record.review()?)?;
    assert_eq!(approved.state, State::Approved);
    coordinator.execute(record.id, 1)?;
    // This clone represents a newly connected client; no request owns the worker.
    let reconnect = coordinator.clone();
    drop(coordinator);
    assert!(matches!(
        reconnect.execute(record.id, 1)?.state,
        State::Validating | State::Executing | State::Succeeded
    ));
    let final_status = settled(&reconnect, record.id).await?;
    assert_eq!(final_status.state, State::Succeeded);
    assert_eq!(final_status.event, 5);
    assert_eq!(reconnect.execute(record.id, 1)?, final_status);
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    assert_eq!(backend.plans.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_retries_persist_one_review_per_key() -> Result<()> {
    const CALLERS: usize = 16;
    let journal = MemoryJournal::default();
    let backend = Mock::new();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let ready = Arc::new(tokio::sync::Barrier::new(CALLERS));
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..CALLERS {
        let coordinator = coordinator.clone();
        let ready = ready.clone();
        tasks.spawn(async move {
            ready.wait().await;
            coordinator.prepare("shared", intent()).await
        });
    }
    while let Some(result) = tasks.join_next().await {
        match result.map_err(|_| Error::InvalidState)? {
            Ok(record) => assert_eq!(record.id, TransactionId(1)),
            Err(Error::Busy) => {}
            Err(error) => return Err(error),
        }
    }
    assert_eq!(backend.plans.load(Ordering::SeqCst), 1);
    assert_eq!(journal.rows.lock().map_err(|_| Error::Storage)?.len(), 1);
    drop(coordinator);
    let reopened = Coordinator::open(backend, Box::new(journal))?;
    assert_eq!(
        reopened.prepare("shared", intent()).await?.id,
        TransactionId(1)
    );
    Ok(())
}

#[tokio::test]
async fn plan_changes_in_dependencies_scope_origin_or_commit_require_review() -> Result<()> {
    for field in 0..6 {
        let backend = Mock::new();
        let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
        let record = approved(&coordinator).await?;
        {
            let mut changed = backend.current.lock().map_err(|_| Error::Storage)?;
            match field {
                0 => changed.changes[1].to_commit = Some("c".repeat(64)),
                1 => changed.changes[1].remote = "different-remote".into(),
                2 => changed.basis = "remote-configuration-changed".into(),
                3 => {
                    changed.changes.pop();
                }
                4 => changed.intent.scope = InstallationScope::System,
                _ => changed.changes[0]
                    .permissions_after
                    .push("filesystems=home".into()),
            }
        }
        coordinator.execute(record.id, 1)?;
        let changed = settled(&coordinator, record.id).await?;
        if field == 4 {
            assert!(matches!(changed.state, State::Refused { .. }));
        } else {
            assert_eq!(changed.state, State::AwaitingReview);
            assert_eq!(changed.revision, 2);
            assert_eq!(
                coordinator.approve(&record.review()?).err(),
                Some(Error::Conflict)
            );
            assert_eq!(
                coordinator.execute(record.id, 1).err(),
                Some(Error::Conflict)
            );
        }
        assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    }
    Ok(())
}

#[tokio::test]
async fn atomic_commit_boundary_can_refuse_a_new_plan() -> Result<()> {
    let backend = Mock::new();
    backend.mode.store(3, Ordering::SeqCst);
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    let record = approved(&coordinator).await?;
    coordinator.execute(record.id, 1)?;
    let changed = settled(&coordinator, record.id).await?;
    assert_eq!(changed.state, State::AwaitingReview);
    assert_eq!(changed.revision, 2);
    assert_eq!(changed.plan.basis, "new-state-at-commit");
    assert_eq!(
        coordinator.execute(record.id, 2).err(),
        Some(Error::InvalidState)
    );
    Ok(())
}

#[tokio::test]
async fn refusal_uncertainty_and_worker_panic_are_distinct() -> Result<()> {
    for mode in [1, 2, 4] {
        let backend = Mock::new();
        backend.mode.store(mode, Ordering::SeqCst);
        let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
        let record = approved(&coordinator).await?;
        coordinator.execute(record.id, 1)?;
        let outcome = settled(&coordinator, record.id).await?;
        assert!(
            !serde_json::to_string(&outcome)
                .map_err(|_| Error::Storage)?
                .contains("secret backend")
        );
        if mode == 1 {
            assert!(matches!(outcome.state, State::Refused { .. }));
        } else {
            assert!(matches!(outcome.state, State::OutcomeUnknown { .. }));
            assert_eq!(
                coordinator.prepare("another", intent()).await.err(),
                Some(Error::ReconciliationRequired)
            );
        }
        assert_eq!(coordinator.execute(record.id, 1)?, outcome);
        assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_during_validation_prevents_apply() -> Result<()> {
    let backend = Mock::new();
    backend.pause_plan.store(true, Ordering::SeqCst);
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    let record = approved(&coordinator).await?;
    coordinator.execute(record.id, 1)?;
    backend.planning.notified().await;
    assert_eq!(
        coordinator.prepare("other", intent()).await.err(),
        Some(Error::Busy)
    );
    assert_eq!(coordinator.cancel(record.id, 1)?.state, State::Cancelled);
    backend.release.notify_one();
    // Wait until the backend's worker has released the shared slot.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while coordinator.gate.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| Error::Busy)?;
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    assert_eq!(
        coordinator.execute(record.id, 1).err(),
        Some(Error::InvalidState)
    );
    Ok(())
}

#[tokio::test]
async fn cannot_cancel_after_execution_boundary_or_run_in_parallel() -> Result<()> {
    let backend = Mock::new();
    backend.pause_apply.store(true, Ordering::SeqCst);
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    let first = approved(&coordinator).await?;
    let second = coordinator.prepare("second", intent()).await?;
    coordinator.approve(&second.review()?)?;
    coordinator.execute(first.id, 1)?;
    backend.applying.notified().await;
    assert_eq!(coordinator.status(first.id)?.state, State::Executing);
    assert_eq!(
        coordinator.cancel(first.id, 1).err(),
        Some(Error::InvalidState)
    );
    assert_eq!(coordinator.execute(second.id, 1).err(), Some(Error::Busy));
    assert_eq!(
        coordinator.prepare("third", intent()).await.err(),
        Some(Error::Busy)
    );
    backend.release.notify_one();
    assert_eq!(
        settled(&coordinator, first.id).await?.state,
        State::Succeeded
    );
    Ok(())
}

#[tokio::test]
async fn journal_failure_before_execution_fails_closed() -> Result<()> {
    let backend = Mock::new();
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let record = approved(&coordinator).await?;
    journal.fail_next.store(true, Ordering::SeqCst);
    assert_eq!(
        coordinator.execute(record.id, 1).err(),
        Some(Error::Storage)
    );
    assert_eq!(coordinator.status(record.id).err(), Some(Error::Storage));
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    // Restarting with successful durable storage invalidates old consent.
    drop(coordinator);
    let restarted = Coordinator::open(backend, Box::new(journal))?;
    assert_eq!(restarted.status(record.id)?.state, State::AwaitingReview);
    assert_eq!(restarted.status(record.id)?.revision, 2);
    Ok(())
}

#[tokio::test]
async fn journal_failure_at_commit_boundary_never_calls_backend() -> Result<()> {
    let backend = Mock::new();
    backend.pause_plan.store(true, Ordering::SeqCst);
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let record = approved(&coordinator).await?;
    coordinator.execute(record.id, 1)?;
    backend.planning.notified().await;
    journal.fail_next.store(true, Ordering::SeqCst);
    backend.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if coordinator.status(record.id).err() == Some(Error::Storage) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| Error::Busy)?;
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn loss_of_completion_record_recovers_as_uncertain() -> Result<()> {
    let backend = Mock::new();
    backend.pause_apply.store(true, Ordering::SeqCst);
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let record = approved(&coordinator).await?;
    coordinator.execute(record.id, 1)?;
    backend.applying.notified().await;
    journal.fail_next.store(true, Ordering::SeqCst);
    backend.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while coordinator.gate.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| Error::Busy)?;
    assert_eq!(coordinator.status(record.id).err(), Some(Error::Storage));
    drop(coordinator);
    let restarted = Coordinator::open(Mock::new(), Box::new(journal))?;
    assert!(matches!(
        restarted.status(record.id)?.state,
        State::OutcomeUnknown { .. }
    ));
    assert_eq!(
        restarted.prepare("new-id-same-app", intent()).await.err(),
        Some(Error::ReconciliationRequired)
    );
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn failed_planning_and_unsupported_scope_never_execute() -> Result<()> {
    let backend = Mock::new();
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let mut invalid = intent();
    invalid.scope = InstallationScope::System;
    assert_eq!(
        coordinator.prepare("scope", invalid).await.err(),
        Some(Error::Unsupported)
    );
    assert_eq!(backend.plans.load(Ordering::SeqCst), 0);
    backend.mode.store(5, Ordering::SeqCst);
    assert_eq!(
        coordinator.prepare("read-failure", intent()).await.err(),
        Some(Error::Planning)
    );
    assert!(journal.rows.lock().map_err(|_| Error::Storage)?.is_empty());
    backend.mode.store(0, Ordering::SeqCst);
    let record = approved(&coordinator).await?;
    backend.mode.store(5, Ordering::SeqCst);
    coordinator.execute(record.id, 1)?;
    assert!(matches!(
        settled(&coordinator, record.id).await?.state,
        State::Refused { .. }
    ));
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn transaction_capacity_refuses_new_work_but_preserves_retry_and_status() -> Result<()> {
    let backend = Mock::new();
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    for index in 0..256 {
        coordinator
            .prepare(&format!("request-{index}"), intent())
            .await?;
    }
    assert_eq!(
        coordinator.prepare("over-capacity", intent()).await.err(),
        Some(Error::Capacity)
    );
    let first = coordinator.prepare("request-0", intent()).await?;
    assert_eq!(first.id, TransactionId(1));
    assert_eq!(coordinator.status(first.id)?, first);
    assert_eq!(backend.plans.load(Ordering::SeqCst), 256);
    Ok(())
}

#[tokio::test]
async fn stalled_read_only_revalidation_is_bounded_and_never_executes() -> Result<()> {
    let backend = Mock::new();
    backend.pause_plan.store(true, Ordering::SeqCst);
    let mut coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    Arc::get_mut(&mut coordinator)
        .ok_or(Error::InvalidState)?
        .planning_timeout = Duration::from_millis(5);
    let record = approved(&coordinator).await?;
    coordinator.execute(record.id, 1)?;
    assert!(matches!(
        settled(&coordinator, record.id).await?.state,
        State::Refused { .. }
    ));
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn replay_invalidates_consent_and_refuses_corrupt_histories() -> Result<()> {
    let backend = Mock::new();
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let record = approved(&coordinator).await?;
    drop(coordinator);
    let restarted = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    assert_eq!(restarted.status(record.id)?.revision, 2);
    assert_eq!(restarted.execute(record.id, 1).err(), Some(Error::Conflict));
    drop(restarted);
    // A persisted success cannot be fabricated by skipping execution phases.
    let mut forged = journal
        .rows
        .lock()
        .map_err(|_| Error::Storage)?
        .last()
        .cloned()
        .ok_or(Error::Storage)?;
    forged.event += 1;
    forged.state = State::Succeeded;
    journal
        .rows
        .lock()
        .map_err(|_| Error::Storage)?
        .push(forged);
    assert_eq!(
        Coordinator::open(backend, Box::new(journal)).err(),
        Some(Error::Storage)
    );
    Ok(())
}

#[test]
fn review_values_reject_ambiguous_or_incomplete_changes() -> Result<()> {
    let original = plan();
    for case in 0..7 {
        let mut invalid = original.clone();
        match case {
            0 => invalid.changes.push(invalid.changes[0].clone()),
            1 => invalid.changes[0].to_commit = None,
            2 => invalid.changes[0].to_commit = Some("latest".into()),
            3 => invalid.changes.remove(0).reference.clear(),
            4 => invalid.changes[1].remote = "--help".into(),
            5 => invalid.basis = "untrusted\nstate".into(),
            _ => invalid.changes[0].action = Action::Update,
        }
        assert!(invalid.normalize(&intent()).is_err());
    }
    let mut reordered = original.clone();
    reordered.changes.reverse();
    assert_eq!(
        reordered.normalize(&intent())?,
        original.normalize(&intent())?
    );
    let mut unsupported = intent();
    unsupported.scope = InstallationScope::System;
    assert_eq!(unsupported.validate(), Err(Error::Unsupported));
    assert!(serde_json::from_str::<Intent>(r#"{"command":"rm"}"#).is_err());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn real_file_journal_survives_runtime_shutdown_and_blocks_unsafe_retry() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if nix::unistd::geteuid().as_raw() == 0 {
        return Ok(());
    }
    let directory = tempfile::tempdir().map_err(|_| Error::Storage)?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .map_err(|_| Error::Storage)?;
    let backend = Mock::new();
    backend.pause_apply.store(true, Ordering::SeqCst);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Storage)?;
    let id = runtime.block_on(async {
        let journal = journal::FileJournal::open(directory.path())?;
        let coordinator = Coordinator::open(backend.clone(), Box::new(journal))?;
        let record = approved(&coordinator).await?;
        coordinator.execute(record.id, 1)?;
        backend.applying.notified().await;
        assert_eq!(coordinator.status(record.id)?.state, State::Executing);
        Ok(record.id)
    })?;
    // Dropping the entire runtime simulates process shutdown, not a client
    // disconnect. The durable Executing entry cannot claim success or rollback.
    drop(runtime);
    let restarted = Coordinator::open(
        Mock::new(),
        Box::new(journal::FileJournal::open(directory.path())?),
    )?;
    assert!(matches!(
        restarted.status(id)?.state,
        State::OutcomeUnknown { .. }
    ));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::Storage)?;
    assert_eq!(
        runtime.block_on(restarted.prepare("retry", intent())).err(),
        Some(Error::ReconciliationRequired)
    );
    let rows = std::fs::read_to_string(directory.path().join("transactions.jsonl"))
        .map_err(|_| Error::Storage)?;
    assert!(rows.contains("outcome_unknown"));
    Ok(())
}

#[tokio::test]
async fn verified_recovery_is_durable_and_never_retries() -> Result<()> {
    for (mode, effect) in [(6, Effect::Applied), (7, Effect::Unchanged)] {
        let journal = MemoryJournal::default();
        let backend = Mock::new();
        backend.mode.store(2, Ordering::SeqCst);
        let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
        let start = approved(&coordinator).await?;
        assert_eq!(
            coordinator.reconcile(start.id).await,
            Err(Error::InvalidState)
        );
        coordinator.execute(start.id, 1)?;
        let unknown = settled(&coordinator, start.id).await?;
        assert!(matches!(unknown.state, State::OutcomeUnknown { .. }));
        assert_eq!(
            coordinator.reconcile(start.id).await,
            Err(Error::ReconciliationRequired)
        );
        assert_eq!(
            coordinator.prepare("blocked", intent()).await,
            Err(Error::ReconciliationRequired)
        );
        assert_eq!(coordinator.status(start.id)?, unknown);

        backend.mode.store(mode, Ordering::SeqCst);
        let verified = coordinator.reconcile(start.id).await?;
        assert_eq!(verified.state, State::Reconciled { effect });
        assert_eq!(verified.event, unknown.event + 1);
        assert_eq!(verified.plan, start.plan);
        drop(coordinator);

        let replay = Coordinator::open(backend.clone(), Box::new(journal))?;
        assert_eq!(replay.reconcile(start.id).await?, verified);
        assert_eq!(replay.execute(start.id, 1)?, verified);
        assert_eq!(replay.prepare(&start.key, intent()).await?, verified);
        assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
        assert_eq!(backend.verifications.load(Ordering::SeqCst), 2);
        assert_eq!(
            replay.prepare("new", intent()).await?.state,
            State::AwaitingReview
        );
    }
    Ok(())
}

#[tokio::test]
async fn recovery_cancellation_timeout_and_storage_failure_preserve_quarantine() -> Result<()> {
    let journal = MemoryJournal::default();
    let backend = Mock::new();
    backend.mode.store(2, Ordering::SeqCst);
    let mut coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    Arc::get_mut(&mut coordinator)
        .ok_or(Error::Busy)?
        .planning_timeout = Duration::from_millis(100);
    let start = approved(&coordinator).await?;
    coordinator.execute(start.id, 1)?;
    let unknown = settled(&coordinator, start.id).await?;
    backend.mode.store(8, Ordering::SeqCst);
    {
        let pending = coordinator.reconcile(start.id);
        tokio::pin!(pending);
        tokio::select! {
            biased;
            _ = &mut pending => panic!("verification should be pending"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(coordinator.reconcile(start.id).await, Err(Error::Busy));
    }
    assert_eq!(
        coordinator.reconcile(start.id).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(coordinator.status(start.id)?, unknown);
    backend.mode.store(6, Ordering::SeqCst);
    journal.fail_next.store(true, Ordering::SeqCst);
    assert_eq!(coordinator.reconcile(start.id).await, Err(Error::Storage));
    assert_eq!(coordinator.status(start.id), Err(Error::Storage));
    drop(coordinator);
    let replay = Coordinator::open(backend.clone(), Box::new(journal))?;
    assert_eq!(replay.status(start.id)?, unknown);
    assert_eq!(
        replay.prepare("no-retry", intent()).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn progress_accepts_only_monotonic_samples_for_approved_refs() {
    let plan = plan();
    let reporter = Reporter::new(TransactionId(9), 3, &plan);
    assert_eq!(reporter.latest(), None);
    let app = &plan.changes[0].reference;
    let runtime = &plan.changes[1].reference;
    assert!(!reporter.observe("unreviewed", 1));
    assert!(reporter.observe(runtime, 0));
    assert!(reporter.observe(runtime, 0));
    assert!(reporter.observe(runtime, 12));
    assert!(!reporter.observe(runtime, 11));
    assert!(!reporter.observe(app, u64::MAX));
    assert!(reporter.observe(app, 20));
    assert!(!reporter.observe(runtime, 13));
    assert_eq!(
        reporter.latest(),
        Some(Progress {
            id: TransactionId(9),
            revision: 3,
            sequence: 3,
            operation: 2,
            total: 2,
            reference: app.clone(),
            action: Action::Install,
            transferred_bytes: 32,
        })
    );
}

#[tokio::test]
async fn progress_is_visible_during_work_and_never_replayed_as_completion() -> Result<()> {
    let backend = Mock::new();
    backend.mode.store(9, Ordering::SeqCst);
    backend.pause_apply.store(true, Ordering::SeqCst);
    let journal = MemoryJournal::default();
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let review = approved(&coordinator).await?;
    let other = coordinator.prepare("other", intent()).await?;
    assert_eq!(coordinator.progress(review.id)?, None);
    coordinator.execute(review.id, review.revision)?;
    backend.applying.notified().await;
    let live = coordinator
        .progress(review.id)?
        .ok_or(Error::InvalidState)?;
    assert_eq!(live.id, review.id);
    assert_eq!(live.revision, review.revision);
    assert_eq!(live.transferred_bytes, 19);
    assert_eq!(coordinator.progress(other.id)?, None);
    assert_eq!(
        coordinator.progress(TransactionId(999)),
        Err(Error::NotFound)
    );
    assert_eq!(coordinator.status(review.id)?.state, State::Executing);
    backend.release.notify_one();
    assert_eq!(
        settled(&coordinator, review.id).await?.state,
        State::Succeeded
    );
    assert_eq!(coordinator.progress(review.id)?, None);
    drop(coordinator);
    let restarted = Coordinator::open(backend, Box::new(journal))?;
    assert_eq!(restarted.progress(review.id)?, None);
    Ok(())
}

#[test]
fn every_saved_state_rejects_unexpected_fields_without_changing_its_encoding() -> Result<()> {
    for state in [
        State::AwaitingReview,
        State::Approved,
        State::Validating,
        State::Executing,
        State::Succeeded,
        State::Cancelled,
        State::Reconciled {
            effect: Effect::Applied,
        },
        refused("fixture refused"),
        uncertain(),
    ] {
        let mut value = serde_json::to_value(&state).map_err(|_| Error::Storage)?;
        assert_eq!(
            serde_json::from_value::<State>(value.clone()).map_err(|_| Error::Storage)?,
            state
        );
        if state == State::Approved {
            assert_eq!(value, serde_json::json!({"type": "approved"}));
        }
        value["unexpected"] = serde_json::json!(true);
        assert!(serde_json::from_value::<State>(value).is_err(), "{state:?}");
    }
    for invalid in [
        r#"{"type":"approved","effect":"applied"}"#,
        r#"{"type":"executing","type":"succeeded"}"#,
        r#"{"type":"reconciled"}"#,
        r#"{"type":"refused","error":null}"#,
    ] {
        assert!(serde_json::from_str::<State>(invalid).is_err());
    }
    Ok(())
}

#[test]
fn absent_change_fields_are_distinct_from_explicit_unknown_values() -> Result<()> {
    let mut reviewed = plan();
    reviewed.changes[0].download_bytes = None;
    let original = serde_json::to_value(&reviewed).map_err(|_| Error::Storage)?;
    assert_eq!(
        serde_json::from_value::<Plan>(original.clone()).map_err(|_| Error::Storage)?,
        reviewed
    );
    for field in ["download_bytes", "to_commit", "from_commit"] {
        let mut value = original.clone();
        value["changes"][0]
            .as_object_mut()
            .ok_or(Error::Storage)?
            .remove(field);
        assert!(serde_json::from_value::<Plan>(value).is_err(), "{field}");
    }
    Ok(())
}

#[test]
fn replay_rejects_skipped_ids_and_parallel_workers() -> Result<()> {
    fn row(id: u64, event: u64, state: State) -> Record {
        Record {
            id: TransactionId(id),
            repair_of: None,
            key: format!("request-{id}"),
            revision: 1,
            event,
            plan: plan(),
            state,
        }
    }
    let first = row(1, 1, State::AwaitingReview);
    let second = row(2, 1, State::AwaitingReview);
    let running = vec![
        first.clone(),
        second.clone(),
        row(1, 2, State::Approved),
        row(2, 2, State::Approved),
        row(1, 3, State::Validating),
        row(1, 4, State::Executing),
    ];
    let replay = |rows: Vec<Record>| {
        Coordinator::open(
            Mock::new(),
            Box::new(MemoryJournal {
                rows: Arc::new(Mutex::new(rows)),
                ..MemoryJournal::default()
            }),
        )
    };
    let mut changed = row(1, 2, State::AwaitingReview);
    changed.revision = 2;
    changed.plan.basis.push_str("-different");
    assert_eq!(
        replay(vec![first.clone(), changed]).err(),
        Some(Error::Storage)
    );
    assert_eq!(replay(vec![second]).err(), Some(Error::Storage));
    assert_eq!(
        replay(vec![first, row(3, 1, State::AwaitingReview)]).err(),
        Some(Error::Storage)
    );
    for next in [
        row(2, 3, State::Validating),
        row(3, 1, State::AwaitingReview),
    ] {
        for blocked in [false, true] {
            let mut rows = running.clone();
            if blocked {
                rows.push(row(1, 5, uncertain()));
            }
            rows.push(next.clone());
            assert_eq!(replay(rows).err(), Some(Error::Storage));
        }
    }
    // Status and cancellation of a separate approved review can coexist
    // with another transaction's worker. Recovery must still quarantine it.
    let mut rows = running;
    rows.push(row(2, 3, State::Cancelled));
    let restored = replay(rows)?;
    assert_eq!(restored.status(TransactionId(2))?.state, State::Cancelled);
    assert!(matches!(
        restored.status(TransactionId(1))?.state,
        State::OutcomeUnknown { .. }
    ));
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn swapped_journal_blocks_approval_without_writing_either_file() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    if nix::unistd::geteuid().is_root() {
        return Ok(());
    }
    let directory = tempfile::tempdir().map_err(|_| Error::Storage)?;
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
        .map_err(|_| Error::Storage)?;
    let path = directory.path().join("transactions.jsonl");
    let saved = directory.path().join("saved");
    let backend = Mock::new();
    let journal = journal::FileJournal::open(directory.path())?;
    let service = Coordinator::open(backend.clone(), Box::new(journal))?;
    let review = service.prepare("approval", intent()).await?;
    let original = fs::read(&path).map_err(|_| Error::Storage)?;
    fs::rename(&path, &saved).map_err(|_| Error::Storage)?;
    fs::write(&path, b"").map_err(|_| Error::Storage)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|_| Error::Storage)?;
    assert_eq!(service.approve(&review.review()?), Err(Error::Storage));
    assert_eq!(service.status(review.id), Err(Error::Storage));
    assert_eq!(
        service.execute(review.id, review.revision),
        Err(Error::Storage)
    );
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(&saved).map_err(|_| Error::Storage)?, original);
    assert!(fs::read(&path).map_err(|_| Error::Storage)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn inspection_is_read_only_and_reconciliation_requires_fresh_complete_evidence() -> Result<()>
{
    let journal = MemoryJournal::default();
    let backend = Mock::new();
    backend.mode.store(2, Ordering::SeqCst);
    let coordinator = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let start = approved(&coordinator).await?;
    assert_eq!(
        coordinator.inspect(start.id).await,
        Err(Error::InvalidState)
    );
    coordinator.execute(start.id, 1)?;
    let unknown = settled(&coordinator, start.id).await?;
    let rows = || {
        journal
            .rows
            .lock()
            .map(|v| v.len())
            .map_err(|_| Error::Storage)
    };
    let count = rows()?;
    backend.mode.store(10, Ordering::SeqCst);
    let (record, observed) = coordinator.inspect(start.id).await?;
    assert_eq!(record, unknown);
    assert!(record.plan.covers(&observed));
    assert_eq!(observed[0].effect, Effect::Unchanged);
    assert_eq!(observed[1].effect, Effect::Applied);
    assert_eq!(
        coordinator.reconcile(start.id).await,
        Err(Error::ReconciliationRequired)
    );
    for invalid in 11..=15 {
        backend.mode.store(invalid, Ordering::SeqCst);
        assert_eq!(
            coordinator.inspect(start.id).await,
            Err(Error::ReconciliationRequired)
        );
        assert_eq!(
            coordinator.reconcile(start.id).await,
            Err(Error::ReconciliationRequired)
        );
    }
    backend.mode.store(6, Ordering::SeqCst);
    assert!(
        coordinator
            .inspect(start.id)
            .await?
            .1
            .iter()
            .all(|item| item.effect == Effect::Applied)
    );
    backend.mode.store(10, Ordering::SeqCst);
    assert_eq!(
        coordinator.reconcile(start.id).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(coordinator.status(start.id)?, unknown);
    assert_eq!(
        coordinator.prepare("blocked", intent()).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(rows()?, count);
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[path = "repair_tests.rs"]
mod repairs;

#[path = "review_tests.rs"]
mod review_tests;
