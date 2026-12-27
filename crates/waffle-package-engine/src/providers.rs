// SPDX-License-Identifier: Apache-2.0
use crate::{
    FlatpakKind, MAX_UPGRADE_PREVIEW_ITEMS, Provider, Task, backend_failure,
    process::{CommandRunner, ReadCommand},
    unavailable, validate_candidate, validate_installed,
};
use std::sync::Arc;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    FlatpakUpdateInfo, FlatpakUpdates, InstallationScope, InstalledPackage, PackageCandidate,
    PackageSource, PackageUpdate, UpgradeAddition, UpgradePreview, UpgradeRemoval,
    UpgradeReplacement, validate_id,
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
    fn updates(&self) -> Task<'_, Vec<PackageUpdate>> {
        Box::pin(async move {
            if self.source != PackageSource::System {
                return Err(crate::unavailable());
            }
            let output = self.runner.run(ReadCommand::PacmanUpdates).await?;
            parse_pacman_updates(&output)
        })
    }
    fn flatpak_runtime_apps<'a>(
        &'a self,
        id: &'a str,
    ) -> Task<'a, waffle_system_api::packages::FlatpakRuntimeApps> {
        Box::pin(async move {
            if self.source != PackageSource::Flatpak {
                return Err(unavailable());
            }
            validate_id(PackageSource::Flatpak, id)?;
            let output = self
                .runner
                .run(ReadCommand::FlatpakRuntimeApps { scope: self.scope })
                .await?;
            crate::flatpak_runtime_apps::parse(&output, id, self.scope)
        })
    }
    fn flatpak_update_info<'a>(
        &'a self,
        kind: FlatpakKind,
        id: &'a str,
    ) -> Task<'a, FlatpakUpdateInfo> {
        Box::pin(async move {
            let remote = self.remote.as_ref().ok_or_else(unavailable)?;
            let scope = self.scope;
            validate_id(PackageSource::Flatpak, id)?;
            let local = self
                .runner
                .run(ReadCommand::FlatpakDeployment {
                    kind,
                    id: id.into(),
                    scope,
                })
                .await?;
            let installed_commit =
                crate::flatpak_updates::exact_commit(&local, kind, id, Some(remote))?;
            let catalog = self
                .runner
                .run(ReadCommand::FlatpakCatalogCommit {
                    kind,
                    id: id.into(),
                    remote: remote.clone(),
                    scope,
                })
                .await?;
            let available_commit = crate::flatpak_updates::exact_commit(&catalog, kind, id, None)?;
            Ok(FlatpakUpdateInfo {
                id: id.into(),
                scope,
                remote: remote.clone(),
                installed_commit,
                available_commit,
            })
        })
    }
    fn flatpak_updates(&self, kind: FlatpakKind) -> Task<'_, FlatpakUpdates> {
        Box::pin(async move {
            let remote = self.remote.as_ref().ok_or_else(unavailable)?;
            let scope = self.scope;
            let candidates = self
                .runner
                .run(ReadCommand::FlatpakUpdates {
                    kind,
                    remote: remote.clone(),
                    scope,
                })
                .await?;
            let installed = if candidates.is_empty() {
                String::new()
            } else {
                self.runner
                    .run(ReadCommand::FlatpakActive { scope, kind })
                    .await?
            };
            crate::flatpak_updates::compare(&candidates, &installed, remote, scope, kind)
        })
    }
    fn upgrade_preview(&self) -> Task<'_, UpgradePreview> {
        Box::pin(async move {
            if self.source != PackageSource::System {
                return Err(crate::unavailable());
            }
            let output = self.runner.run_upgrade_preview().await?;
            parse_upgrade_preview(&output)
        })
    }
}

fn parse_upgrade_preview(output: &str) -> Result<UpgradePreview> {
    let mut preview = UpgradePreview {
        additions: Vec::new(),
        removals: Vec::new(),
        replacements: Vec::new(),
    };
    for (row_count, line) in output.split_terminator('\n').enumerate() {
        if line.is_empty() || line.contains('\r') || row_count == MAX_UPGRADE_PREVIEW_ITEMS {
            return Err(backend_failure());
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields.as_slice() {
            [
                "add",
                name,
                installed_version,
                available_version,
                repository,
            ] => {
                preview.additions.push(UpgradeAddition {
                    name: (*name).into(),
                    installed_version: (!installed_version.is_empty())
                        .then(|| (*installed_version).into()),
                    available_version: (*available_version).into(),
                    repository: (*repository).into(),
                });
            }
            ["remove", name, version] => preview.removals.push(UpgradeRemoval {
                name: (*name).into(),
                version: (*version).into(),
            }),
            ["replace", old_name, new_name] => {
                preview.replacements.push(UpgradeReplacement {
                    old_name: (*old_name).into(),
                    new_name: (*new_name).into(),
                });
            }
            _ => return Err(backend_failure()),
        }
    }
    Ok(preview)
}

fn parse_pacman_updates(output: &str) -> Result<Vec<PackageUpdate>> {
    let mut result = Vec::new();
    for line in output.lines() {
        let fields: Vec<_> = line.split(' ').collect();
        if line.is_empty()
            || line.trim() != line
            || (fields.len() != 4 && fields.len() != 5)
            || fields[2] != "->"
            || (fields.len() == 5 && fields[4] != "[ignored]")
        {
            return Err(backend_failure());
        }
        result.push(PackageUpdate {
            name: fields[0].into(),
            installed_version: fields[1].into(),
            available_version: fields[3].into(),
            ignored: fields.len() == 5,
        });
    }
    Ok(result)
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
        let (name, version) = line.split_once(' ').ok_or_else(backend_failure)?;
        let package = InstalledPackage {
            id: name.into(),
            name: name.into(),
            version: Some(version.into()),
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
