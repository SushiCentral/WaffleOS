// SPDX-License-Identifier: Apache-2.0
//! Display-only update candidates for one preconfigured Flatpak remote.
use super::{PackageEngine, backend_failure, busy, unavailable};
use std::collections::BTreeMap;
use waffle_config::valid_remote;
use waffle_core::Result;
use waffle_system_api::packages::{
    FlatpakUpdate, FlatpakUpdates, InstallationScope, MAX_PACKAGE_UPDATES, PackageSource,
    validate_id,
};

fn prefix(text: &str) -> bool {
    (12..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn row(line: &str) -> Result<(&str, &str, &str)> {
    let mut cols = line.split('\t');
    let (Some(reference), Some(origin), Some(commit), None) =
        (cols.next(), cols.next(), cols.next(), cols.next())
    else {
        return Err(backend_failure());
    };
    if !prefix(commit) || !valid_remote(origin) {
        return Err(backend_failure());
    }
    Ok((reference, origin, commit))
}

pub(super) fn compare(
    candidates: &str,
    installed: &str,
    remote: &str,
    scope: InstallationScope,
) -> Result<FlatpakUpdates> {
    // Flatpak list prints ID/arch/branch. remote-ls adds an app/ prefix.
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
        let id = reference.strip_prefix("app/").ok_or_else(backend_failure)?;
        let (recorded, active) = current.remove(id).ok_or_else(backend_failure)?;
        // A removed app, a changed origin, or an update applied between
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

impl PackageEngine {
    /// List cached application update candidates for the configured installation.
    /// Runtime updates and other remotes are outside this operation's scope.
    pub async fn flatpak_updates(&self) -> Result<FlatpakUpdates> {
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let mut result = self
            .providers
            .get(&PackageSource::Flatpak)
            .ok_or_else(unavailable)?
            .flatpak_updates()
            .await?;
        if !valid_remote(&result.remote)
            || result.truncated
            || result.packages.iter().any(|item| {
                let active = &item.installed_commit_prefix;
                let available = &item.available_commit_prefix;
                validate_id(PackageSource::Flatpak, &item.id).is_err()
                    || !prefix(active)
                    || !prefix(available)
                    || active.starts_with(available)
                    || available.starts_with(active)
            })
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
                    ReadCommand::FlatpakUpdates { .. } => &self.remote,
                    ReadCommand::FlatpakActive { .. } => &self.local,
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
    async fn updates_use_one_configured_installation_and_bounded_arguments() -> Result<()> {
        for scope in [InstallationScope::User, InstallationScope::System] {
            let (engine, runner) = setup(CATALOG, CURRENT, scope)?;
            let items = engine.flatpak_updates().await?;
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
                        remote: "selected".into(),
                        scope
                    },
                    ReadCommand::FlatpakActive { scope },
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
            engine.flatpak_updates().await.err().map(|e| e.code),
            Some(ErrorCode::Busy)
        );
        drop(permit);
        let empty = engine.flatpak_updates().await?;
        assert!(empty.packages.is_empty() && !empty.truncated);
        let local = NativeProvider::flatpak_inventory(InstallationScope::User, runner.clone());
        for other in [
            PackageEngine::new(vec![])?,
            PackageEngine::new(vec![Arc::new(local)])?,
        ] {
            assert_eq!(
                other.flatpak_updates().await.err().map(|e| e.code),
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
                engine.flatpak_updates().await.err().map(|e| e.code),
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
        let result = engine.flatpak_updates().await?;
        assert_eq!(result.packages.len(), MAX_PACKAGE_UPDATES);
        assert!(result.truncated);
        assert!(result.packages[0].id.contains("Test0000"));
        assert!(result.packages.windows(2).all(|w| w[0].id < w[1].id));
        let (broken, _) = setup(&(catalog + "untrusted\n"), &local, InstallationScope::User)?;
        assert!(broken.flatpak_updates().await.is_err());
        Ok(())
    }
}
