// SPDX-License-Identifier: Apache-2.0
//! Provider-independent package values and validation.
mod validation;
use serde::{Deserialize, Serialize};
pub use validation::*;
use waffle_core::{ErrorCode, Result, WaffleError};

/// Initial package providers. No implicit AUR or Snap support.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    /// Packages in the machine's already-configured pacman repositories.
    System,
    /// Local applications in a selected scope, with an optional existing catalog remote.
    Flatpak,
}

/// Installation namespace; selecting it never grants additional authority.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationScope {
    /// The default machine-wide installation (and all pacman packages).
    #[default]
    System,
    /// The daemon owner's per-user Flatpak installation.
    User,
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
    /// Installation namespace selected by service configuration.
    pub scope: InstallationScope,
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

/// A bounded page of installed items. Each request queries live state anew.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InstalledQuery {
    /// None enumerates both sources with explicit partial-provider failures.
    pub source: Option<PackageSource>,
    /// Zero-based offset in deterministic source/scope/identifier order.
    pub offset: u32,
    /// Page size, from 1 to 100; default 100.
    pub limit: u16,
}

impl Default for InstalledQuery {
    fn default() -> Self {
        Self {
            source: None,
            offset: 0,
            limit: 100,
        }
    }
}

impl InstalledQuery {
    /// Reject invalid page sizes before any backend work.
    pub fn validate(&self) -> Result<()> {
        if !(1..=100).contains(&self.limit) {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Installed page size must be between 1 and 100.",
            ));
        }
        Ok(())
    }
}

/// Installed identity from the local database, independent of a remote catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPackage {
    /// Pacman package name, or Flatpak application/architecture/branch.
    /// Pacman's local database cannot establish a current repository/name ID.
    pub id: String,
    /// Display name, treated as plain text.
    pub name: String,
    /// Installed version, if supplied by the backend.
    pub version: Option<String>,
    /// Provider responsible for the local database.
    pub source: PackageSource,
    /// System or daemon-owner user installation.
    pub scope: InstallationScope,
    /// Recorded Flatpak remote, if known; unknown for installed pacman packages.
    /// A recorded remote name is not a publisher trust endorsement.
    pub origin: Option<String>,
}

/// One page of installed packages and failures from requested providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledResults {
    /// At most the requested number of items.
    pub packages: Vec<InstalledPackage>,
    /// Providers that could not be enumerated; an empty list is not implied.
    pub failures: Vec<ProviderFailure>,
    /// Offset applied to this live enumeration.
    pub offset: u32,
    /// Offset for another page, or none at the end of successful-provider results.
    pub next_offset: Option<u32>,
    /// Number of unique items returned by successful providers before paging.
    pub total: u32,
}

/// An installed Arch package selected for removal by the upgrade resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpgradeRemoval {
    /// Local package name, with no inferred repository.
    pub name: String,
    /// Installed version as reported by pacman.
    pub version: String,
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

/// Apps installed in one scope that declare the specified runtime.
/// Runtime resolution can cross installations. This is a reference list,
/// never an indication that a runtime or extension can safely be removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatpakRuntimeApps {
    /// Exact runtime name/architecture/branch.
    pub id: String,
    /// The installation from which application declarations were read.
    pub scope: InstallationScope,
    /// Unique, sorted application refs without the app/ prefix.
    pub apps: Vec<String>,
    /// More matching declarations were present.
    pub truncated: bool,
}

/// A different app or runtime commit reported by Flatpak's cached update listing.
/// These prefixes are display hints only. They never authorize a deployment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatpakUpdate {
    /// Name/architecture/branch for the ref kind specified by the response.
    pub id: String,
    /// Abbreviated active commit reported by Flatpak.
    pub installed_commit_prefix: String,
    /// Abbreviated commit advertised by the selected remote.
    pub available_commit_prefix: String,
}

/// Updates for a single ref kind visible in one configured Flatpak namespace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatpakUpdates {
    /// The daemon's configured installation scope.
    pub scope: InstallationScope,
    /// The configured remote, shared by every result.
    pub remote: String,
    /// Candidates sorted by their full identifiers within that kind.
    pub packages: Vec<FlatpakUpdate>,
    /// More matches were available than the response limit.
    pub truncated: bool,
}

/// Full identities observed by two separate read-only Flatpak queries.
/// Equality is valid. Different commits do not establish upgrade ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlatpakUpdateInfo {
    /// Name/architecture/branch without the app/ or runtime/ prefix.
    pub id: String,
    /// Installation selected by the daemon.
    pub scope: InstallationScope,
    /// Configured remote, checked against the installed ref's origin.
    pub remote: String,
    /// Full commit reported for the local deployment.
    pub installed_commit: String,
    /// Full commit reported by the selected catalog in cached mode.
    pub available_commit: String,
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
    pub removals: Vec<UpgradeRemoval>,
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
            "A Flatpak identifier must include name, architecture, and branch.",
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
    #[test]
    fn installed_query_defaults_and_wire_bounds() -> std::result::Result<(), serde_json::Error> {
        let query: InstalledQuery = serde_json::from_str("{}")?;
        assert_eq!(query.limit, 100);
        assert_eq!(query.offset, 0);
        assert!(query.validate().is_ok());
        for input in [
            r#"{"offset":-1}"#,
            r#"{"offset":4294967296}"#,
            r#"{"limit":65536}"#,
            r#"{"scope":"root"}"#,
        ] {
            assert!(serde_json::from_str::<InstalledQuery>(input).is_err());
        }
        for limit in [0, 101] {
            assert!(
                InstalledQuery {
                    limit,
                    ..Default::default()
                }
                .validate()
                .is_err()
            );
        }
        Ok(())
    }
}
