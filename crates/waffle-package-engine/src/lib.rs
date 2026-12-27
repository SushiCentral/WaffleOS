// SPDX-License-Identifier: Apache-2.0
//! Read-only package engine. No transaction or elevation entry point exists.
mod flatpak_updates;
pub mod process;
mod providers;

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use tokio::sync::Semaphore;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    FlatpakUpdates, InstallationScope, InstalledPackage, InstalledQuery, InstalledResults,
    MAX_PACKAGE_UPDATES, PackageCandidate, PackageQuery, PackageSource, PackageUpdate,
    PackageUpdates, ProviderFailure, SearchResults, UpgradePreview, validate_id,
};

pub use providers::NativeProvider;

/// Object-safe asynchronous boundary used by real and fixture providers.
pub type Task<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// A package source supporting only read operations.
pub trait Provider: Send + Sync {
    /// Provider identity.
    fn source(&self) -> PackageSource;
    /// Search literal text; the engine validates the query first.
    fn search<'a>(&'a self, query: &'a str) -> Task<'a, Vec<PackageCandidate>>;
    /// Read basic metadata for an exact identifier.
    fn metadata<'a>(&'a self, id: &'a str) -> Task<'a, PackageCandidate>;
    /// Enumerate local installed items, independently of remote availability.
    fn installed(&self) -> Task<'_, Vec<InstalledPackage>> {
        Box::pin(async { Err(unavailable()) })
    }
    /// List cached system repository updates when supported by this provider.
    fn updates(&self) -> Task<'_, Vec<PackageUpdate>> {
        Box::pin(async { Err(unavailable()) })
    }
    /// Read app update candidates from a configured remote. No inventory-only fallback.
    fn flatpak_updates(&self) -> Task<'_, FlatpakUpdates> {
        Box::pin(async { Err(unavailable()) })
    }
    /// Resolve a complete read-only upgrade plan from existing local metadata.
    fn upgrade_preview(&self) -> Task<'_, UpgradePreview> {
        Box::pin(async { Err(unavailable()) })
    }
}

/// Coordinates backend work with a single bounded read slot.
pub struct PackageEngine {
    providers: BTreeMap<PackageSource, Arc<dyn Provider>>,
    gate: Semaphore,
}

impl PackageEngine {
    /// Construct with explicit providers; duplicate source registration is rejected.
    pub fn new(providers: Vec<Arc<dyn Provider>>) -> Result<Self> {
        let mut entries = BTreeMap::new();
        for provider in providers {
            if entries.insert(provider.source(), provider).is_some() {
                return Err(WaffleError::new(
                    ErrorCode::InvalidInput,
                    "A package source was registered twice.",
                ));
            }
        }
        Ok(Self {
            providers: entries,
            gate: Semaphore::new(1),
        })
    }

    /// Search both sources or one selected source, returning explicit partial errors.
    pub async fn search(&self, query: &PackageQuery) -> Result<SearchResults> {
        query.validate()?;
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let mut result = SearchResults {
            candidates: Vec::new(),
            failures: Vec::new(),
            truncated: false,
        };
        for source in [PackageSource::System, PackageSource::Flatpak] {
            if query.source.is_some_and(|selected| selected != source) {
                continue;
            }
            let response = match self.providers.get(&source) {
                Some(provider) => provider.search(&query.query).await.and_then(|items| {
                    for item in &items {
                        validate_candidate(item, source)?;
                    }
                    Ok(items)
                }),
                None => Err(unavailable()),
            };
            match response {
                Ok(mut candidates) => result.candidates.append(&mut candidates),
                Err(error) if query.source.is_some() => return Err(error),
                Err(error) => result.failures.push(ProviderFailure { source, error }),
            }
        }
        result
            .candidates
            .sort_by(|a, b| (a.source, a.scope, &a.id).cmp(&(b.source, b.scope, &b.id)));
        result
            .candidates
            .dedup_by(|a, b| a.source == b.source && a.scope == b.scope && a.id == b.id);
        result.truncated = result.candidates.len() > 100;
        result.candidates.truncate(100);
        Ok(result)
    }

    /// Look up an exact package; backend errors remain structured.
    pub async fn metadata(&self, source: PackageSource, id: &str) -> Result<PackageCandidate> {
        validate_id(source, id)?;
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let candidate = self
            .providers
            .get(&source)
            .ok_or_else(unavailable)?
            .metadata(id)
            .await?;
        validate_candidate(&candidate, source)?;
        if candidate.id != id {
            return Err(backend_failure());
        }
        Ok(candidate)
    }

    /// Enumerate installed items using the same bounded read slot as other queries.
    /// Pagination is over live state, not a stable transaction/snapshot cursor.
    pub async fn installed(&self, query: &InstalledQuery) -> Result<InstalledResults> {
        query.validate()?;
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let mut items = Vec::new();
        let mut failures = Vec::new();
        for source in [PackageSource::System, PackageSource::Flatpak] {
            if query.source.is_some_and(|selected| selected != source) {
                continue;
            }
            let response = match self.providers.get(&source) {
                Some(provider) => provider.installed().await.and_then(|mut packages| {
                    for package in &packages {
                        validate_installed(package, source)?;
                    }
                    packages.sort_by(|a, b| (a.scope, &a.id).cmp(&(b.scope, &b.id)));
                    // Pacman must provide exactly one row per name. Flatpak may
                    // repeat a row, but conflicting records are never trusted.
                    if packages.windows(2).any(|pair| {
                        pair[0].scope == pair[1].scope
                            && pair[0].id == pair[1].id
                            && (source == PackageSource::System || pair[0] != pair[1])
                    }) {
                        return Err(backend_failure());
                    }
                    packages.dedup();
                    Ok(packages)
                }),
                None => Err(unavailable()),
            };
            match response {
                Ok(mut packages) => items.append(&mut packages),
                Err(error) if query.source.is_some() => return Err(error),
                Err(error) => failures.push(ProviderFailure { source, error }),
            }
        }
        let total = u32::try_from(items.len()).map_err(|_| backend_failure())?;
        let start = (query.offset as usize).min(items.len());
        let end = start
            .saturating_add(usize::from(query.limit))
            .min(items.len());
        let next_offset = if end < items.len() {
            Some(u32::try_from(end).map_err(|_| backend_failure())?)
        } else {
            None
        };
        Ok(InstalledResults {
            packages: items.drain(start..end).collect(),
            failures,
            offset: query.offset,
            next_offset,
            total,
        })
    }

    /// List updates visible in the cached system repository databases.
    pub async fn updates(&self) -> Result<PackageUpdates> {
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let mut packages = self
            .providers
            .get(&PackageSource::System)
            .ok_or_else(unavailable)?
            .updates()
            .await?;
        if packages.iter().any(|package| {
            !valid_installed_name(&package.name)
                || !valid_package_version(&package.installed_version)
                || !valid_package_version(&package.available_version)
                || package.installed_version == package.available_version
        }) {
            return Err(backend_failure());
        }
        packages.sort_by(|left, right| left.name.cmp(&right.name));
        if packages.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return Err(backend_failure());
        }
        let truncated = packages.len() > MAX_PACKAGE_UPDATES;
        packages.truncate(MAX_PACKAGE_UPDATES);
        Ok(PackageUpdates {
            packages,
            truncated,
        })
    }

    /// Resolve the complete cached-metadata system upgrade plan without applying it.
    pub async fn upgrade_preview(&self) -> Result<UpgradePreview> {
        let _permit = self.gate.try_acquire().map_err(|_| busy())?;
        let preview = self
            .providers
            .get(&PackageSource::System)
            .ok_or_else(unavailable)?
            .upgrade_preview()
            .await?;
        validate_upgrade_preview(preview)
    }
}

/// A deliberately low cap leaves the worst-case serialized response below one MiB.
pub(crate) const MAX_UPGRADE_PREVIEW_ITEMS: usize = 500;

fn validate_upgrade_preview(mut preview: UpgradePreview) -> Result<UpgradePreview> {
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

    preview
        .additions
        .sort_by(|left, right| left.name.cmp(&right.name));
    preview
        .removals
        .sort_by(|left, right| left.name.cmp(&right.name));
    preview.replacements.sort_by(|left, right| {
        (&left.old_name, &left.new_name).cmp(&(&right.old_name, &right.new_name))
    });

    if preview
        .additions
        .windows(2)
        .any(|pair| pair[0].name == pair[1].name)
        || preview
            .removals
            .windows(2)
            .any(|pair| pair[0].name == pair[1].name)
        || preview.replacements.windows(2).any(|pair| {
            pair[0].old_name == pair[1].old_name && pair[0].new_name == pair[1].new_name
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
    Ok(preview)
}

fn validate_installed(item: &InstalledPackage, source: PackageSource) -> Result<()> {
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

fn validate_candidate(item: &PackageCandidate, source: PackageSource) -> Result<()> {
    if item.source != source
        || (source == PackageSource::System && item.scope != InstallationScope::System)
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

fn safe_text(value: &str, limit: usize) -> bool {
    value.len() <= limit && !value.chars().any(char::is_control)
}
fn unavailable() -> WaffleError {
    WaffleError::new(
        ErrorCode::BackendUnavailable,
        "This package source is disabled or unavailable.",
    )
}
fn backend_failure() -> WaffleError {
    WaffleError::new(
        ErrorCode::BackendFailure,
        "The package source returned invalid data or failed.",
    )
}
fn busy() -> WaffleError {
    WaffleError::new(
        ErrorCode::Busy,
        "Another package query is running. Try again shortly.",
    )
}

#[cfg(test)]
mod installed_tests;
#[cfg(test)]
mod tests;
