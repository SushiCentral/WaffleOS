// SPDX-License-Identifier: Apache-2.0
//! Bounded, offline inspection of the runtime declared by installed Flatpak apps.
use super::{PackageEngine, backend_failure, busy, unavailable};
use std::collections::BTreeMap;
use waffle_core::Result;
use waffle_system_api::packages::{
    FlatpakRuntimeApps, InstallationScope, MAX_PACKAGE_UPDATES, PackageSource, valid_runtime_apps,
    validate_id,
};

pub(super) fn parse(
    output: &str,
    id: &str,
    scope: InstallationScope,
) -> Result<FlatpakRuntimeApps> {
    validate_id(PackageSource::Flatpak, id)?;
    // Check the entire machine-readable listing, including nonmatches and
    // entries beyond the limit. Never silently discard a conflicting row.
    let mut declarations = BTreeMap::new();
    for row in output.lines() {
        let (app, runtime) = row.split_once('\t').ok_or_else(backend_failure)?;
        for reference in [app, runtime] {
            validate_id(PackageSource::Flatpak, reference).map_err(|_| backend_failure())?;
        }
        if declarations.insert(app, runtime).is_some() {
            return Err(backend_failure());
        }
    }
    let mut matches = declarations
        .into_iter()
        .filter_map(|(app, runtime)| (runtime == id).then_some(app));
    let apps = matches
        .by_ref()
        .take(MAX_PACKAGE_UPDATES)
        .map(str::to_owned)
        .collect();
    Ok(FlatpakRuntimeApps {
        id: id.into(),
        scope,
        apps,
        truncated: matches.next().is_some(),
    })
}

impl PackageEngine {
    /// List app refs that declare a runtime in the selected installation.
    /// The runtime itself could be supplied by a different installation.
    pub async fn flatpak_runtime_apps(&self, id: &str) -> Result<FlatpakRuntimeApps> {
        validate_id(PackageSource::Flatpak, id)?;
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let result = self
            .providers
            .get(&PackageSource::Flatpak)
            .ok_or_else(unavailable)?
            .flatpak_runtime_apps(id)
            .await?;
        if !valid_runtime_apps(&result, id) {
            return Err(backend_failure());
        }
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
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use waffle_core::ErrorCode;

    const PLATFORM: &str = "org.example.Platform/x86_64/1";
    const APP: &str = "org.example.Test/x86_64/stable";

    struct Inventory {
        scope: InstallationScope,
        calls: AtomicUsize,
    }

    impl CommandRunner for Inventory {
        fn run(&self, command: ReadCommand) -> Task<'_, String> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::Relaxed);
                assert_eq!(
                    command,
                    ReadCommand::FlatpakRuntimeApps { scope: self.scope }
                );
                let arg = match self.scope {
                    InstallationScope::User => "--user",
                    InstallationScope::System => "--system",
                };
                let (bin, args) = command.invocation()?;
                assert_eq!(bin, "/usr/bin/flatpak");
                assert_eq!(
                    args,
                    [
                        arg,
                        "list",
                        "--app",
                        "--all",
                        "--columns=ref:full,runtime:full"
                    ]
                );
                Ok(format!("{APP}\t{PLATFORM}\n"))
            })
        }
    }

    #[tokio::test]
    async fn local_only_in_both_scopes_with_no_catalog_or_user_arguments() -> Result<()> {
        for scope in [InstallationScope::User, InstallationScope::System] {
            let runner = Arc::new(Inventory {
                scope,
                calls: AtomicUsize::new(0),
            });
            let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak_inventory(
                scope,
                runner.clone(),
            ))])?;
            for bad in [
                "--help",
                "org.example.Platform",
                "../",
                "runtime/org.example.Platform/x86_64/1",
            ] {
                assert!(engine.flatpak_runtime_apps(bad).await.is_err());
            }
            {
                let _permit = engine.gate.try_acquire().map_err(|_| busy())?;
                assert_eq!(
                    engine
                        .flatpak_runtime_apps(PLATFORM)
                        .await
                        .err()
                        .map(|e| e.code),
                    Some(ErrorCode::Busy)
                );
            }
            assert_eq!(runner.calls.load(Ordering::Relaxed), 0);
            let result = engine.flatpak_runtime_apps(PLATFORM).await?;
            assert_eq!(result.apps, [APP]);
            assert_eq!(result.scope, scope);
            assert_eq!(result.id, PLATFORM);
            assert!(!result.truncated);
            assert_eq!(runner.calls.load(Ordering::Relaxed), 1);
        }
        Ok(())
    }

    #[test]
    fn exact_matching_and_duplicate_rejection_include_all_arches_and_branches() -> Result<()> {
        let scope = InstallationScope::User;
        let row = format!("{APP}\t{PLATFORM}\n");
        let beta = APP.replace("stable", "beta");
        let other = APP.replace("Test", "Other");
        let mut text = format!("{row}{beta}\t{PLATFORM}\n{other}\t{PLATFORM}0\n");
        text.push_str(&row.replace("x86_64", "aarch64"));
        assert_eq!(parse(&text, PLATFORM, scope)?.apps, [beta, APP.to_owned()]);
        assert!(parse("", PLATFORM, scope)?.apps.is_empty());
        for extra in [
            row.clone(),
            format!("{APP}\t{PLATFORM}0\n"),
            format!("{other}\t\n"),
            format!("{other}\t{PLATFORM}\textra\n"),
            format!("app/{other}\t{PLATFORM}"),
            format!("{other}\truntime/{PLATFORM}"),
            "broken".to_owned(),
            "\n".to_owned(),
        ] {
            assert!(parse(&format!("{row}{extra}"), PLATFORM, scope).is_err());
        }
        Ok(())
    }

    #[test]
    fn sort_before_capping_and_reject_invalid_trailing_records() -> Result<()> {
        use std::fmt::Write;
        let mut text = String::new();
        for n in (0..=MAX_PACKAGE_UPDATES).rev() {
            writeln!(text, "org.example.T{n:04}/x86_64/stable\t{PLATFORM}")
                .map_err(|_| backend_failure())?;
        }
        let result = parse(&text, PLATFORM, InstallationScope::System)?;
        assert!(result.truncated && valid_runtime_apps(&result, PLATFORM));
        assert_eq!(result.apps[0], "org.example.T0000/x86_64/stable");
        text.push_str("bad\t");
        assert!(parse(&text, PLATFORM, InstallationScope::System).is_err());
        Ok(())
    }
}
