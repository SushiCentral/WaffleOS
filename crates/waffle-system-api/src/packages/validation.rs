// SPDX-License-Identifier: Apache-2.0
//! Shared identity and size invariants for providers and client replies.
use super::{
    FlatpakUpdate, FlatpakUpdateInfo, InstallationScope, InstalledPackage, PackageCandidate,
    PackageSource, PackageUpdate, UpgradePreview, validate_id,
};
use waffle_core::{ErrorCode, Result, WaffleError};

/// Maximum combined search results across all providers.
pub const MAX_SEARCH_RESULTS: usize = 100;

/// A configured remote is a name, never a path, URL, or option.
pub fn valid_remote(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Flatpak displays abbreviated lowercase commit IDs in native listings.
pub fn valid_commit_prefix(text: &str) -> bool {
    (12..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An exact commit identity, as opposed to the prefix used in a list.
pub fn valid_flatpak_commit(value: &str) -> bool {
    value.len() == 64 && valid_commit_prefix(value)
}

/// Validate a bounded, deterministic local runtime reference list.
pub fn valid_runtime_apps(result: &super::FlatpakRuntimeApps, runtime: &str) -> bool {
    result.id == runtime
        && validate_id(PackageSource::Flatpak, runtime).is_ok()
        && result.apps.len() <= super::MAX_PACKAGE_UPDATES
        && (!result.truncated || result.apps.len() == super::MAX_PACKAGE_UPDATES)
        && result.apps.is_sorted_by(|a, b| a < b)
        && result
            .apps
            .iter()
            .all(|id| validate_id(PackageSource::Flatpak, id).is_ok())
}

/// Verify a comparison is complete and belongs to the requested ref.
pub fn valid_flatpak_info(item: &FlatpakUpdateInfo, id: &str) -> bool {
    item.id == id
        && validate_id(PackageSource::Flatpak, id).is_ok()
        && valid_remote(&item.remote)
        && valid_flatpak_commit(&item.installed_commit)
        && valid_flatpak_commit(&item.available_commit)
}

/// The display prefixes must distinguish the two versions of this exact ref.
pub fn valid_flatpak_update(item: &FlatpakUpdate) -> bool {
    let active = &item.installed_commit_prefix;
    let available = &item.available_commit_prefix;
    validate_id(PackageSource::Flatpak, &item.id).is_ok()
        && valid_commit_prefix(active)
        && valid_commit_prefix(available)
        && !active.starts_with(available)
        && !available.starts_with(active)
}

/// Check one cached pacman update without attempting to order versions.
pub fn valid_package_update(package: &PackageUpdate) -> bool {
    valid_installed_name(&package.name)
        && valid_package_version(&package.installed_version)
        && valid_package_version(&package.available_version)
        && package.installed_version != package.available_version
}

/// A deliberately low cap leaves the worst-case serialized response below one MiB.
pub const MAX_UPGRADE_PREVIEW_ITEMS: usize = 500;

/// Check all rows and cross-references of an already sorted resolver result.
pub fn validate_upgrade_preview(preview: &UpgradePreview) -> Result<()> {
    let item_count = preview
        .additions
        .len()
        .checked_add(preview.removals.len())
        .and_then(|count| count.checked_add(preview.replacements.len()))
        .ok_or_else(backend_failure)?;
    if item_count > MAX_UPGRADE_PREVIEW_ITEMS
        || preview.additions.iter().any(|addition| {
            !valid_installed_name(&addition.name)
                || !valid_package_version(&addition.available_version)
                || addition
                    .installed_version
                    .as_deref()
                    .is_some_and(|version| !valid_package_version(version))
                || !valid_installed_name(&addition.repository)
        })
        || preview.removals.iter().any(|package| {
            !valid_installed_name(&package.name) || !valid_package_version(&package.version)
        })
        || preview.replacements.iter().any(|replacement| {
            !valid_installed_name(&replacement.old_name)
                || !valid_installed_name(&replacement.new_name)
                || replacement.old_name == replacement.new_name
        })
    {
        return Err(backend_failure());
    }

    if preview
        .additions
        .windows(2)
        .any(|pair| pair[0].name >= pair[1].name)
        || preview
            .removals
            .windows(2)
            .any(|pair| pair[0].name >= pair[1].name)
        || preview.replacements.windows(2).any(|pair| {
            (&pair[0].old_name, &pair[0].new_name) >= (&pair[1].old_name, &pair[1].new_name)
        })
        || preview.additions.iter().any(|addition| {
            preview
                .removals
                .binary_search_by(|package| package.name.cmp(&addition.name))
                .is_ok()
        })
        || preview.replacements.iter().any(|replacement| {
            preview
                .removals
                .binary_search_by(|package| package.name.cmp(&replacement.old_name))
                .is_err()
                || preview
                    .additions
                    .binary_search_by(|addition| addition.name.cmp(&replacement.new_name))
                    .is_err()
        })
    {
        return Err(backend_failure());
    }
    Ok(())
}

/// Validate the local identity and display fields for one source.
pub fn validate_installed(item: &InstalledPackage, source: PackageSource) -> Result<()> {
    let identity_valid = match source {
        PackageSource::System => {
            valid_installed_name(&item.id)
                && item.name == item.id
                && item.scope == InstallationScope::System
                && item.origin.is_none()
                && item.version.as_deref().is_some_and(valid_package_version)
        }
        PackageSource::Flatpak => {
            validate_id(source, &item.id).is_ok()
                && item
                    .version
                    .as_deref()
                    .is_none_or(|s| !s.is_empty() && safe_text(s, 128))
        }
    };
    if item.source != source
        || !identity_valid
        || item.name.is_empty()
        || !safe_text(&item.name, 256)
        || item
            .origin
            .as_deref()
            .is_some_and(|s| s.is_empty() || !safe_text(s, 128))
    {
        return Err(backend_failure());
    }
    Ok(())
}

/// Check one catalog identity and its bounded display fields.
pub fn validate_candidate(item: &PackageCandidate, source: PackageSource) -> Result<()> {
    if item.source != source
        || (source == PackageSource::System
            && (item.scope != InstallationScope::System
                || item
                    .id
                    .split_once('/')
                    .is_none_or(|(repo, name)| repo != item.origin || name != item.name)))
        || (source == PackageSource::Flatpak && !valid_remote(&item.origin))
        || validate_id(source, &item.id).is_err()
        || !safe_text(&item.name, 256)
        || item.name.is_empty()
        || !safe_text(&item.origin, 128)
        || item.origin.is_empty()
        || item.summary.as_deref().is_some_and(|s| !safe_text(s, 2048))
        || item.version.as_deref().is_some_and(|s| !safe_text(s, 128))
    {
        return Err(backend_failure());
    }
    Ok(())
}

fn valid_installed_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|first| first != b'-' && first != b'.')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@._+-".contains(&byte))
}

fn valid_package_version(value: &str) -> bool {
    !value.is_empty() && safe_text(value, 256) && !value.chars().any(char::is_whitespace)
}

pub(crate) fn safe_text(value: &str, limit: usize) -> bool {
    value.len() <= limit && !value.chars().any(char::is_control)
}

fn backend_failure() -> WaffleError {
    WaffleError::new(
        ErrorCode::BackendFailure,
        "The package source returned invalid data or failed.",
    )
}
