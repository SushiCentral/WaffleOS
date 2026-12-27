// SPDX-License-Identifier: Apache-2.0
use super::*;

#[tokio::test]
async fn exact_approval_rejects_substitutions_even_on_retry() -> Result<()> {
    let backend = Mock::new();
    let coordinator = Coordinator::open(backend.clone(), Box::new(MemoryJournal::default()))?;
    let first = coordinator.prepare("same-plan", intent()).await?;
    let second = coordinator.prepare("second", intent()).await?;
    let exact = second.review()?;
    for retry in [false, true] {
        if retry {
            assert_eq!(coordinator.approve(&exact)?.review()?, exact);
        }
        let previous = coordinator.status(second.id)?;
        for part in 0..12 {
            let mut attempt = exact.clone();
            match part {
                0 => attempt.plan.changes[0].permissions_after.clear(),
                1 => attempt.plan.changes[1].remote = "other".into(),
                2 => attempt.plan.changes[0].download_bytes = None,
                3 => attempt.plan.changes[1].to_commit = Some("c".repeat(64)),
                4 => attempt.plan.changes.truncate(1),
                5 => attempt.plan.basis = "other".into(),
                6 => attempt.plan.changes.reverse(),
                7 => attempt.key = first.key.clone(),
                8 => attempt.repair_of = Some(first.id),
                9 => attempt.revision += 1,
                10 => attempt.id = first.id,
                _ => attempt.plan.intent.scope = InstallationScope::System,
            }
            assert_eq!(coordinator.approve(&attempt), Err(Error::Conflict));
            assert_eq!(coordinator.status(first.id)?, first);
            assert_eq!(coordinator.status(second.id)?, previous);
        }
    }
    assert_eq!(backend.applies.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn incomplete_or_noncanonical_reviews_are_not_displayable() -> Result<()> {
    let coordinator = Coordinator::open(Mock::new(), Box::new(MemoryJournal::default()))?;
    let record = coordinator.prepare("display", intent()).await?;
    let original = serde_json::to_value(record.review()?).map_err(|_| Error::Storage)?;
    for key in ["id", "key", "revision", "repair_of", "plan"] {
        let mut data = original.clone();
        data.as_object_mut().ok_or(Error::Storage)?.remove(key);
        assert!(serde_json::from_value::<Review>(data).is_err());
    }
    let mut extra = original;
    extra["approved"] = serde_json::Value::Bool(true);
    assert!(serde_json::from_value::<Review>(extra).is_err());
    let mut invalid = record.clone();
    invalid.plan.changes.reverse();
    assert_eq!(invalid.review(), Err(Error::InvalidPlan));
    invalid = record.clone();
    invalid.repair_of = Some(record.id);
    assert_eq!(invalid.review(), Err(Error::InvalidPlan));
    let stopped = coordinator.cancel(record.id, record.revision)?;
    assert_eq!(stopped.review(), Err(Error::InvalidState));
    assert_eq!(
        coordinator.approve(&record.review()?),
        Err(Error::InvalidState)
    );
    Ok(())
}

#[tokio::test]
async fn download_summary_distinguishes_zero_unknown_and_overflow() -> Result<()> {
    let coordinator = Coordinator::open(Mock::new(), Box::new(MemoryJournal::default()))?;
    let mut record = coordinator.prepare("sizes", intent()).await?;
    let review = record.review()?;
    let sizes = review.downloads()?;
    assert_eq!(sizes.known_bytes, 10);
    assert_eq!(
        sizes.unknown_refs,
        [record.plan.changes[1].reference.as_str()]
    );
    record.plan.changes[1].download_bytes = Some(0);
    assert!(record.review()?.downloads()?.unknown_refs.is_empty());
    record.plan.changes[1].download_bytes = Some(u64::MAX);
    assert_eq!(record.review(), Err(Error::InvalidPlan));
    let mut forged = review;
    forged.plan = record.plan;
    assert_eq!(forged.downloads(), Err(Error::InvalidPlan));
    Ok(())
}

#[tokio::test]
async fn permission_changes_include_new_removed_and_unchanged_refs() -> Result<()> {
    let backend = Mock::new();
    {
        let mut current = backend.current.lock().map_err(|_| Error::Storage)?;
        current.intent.action = Action::Update;
        let app = &mut current.changes[0];
        app.action = Action::Update;
        app.from_commit = Some("e".repeat(64));
        app.permissions_before = vec!["ipc".into(), "old".into()];
        app.permissions_after = vec!["network".into(), "ipc".into()];
    }
    let coordinator = Coordinator::open(backend, Box::new(MemoryJournal::default()))?;
    let mut request = intent();
    request.action = Action::Update;
    let review = coordinator
        .prepare("permissions", request)
        .await?
        .review()?;
    let changes = review.permission_changes().collect::<Vec<_>>();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].added, ["network"]);
    assert_eq!(changes[0].removed, ["old"]);
    assert!(changes[1].added.is_empty() && changes[1].removed.is_empty());
    Ok(())
}
