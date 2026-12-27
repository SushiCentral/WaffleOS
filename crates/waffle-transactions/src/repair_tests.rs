// SPDX-License-Identifier: Apache-2.0
use super::*;

fn remaining() -> Plan {
    let mut fresh = plan();
    fresh.basis = "partial-install".into();
    fresh.changes.truncate(1);
    fresh.changes[0].download_bytes = Some(4);
    fresh
}

async fn blocked() -> Result<(Arc<Mock>, MemoryJournal, Arc<Coordinator>, Record)> {
    let backend = Mock::new();
    let journal = MemoryJournal::default();
    let service = Coordinator::open(backend.clone(), Box::new(journal.clone()))?;
    let original = approved(&service).await?;
    backend.mode.store(2, Ordering::SeqCst);
    service.execute(original.id, original.revision)?;
    let original = settled(&service, original.id).await?;
    assert!(matches!(original.state, State::OutcomeUnknown { .. }));
    *backend.current.lock().map_err(|_| Error::Storage)? = remaining();
    backend.mode.store(10, Ordering::SeqCst);
    Ok((backend, journal, service, original))
}

#[tokio::test]
async fn stalled_inventory_or_repair_resolution_cannot_unblock_the_original() -> Result<()> {
    for stall_inventory in [true, false] {
        let (backend, journal, service, original) = blocked().await?;
        drop(service);
        let mut reopened = Coordinator::open(backend.clone(), Box::new(journal))?;
        Arc::get_mut(&mut reopened)
            .ok_or(Error::InvalidState)?
            .planning_timeout = Duration::from_millis(30);
        let repair = reopened.prepare_repair("repair", original.id).await?;
        reopened.approve(&repair.review()?)?;
        let previous_calls = backend.plans.load(Ordering::SeqCst);
        if stall_inventory {
            backend.mode.store(8, Ordering::SeqCst);
        } else {
            backend.pause_plan.store(true, Ordering::SeqCst);
        }
        reopened.execute(repair.id, repair.revision)?;
        assert!(matches!(
            settled(&reopened, repair.id).await?.state,
            State::Refused { .. }
        ));
        assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
        assert_eq!(
            backend.plans.load(Ordering::SeqCst),
            previous_calls + usize::from(!stall_inventory)
        );
        assert_eq!(reopened.status(original.id)?, original);
        assert_eq!(
            reopened.prepare("ordinary", intent()).await,
            Err(Error::ReconciliationRequired)
        );
    }
    Ok(())
}

#[tokio::test]
async fn repairing_needs_separate_consent_and_reconciliation() -> Result<()> {
    let (backend, journal, service, original) = blocked().await?;
    let repair = service.prepare_repair("repair", original.id).await?;
    assert_eq!(repair.repair_of, Some(original.id));
    assert_eq!(repair.plan, remaining());
    assert_eq!(repair.state, State::AwaitingReview);
    assert_eq!(service.prepare_repair("repair", original.id).await?, repair);
    assert_eq!(
        service.prepare("repair", intent()).await,
        Err(Error::Conflict)
    );
    assert_eq!(
        service.prepare_repair("request-1", original.id).await,
        Err(Error::Conflict)
    );
    assert_eq!(
        service.prepare_repair("repair", repair.id).await,
        Err(Error::Conflict)
    );
    assert_eq!(
        service.prepare_repair("extra", original.id).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(
        service.execute(repair.id, repair.revision),
        Err(Error::InvalidState)
    );
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    service.approve(&repair.review()?)?;
    service.execute(repair.id, repair.revision)?;
    let done = settled(&service, repair.id).await?;
    assert_eq!(done.state, State::Succeeded);
    assert_eq!(service.execute(repair.id, repair.revision)?, done);
    assert_eq!(service.status(original.id)?, original);
    assert_eq!(
        service.prepare("unrelated", intent()).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(
        service.prepare_repair("again", original.id).await,
        Err(Error::ReconciliationRequired)
    );
    assert_eq!(
        service.reconcile(original.id).await,
        Err(Error::ReconciliationRequired)
    );
    backend.mode.store(6, Ordering::SeqCst);
    let resolved = service.reconcile(original.id).await?;
    assert_eq!(
        resolved.state,
        State::Reconciled {
            effect: Effect::Applied
        }
    );
    drop(service);
    let service = Coordinator::open(backend.clone(), Box::new(journal))?;
    assert_eq!(service.status(original.id)?, resolved);
    assert_eq!(service.prepare_repair("repair", original.id).await?, done);
    assert_eq!(
        service.prepare_repair("again", original.id).await,
        Err(Error::InvalidState)
    );
    assert_eq!(backend.applies.load(Ordering::SeqCst), 2);
    service.prepare("unrelated", intent()).await?;
    Ok(())
}

#[tokio::test]
async fn refuse_ambiguous_inventory_or_changed_app_and_dependencies() -> Result<()> {
    let (backend, _, service, original) = blocked().await?;
    assert_eq!(
        service.prepare_repair("../repair", original.id).await,
        Err(Error::InvalidInput)
    );
    assert_eq!(
        service.prepare_repair("repair", TransactionId(9)).await,
        Err(Error::NotFound)
    );
    for mode in [0, 6, 7, 11, 12, 13, 14, 15] {
        backend.mode.store(mode, Ordering::SeqCst);
        assert_eq!(
            service.prepare_repair("repair", original.id).await,
            Err(Error::ReconciliationRequired)
        );
    }
    assert_eq!(backend.plans.load(Ordering::SeqCst), 2);
    backend.mode.store(10, Ordering::SeqCst);
    for case in 0..5 {
        let mut next = remaining();
        match case {
            0 => next.basis = original.plan.basis.clone(),
            1 => next.changes.push(plan().changes[1].clone()),
            2 => next.changes[0].to_commit = Some("c".repeat(64)),
            3 => next.changes[0].permissions_after.push("shared=ipc".into()),
            _ => next.changes[0].remote = "other".into(),
        }
        *backend.current.lock().map_err(|_| Error::Storage)? = next;
        assert!(matches!(
            service.prepare_repair("repair", original.id).await,
            Err(Error::ReconciliationRequired | Error::InvalidPlan)
        ));
    }
    assert_eq!(service.status(TransactionId(2)), Err(Error::NotFound));
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn restart_revokes_approval_and_cancellation_allows_a_new_review() -> Result<()> {
    let (backend, journal, service, original) = blocked().await?;
    let repair = service.prepare_repair("repair", original.id).await?;
    service.approve(&repair.review()?)?;
    drop(service);
    let service = Coordinator::open(backend.clone(), Box::new(journal))?;
    let pending = service.status(repair.id)?;
    assert_eq!(pending.state, State::AwaitingReview);
    assert_eq!(pending.revision, repair.revision + 1);
    assert_eq!(
        service.execute(repair.id, repair.revision),
        Err(Error::Conflict)
    );
    backend.mode.store(6, Ordering::SeqCst);
    assert_eq!(
        service.reconcile(original.id).await,
        Err(Error::ReconciliationRequired)
    );
    service.cancel(pending.id, pending.revision)?;
    backend.mode.store(10, Ordering::SeqCst);
    let replacement = service.prepare_repair("next", original.id).await?;
    assert_ne!(pending.id, replacement.id);
    assert_eq!(replacement.state, State::AwaitingReview);
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn drift_during_validation_or_execution_never_substitutes_a_repair() -> Result<()> {
    let (backend, _, service, original) = blocked().await?;
    for (key, mode) in [("missing", 7), ("new-basis", 10), ("late", 17)] {
        *backend.current.lock().map_err(|_| Error::Storage)? = remaining();
        backend.mode.store(10, Ordering::SeqCst);
        let repair = service.prepare_repair(key, original.id).await?;
        service.approve(&repair.review()?)?;
        backend.mode.store(mode, Ordering::SeqCst);
        if mode == 10 {
            backend.current.lock().map_err(|_| Error::Storage)?.basis = "cache-changed".into();
        }
        service.execute(repair.id, repair.revision)?;
        let record = settled(&service, repair.id).await?;
        assert!(matches!(record.state, State::Refused { .. }));
        assert_eq!(record.plan, repair.plan);
        assert_eq!(record.revision, repair.revision);
    }
    assert_eq!(backend.applies.load(Ordering::SeqCst), 2);
    assert_eq!(service.status(original.id)?, original);
    Ok(())
}

#[tokio::test]
async fn uncertain_child_is_reconciled_first_and_cannot_have_a_child() -> Result<()> {
    let (backend, journal, service, original) = blocked().await?;
    let repair = service.prepare_repair("repair", original.id).await?;
    service.approve(&repair.review()?)?;
    backend.mode.store(16, Ordering::SeqCst);
    service.execute(repair.id, repair.revision)?;
    assert!(matches!(
        settled(&service, repair.id).await?.state,
        State::OutcomeUnknown { .. }
    ));
    drop(service);
    let service = Coordinator::open(backend.clone(), Box::new(journal))?;
    assert_eq!(
        service.prepare_repair("nested", repair.id).await,
        Err(Error::InvalidState)
    );
    assert_eq!(
        service.prepare_repair("repeat", original.id).await,
        Err(Error::ReconciliationRequired)
    );
    backend.mode.store(6, Ordering::SeqCst);
    assert_eq!(
        service.reconcile(original.id).await,
        Err(Error::ReconciliationRequired)
    );
    backend.mode.store(7, Ordering::SeqCst);
    assert_eq!(
        service.reconcile(repair.id).await?.state,
        State::Reconciled {
            effect: Effect::Unchanged
        }
    );
    backend.mode.store(10, Ordering::SeqCst);
    service.prepare_repair("repeat", original.id).await?;
    assert_eq!(backend.applies.load(Ordering::SeqCst), 2);
    Ok(())
}

#[tokio::test]
async fn replay_rejects_forged_parent_and_changed_permissions() -> Result<()> {
    let (backend, journal, service, original) = blocked().await?;
    let repair = service.prepare_repair("repair", original.id).await?;
    service.approve(&repair.review()?)?;
    drop(service);
    let rows = journal.rows.lock().map_err(|_| Error::Storage)?.clone();
    for case in 0..5 {
        let mut bad = rows.clone();
        let last = bad.last_mut().ok_or(Error::Storage)?;
        match case {
            0 => last.repair_of = None,
            1 => last.repair_of = Some(repair.id),
            2 => last.repair_of = Some(TransactionId(77)),
            3 => last.plan.changes[0].permissions_after.clear(),
            _ => {
                for row in bad.iter_mut().filter(|record| record.id == repair.id) {
                    row.plan.changes[0].to_commit = Some("c".repeat(64));
                }
            }
        }
        *journal.rows.lock().map_err(|_| Error::Storage)? = bad;
        assert!(matches!(
            Coordinator::open(backend.clone(), Box::new(journal.clone())),
            Err(Error::Storage)
        ));
    }
    let mut json = serde_json::to_value(&original).map_err(|_| Error::Storage)?;
    assert!(json.get("repair_of").is_none());
    json["repair_of"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<Record>(json).is_err());
    Ok(())
}

#[tokio::test]
async fn repair_shares_the_gate_and_cancellation_prevents_execution() -> Result<()> {
    let (backend, _, service, original) = blocked().await?;
    backend.pause_plan.store(true, Ordering::SeqCst);
    let request = {
        let service = service.clone();
        tokio::spawn(async move { service.prepare_repair("repair", original.id).await })
    };
    backend.planning.notified().await;
    assert_eq!(
        service.prepare_repair("other", original.id).await,
        Err(Error::Busy)
    );
    assert_eq!(service.reconcile(original.id).await, Err(Error::Busy));
    backend.release.notify_one();
    let review = request.await.map_err(|_| Error::Busy)??;
    service.approve(&review.review()?)?;
    service.execute(review.id, review.revision)?;
    backend.planning.notified().await;
    service.cancel(review.id, review.revision)?;
    backend.release.notify_one();
    let _permit = service.gate.acquire().await.map_err(|_| Error::Busy)?;
    assert_eq!(service.status(review.id)?.state, State::Cancelled);
    assert_eq!(backend.applies.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn lost_repair_acknowledgement_requires_two_verified_decisions() -> Result<()> {
    let (backend, journal, service, original) = blocked().await?;
    let review = service.prepare_repair("repair", original.id).await?;
    service.approve(&review.review()?)?;
    backend.pause_apply.store(true, Ordering::SeqCst);
    // Consume the initial install notification before waiting for the repair.
    backend.applying.notified().await;
    service.execute(review.id, review.revision)?;
    backend.applying.notified().await;
    journal.fail_next.store(true, Ordering::SeqCst);
    backend.release.notify_one();
    drop(service.gate.acquire().await.map_err(|_| Error::Busy)?);
    assert_eq!(service.status(review.id), Err(Error::Storage));
    drop(service);
    let service = Coordinator::open(backend.clone(), Box::new(journal))?;
    let child = service.status(review.id)?;
    assert!(matches!(child.state, State::OutcomeUnknown { .. }));
    assert_eq!(child.repair_of, Some(original.id));
    backend.mode.store(6, Ordering::SeqCst);
    assert_eq!(
        service.reconcile(original.id).await,
        Err(Error::ReconciliationRequired)
    );
    let applied = State::Reconciled {
        effect: Effect::Applied,
    };
    assert_eq!(service.reconcile(child.id).await?.state, applied);
    assert_eq!(service.status(original.id)?, original);
    assert_eq!(service.reconcile(original.id).await?.state, applied);
    assert_eq!(backend.applies.load(Ordering::SeqCst), 2);
    Ok(())
}
