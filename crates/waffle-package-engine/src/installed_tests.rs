// SPDX-License-Identifier: Apache-2.0
use super::*;
use crate::process::{CommandRunner, ReadCommand};
use std::sync::Mutex;
use waffle_system_api::packages::InstallationScope;

struct Fixture {
    output: String,
    calls: Mutex<Vec<ReadCommand>>,
}
impl CommandRunner for Fixture {
    fn run(&self, command: ReadCommand) -> Task<'_, String> {
        Box::pin(async move {
            self.calls
                .lock()
                .map_err(|_| backend_failure())?
                .push(command);
            Ok(self.output.clone())
        })
    }
}
fn fixture(output: &str) -> Arc<Fixture> {
    Arc::new(Fixture {
        output: output.into(),
        calls: Mutex::new(Vec::new()),
    })
}
fn system_query(offset: u32, limit: u16) -> InstalledQuery {
    InstalledQuery {
        source: Some(PackageSource::System),
        offset,
        limit,
    }
}

#[tokio::test]
async fn installed_pacman_identity_and_pages_do_not_invent_repository_origins() -> Result<()> {
    let mut output = String::new();
    for index in (0..205).rev() {
        output.push_str(&format!("pkg{index:03} 1.2-1\n"));
    }
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(&output)))])?;
    let first = engine.installed(&system_query(0, 100)).await?;
    assert_eq!(first.total, 205);
    assert_eq!(first.next_offset, Some(100));
    assert_eq!(first.packages[0].id, "pkg000");
    assert_eq!(first.packages[99].id, "pkg099");
    assert_eq!(first.packages[0].origin, None);
    assert_eq!(first.packages[0].scope, InstallationScope::System);
    assert_eq!(first.packages[0].version.as_deref(), Some("1.2-1"));
    let second = engine.installed(&system_query(100, 100)).await?;
    assert_eq!(second.packages[0].id, "pkg100");
    assert_eq!(second.next_offset, Some(200));
    let last = engine.installed(&system_query(200, 100)).await?;
    assert_eq!(last.packages.len(), 5);
    assert_eq!(last.next_offset, None);
    let beyond = engine.installed(&system_query(u32::MAX, 100)).await?;
    assert!(beyond.packages.is_empty());
    assert_eq!(beyond.next_offset, None);
    Ok(())
}

#[tokio::test]
async fn flatpak_inventory_is_scoped_local_and_independent_of_catalog_remote() -> Result<()> {
    for scope in [InstallationScope::User, InstallationScope::System] {
        let runner = fixture(
            "org.example.App\tExample\t1.0\tx86_64\tstable\told-remote\norg.example.Other\t\t\taarch64\tbeta\t\n",
        );
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak_scoped(
            "selected-remote".into(),
            scope,
            runner.clone(),
        )?)])?;
        let result = engine
            .installed(&InstalledQuery {
                source: Some(PackageSource::Flatpak),
                ..Default::default()
            })
            .await?;
        assert_eq!(result.packages.len(), 2);
        assert_eq!(result.packages[0].scope, scope);
        assert_eq!(result.packages[0].origin.as_deref(), Some("old-remote"));
        assert_eq!(result.packages[1].version, None);
        assert_eq!(result.packages[1].origin, None);
        assert_eq!(result.packages[1].id, "org.example.Other/aarch64/beta");
        assert_eq!(
            *runner.calls.lock().map_err(|_| backend_failure())?,
            vec![ReadCommand::FlatpakInstalled { scope }]
        );
        let (_, arguments) = ReadCommand::FlatpakInstalled { scope }.invocation()?;
        assert_eq!(
            arguments[0],
            if scope == InstallationScope::User {
                "--user"
            } else {
                "--system"
            }
        );
        assert_eq!(arguments[1], "list");
        let (_, arguments) = ReadCommand::FlatpakCatalog {
            scope,
            remote: "selected-remote".into(),
        }
        .invocation()?;
        assert_eq!(
            arguments[0],
            if scope == InstallationScope::User {
                "--user"
            } else {
                "--system"
            }
        );
        assert!(arguments.iter().any(|argument| argument == "--cached"));
    }
    Ok(())
}

#[tokio::test]
async fn invalid_page_limits_never_reach_backend() -> Result<()> {
    let runner = fixture("bash 5.3-1\n");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(runner.clone()))])?;
    for limit in [0, 101, u16::MAX] {
        assert_eq!(
            engine
                .installed(&system_query(0, limit))
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::InvalidInput)
        );
    }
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
async fn local_flatpak_inventory_requires_no_remote_and_does_not_enable_catalog() -> Result<()> {
    let runner = fixture("");
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak_inventory(
        InstallationScope::User,
        runner.clone(),
    ))])?;
    assert!(
        engine
            .installed(&InstalledQuery {
                source: Some(PackageSource::Flatpak),
                ..Default::default()
            })
            .await?
            .packages
            .is_empty()
    );
    assert_eq!(
        engine
            .search(&PackageQuery {
                source: Some(PackageSource::Flatpak),
                query: "app".into()
            })
            .await
            .err()
            .map(|error| error.code),
        Some(ErrorCode::BackendUnavailable)
    );
    assert_eq!(
        *runner.calls.lock().map_err(|_| backend_failure())?,
        vec![ReadCommand::FlatpakInstalled {
            scope: InstallationScope::User
        }]
    );
    Ok(())
}

#[tokio::test]
async fn unavailable_inventory_is_not_reported_as_empty_and_mixed_results_keep_failures()
-> Result<()> {
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(
        "bash 5.3-1\n",
    )))])?;
    let result = engine.installed(&InstalledQuery::default()).await?;
    assert_eq!(result.packages.len(), 1);
    assert_eq!(result.failures.len(), 1);
    assert_eq!(result.failures[0].source, PackageSource::Flatpak);
    assert_eq!(result.failures[0].error.code, ErrorCode::BackendUnavailable);
    assert_eq!(
        engine
            .installed(&InstalledQuery {
                source: Some(PackageSource::Flatpak),
                ..Default::default()
            })
            .await
            .err()
            .map(|error| error.code),
        Some(ErrorCode::BackendUnavailable)
    );
    let empty = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture("")))])?
        .installed(&system_query(0, 100))
        .await?;
    assert!(empty.packages.is_empty());
    assert!(empty.failures.is_empty());
    assert_eq!(empty.total, 0);
    assert_eq!(empty.next_offset, None);
    Ok(())
}

#[tokio::test]
async fn malformed_and_hostile_installed_data_fail_closed() -> Result<()> {
    for output in [
        "bash",
        "bash 1 extra\n",
        "../bash 1\n",
        "bash \u{1b}[31m\n",
        "bash 1\n\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(fixture(output)))])?;
        assert_eq!(
            engine
                .installed(&system_query(0, 100))
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendFailure)
        );
    }
    for output in [
        "org.example.App\tApp\t1\tx86_64\tstable\n",
        "../App\tApp\t1\tx86_64\tstable\tremote\n",
        "org.example.App\tApp\t1\tx86_64\tstable\tbad\u{1b}remote\n",
    ] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak(
            "remote".into(),
            fixture(output),
        )?)])?;
        assert_eq!(
            engine
                .installed(&InstalledQuery {
                    source: Some(PackageSource::Flatpak),
                    ..Default::default()
                })
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::BackendFailure)
        );
    }
    Ok(())
}

#[tokio::test]
async fn mixed_inventory_pages_across_sources_and_reports_bad_records() -> Result<()> {
    let row = "org.example.App\tExample\t1.0\tx86_64\tstable\tlocal\n";
    let engine = PackageEngine::new(vec![
        Arc::new(NativeProvider::flatpak_inventory(
            InstallationScope::User,
            fixture(&row.repeat(2)),
        )),
        Arc::new(NativeProvider::pacman(fixture("z-last 2\n+local 1\n"))),
    ])?;
    let mut page = InstalledQuery {
        limit: 2,
        ..Default::default()
    };
    let first = engine.installed(&page).await?;
    assert!(first.failures.is_empty());
    assert_eq!(first.total, 3);
    assert_eq!(first.packages[0].id, "+local");
    assert_eq!(first.packages[1].id, "z-last");
    assert_eq!(first.next_offset, Some(2));
    page.offset = 2;
    let last = engine.installed(&page).await?;
    assert_eq!(last.packages.len(), 1);
    assert_eq!(last.packages[0].scope, InstallationScope::User);
    assert_eq!(last.packages[0].id, "org.example.App/x86_64/stable");
    assert_eq!(last.next_offset, None);

    let engine = PackageEngine::new(vec![
        Arc::new(NativeProvider::flatpak_inventory(
            InstallationScope::User,
            fixture(&format!("{row}{}", row.replace("1.0", "1.1"))),
        )),
        Arc::new(NativeProvider::pacman(fixture("bash 1\n"))),
    ])?;
    let partial = engine.installed(&InstalledQuery::default()).await?;
    assert_eq!(partial.total, 1);
    assert_eq!(partial.packages[0].id, "bash");
    assert_eq!(partial.failures.len(), 1);
    assert_eq!(partial.failures[0].source, PackageSource::Flatpak);
    assert_eq!(partial.failures[0].error.code, ErrorCode::BackendFailure);
    Ok(())
}
