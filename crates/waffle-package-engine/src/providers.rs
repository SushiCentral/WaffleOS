// SPDX-License-Identifier: Apache-2.0
use crate::{
    Provider, Task, backend_failure,
    process::{CommandRunner, ReadCommand},
    unavailable, validate_candidate, validate_installed,
};
use std::sync::Arc;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    InstallationScope, InstalledPackage, PackageCandidate, PackageSource, validate_id,
};

/// Native read-only provider, with an injectable command boundary.
pub struct NativeProvider {
    source: PackageSource,
    remote: Option<String>,
    scope: InstallationScope,
    runner: Arc<dyn CommandRunner>,
}

impl NativeProvider {
    /// Enumerate a local Flatpak installation without requiring a catalog remote.
    /// Search/metadata remain unavailable until a remote is explicitly selected.
    pub fn flatpak_inventory(scope: InstallationScope, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            source: PackageSource::Flatpak,
            remote: None,
            scope,
            runner,
        }
    }
    /// Pacman adapter for current configured repositories, without refresh or mutation.
    pub fn pacman(runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            source: PackageSource::System,
            remote: None,
            scope: InstallationScope::System,
            runner,
        }
    }
    /// Flatpak adapter for an existing system remote; never adds/enables remotes.
    pub fn flatpak(remote: String, runner: Arc<dyn CommandRunner>) -> Result<Self> {
        Self::flatpak_scoped(remote, InstallationScope::System, runner)
    }
    /// Flatpak adapter for one explicit installation scope and an existing remote.
    pub fn flatpak_scoped(
        remote: String,
        scope: InstallationScope,
        runner: Arc<dyn CommandRunner>,
    ) -> Result<Self> {
        if !waffle_config::valid_remote(&remote) {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Invalid configured Flatpak remote.",
            ));
        }
        Ok(Self {
            source: PackageSource::Flatpak,
            remote: Some(remote),
            scope,
            runner,
        })
    }
    async fn catalog(&self) -> Result<Vec<PackageCandidate>> {
        let remote = self.remote.as_ref().ok_or_else(unavailable)?;
        let output = self
            .runner
            .run(ReadCommand::FlatpakCatalog {
                remote: remote.clone(),
                scope: self.scope,
            })
            .await?;
        parse_flatpak(&output, remote, self.scope)
    }
}

impl Provider for NativeProvider {
    fn source(&self) -> PackageSource {
        self.source
    }
    fn search<'a>(&'a self, query: &'a str) -> Task<'a, Vec<PackageCandidate>> {
        Box::pin(async move {
            match self.source {
                PackageSource::System => {
                    let output = self
                        .runner
                        .run(ReadCommand::PacmanSearch {
                            literal: query.into(),
                        })
                        .await?;
                    parse_pacman_search(&output)
                }
                PackageSource::Flatpak => {
                    let needle = query.to_lowercase();
                    Ok(self
                        .catalog()
                        .await?
                        .into_iter()
                        .filter(|item| {
                            item.id.to_lowercase().contains(&needle)
                                || item.name.to_lowercase().contains(&needle)
                                || item
                                    .summary
                                    .as_deref()
                                    .unwrap_or_default()
                                    .to_lowercase()
                                    .contains(&needle)
                        })
                        .collect())
                }
            }
        })
    }
    fn metadata<'a>(&'a self, id: &'a str) -> Task<'a, PackageCandidate> {
        Box::pin(async move {
            validate_id(self.source, id)?;
            match self.source {
                PackageSource::System => {
                    let output = self
                        .runner
                        .run(ReadCommand::PacmanMetadata { id: id.into() })
                        .await?;
                    parse_pacman_metadata(&output, id)
                }
                PackageSource::Flatpak => self
                    .catalog()
                    .await?
                    .into_iter()
                    .find(|item| item.id == id)
                    .ok_or_else(|| {
                        WaffleError::new(
                            ErrorCode::NotFound,
                            "This application was not found in the configured remote.",
                        )
                    }),
            }
        })
    }
    fn installed(&self) -> Task<'_, Vec<InstalledPackage>> {
        Box::pin(async move {
            match self.source {
                PackageSource::System => {
                    parse_pacman_installed(&self.runner.run(ReadCommand::PacmanInstalled).await?)
                }
                PackageSource::Flatpak => parse_flatpak_installed(
                    &self
                        .runner
                        .run(ReadCommand::FlatpakInstalled { scope: self.scope })
                        .await?,
                    self.scope,
                ),
            }
        })
    }
}

fn parse_pacman_search(output: &str) -> Result<Vec<PackageCandidate>> {
    let mut result = Vec::new();
    let mut lines = output.lines().peekable();
    while let Some(header) = lines.next() {
        if header.is_empty() {
            continue;
        }
        let mut fields = header.split_whitespace();
        let id = fields.next().ok_or_else(backend_failure)?;
        let version = fields.next().ok_or_else(backend_failure)?;
        let (origin, name) = id.split_once('/').ok_or_else(backend_failure)?;
        let mut description = Vec::new();
        while lines.peek().is_some_and(|line| line.starts_with("    ")) {
            if let Some(line) = lines.next() {
                description.push(line.trim());
            }
        }
        if description.is_empty() {
            return Err(backend_failure());
        }
        let summary = Some(description.join(" "));
        let candidate = PackageCandidate {
            id: id.into(),
            name: name.into(),
            summary,
            source: PackageSource::System,
            scope: InstallationScope::System,
            version: Some(version.into()),
            installed: Some(header.contains("[installed")),
            origin: origin.into(),
        };
        validate_candidate(&candidate, PackageSource::System)?;
        result.push(candidate);
    }
    Ok(result)
}

fn parse_pacman_metadata(output: &str, expected: &str) -> Result<PackageCandidate> {
    let mut fields = std::collections::BTreeMap::new();
    for line in output.lines() {
        if let Some((key, value)) = line.split_once(':') {
            fields.insert(key.trim(), value.trim());
        }
    }
    let origin = *fields.get("Repository").ok_or_else(backend_failure)?;
    let name = *fields.get("Name").ok_or_else(backend_failure)?;
    let version = *fields.get("Version").ok_or_else(backend_failure)?;
    let candidate = PackageCandidate {
        id: format!("{origin}/{name}"),
        name: name.into(),
        summary: fields.get("Description").map(|s| (*s).into()),
        source: PackageSource::System,
        scope: InstallationScope::System,
        version: Some(version.into()),
        installed: None,
        origin: origin.into(),
    };
    validate_candidate(&candidate, PackageSource::System)?;
    if candidate.id != expected {
        return Err(backend_failure());
    }
    Ok(candidate)
}

fn parse_flatpak(
    output: &str,
    remote: &str,
    scope: InstallationScope,
) -> Result<Vec<PackageCandidate>> {
    let mut result = Vec::new();
    for line in output.lines().filter(|line| !line.is_empty()) {
        let columns: Vec<_> = line.split('\t').collect();
        if columns.len() != 6 {
            return Err(backend_failure());
        }
        let candidate = PackageCandidate {
            id: format!("{}/{}/{}", columns[0], columns[4], columns[5]),
            name: if columns[1].is_empty() {
                columns[0]
            } else {
                columns[1]
            }
            .into(),
            summary: (!columns[2].is_empty()).then(|| columns[2].into()),
            source: PackageSource::Flatpak,
            scope,
            version: (!columns[3].is_empty()).then(|| columns[3].into()),
            installed: None,
            origin: remote.into(),
        };
        validate_candidate(&candidate, PackageSource::Flatpak)?;
        result.push(candidate);
    }
    Ok(result)
}

fn parse_pacman_installed(output: &str) -> Result<Vec<InstalledPackage>> {
    let mut result = Vec::new();
    for line in output.lines() {
        let columns: Vec<_> = line.split_whitespace().collect();
        if columns.len() != 2 {
            return Err(backend_failure());
        }
        let package = InstalledPackage {
            id: columns[0].into(),
            name: columns[0].into(),
            version: Some(columns[1].into()),
            source: PackageSource::System,
            scope: InstallationScope::System,
            origin: None,
        };
        validate_installed(&package, PackageSource::System)?;
        result.push(package);
    }
    Ok(result)
}

fn parse_flatpak_installed(
    output: &str,
    scope: InstallationScope,
) -> Result<Vec<InstalledPackage>> {
    let mut result = Vec::new();
    for line in output.lines() {
        let columns: Vec<_> = line.split('\t').collect();
        if columns.len() != 6 {
            return Err(backend_failure());
        }
        let package = InstalledPackage {
            id: format!("{}/{}/{}", columns[0], columns[3], columns[4]),
            name: if columns[1].is_empty() {
                columns[0]
            } else {
                columns[1]
            }
            .into(),
            version: (!columns[2].is_empty()).then(|| columns[2].into()),
            source: PackageSource::Flatpak,
            scope,
            origin: (!columns[5].is_empty()).then(|| columns[5].into()),
        };
        validate_installed(&package, PackageSource::Flatpak)?;
        result.push(package);
    }
    Ok(result)
}
