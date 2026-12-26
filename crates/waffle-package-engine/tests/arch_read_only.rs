// SPDX-License-Identifier: Apache-2.0
//! Explicitly opt-in tests against real, already-installed Arch backends.
#![cfg(target_os = "linux")]
use std::{sync::Arc, time::Duration};
use waffle_package_engine::{NativeProvider, PackageEngine, process::NativeRunner};
use waffle_system_api::packages::{MAX_PACKAGE_UPDATES, PackageQuery, PackageSource};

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
    let inventory = engine.installed().await?;
    assert!(!inventory.packages.is_empty());
    assert!(inventory.packages.len() <= 1000);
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
#[ignore = "requires WAFFLE_ARCH_INTEGRATION=1 and WAFFLE_TEST_FLATPAK_REMOTE naming an existing system remote"]
async fn flatpak_cached_catalog_then_metadata()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WAFFLE_ARCH_INTEGRATION").as_deref(), Ok("1"));
    let os = std::fs::read_to_string("/etc/os-release")?;
    assert!(
        os.lines()
            .any(|line| line == "ID=arch" || line == "ID=\"arch\"")
    );
    let remote = std::env::var("WAFFLE_TEST_FLATPAK_REMOTE")?;
    let engine = PackageEngine::new(vec![Arc::new(NativeProvider::flatpak(
        remote.clone(),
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
    Ok(())
}
