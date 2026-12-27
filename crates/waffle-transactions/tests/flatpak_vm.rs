// SPDX-License-Identifier: Apache-2.0
//! Opt-in checks for the signed Flatpak fixture. No native worker is linked into Waffle.
#![cfg(target_os = "linux")]

#[path = "flatpak_vm/adapter.rs"]
mod adapter;
#[path = "flatpak_vm/boundaries.rs"]
mod boundaries;
#[path = "flatpak_vm/protocol.rs"]
mod protocol;
#[path = "flatpak_vm/transport.rs"]
mod transport;
use protocol::{Command, Failure};
use transport::{Client, TestServer};

use adapter::{UserFlatpak, change_settings, fixture};
use nix::unistd::geteuid;
use std::{path::Path, sync::Arc, time::Duration};
use waffle_system_api::packages::{InstallationScope, PackageSource};
use waffle_transactions::{
    Action, ApplyOutcome, Backend, Coordinator, Effect, Error, Intent, Observation, Record, State,
    TransactionId,
    journal::{FileJournal, Journal},
};

const APP: &str = "app/org.example.WaffleTest/x86_64/stable";
const RUNTIME: &str = "runtime/org.example.Platform/x86_64/1";

fn intent(action: Action) -> Intent {
    Intent {
        source: PackageSource::Flatpak,
        scope: InstallationScope::User,
        id: APP[4..].into(),
        remote: "waffle-fixture".into(),
        action,
    }
}

// Exercise the real disk journal up to but not including the final
// acknowledgement of a successful removal. Simulate an I/O failure.
struct LostCompletion(FileJournal);

impl Journal for LostCompletion {
    fn load(&mut self) -> waffle_transactions::Result<Vec<Record>> {
        self.0.load()
    }

    fn append(&mut self, record: &Record) -> waffle_transactions::Result<()> {
        if record.state == State::Succeeded && record.plan.intent.action == Action::Remove {
            return Err(Error::Storage);
        }
        self.0.append(record)
    }
}

fn journal() -> waffle_transactions::Result<FileJournal> {
    FileJournal::open(Path::new("/home/waffle/flatpak-http-test/journal"))
}

fn listen(journal: impl Journal + 'static) -> Result<TestServer, Failure> {
    let coordinator = Coordinator::open(Arc::new(UserFlatpak), Box::new(journal))?;
    TestServer::start(Path::new("/home/waffle/flatpak-http-test/run"), coordinator)
        .map_err(|_| Failure::Transport)
}

async fn settle(coordinator: &Client, id: TransactionId) -> Result<Record, Failure> {
    tokio::time::timeout(Duration::from_secs(95), async {
        let mut last = None;
        loop {
            let (record, progress) = coordinator.snapshot(id).await?;
            if let Some(progress) = progress {
                let sample = (
                    progress.sequence,
                    progress.operation,
                    progress.transferred_bytes,
                );
                if let Some((seq, operation, bytes)) = last {
                    assert!(sample.0 >= seq && sample.1 >= operation && sample.2 >= bytes);
                }
                last = Some(sample);
            }
            if !matches!(
                record.state,
                State::Approved | State::Validating | State::Executing
            ) {
                if let Some((sequence, operation, bytes)) = last {
                    println!(
                        "live progress: event {sequence}, operation {operation}, bytes {bytes}"
                    );
                }
                return Ok(record);
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .map_err(|_| Failure::Busy)?
}

async fn execute(coordinator: &Client, review: &Record) -> Result<Record, Failure> {
    coordinator.approve(review).await?;
    let start = coordinator.execute(review.id, review.revision).await?;
    assert_eq!(start.state, State::Validating);
    settle(coordinator, review.id).await
}

#[tokio::test]
#[ignore = "requires a disposable offline Flatpak guest and a fresh private test account"]
async fn signed_flatpak_lifecycle() -> Result<(), Failure> {
    // A single-threaded libtest may leave its test name on the same line as
    // the first print. Start a separate line for the structured evidence.
    println!("\nsigned_flatpak_lifecycle: BEGIN");
    assert_eq!(geteuid().as_raw(), 10001);
    let args = std::fs::read_to_string("/proc/cmdline").map_err(|_| Failure::Unsupported)?;
    let marked = |marker: &str| args.split_whitespace().any(|a| a == marker);
    assert!(
        (marked("waffle.validation=1") && marked("waffle.flatpak-test=1"))
            || (Path::new("/.dockerenv").is_file()
                && std::env::var("WAFFLE_FLATPAK_TRANSACTION_TESTS").as_deref() == Ok("1"))
    );
    let read = async |what| fixture(what).await.map_err(|_| Failure::Planning);
    assert!(read("inventory").await?.is_empty());
    let server = listen(LostCompletion(journal()?))?;
    let service = &server.client;
    let mut wrong = intent(Action::Install);
    wrong.scope = InstallationScope::System;
    assert_eq!(
        service.prepare("system", wrong).await,
        Err(Failure::Unsupported)
    );

    let install = service.prepare("install", intent(Action::Install)).await?;
    assert_eq!(install.plan.changes.len(), 2);
    let application = &install.plan.changes[0];
    let runtime = &install.plan.changes[1];
    assert_eq!(application.reference, APP);
    assert_eq!(runtime.reference, RUNTIME);
    assert!(
        install
            .plan
            .changes
            .iter()
            .all(|c| c.download_bytes.is_some_and(|b| b > 0))
    );
    assert_eq!(
        application.permissions_after,
        ["Context.shared=ipc", "Context.sockets=wayland"]
    );
    assert_eq!(
        service.execute(install.id, 1).await,
        Err(Failure::InvalidState)
    );
    assert!(read("inventory").await?.is_empty());
    // The worker must independently compare every operation at ready.
    let mut altered = install.plan.clone();
    altered.changes.pop();
    assert!(
        matches!(UserFlatpak.apply(&altered).await, ApplyOutcome::Changed(ref p) if *p == install.plan)
    );
    let observed = UserFlatpak
        .verify(&install.plan)
        .await
        .ok_or(Failure::Planning)?;
    assert!(install.plan.covers(&observed));
    assert!(observed.iter().all(|item| item.effect == Effect::Unchanged));
    assert_eq!(
        service.inspect(install.id).await,
        Err(Failure::InvalidState)
    );
    assert!(read("inventory").await?.is_empty());
    let mut incomplete = install.clone();
    incomplete.plan.changes.pop();
    assert_eq!(service.approve(&incomplete).await, Err(Failure::Conflict));
    assert_eq!(service.status(install.id).await?, install);
    service.approve(&install).await?;
    println!("phase: full-review-required");
    service
        .disconnect(Command::Execute {
            id: install.id,
            revision: 1,
        })
        .await
        .map_err(|_| Failure::Transport)?;
    let result = settle(service, install.id).await?;
    assert_eq!(
        service.prepare("install", intent(Action::Install)).await?,
        result
    );
    println!("phase: client-reconnected");
    assert_eq!(result.state, State::Succeeded);
    assert_eq!(service.execute(install.id, 1).await?, result);
    let before = read("inventory").await?;
    assert_eq!(before.len(), 2);
    assert_eq!(Some(&before[APP].0), application.to_commit.as_ref());
    assert_eq!(Some(&before[RUNTIME].0), runtime.to_commit.as_ref());
    println!("phase: signed-install");

    assert_eq!(read("two").await?, before);
    let update = service.prepare("update", intent(Action::Update)).await?;
    assert_eq!(read("three").await?, before);
    let changed = execute(service, &update).await?;
    assert_eq!(changed.state, State::AwaitingReview);
    assert_eq!(changed.revision, 2);
    assert_eq!(changed.plan.changes.len(), 1);
    let replacement = &changed.plan.changes[0];
    assert_ne!(replacement.to_commit, update.plan.changes[0].to_commit);
    assert_eq!(
        replacement.permissions_before,
        application.permissions_after
    );
    let reviewed = changed.review()?;
    let changes: Vec<_> = reviewed.permission_changes().collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].change.reference, APP);
    assert_eq!(
        changes[0].added,
        [
            "Context.filesystems=xdg-download:ro",
            "Context.shared=network",
            "Session Bus Policy.org.freedesktop.Notifications=talk",
        ]
    );
    assert_eq!(changes[0].removed, ["Context.shared=ipc"]);
    let sizes = reviewed.downloads()?;
    assert!(sizes.known_bytes > 0 && sizes.unknown_refs.is_empty());
    let mut hidden = changed.clone();
    hidden.plan.changes[0]
        .permissions_after
        .retain(|p| !p.starts_with("Session Bus"));
    assert_eq!(service.approve(&hidden).await, Err(Failure::Conflict));
    println!("phase: permission-changes-reviewed");
    assert_eq!(service.approve(&update).await, Err(Failure::Conflict));
    assert!(
        matches!(UserFlatpak.apply(&update.plan).await, ApplyOutcome::Changed(ref p) if *p == changed.plan)
    );
    assert_eq!(read("inventory").await?, before);
    // A real HTTP 404 on a payload happens after resolution and approval.
    // Never retry automatically or infer rollback from a failed transfer.
    assert_eq!(read("block").await?, before);
    let failed = execute(service, &changed).await?;
    assert!(matches!(failed.state, State::OutcomeUnknown { .. }));
    assert_eq!(
        service
            .prepare("fresh-update", intent(Action::Update))
            .await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(read("unblock").await?, before);
    // The installed commit did not change, but an external permission
    // override invalidates the declaration we showed during review.
    change_settings("add-override")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(
        service.inspect(changed.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(
        service.reconcile(changed.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(service.status(changed.id).await?, failed);
    assert!(matches!(
        UserFlatpak.apply(&changed.plan).await,
        ApplyOutcome::Refused(_)
    ));
    change_settings("save-override")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(read("inventory").await?, before);
    println!("phase: permission-override-refused");
    change_settings("add-global-override")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(
        service.inspect(changed.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(
        service.reconcile(changed.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(service.status(changed.id).await?, failed);
    assert!(matches!(
        UserFlatpak.apply(&changed.plan).await,
        ApplyOutcome::Refused(_)
    ));
    change_settings("save-global-override")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(read("inventory").await?, before);
    println!("phase: global-override-refused");
    let (blocked, observations) = service.inspect(changed.id).await?;
    assert_eq!(blocked, failed);
    assert_eq!(
        observations,
        [Observation {
            reference: APP.into(),
            effect: Effect::Unchanged
        }]
    );
    let verified = service.reconcile(changed.id).await?;
    assert_eq!(
        verified.state,
        State::Reconciled {
            effect: Effect::Unchanged
        }
    );
    assert_eq!(
        service.execute(changed.id, changed.revision).await?,
        verified
    );
    println!("phase: failed-download");

    let fresh = service
        .prepare("fresh-update", intent(Action::Update))
        .await?;
    assert_eq!(fresh.state, State::AwaitingReview);
    assert_eq!(fresh.plan, changed.plan);
    assert_eq!(execute(service, &fresh).await?.state, State::Succeeded);
    let after = read("inventory").await?;
    assert_eq!(Some(&after[APP].0), replacement.to_commit.as_ref());
    assert_eq!(after[APP].1, replacement.permissions_after);
    assert_eq!(after[RUNTIME], before[RUNTIME]);
    assert_eq!(UserFlatpak.verify(&install.plan).await, None);
    println!("phase: reapproved-update");

    // The loopback server pauses a real payload mid-transfer. An external
    // Flatpak command changes the app's overrides while the worker owns its
    // lock. The cached content must never be deployed on the stale review.
    assert_eq!(read("during-transfer").await?, after);
    let race = service
        .prepare("transfer-drift", intent(Action::Update))
        .await?;
    assert_ne!(race.plan.changes[0].to_commit, replacement.to_commit);
    change_settings("intervene")
        .await
        .map_err(|_| Failure::Planning)?;
    let interrupted = execute(service, &race).await?;
    assert!(matches!(interrupted.state, State::OutcomeUnknown { .. }));
    assert_eq!(
        service.reconcile(race.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(
        service
            .prepare("blocked-remove", intent(Action::Remove))
            .await,
        Err(Failure::ReconciliationRequired)
    );
    change_settings("save-intervention")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(read("inventory").await?, after);
    let reconciled = service.reconcile(race.id).await?;
    assert_eq!(
        reconciled.state,
        State::Reconciled {
            effect: Effect::Unchanged
        }
    );
    assert_eq!(service.execute(race.id, race.revision).await?, reconciled);
    println!("phase: update-stopped-before-deployment");

    let removal = service.prepare("remove", intent(Action::Remove)).await?;
    assert_eq!(removal.plan.changes.len(), 1);
    assert_eq!(removal.plan.changes[0].from_commit, replacement.to_commit);
    assert_eq!(execute(service, &removal).await, Err(Failure::Storage));
    server.close().await.map_err(|_| Failure::Transport)?;
    let server = listen(journal()?)?;
    let reopened = &server.client;
    assert!(matches!(
        reopened.status(removal.id).await?.state,
        State::OutcomeUnknown { .. }
    ));
    assert_eq!(
        reopened.prepare("retry", intent(Action::Install)).await,
        Err(Failure::ReconciliationRequired)
    );
    let remaining = read("inventory").await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[RUNTIME], before[RUNTIME]);
    let verified = reopened.reconcile(removal.id).await?;
    assert_eq!(
        verified.state,
        State::Reconciled {
            effect: Effect::Applied
        }
    );
    assert_eq!(reopened.execute(removal.id, 1).await?, verified);
    server.close().await.map_err(|_| Failure::Transport)?;
    let server = listen(journal()?)?;
    let replay = &server.client;
    assert_eq!(replay.status(removal.id).await?, verified);
    let retry = replay.prepare("retry", intent(Action::Install)).await?;
    assert_eq!(retry.plan.changes.len(), 1);
    assert_eq!(
        replay.cancel(retry.id, retry.revision).await?.state,
        State::Cancelled
    );
    assert_eq!(read("inventory").await?, remaining);
    server.close().await.map_err(|_| Failure::Transport)?;
    println!("phase: verified-removal");
    println!("phase: reconciled-journal");
    partial_install().await?;
    println!("signed_flatpak_lifecycle: PASS");
    Ok(())
}

/// A transfer failure must leave both deployments untouched. Interrupt a
/// later deployment after the runtime to exercise actual partial recovery.
async fn partial_install() -> Result<(), Failure> {
    let read = async |what| fixture(what).await.map_err(|_| Failure::Planning);
    let before = read("four").await?;
    assert_eq!(before.len(), 1);
    let server = listen(journal()?)?;
    let client = &server.client;
    let review = client.prepare("partial", intent(Action::Install)).await?;
    assert_eq!(review.plan.changes.len(), 1);
    client.approve(&review).await?;
    assert!(read("external-runtime-removal").await?.is_empty());
    client.execute(review.id, review.revision).await?;
    let changed = settle(client, review.id).await?;
    assert_eq!(changed.state, State::AwaitingReview);
    assert_eq!(changed.revision, review.revision + 1);
    assert_ne!(changed.plan.basis, review.plan.basis);
    assert_eq!(changed.plan.changes.len(), 2);
    assert_eq!(changed.plan.changes[0].reference, APP);
    assert_eq!(
        changed.plan.changes[0].to_commit,
        review.plan.changes[0].to_commit
    );
    assert_eq!(changed.plan.changes[1].reference, RUNTIME);
    assert_eq!(
        changed.plan.changes[1].to_commit.as_ref(),
        Some(&before[RUNTIME].0)
    );
    assert_eq!(
        client.execute(review.id, review.revision).await,
        Err(Failure::Conflict)
    );
    assert_eq!(
        client.execute(changed.id, changed.revision).await,
        Err(Failure::InvalidState)
    );
    assert!(matches!(UserFlatpak.apply(&review.plan).await,
                     ApplyOutcome::Changed(ref p) if *p == changed.plan));
    assert!(read("inventory").await?.is_empty());
    println!("phase: external-runtime-change");

    assert!(read("block").await?.is_empty());
    let failed = execute(client, &changed).await?;
    assert!(matches!(failed.state, State::OutcomeUnknown { .. }));
    assert!(read("unblock").await?.is_empty());
    assert_eq!(
        client
            .prepare("retry-install", intent(Action::Install))
            .await,
        Err(Failure::ReconciliationRequired)
    );
    let stopped = client.inspect(failed.id).await?;
    assert_eq!(stopped.0, failed);
    assert_eq!(stopped.1.len(), 2);
    assert!(
        stopped
            .1
            .iter()
            .all(|item| item.effect == Effect::Unchanged)
    );
    assert_eq!(
        client.reconcile(failed.id).await?.state,
        State::Reconciled {
            effect: Effect::Unchanged
        }
    );
    println!("phase: failed-install-no-deployment");

    let reviewed = client
        .prepare("retry-install", intent(Action::Install))
        .await?;
    assert_ne!(reviewed.id, failed.id);
    assert_eq!(reviewed.state, State::AwaitingReview);
    assert_eq!(reviewed.plan.changes.len(), 2);
    assert_eq!(
        client.execute(reviewed.id, reviewed.revision).await,
        Err(Failure::InvalidState)
    );
    assert!(read("stop-after-runtime").await?.is_empty());
    let partial = execute(client, &reviewed).await?;
    assert!(matches!(partial.state, State::OutcomeUnknown { .. }));
    assert_eq!(read("clear-interruption").await?, before);
    println!("phase: interrupted-after-runtime");
    let snapshot = client.inspect(partial.id).await?;
    assert_eq!(snapshot.0, partial);
    assert_eq!(
        snapshot.1,
        [
            Observation {
                reference: APP.into(),
                effect: Effect::Unchanged
            },
            Observation {
                reference: RUNTIME.into(),
                effect: Effect::Applied
            },
        ]
    );
    assert_eq!(
        client.reconcile(partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(client.status(partial.id).await?, partial);
    server.close().await.map_err(|_| Failure::Transport)?;
    let server = listen(journal()?)?;
    let client = &server.client;
    assert_eq!(client.status(partial.id).await?, partial);
    assert_eq!(client.inspect(partial.id).await?, snapshot);
    println!("phase: partial-inventory-verified");
    assert_eq!(
        client.reconcile(partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(client.execute(partial.id, partial.revision).await?, partial);
    assert_eq!(
        client
            .prepare("retry-install", intent(Action::Install))
            .await?,
        partial
    );
    assert_eq!(
        client.prepare("new-key", intent(Action::Install)).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(read("inventory").await?, before);
    println!("phase: partial-install-quarantined");
    change_settings("rename-remote-title")
        .await
        .map_err(|_| Failure::Planning)?;
    assert_eq!(
        client.inspect(partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(
        client.reconcile(partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(client.status(partial.id).await?, partial);
    assert!(UserFlatpak.plan(&intent(Action::Install)).await.is_err());
    assert_eq!(
        client.prepare_repair("repair", partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    assert!(UserFlatpak.plan_repair(&partial.plan).await.is_err());
    println!("phase: remote-change-refused");
    change_settings("restore-remote-title")
        .await
        .map_err(|_| Failure::Planning)?;
    let repair = client.prepare_repair("repair", partial.id).await?;
    assert_eq!(repair.state, State::AwaitingReview);
    assert_eq!(repair.repair_of, Some(partial.id));
    assert_eq!(repair.plan.changes.len(), 1);
    assert_ne!(repair.plan.basis, partial.plan.basis);
    let mut expected = partial.plan.changes[0].clone();
    expected.download_bytes = repair.plan.changes[0].download_bytes;
    assert_eq!(repair.plan.changes[0], expected);
    assert_eq!(client.prepare_repair("repair", partial.id).await?, repair);
    assert_eq!(
        client.execute(repair.id, repair.revision).await,
        Err(Failure::InvalidState)
    );
    let mut unlinked = repair.clone();
    unlinked.repair_of = None;
    assert_eq!(client.approve(&unlinked).await, Err(Failure::Conflict));
    client.approve(&repair).await?;
    server.close().await.map_err(|_| Failure::Transport)?;

    let server = listen(journal()?)?;
    let client = &server.client;
    let fresh = client.status(repair.id).await?;
    assert_eq!(fresh.revision, repair.revision + 1);
    assert_eq!(fresh.state, State::AwaitingReview);
    assert_eq!(fresh.plan, repair.plan);
    assert_eq!(
        client.execute(repair.id, repair.revision).await,
        Err(Failure::Conflict)
    );
    assert_eq!(
        client.execute(fresh.id, fresh.revision).await,
        Err(Failure::InvalidState)
    );
    assert_eq!(read("inventory").await?, before);
    println!("phase: repair-requires-consent");

    let completed = execute(client, &fresh).await?;
    assert_eq!(completed.state, State::Succeeded);
    assert_eq!(client.execute(fresh.id, fresh.revision).await?, completed);
    let after = read("inventory").await?;
    assert_eq!(after.len(), 2);
    assert_eq!(after[RUNTIME], before[RUNTIME]);
    assert_eq!(Some(&after[APP].0), expected.to_commit.as_ref());
    assert_eq!(after[APP].1, expected.permissions_after);
    assert_eq!(client.status(partial.id).await?, partial);
    assert_eq!(
        client.prepare("unrelated", intent(Action::Remove)).await,
        Err(Failure::ReconciliationRequired)
    );
    assert_eq!(
        client.prepare_repair("second", partial.id).await,
        Err(Failure::ReconciliationRequired)
    );
    println!("phase: missing-app-repaired");

    let resolved = client.reconcile(partial.id).await?;
    assert_eq!(
        resolved.state,
        State::Reconciled {
            effect: Effect::Applied
        }
    );
    server.close().await.map_err(|_| Failure::Transport)?;
    let server = listen(journal()?)?;
    assert_eq!(server.client.status(partial.id).await?, resolved);
    assert_eq!(
        server.client.prepare_repair("repair", partial.id).await?,
        completed
    );
    assert_eq!(
        server.client.prepare_repair("late", partial.id).await,
        Err(Failure::InvalidState)
    );
    let next = server
        .client
        .prepare("unrelated", intent(Action::Remove))
        .await?;
    assert_eq!(next.state, State::AwaitingReview);
    assert_eq!(next.plan.changes[0].from_commit, expected.to_commit);
    server.close().await.map_err(|_| Failure::Transport)?;
    println!("phase: original-install-reconciled");
    Ok(())
}
