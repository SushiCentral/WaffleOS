// SPDX-License-Identifier: Apache-2.0
use super::*;
#[cfg(not(target_os = "linux"))]
use crate::process::NativeRunner;
use crate::process::{CommandRunner, ReadCommand};
use std::{sync::Mutex, time::Duration};

struct FixtureRunner {
    output: std::result::Result<String, ErrorCode>,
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
}
fn fixture(output: &str) -> Arc<FixtureRunner> {
    Arc::new(FixtureRunner {
        output: Ok(output.into()),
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
