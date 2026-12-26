// SPDX-License-Identifier: Apache-2.0
//! Read-only package engine. No transaction or elevation entry point exists.
pub mod process;
mod providers;

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use tokio::sync::Semaphore;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    InstallationScope, InstalledPackage, InstalledQuery, InstalledResults, PackageCandidate,
    PackageQuery, PackageSource, ProviderFailure, SearchResults, valid_component, validate_id,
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
                Some(provider) => provider.installed().await.and_then(|packages| {
                    for package in &packages {
                        validate_installed(package, source)?;
                    }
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
        items.sort_by(|a, b| (a.source, a.scope, &a.id).cmp(&(b.source, b.scope, &b.id)));
        items.dedup_by(|a, b| a.source == b.source && a.scope == b.scope && a.id == b.id);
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
}

fn validate_installed(item: &InstalledPackage, source: PackageSource) -> Result<()> {
    let identity_valid = match source {
        PackageSource::System => {
            valid_component(&item.id)
                && item.name == item.id
                && item.scope == InstallationScope::System
                && item.origin.is_none()
                && item.version.is_some()
        }
        PackageSource::Flatpak => validate_id(source, &item.id).is_ok(),
    };
    if item.source != source
        || !identity_valid
        || item.name.is_empty()
        || !safe_text(&item.name, 256)
        || item
            .version
            .as_deref()
            .is_some_and(|s| s.is_empty() || !safe_text(s, 128))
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
