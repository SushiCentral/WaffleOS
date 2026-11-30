// SPDX-License-Identifier: Apache-2.0
use crate::{
    MAX_UPGRADE_PREVIEW_ITEMS, Provider, Task, backend_failure,
    process::{CommandRunner, ReadCommand},
    validate_candidate,
};
use std::sync::Arc;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::{
    InstalledPackage, PackageCandidate, PackageSource, PackageUpdate, UpgradeAddition,
    UpgradePreview, UpgradeReplacement, validate_id,
};

/// Native read-only provider, with an injectable command boundary.
pub struct NativeProvider {
    source: PackageSource,
    remote: Option<String>,
    runner: Arc<dyn CommandRunner>,
}

impl NativeProvider {
    /// Pacman adapter for current configured repositories, without refresh or mutation.
    pub fn pacman(runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            source: PackageSource::System,
            remote: None,
            runner,
        }
    }
    /// Flatpak adapter for an existing system remote; never adds/enables remotes.
    pub fn flatpak(remote: String, runner: Arc<dyn CommandRunner>) -> Result<Self> {
        if !waffle_config::valid_remote(&remote) {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Invalid configured Flatpak remote.",
            ));
        }
        Ok(Self {
            source: PackageSource::Flatpak,
            remote: Some(remote),
            runner,
        })
    }
    async fn catalog(&self) -> Result<Vec<PackageCandidate>> {
        let remote = self.remote.as_ref().ok_or_else(backend_failure)?;
        let output = self
            .runner
            .run(ReadCommand::FlatpakCatalog {
                remote: remote.clone(),
            })
            .await?;
        parse_flatpak(&output, remote)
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
            if self.source != PackageSource::System {
                return Err(crate::unavailable());
            }
            let output = self.runner.run(ReadCommand::PacmanInstalled).await?;
            parse_pacman_installed(&output)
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
            ["remove", name, version] => preview.removals.push(InstalledPackage {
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

fn parse_pacman_installed(output: &str) -> Result<Vec<InstalledPackage>> {
    let mut result = Vec::new();
    for line in output.lines() {
        let (name, version) = line.split_once(' ').ok_or_else(backend_failure)?;
        if name.is_empty() || version.is_empty() || version.contains(' ') {
            return Err(backend_failure());
        }
        result.push(InstalledPackage {
            name: name.into(),
            version: version.into(),
        });
    }
    Ok(result)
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

fn parse_flatpak(output: &str, remote: &str) -> Result<Vec<PackageCandidate>> {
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
            version: (!columns[3].is_empty()).then(|| columns[3].into()),
            installed: None,
            origin: remote.into(),
        };
        validate_candidate(&candidate, PackageSource::Flatpak)?;
        result.push(candidate);
    }
    Ok(result)
}
