// SPDX-License-Identifier: Apache-2.0
use super::*;
#[cfg(not(target_os = "linux"))]
use crate::process::NativeRunner;
use crate::process::{CommandRunner, ReadCommand};
use std::{sync::Mutex, time::Duration};
use waffle_system_api::packages::{MAX_PACKAGE_UPDATES, UpgradeRemoval, UpgradeReplacement};

struct FixtureRunner {
    output: std::result::Result<String, ErrorCode>,
    preview_output: std::result::Result<String, ErrorCode>,
    calls: Mutex<Vec<ReadCommand>>,
}
impl CommandRunner for FixtureRunner {
    fn run(&self, command: ReadCommand) -> Task<'_, String> {
        Box::pin(async move {
            self.calls
                .lock()
                .map_err(|_| backend_failure())?
                .push(command);
            self.output
                .clone()
                .map_err(|code| WaffleError::new(code, "Fixture backend failure."))
        })
    }

    fn run_upgrade_preview(&self) -> Task<'_, String> {
        Box::pin(async move {
            self.preview_output
                .clone()
                .map_err(|code| WaffleError::new(code, "Fixture preview failure."))
        })
    }
}
fn fixture(output: &str) -> Arc<FixtureRunner> {
    Arc::new(FixtureRunner {
        output: Ok(output.into()),
        preview_output: Err(ErrorCode::BackendUnavailable),
        calls: Mutex::new(Vec::new()),
    })
}
fn preview_fixture(output: &str) -> Arc<FixtureRunner> {
    Arc::new(FixtureRunner {
        output: Ok(String::new()),
        preview_output: Ok(output.into()),
        calls: Mutex::new(Vec::new()),
    })
}
fn query(source: Option<PackageSource>) -> PackageQuery {
    PackageQuery {
        query: "bash".into(),
        source,
    }
}

#[tokio::test]
async fn recorded_pacman_7_1_output_is_accepted() -> Result<()> {
    let search_runner = fixture(include_str!("../tests/fixtures/pacman-7.1.0-search.txt"));
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(search_runner))])?;
    let results = engine.search(&query(Some(PackageSource::System))).await?;
    assert_eq!(results.candidates.len(), 1);
    assert_eq!(results.candidates[0].id, "core/bash");
    assert_eq!(results.candidates[0].version.as_deref(), Some("5.3.20-1"));
    assert_eq!(results.candidates[0].installed, Some(true));
    let metadata_runner = fixture(include_str!("../tests/fixtures/pacman-7.1.0-metadata.txt"));
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(metadata_runner))])?;
    let package = engine.metadata(PackageSource::System, "core/bash").await?;
    assert_eq!(package.version, results.candidates[0].version);
    assert_eq!(
        package.summary.as_deref(),
        Some("The GNU Bourne Again shell")
    );
    assert_eq!(package.installed, None);
    Ok(())
}

fn installed_system(offset: u32) -> InstalledQuery {
    InstalledQuery {
        source: Some(PackageSource::System),
        offset,
        ..Default::default()
    }
}

#[tokio::test]
async fn installed_pacman_fixture_is_sorted_and_uses_local_names() -> Result<()> {
    let runner = fixture(include_str!("../tests/fixtures/pacman-7.1.0-query.txt"));
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner.clone()))])?;
    let inventory = engine.installed(&installed_system(0)).await?;
    assert_eq!(
        inventory
            .packages
            .iter()
            .map(|package| (package.name.as_str(), package.version.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            ("base", Some("3-2")),
            ("bash", Some("5.3.20-1")),
            ("linux", Some("6.12.4.arch1-1"))
        ]
    );
    assert_eq!(inventory.next_offset, None);
    assert_eq!(
        runner
            .calls
            .lock()
            .map_err(|_| backend_failure())?
            .as_slice(),
        &[ReadCommand::PacmanInstalled]
    );
    assert_eq!(
        ReadCommand::PacmanInstalled.invocation()?,
        (
            "/usr/bin/pacman",
            vec!["-Q".into(), "--color".into(), "never".into()]
        )
    );
    Ok(())
}

#[tokio::test]
async fn installed_pacman_output_is_strict_and_capped() -> Result<()> {
    for output in [
        "bash  5.3-1\n",
        "bash\t5.3-1\n",
        "bash 5.3-1\nbash 5.3-1\n",
        "not-a-row\n",
        "bash 5.3-1 extra\n",
        "../bash 5.3-1\n",
        "bash 5.3-1\n\nbase 3-2\n",
        "bash 5.3-1\nbase 3-2\nbash 5.4-1\n",
        "bash 5.3-1\u{1b}\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(output)))])?;
        assert_eq!(
            engine
                .installed(&installed_system(0))
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendFailure),
            "unexpectedly accepted {output:?}"
        );
    }

    let runner = fixture("");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner))])?;
    assert!(
        engine
            .installed(&installed_system(0))
            .await?
            .packages
            .is_empty()
    );

    let mut output = String::new();
    for index in (0..1005).rev() {
        output.push_str(&format!("pkg{index:04} 1.0-1\n"));
    }
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(&output)))])?;
    let inventory = engine.installed(&installed_system(0)).await?;
    assert_eq!(inventory.total, 1005);
    assert_eq!(inventory.packages.len(), 100);
    assert_eq!(inventory.next_offset, Some(100));
    assert_eq!(
        inventory.packages.first().map(|p| p.name.as_str()),
        Some("pkg0000")
    );
    assert_eq!(
        inventory.packages.last().map(|p| p.name.as_str()),
        Some("pkg0099")
    );
    let last = engine.installed(&installed_system(1000)).await?;
    assert_eq!(last.packages.len(), 5);
    assert_eq!(last.packages[0].id, "pkg1000");
    assert_eq!(last.packages[4].id, "pkg1004");
    assert_eq!(last.next_offset, None);
    Ok(())
}

#[tokio::test]
async fn installed_output_accepts_arch_names_and_unicode_versions() -> Result<()> {
    let runner = fixture("_local 1.0-1\n+local 2.0-1\n@local 3.0-1+Δ\n");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner))])?;
    let inventory = engine.installed(&installed_system(0)).await?;
    assert_eq!(
        inventory
            .packages
            .iter()
            .map(|package| (package.name.as_str(), package.version.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            ("+local", Some("2.0-1")),
            ("@local", Some("3.0-1+Δ")),
            ("_local", Some("1.0-1"))
        ]
    );
    Ok(())
}

#[tokio::test]
async fn recorded_pacman_updates_are_parsed_sorted_and_use_cached_query() -> Result<()> {
    let runner = fixture(include_str!("../tests/fixtures/pacman-7.1.0-updates.txt"));
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner.clone()))])?;
    let updates = engine.updates().await?;
    assert_eq!(
        updates
            .packages
            .iter()
            .map(|package| (
                package.name.as_str(),
                package.installed_version.as_str(),
                package.available_version.as_str(),
                package.ignored,
            ))
            .collect::<Vec<_>>(),
        vec![
            ("bash", "5.3.20-1", "5.3.21-1", false),
            ("linux", "6.12.4.arch1-1", "6.12.5.arch1-1", false),
            ("pacman", "7.1.0-1", "7.1.1-1", true),
        ]
    );
    assert!(!updates.truncated);
    assert_eq!(
        runner
            .calls
            .lock()
            .map_err(|_| backend_failure())?
            .as_slice(),
        &[ReadCommand::PacmanUpdates]
    );
    assert_eq!(
        ReadCommand::PacmanUpdates.invocation()?,
        ("/usr/bin/pacman", vec!["-Qu".into()])
    );
    Ok(())
}

#[tokio::test]
async fn pacman_updates_output_is_strict_deduplicated_and_capped() -> Result<()> {
    for output in [
        "not-a-row\n",
        "bash 5.3-1 -> 5.4-1 extra\n",
        "../bash 5.3-1 -> 5.4-1\n",
        "bash 5.3-1 -> 5.4-1\n\nbase 3-2 -> 3-3\n",
        "bash 5.3-1 -> 5.3-1\n",
        "bash 5.3-1 -> 5.4-1 [unknown]\n",
        "bash  5.3-1 -> 5.4-1\n",
        "bash\t5.3-1 -> 5.4-1\n",
        "bash 5.3-1 -> 5.4-1\nbash 5.3-1 -> 5.4-1\n",
        "bash 5.3-1 -> 5.4-1\nbash 5.3-1 -> 5.5-1\n",
        "bash 5.3-1 -> 5.4-1\u{1b}\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(output)))])?;
        assert_eq!(
            engine.updates().await.err().map(|error| error.code),
            Some(ErrorCode::BackendFailure),
            "unexpectedly accepted {output:?}"
        );
    }

    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture("")))])?;
    assert!(engine.updates().await?.packages.is_empty());

    let mut output = String::new();
    for index in (0..MAX_PACKAGE_UPDATES + 5).rev() {
        output.push_str(&format!("pkg{index:04} 1.0-1 -> 2.0-1\n"));
    }
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(&output)))])?;
    let updates = engine.updates().await?;
    assert_eq!(updates.packages.len(), MAX_PACKAGE_UPDATES);
    assert!(updates.truncated);
    assert_eq!(
        updates
            .packages
            .first()
            .map(|package| package.name.as_str()),
        Some("pkg0000")
    );
    assert_eq!(
        updates.packages.last().map(|package| package.name.as_str()),
        Some("pkg0749")
    );
    Ok(())
}

#[tokio::test]
async fn upgrade_preview_tsv_is_parsed_sorted_and_complete() -> Result<()> {
    let runner = preview_fixture(
        "add\tnewpkg\t\t1.0-1\textra\nadd\tbash\t5.3.20-1\t5.3.21-1\tcore\nremove\toldlib\t1.0-1\nreplace\toldlib\tnewpkg\n",
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner))])?;
    let preview = engine.upgrade_preview().await?;
    assert_eq!(
        preview
            .additions
            .iter()
            .map(|item| (
                item.name.as_str(),
                item.installed_version.as_deref(),
                item.available_version.as_str(),
                item.repository.as_str(),
            ))
            .collect::<Vec<_>>(),
        vec![
            ("bash", Some("5.3.20-1"), "5.3.21-1", "core"),
            ("newpkg", None, "1.0-1", "extra"),
        ]
    );
    assert_eq!(
        preview.removals,
        vec![UpgradeRemoval {
            name: "oldlib".into(),
            version: "1.0-1".into(),
        }]
    );
    assert_eq!(
        preview.replacements,
        vec![UpgradeReplacement {
            old_name: "oldlib".into(),
            new_name: "newpkg".into(),
        }]
    );

    let reinstall = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(preview_fixture(
        "add\tbash\t5.3.20-1\t5.3.20-1\tcore\n",
    )))])?;
    assert_eq!(reinstall.upgrade_preview().await?.additions.len(), 1);

    let empty = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(preview_fixture("")))])?;
    let empty = empty.upgrade_preview().await?;
    assert!(empty.additions.is_empty());
    assert!(empty.removals.is_empty());
    assert!(empty.replacements.is_empty());
    Ok(())
}

#[tokio::test]
async fn upgrade_preview_withholds_malformed_or_oversized_plans() -> Result<()> {
    for output in [
        "add\tbash\t1.0\t2.0\n",
        "add\t../bash\t1.0\t2.0\tcore\n",
        "add\tbash\t1.0\t2.0\textra\textra\n",
        "add\tbash\t1.0\t2.0\tcore\n\n",
        "remove\toldlib\t1.0\nreplace\toldlib\tmissing\n",
        "add\tbash\t1.0\t2.0\tcore\nadd\tbash\t2.0\t3.0\textra\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(preview_fixture(
            output,
        )))])?;
        assert_eq!(
            engine.upgrade_preview().await.err().map(|error| error.code),
            Some(ErrorCode::BackendFailure),
            "unexpectedly accepted {output:?}"
        );
    }

    let oversized_version = "v".repeat(257);
    let output = format!("add\tbash\t\t{oversized_version}\tcore\n");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(preview_fixture(
        &output,
    )))])?;
    assert_eq!(
        engine.upgrade_preview().await.err().map(|error| error.code),
        Some(ErrorCode::BackendFailure)
    );

    let mut output = String::new();
    for index in 0..=MAX_UPGRADE_PREVIEW_ITEMS {
        output.push_str(&format!("add\tpkg{index:04}\t\t1.0\tcore\n"));
    }
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(preview_fixture(
        &output,
    )))])?;
    assert_eq!(
        engine.upgrade_preview().await.err().map(|error| error.code),
        Some(ErrorCode::BackendFailure)
    );
    Ok(())
}

#[tokio::test]
async fn upgrade_preview_is_system_only_and_maps_helper_failures() -> Result<()> {
    let flatpak = NativeProvider::flatpak("existing".into(), fixture(""))?;
    let engine = PackageEngine::new(vec![Arc::new(flatpak)])?;
    assert_eq!(
        engine.upgrade_preview().await.err().map(|error| error.code),
        Some(ErrorCode::BackendUnavailable)
    );

    for code in [
        ErrorCode::Busy,
        ErrorCode::BackendUnavailable,
        ErrorCode::ResolutionFailed,
        ErrorCode::BackendFailure,
    ] {
        let runner = Arc::new(FixtureRunner {
            output: Ok(String::new()),
            preview_output: Err(code),
            calls: Mutex::new(Vec::new()),
        });
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner))])?;
        assert_eq!(
            engine.upgrade_preview().await.err().map(|error| error.code),
            Some(code)
        );
    }
    Ok(())
}

#[tokio::test]
async fn pacman_search_metadata_and_literal_command() -> Result<()> {
    let runner = fixture(
        "core/bash 5.3-1 [installed]\n    The GNU shell\nextra/bash-completion 2.16-1\n    Completion for bash\n",
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner.clone()))])?;
    let results = engine.search(&query(Some(PackageSource::System))).await?;
    assert_eq!(results.candidates.len(), 2);
    assert_eq!(results.candidates[0].installed, Some(true));
    assert_eq!(runner.calls.lock().map_err(|_| backend_failure())?.len(), 1);
    let hostile = "--help;$(id).*";
    let (_, args) = ReadCommand::PacmanSearch {
        literal: hostile.into(),
    }
    .invocation()?;
    assert_eq!(args[4], "--");
    assert_eq!(args[5], r"--help;\$\(id\)\.\*");
    let (_, hyphen_args) = ReadCommand::PacmanSearch {
        literal: "-".into(),
    }
    .invocation()?;
    assert_eq!(hyphen_args[5], "[-]");
    let metadata = fixture(
        "Repository      : core\nName            : bash\nVersion         : 5.3-1\nDescription     : The GNU shell\n",
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(metadata))])?;
    assert_eq!(
        engine
            .metadata(PackageSource::System, "core/bash")
            .await?
            .installed,
        None
    );
    Ok(())
}

#[tokio::test]
async fn recorded_flatpak_1_18_local_catalog_is_accepted() -> Result<()> {
    let runner = fixture(include_str!("../tests/fixtures/flatpak-1.18.4-local.txt"));
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak(
        "fixture-local".into(),
        runner,
    )?)])?;
    let package = engine
        .metadata(
            PackageSource::Flatpak,
            "org.example.WaffleTest/x86_64/stable",
        )
        .await?;
    assert_eq!(package.name, "WaffleTest");
    assert_eq!(package.summary, None);
    assert_eq!(package.version, None);
    assert_eq!(package.installed, None);
    Ok(())
}

#[tokio::test]
async fn flatpak_identity_filter_and_metadata() -> Result<()> {
    let runner = fixture(
        "org.gnome.Calculator\tCalculator\tDo maths\t49\tx86_64\tstable\norg.gnome.Editor\tText Editor\tWrite text\t\tx86_64\tstable\n",
    );
    let provider = NativeProvider::flatpak("existing-remote".into(), runner)?;
    let engine = PackageEngine::new(vec![Arc::new(provider)])?;
    let results = engine
        .search(&PackageQuery {
            query: "maths".into(),
            source: Some(PackageSource::Flatpak),
        })
        .await?;
    assert_eq!(results.candidates.len(), 1);
    let item = engine
        .metadata(PackageSource::Flatpak, "org.gnome.Calculator/x86_64/stable")
        .await?;
    assert_eq!(item.origin, "existing-remote");
    assert_eq!(item.installed, None);
    assert_eq!(
        engine
            .metadata(PackageSource::Flatpak, "org.gnome.Missing/x86_64/stable")
            .await
            .err()
            .map(|e| e.code),
        Some(ErrorCode::NotFound)
    );
    Ok(())
}

#[tokio::test]
async fn empty_partial_failed_and_hostile_outputs() -> Result<()> {
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture("")))])?;
    let results = engine.search(&query(None)).await?;
    assert!(results.candidates.is_empty());
    assert_eq!(results.failures.len(), 1);
    assert_eq!(results.failures[0].source, PackageSource::Flatpak);
    for text in [
        "garbage",
        "core/bash 1\n    secret\u{1b}[31m\n",
        "../../bash 1\n    Bad path\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(text)))])?;
        assert_eq!(
            engine
                .search(&query(Some(PackageSource::System)))
                .await
                .err()
                .map(|e| e.code),
            Some(ErrorCode::BackendFailure)
        );
    }
    for code in [
        ErrorCode::Timeout,
        ErrorCode::BackendUnavailable,
        ErrorCode::BackendFailure,
    ] {
        let runner = Arc::new(FixtureRunner {
            output: Err(code),
            preview_output: Err(ErrorCode::BackendUnavailable),
            calls: Mutex::new(Vec::new()),
        });
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner))])?;
        assert_eq!(
            engine
                .search(&query(Some(PackageSource::System)))
                .await
                .err()
                .map(|e| e.code),
            Some(code)
        );
    }
    Ok(())
}

#[tokio::test]
async fn invalid_identifiers_never_reach_backend() -> Result<()> {
    let runner = fixture("");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner.clone()))])?;
    for id in ["core/--help", "../bash", "core/bash;id", "core/bash\n"] {
        assert!(engine.metadata(PackageSource::System, id).await.is_err());
    }
    assert!(
        engine
            .search(&PackageQuery {
                query: "".into(),
                source: None
            })
            .await
            .is_err()
    );
    assert!(
        runner
            .calls
            .lock()
            .map_err(|_| backend_failure())?
            .is_empty()
    );
    Ok(())
}

struct SlowProvider {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
impl Provider for SlowProvider {
    fn source(&self) -> PackageSource {
        PackageSource::System
    }
    fn search<'a>(&'a self, _: &'a str) -> Task<'a, Vec<PackageCandidate>> {
        Box::pin(async {
            self.started.notify_one();
            self.release.notified().await;
            Ok(vec![])
        })
    }
    fn metadata<'a>(&'a self, _: &'a str) -> Task<'a, PackageCandidate> {
        Box::pin(async { Err(unavailable()) })
    }
}

#[tokio::test]
async fn concurrent_queries_are_bounded_and_cancellation_releases_slot() -> Result<()> {
    let provider = Arc::new(SlowProvider {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let engine = Arc::new(PackageEngine::new(vec![provider.clone()])?);
    let task_engine = engine.clone();
    let running = tokio::spawn(async move {
        task_engine
            .search(&query(Some(PackageSource::System)))
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), provider.started.notified())
        .await
        .map_err(|_| backend_failure())?;
    assert_eq!(
        engine.search(&query(None)).await.err().map(|e| e.code),
        Some(ErrorCode::Busy)
    );
    assert_eq!(
        engine
            .installed(&InstalledQuery::default())
            .await
            .err()
            .map(|error| error.code),
        Some(ErrorCode::Busy)
    );
    assert_eq!(
        engine.updates().await.err().map(|e| e.code),
        Some(ErrorCode::Busy)
    );
    assert_eq!(
        engine.upgrade_preview().await.err().map(|e| e.code),
        Some(ErrorCode::Busy)
    );
    running.abort();
    assert!(running.await.is_err());
    provider.release.notify_one();
    assert!(
        engine
            .search(&query(Some(PackageSource::System)))
            .await
            .is_ok()
    );
    Ok(())
}

#[tokio::test]
async fn response_cap_and_duplicate_provider_registration() -> Result<()> {
    let mut output = String::new();
    for n in 0..105 {
        output.push_str(&format!("extra/pkg{n} 1\n    Description\n"));
    }
    let provider = Arc::new(NativeProvider::pacman(fixture(&output)));
    assert!(PackageEngine::new(vec![provider.clone(), provider.clone()]).is_err());
    let engine = PackageEngine::new(vec![provider])?;
    let results = engine.search(&query(Some(PackageSource::System))).await?;
    assert_eq!(results.candidates.len(), 100);
    assert!(results.truncated);
    Ok(())
}

#[cfg(not(target_os = "linux"))]
#[tokio::test]
async fn non_linux_native_execution_fails_closed() {
    let runner = NativeRunner {
        timeout: Duration::from_secs(1),
    };
    assert_eq!(
        runner
            .run(ReadCommand::PacmanSearch {
                literal: "bash".into()
            })
            .await
            .err()
            .map(|e| e.code),
        Some(ErrorCode::BackendUnavailable)
    );
}
