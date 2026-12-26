// SPDX-License-Identifier: Apache-2.0
//! Provider-independent package values and validation.
use serde::{Deserialize, Serialize};
use waffle_core::{ErrorCode, Result, WaffleError};

/// Initial package providers. No implicit AUR or Snap support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    /// Packages in the machine's already-configured pacman repositories.
    System,
    /// Applications from one explicitly configured existing system Flatpak remote.
    Flatpak,
}

/// Literal, bounded search; the public API does not accept backend options or regexes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageQuery {
    /// 1..=128 UTF-8 bytes without control characters or surrounding whitespace.
    pub query: String,
    /// None requests both sources and reports individual failures.
    pub source: Option<PackageSource>,
}

impl PackageQuery {
    /// Validate before any provider work.
    pub fn validate(&self) -> Result<()> {
        if self.query.is_empty()
            || self.query.len() > 128
            || self.query.trim() != self.query
            || self.query.chars().any(char::is_control)
        {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Search text must contain 1 to 128 bytes with no control characters or surrounding spaces.",
            ));
        }
        Ok(())
    }
}

/// Basic metadata, with source/trust boundary preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageCandidate {
    /// Stable within the provider: repository/name or application/architecture/branch.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Plain-text description, not markup.
    pub summary: Option<String>,
    /// Backend source.
    pub source: PackageSource,
    /// Repository version if provided; may be absent for Flatpak.
    pub version: Option<String>,
    /// None means installation state was not queried.
    pub installed: Option<bool>,
    /// Existing pacman repository or configured Flatpak remote; not a trust endorsement.
    pub origin: String,
}

/// Provider-specific failure; clients must display partial results honestly.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderFailure {
    /// Failing source.
    pub source: PackageSource,
    /// Safe failure detail.
    pub error: WaffleError,
}

/// Search returns at most 100 candidates, with deterministic source ordering.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchResults {
    /// Matching entries.
    pub candidates: Vec<PackageCandidate>,
    /// Explicit failures, including disabled providers.
    pub failures: Vec<ProviderFailure>,
    /// More results existed than the response cap.
    pub truncated: bool,
}

/// A package recorded in the local Arch package database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackage {
    /// Local package name, with no inferred repository.
    pub name: String,
    /// Installed version as reported by pacman.
    pub version: String,
}

/// The first 1,000 installed packages in package-name order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackages {
    /// Installed package names and versions.
    pub packages: Vec<InstalledPackage>,
    /// More installed packages exist than fit in this response.
    pub truncated: bool,
}

/// Maximum number of updates in one response, including room for escaped versions.
pub const MAX_PACKAGE_UPDATES: usize = 750;

/// A newer version found in Arch's cached repository databases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageUpdate {
    /// Name of the installed package.
    pub name: String,
    /// Version in the local package database.
    pub installed_version: String,
    /// Newer version from the cached repository data.
    pub available_version: String,
    /// Whether pacman marks this update as ignored by its configuration.
    pub ignored: bool,
}

/// Cached updates in package-name order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageUpdates {
    /// Update candidates from the existing cache, which may be stale.
    pub packages: Vec<PackageUpdate>,
    /// More candidates exist than fit in this response.
    pub truncated: bool,
}

/// Package selected for the add side of a full upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpgradeAddition {
    /// Package name selected by the resolver.
    pub name: String,
    /// Current version, or none for a newly installed name.
    pub installed_version: Option<String>,
    /// Version selected from a cached repository.
    pub available_version: String,
    /// Repository that supplies the selected version.
    pub repository: String,
}

/// A resolver-selected replacement relating a removal to an addition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpgradeReplacement {
    /// Installed name that the preview removes.
    pub old_name: String,
    /// Repository package that replaces it.
    pub new_name: String,
}

/// Complete, advisory package changes resolved against local cached metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpgradePreview {
    /// Upgrades and new packages, including dependencies, sorted by name.
    pub additions: Vec<UpgradeAddition>,
    /// Installed packages the resolver would remove, sorted by name.
    pub removals: Vec<InstalledPackage>,
    /// Explicit package replacements sorted by old and new name.
    pub replacements: Vec<UpgradeReplacement>,
}

/// Reject paths, options, shell syntax and ambiguous identities before invoking a backend.
pub fn validate_id(source: PackageSource, id: &str) -> Result<()> {
    let segments: Vec<_> = id.split('/').collect();
    let count = match source {
        PackageSource::System => 2,
        PackageSource::Flatpak => 3,
    };
    if id.len() > 384 || segments.len() != count || segments.iter().any(|s| !valid_component(s)) {
        return Err(WaffleError::new(
            ErrorCode::InvalidInput,
            "Invalid package identifier for the selected source.",
        ));
    }
    if source == PackageSource::Flatpak
        && (segments[0].split('.').count() < 3 || segments[0].split('.').any(str::is_empty))
    {
        return Err(WaffleError::new(
            ErrorCode::InvalidInput,
            "A Flatpak identifier must include application, architecture, and branch.",
        ));
    }
    Ok(())
}

/// Conservative package identifier component accepted by this initial slice.
pub fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
        && value != "."
        && value != ".."
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers_and_search_boundaries() {
        for id in [
            "",
            "--help",
            "core/../bash",
            "core/--help",
            "core/bash;id",
            "core/$(id)",
            "core/bash\n",
        ] {
            assert!(validate_id(PackageSource::System, id).is_err());
        }
        assert!(validate_id(PackageSource::System, "core/bash").is_ok());
        assert!(validate_id(PackageSource::Flatpak, "org.gnome.Calculator/x86_64/stable").is_ok());
        for query in ["".into(), " ".into(), "a\n".into(), "a".repeat(129)] {
            assert!(
                PackageQuery {
                    query,
                    source: None
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            PackageQuery {
                query: "$(echo harmless)".into(),
                source: None
            }
            .validate()
            .is_ok()
        );
    }
}
