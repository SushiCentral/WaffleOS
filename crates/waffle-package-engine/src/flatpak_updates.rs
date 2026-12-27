// SPDX-License-Identifier: Apache-2.0
//! Display-only update candidates for one preconfigured Flatpak remote.
use super::{FlatpakKind, PackageEngine, backend_failure, busy, unavailable};
use std::collections::BTreeMap;
use waffle_config::valid_remote;
use waffle_core::Result;
use waffle_system_api::packages::{
    FlatpakUpdate, FlatpakUpdateInfo, FlatpakUpdates, InstallationScope, MAX_PACKAGE_UPDATES,
    PackageSource, valid_commit_prefix, valid_flatpak_commit, valid_flatpak_info,
    valid_flatpak_update, validate_id,
};

fn row(line: &str) -> Result<(&str, &str, &str)> {
    let mut cols = line.split('\t');
    let (Some(reference), Some(origin), Some(commit), None) =
        (cols.next(), cols.next(), cols.next(), cols.next())
    else {
        return Err(backend_failure());
    };
    if !valid_commit_prefix(commit) || !valid_remote(origin) {
        return Err(backend_failure());
    }
    Ok((reference, origin, commit))
}

pub(super) fn compare(
    candidates: &str,
    installed: &str,
    remote: &str,
    scope: InstallationScope,
    kind: FlatpakKind,
) -> Result<FlatpakUpdates> {
    // Flatpak list prints ID/arch/branch. remote-ls adds the ref kind.
    let mut current = BTreeMap::new();
    for line in installed.lines() {
        let (id, origin, active) = row(line)?;
        validate_id(PackageSource::Flatpak, id).map_err(|_| backend_failure())?;
        if current.insert(id, (origin, active)).is_some() {
            return Err(backend_failure());
        }
    }
    let mut packages = Vec::new();
    for line in candidates.lines() {
        let (reference, origin, available) = row(line)?;
        let id = reference
            .strip_prefix(kind.prefix())
            .ok_or_else(backend_failure)?;
        let (recorded, active) = current.remove(id).ok_or_else(backend_failure)?;
        // A removed ref, a changed origin, or an update applied between
        // reads invalidates this snapshot. Never infer a missing version.
        if recorded != remote
            || origin != remote
            || active.starts_with(available)
            || available.starts_with(active)
        {
            return Err(backend_failure());
        }
        packages.push(FlatpakUpdate {
            id: id.into(),
            installed_commit_prefix: active.into(),
            available_commit_prefix: available.into(),
        });
    }
    Ok(FlatpakUpdates {
        scope,
        remote: remote.into(),
        packages,
        truncated: false,
    })
}

/// Parse only the exact single-row output requested by the two info commands.
/// The installed row must name the configured remote before a catalog lookup.
pub(super) fn exact_commit(
    output: &str,
    kind: FlatpakKind,
    id: &str,
    origin: Option<&str>,
) -> Result<String> {
    let line = output.strip_suffix('\n').unwrap_or(output);
    let mut fields = line.split(' ');
    if fields
        .next()
        .and_then(|value| value.strip_prefix(kind.prefix()))
        != Some(id)
        || origin.is_some_and(|expected| fields.next() != Some(expected))
    {
        return Err(backend_failure());
    }
    let commit = fields
        .next()
        .filter(|value| valid_flatpak_commit(value))
        .ok_or_else(backend_failure)?;
    if fields.next().is_some() {
        return Err(backend_failure());
    }
    Ok(commit.into())
}

impl PackageEngine {
    /// Read the two full commit identities. This is an observation, not an
    /// authorization, ordering guarantee, or an atomic snapshot.
    pub async fn flatpak_update_info(
        &self,
        kind: FlatpakKind,
        id: &str,
    ) -> Result<FlatpakUpdateInfo> {
        validate_id(PackageSource::Flatpak, id)?;
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let result = self
            .providers
            .get(&PackageSource::Flatpak)
            .ok_or_else(unavailable)?
            .flatpak_update_info(kind, id)
            .await?;
        if !valid_flatpak_info(&result, id) {
            return Err(backend_failure());
        }
        Ok(result)
    }

    /// List updates for a single ref kind in the configured installation.
    pub async fn flatpak_updates(&self, kind: FlatpakKind) -> Result<FlatpakUpdates> {
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let mut result = self
            .providers
            .get(&PackageSource::Flatpak)
            .ok_or_else(unavailable)?
            .flatpak_updates(kind)
            .await?;
        if !valid_remote(&result.remote)
            || result.truncated
            || !result.packages.iter().all(valid_flatpak_update)
        {
            return Err(backend_failure());
        }
        result.packages.sort_by(|a, b| a.id.cmp(&b.id));
        if result
            .packages
            .windows(2)
            .any(|pair| pair[0].id == pair[1].id)
        {
            return Err(backend_failure());
        }
        result.truncated = result.packages.len() > MAX_PACKAGE_UPDATES;
        result.packages.truncate(MAX_PACKAGE_UPDATES);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NativeProvider, Task,
        process::{CommandRunner, ReadCommand},
    };
    use std::sync::{Arc, Mutex};
    use waffle_core::ErrorCode;

    const CATALOG: &str = "app/org.example.Test/x86_64/stable\tselected\tabcdeffedcba\n";
    const CURRENT: &str = "org.example.Test/x86_64/stable\tselected\t123456789abc\n";

    struct Runner {
        remote: String,
        local: String,
        calls: Mutex<Vec<ReadCommand>>,
    }

    impl CommandRunner for Runner {
        fn run(&self, command: ReadCommand) -> Task<'_, String> {
            Box::pin(async move {
                let output = match &command {
                    ReadCommand::FlatpakUpdates { .. }
                    | ReadCommand::FlatpakCatalogCommit { .. } => &self.remote,
                    ReadCommand::FlatpakActive { .. } | ReadCommand::FlatpakDeployment { .. } => {
                        &self.local
                    }
                    _ => return Err(backend_failure()),
                };
                self.calls
                    .lock()
                    .map_err(|_| backend_failure())?
                    .push(command);
                Ok(output.clone())
            })
        }
    }

    fn setup(
        remote: &str,
        local: &str,
        scope: InstallationScope,
    ) -> Result<(PackageEngine, Arc<Runner>)> {
        let runner = Arc::new(Runner {
            remote: remote.into(),
            local: local.into(),
            calls: Mutex::new(Vec::new()),
        });
        let provider = NativeProvider::flatpak_scoped("selected".into(), scope, runner.clone())?;
        Ok((PackageEngine::new(vec![Arc::new(provider)])?, runner))
    }

    #[tokio::test]
    async fn runtime_updates_select_the_right_kind_in_each_installation() -> Result<()> {
        let remote = CATALOG.replace("app/", "runtime/");
        let id = "org.example.Test/x86_64/stable";
        for (scope, flag) in [
            (InstallationScope::User, "--user"),
            (InstallationScope::System, "--system"),
        ] {
            let (engine, runner) = setup(&remote, CURRENT, scope)?;
            let result = engine.flatpak_updates(FlatpakKind::Runtime).await?;
            assert_eq!(result.scope, scope);
            assert_eq!(result.packages.len(), 1);
            assert_eq!(result.packages[0].id, id);
            {
                let calls = runner.calls.lock().map_err(|_| backend_failure())?;
                assert_eq!(calls.len(), 2);
                assert_eq!(
                    calls[0].invocation()?.1,
                    [
                        flag,
                        "remote-ls",
                        "--cached",
                        "--updates",
                        "--runtime",
                        "--all",
                        "--columns=ref:full,origin:full,commit:full",
                        "--",
                        "selected"
                    ]
                );
                assert_eq!(
                    calls[1].invocation()?.1,
                    [
                        flag,
                        "list",
                        "--runtime",
                        "--all",
                        "--columns=ref:full,origin:full,active:full"
                    ]
                );
            }
            assert!(engine.flatpak_updates(FlatpakKind::App).await.is_err());
            let (wrong, _) = setup(CATALOG, CURRENT, scope)?;
            assert!(wrong.flatpak_updates(FlatpakKind::Runtime).await.is_err());
            let active = "a".repeat(64);
            let next = "b".repeat(64);
            let local = format!("runtime/{id} selected {active}\n");
            let catalog = format!("runtime/{id} {next}\n");
            let (exact, calls) = setup(&catalog, &local, scope)?;
            let info = exact.flatpak_update_info(FlatpakKind::Runtime, id).await?;
            assert_eq!(info.installed_commit, active);
            assert_eq!(info.available_commit, next);
            for cmd in calls.calls.lock().map_err(|_| backend_failure())?.iter() {
                let args = cmd.invocation()?.1;
                assert_eq!(args[0], flag);
                assert_eq!(args.last(), Some(&format!("runtime/{id}")));
            }
            for (remote, installed, count) in [
                (catalog.clone(), local.replace("runtime/", "app/"), 1),
                (catalog.clone(), local.replace("selected", "elsewhere"), 1),
                (catalog.replace("runtime/", "app/"), local.clone(), 2),
            ] {
                let (bad, calls) = setup(&remote, &installed, scope)?;
                assert!(
                    bad.flatpak_update_info(FlatpakKind::Runtime, id)
                        .await
                        .is_err()
                );
                assert_eq!(
                    calls.calls.lock().map_err(|_| backend_failure())?.len(),
                    count
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn exact_comparison_checks_origin_before_querying_catalog() -> Result<()> {
        let id = "org.example.Test/x86_64/stable";
        let current = "a".repeat(64);
        let local = format!("app/{id} selected {current}\n");
        for (scope, arg) in [
            (InstallationScope::User, "--user"),
            (InstallationScope::System, "--system"),
        ] {
            for next in [current.clone(), "b".repeat(64)] {
                let (engine, runner) = setup(&format!("app/{id} {next}\n"), &local, scope)?;
                let info = engine.flatpak_update_info(FlatpakKind::App, id).await?;
                assert_eq!(
                    info,
                    FlatpakUpdateInfo {
                        id: id.into(),
                        remote: "selected".into(),
                        scope,
                        installed_commit: current.clone(),
                        available_commit: next
                    }
                );
                let calls = runner.calls.lock().map_err(|_| backend_failure())?;
                assert_eq!(calls.len(), 2);
                let full = format!("app/{id}");
                assert_eq!(
                    calls[0].invocation()?,
                    (
                        "/usr/bin/flatpak",
                        vec![
                            arg.into(),
                            "info".into(),
                            "--show-ref".into(),
                            "--show-origin".into(),
                            "--show-commit".into(),
                            "--".into(),
                            full.clone()
                        ]
                    )
                );
                assert_eq!(
                    calls[1].invocation()?,
                    (
                        "/usr/bin/flatpak",
                        vec![
                            arg.into(),
                            "remote-info".into(),
                            "--cached".into(),
                            "--show-ref".into(),
                            "--show-commit".into(),
                            "--".into(),
                            "selected".into(),
                            full
                        ]
                    )
                );
            }
        }
        for bad in [
            local.replace("selected", "other"),
            local.replace("app/", "runtime/"),
            local.replace("stable", "beta"),
            local.replace(&current, "abc123"),
            local.replace(&current, &"A".repeat(64)),
            local.repeat(2),
            format!("{local}diagnostic"),
        ] {
            let (engine, runner) = setup("", &bad, InstallationScope::User)?;
            assert!(
                engine
                    .flatpak_update_info(FlatpakKind::App, id)
                    .await
                    .is_err()
            );
            assert_eq!(runner.calls.lock().map_err(|_| backend_failure())?.len(), 1);
        }
        for bad in [
            format!("app/{id} extra {current}"),
            format!("app/{id} {current}0"),
            format!("app/{id} abc"),
            format!("app/{id} {current}\n\n"),
            format!("app/{id}-other {current}"),
        ] {
            let (engine, runner) = setup(&bad, &local, InstallationScope::User)?;
            assert!(
                engine
                    .flatpak_update_info(FlatpakKind::App, id)
                    .await
                    .is_err()
            );
            assert_eq!(runner.calls.lock().map_err(|_| backend_failure())?.len(), 2);
        }
        Ok(())
    }

    #[tokio::test]
    async fn comparison_requires_a_valid_id_and_configured_remote() -> Result<()> {
        let (engine, runner) = setup("", "", InstallationScope::User)?;
        assert!(
            engine
                .flatpak_update_info(FlatpakKind::App, "--unsafe")
                .await
                .is_err()
        );
        let inventory = NativeProvider::flatpak_inventory(InstallationScope::User, runner.clone());
        let inventory = PackageEngine::new(vec![Arc::new(inventory)])?;
        assert!(matches!(
            inventory
                .flatpak_update_info(FlatpakKind::App, "org.example.Test/x86_64/stable")
                .await,
            Err(waffle_core::WaffleError {
                code: ErrorCode::BackendUnavailable,
                ..
            })
        ));
        assert!(
            runner
                .calls
                .lock()
                .map_err(|_| backend_failure())?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn updates_use_one_configured_installation_and_bounded_arguments() -> Result<()> {
        for scope in [InstallationScope::User, InstallationScope::System] {
            let (engine, runner) = setup(CATALOG, CURRENT, scope)?;
            let items = engine.flatpak_updates(FlatpakKind::App).await?;
            assert_eq!(items.remote, "selected");
            assert_eq!(items.scope, scope);
            assert!(!items.truncated);
            assert_eq!(
                items.packages,
                [FlatpakUpdate {
                    id: "org.example.Test/x86_64/stable".into(),
                    installed_commit_prefix: "123456789abc".into(),
                    available_commit_prefix: "abcdeffedcba".into(),
                }]
            );
            let calls = runner.calls.lock().map_err(|_| backend_failure())?;
            assert_eq!(
                calls.as_slice(),
                [
                    ReadCommand::FlatpakUpdates {
                        kind: FlatpakKind::App,
                        remote: "selected".into(),
                        scope
                    },
                    ReadCommand::FlatpakActive {
                        scope,
                        kind: FlatpakKind::App
                    },
                ]
            );
            let scope_arg = if scope == InstallationScope::User {
                "--user"
            } else {
                "--system"
            };
            let (bin, args) = calls[0].invocation()?;
            assert_eq!(bin, "/usr/bin/flatpak");
            assert_eq!(
                args,
                [
                    scope_arg,
                    "remote-ls",
                    "--cached",
                    "--updates",
                    "--app",
                    "--all",
                    "--columns=ref:full,origin:full,commit:full",
                    "--",
                    "selected"
                ]
            );
            assert_eq!(
                calls[1].invocation()?.1,
                [
                    scope_arg,
                    "list",
                    "--app",
                    "--all",
                    "--columns=ref:full,origin:full,active:full"
                ]
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn inventory_only_missing_and_contended_sources_are_not_empty_updates() -> Result<()> {
        let (engine, runner) = setup("", "", InstallationScope::User)?;
        let permit = engine.gate.try_acquire().map_err(|_| busy())?;
        assert_eq!(
            engine
                .flatpak_updates(FlatpakKind::App)
                .await
                .err()
                .map(|e| e.code),
            Some(ErrorCode::Busy)
        );
        drop(permit);
        let empty = engine.flatpak_updates(FlatpakKind::App).await?;
        assert!(empty.packages.is_empty() && !empty.truncated);
        let local = NativeProvider::flatpak_inventory(InstallationScope::User, runner.clone());
        for other in [
            PackageEngine::new(vec![])?,
            PackageEngine::new(vec![Arc::new(local)])?,
        ] {
            assert_eq!(
                other
                    .flatpak_updates(FlatpakKind::App)
                    .await
                    .err()
                    .map(|e| e.code),
                Some(ErrorCode::BackendUnavailable)
            );
        }
        assert_eq!(runner.calls.lock().map_err(|_| backend_failure())?.len(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn refuse_malformed_mixed_or_stale_rows() -> Result<()> {
        for remote in [
            "--help",
            "../bad",
            "https://source.invalid",
            "bad name",
            "",
            "name\n",
        ] {
            assert!(
                ReadCommand::FlatpakUpdates {
                    kind: FlatpakKind::App,
                    remote: remote.into(),
                    scope: InstallationScope::User
                }
                .invocation()
                .is_err()
            );
        }
        for (remote, local) in [
            (CATALOG.repeat(2), CURRENT.into()),
            (CATALOG.into(), CURRENT.repeat(2)),
            (CATALOG.replace("selected", "another"), CURRENT.into()),
            (CATALOG.into(), CURRENT.replace("selected", "another")),
            (CATALOG.replace("app/", "runtime/"), CURRENT.into()),
            (
                CATALOG.replace("abcdeffedcba", "ABCDEFFEDCBA"),
                CURRENT.into(),
            ),
            (
                CATALOG.replace("abcdeffedcba", "123456789abcdef"),
                CURRENT.into(),
            ),
            (
                CATALOG.replace("abcdeffedcba", "123456789abc"),
                CURRENT.into(),
            ),
            (CATALOG.into(), CURRENT.replace("123456789abc", "short")),
            (CATALOG.into(), CURRENT.replace("stable", "beta")),
            (CATALOG.trim_end().to_owned() + "\tfoo\n", CURRENT.into()),
            (CATALOG.into(), String::new()),
            (
                CATALOG.replace("Test", "../bad"),
                CURRENT.replace("Test", "../bad"),
            ),
        ] {
            let (engine, _) = setup(&remote, &local, InstallationScope::System)?;
            assert_eq!(
                engine
                    .flatpak_updates(FlatpakKind::App)
                    .await
                    .err()
                    .map(|e| e.code),
                Some(ErrorCode::BackendFailure)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn sort_before_truncating_and_validate_the_tail() -> Result<()> {
        let mut catalog = String::new();
        let mut local = String::new();
        for n in (0..=MAX_PACKAGE_UPDATES).rev() {
            let app = format!("Test{n:04}");
            catalog.push_str(&CATALOG.replace("Test", &app));
            local.push_str(&CURRENT.replace("Test", &app));
        }
        let (engine, _) = setup(&catalog, &local, InstallationScope::User)?;
        let result = engine.flatpak_updates(FlatpakKind::App).await?;
        assert_eq!(result.packages.len(), MAX_PACKAGE_UPDATES);
        assert!(result.truncated);
        assert!(result.packages[0].id.contains("Test0000"));
        assert!(result.packages.windows(2).all(|w| w[0].id < w[1].id));
        let (broken, _) = setup(&(catalog + "untrusted\n"), &local, InstallationScope::User)?;
        assert!(broken.flatpak_updates(FlatpakKind::App).await.is_err());
        Ok(())
    }
}
