// SPDX-License-Identifier: Apache-2.0
//! Explicitly opt-in tests against real, already-installed Arch backends.
#![cfg(target_os = "linux")]
use std::{sync::Arc, time::Duration};
use waffle_package_engine::{NativeProvider, PackageEngine, process::NativeRunner};
use waffle_system_api::packages::{
    InstallationScope, InstalledQuery, MAX_PACKAGE_UPDATES, PackageQuery, PackageSource,
};

#[tokio::test]
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 in an Arch VM with existing pacman sync databases"]
async fn pacman_search_then_exact_metadata() -> std::result::Result<(), Box<dyn std::error::Error>>
{
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    let os = std::fs::read_to_string("/etc/os-release")?;
    assert!(
        os.lines()
            .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(Arc::new(
        NativeRunner {
            timeout: Duration::from_secs(5),
        },
    )))])?;
    let results = engine
        .search(&PackageQuery {
            query: "bash".into(),
            source: Some(PackageSource::System),
        })
        .await?;
    let candidate = results
        .candidates
        .iter()
        .find(|item| item.name == "bash")
        .ok_or("bash missing from existing sync databases")?;
    assert_eq!(
        engine
            .metadata(PackageSource::System, &candidate.id)
            .await?
            .id,
        candidate.id
    );
    let inventory = engine
        .installed(&InstalledQuery {
            source: Some(PackageSource::System),
            limit: 10,
            ..Default::default()
        })
        .await?;
    assert!(!inventory.packages.is_empty());
    assert!(inventory.packages.len() <= 10);
    assert!(inventory.total >= inventory.packages.len() as u32);
    assert!(
        inventory
            .packages
            .iter()
            .all(|package| package.scope == InstallationScope::System
                && package.origin.is_none()
                && package.version.is_some())
    );
    if let Some(offset) = inventory.next_offset {
        let next = engine
            .installed(&InstalledQuery {
                source: Some(PackageSource::System),
                limit: 10,
                offset,
            })
            .await?;
        assert!(!next.packages.is_empty());
        assert!(next.packages.iter().all(|package| {
            inventory
                .packages
                .iter()
                .all(|previous| previous.id != package.id)
        }));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 in an Arch VM"]
async fn pacman_installed_inventory_is_sorted_and_capped()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    let os = std::fs::read_to_string("/etc/os-release")?;
    assert!(
        os.lines()
            .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(Arc::new(
        NativeRunner {
            timeout: Duration::from_secs(5),
        },
    )))])?;
    let inventory = engine
        .installed(&InstalledQuery {
            source: Some(PackageSource::System),
            ..Default::default()
        })
        .await?;
    assert!(!inventory.packages.is_empty());
    assert!(inventory.packages.len() <= 100);
    assert_eq!(
        inventory.next_offset,
        (inventory.total > 100).then_some(100)
    );
    assert!(
        inventory
            .packages
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 in an Arch VM with existing pacman sync databases"]
async fn pacman_cached_updates_are_sorted_and_capped()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    let os = std::fs::read_to_string("/etc/os-release")?;
    assert!(
        os.lines()
            .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
    );
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::pacman(Arc::new(
        NativeRunner {
            timeout: Duration::from_secs(5),
        },
    )))])?;
    let updates = engine.updates().await?;
    assert!(updates.packages.len() <= MAX_PACKAGE_UPDATES);
    assert!(
        updates
            .packages
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 and WAFFLE_TEST_FLATPAK_REMOTE naming an existing remote in the selected scope"]
async fn flatpak_cached_catalog_then_metadata()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    let os = std::fs::read_to_string("/etc/os-release")?;
    assert!(
        os.lines()
            .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
    );
    let remote = std::env::var("WAFFLE_TEST_FLATPAK_REMOTE")?;
    let scope = match std::env::var("WAFFLE_TEST_FLATPAK_SCOPE").as_deref() {
        Err(_) | Ok("system") => InstallationScope::System,
        Ok("user") => InstallationScope::User,
        _ => return Err("Invalid Flatpak integration scope".into()),
    };
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak_scoped(
        remote.clone(),
        scope,
        Arc::new(NativeRunner {
            timeout: Duration::from_secs(5),
        }),
    )?)])?;
    let results = engine
        .search(&PackageQuery {
            query: "org".into(),
            source: Some(PackageSource::Flatpak),
        })
        .await?;
    assert!(
        results.failures.is_empty(),
        "Selected Flatpak catalog failed: {:?}",
        results.failures
    );
    let candidate = results
        .candidates
        .first()
        .ok_or("No matching cached applications in selected remote")?;
    assert_eq!(candidate.origin, remote);
    assert_eq!(candidate.source, PackageSource::Flatpak);
    let metadata = engine
        .metadata(PackageSource::Flatpak, &candidate.id)
        .await?;
    assert_eq!(metadata.id, candidate.id);
    assert_eq!(metadata.origin, remote);
    assert_eq!(metadata.source, PackageSource::Flatpak);
    assert_eq!(candidate.scope, scope);
    assert_eq!(metadata.scope, scope);
    Ok(())
}

#[tokio::test]
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 on Arch with Flatpak installed; changes no packages or remotes"]
async fn flatpak_installed_scopes() -> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    for scope in [InstallationScope::System, InstallationScope::User] {
        let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak_inventory(
            scope,
            Arc::new(NativeRunner {
                timeout: Duration::from_secs(5),
            }),
        ))])?;
        let result = engine
            .installed(&InstalledQuery {
                source: Some(PackageSource::Flatpak),
                ..Default::default()
            })
            .await?;
        assert!(result.failures.is_empty());
        assert!(
            result
                .packages
                .iter()
                .all(|item| item.source == PackageSource::Flatpak && item.scope == scope)
        );
    }
    Ok(())
}
