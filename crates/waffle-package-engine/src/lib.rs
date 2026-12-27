// SPDX-License-Identifier: Apache-2.0
//! Read-only package engine. No transaction or elevation entry point exists.
mod flatpak_runtime_apps;
mod flatpak_updates;
pub mod process;
mod providers;

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use tokio::sync::Semaphore;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    FlatpakRuntimeApps, FlatpakUpdateInfo, FlatpakUpdates, InstalledPackage, InstalledQuery,
    InstalledResults, MAX_PACKAGE_UPDATES, MAX_SEARCH_RESULTS, MAX_UPGRADE_PREVIEW_ITEMS,
    PackageCandidate, PackageQuery, PackageSource, PackageUpdate, PackageUpdates, ProviderFailure,
    SearchResults, UpgradePreview, valid_package_update, validate_candidate, validate_id,
    validate_installed, validate_upgrade_preview,
};

pub use providers::NativeProvider;

/// The daemon selects one ref kind per operation. It is never a command string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(target_os = "linux", serde(rename_all = "snake_case"))]
pub enum FlatpakKind {
    /// A desktop application.
    App,
    /// A runtime, including installed extensions reported by Flatpak.
    Runtime,
}

impl FlatpakKind {
    /// Prefix used in a fully qualified Flatpak ref.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::App => "app/",
            Self::Runtime => "runtime/",
        }
    }

    fn filter(self) -> &'static str {
        match self {
            Self::App => "--app",
            Self::Runtime => "--runtime",
        }
    }
}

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
    /// Read direct app declarations from the local Flatpak inventory.
    fn flatpak_runtime_apps<'a>(&'a self, _id: &'a str) -> Task<'a, FlatpakRuntimeApps> {
        Box::pin(async { Err(unavailable()) })
    }
    /// Compare installed and catalog commits for a single deployed ref.
    fn flatpak_update_info<'a>(
        &'a self,
        _kind: FlatpakKind,
        _id: &'a str,
    ) -> Task<'a, FlatpakUpdateInfo> {
        Box::pin(async { Err(unavailable()) })
    }
    /// Read app or runtime update candidates from a configured remote. No inventory-only fallback.
    fn flatpak_updates(&self, _kind: FlatpakKind) -> Task<'_, FlatpakUpdates> {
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
        result.truncated = result.candidates.len() > MAX_SEARCH_RESULTS;
        result.candidates.truncate(MAX_SEARCH_RESULTS);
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
        if !packages.iter().all(valid_package_update) {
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
        let mut preview = self
            .providers
            .get(&PackageSource::System)
            .ok_or_else(unavailable)?
            .upgrade_preview()
            .await?;
        if preview.additions.len() + preview.removals.len() + preview.replacements.len()
            > MAX_UPGRADE_PREVIEW_ITEMS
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

        validate_upgrade_preview(&preview)?;
        Ok(preview)
    }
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
