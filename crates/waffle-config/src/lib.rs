// SPDX-License-Identifier: Apache-2.0
//! Strict, bounded configuration for an unprivileged read-only service.
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::packages::InstallationScope;

/// Structured logging verbosity, with no arbitrary filter directives.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// Errors only.
    Error,
    /// Warnings and errors.
    Warn,
    /// Lifecycle events (default).
    #[default]
    Info,
    /// Diagnostic events, still without payloads.
    Debug,
    /// Most verbose diagnostics.
    Trace,
}

/// No configuration here authorizes privileged operations.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Log level; default info.
    pub log_level: LogLevel,
    /// Backend time budget, 100..=30000 ms; default 5000.
    pub backend_timeout_ms: u64,
    /// Entire connection time budget, 1000..=60000 ms; default 15000.
    pub request_timeout_ms: u64,
    /// Accepted concurrent connections, 1..=32; default 8.
    pub max_connections: usize,
    /// Existing Flatpak remote in flatpak_scope; none disables catalog reads only.
    pub flatpak_remote: Option<String>,
    /// Flatpak installation namespace; system by default for existing configs.
    pub flatpak_scope: InstallationScope,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            log_level: LogLevel::Info,
            backend_timeout_ms: 5000,
            request_timeout_ms: 15000,
            max_connections: 8,
            flatpak_remote: None,
            flatpak_scope: InstallationScope::System,
        }
    }
}

impl Config {
    /// Parse TOML and reject unknown fields, invalid bounds, and unsafe remote names.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > 16384 {
            return Err(invalid());
        }
        let config: Self = toml::from_str(text).map_err(|_| invalid())?;
        config.validate()?;
        Ok(config)
    }

    /// Load only an explicitly selected file; unreadable files never silently default.
    pub fn load(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)
            .map_err(|_| WaffleError::new(ErrorCode::Io, "Cannot open the configuration file."))?;
        let mut text = String::new();
        file.take(16385)
            .read_to_string(&mut text)
            .map_err(|_| invalid())?;
        Self::parse(&text)
    }

    /// Validate values constructed by code as well as deserialized configuration.
    pub fn validate(&self) -> Result<()> {
        if !(100..=30000).contains(&self.backend_timeout_ms)
            || !(1000..=60000).contains(&self.request_timeout_ms)
            || self.request_timeout_ms <= self.backend_timeout_ms * 2
            || !(1..=32).contains(&self.max_connections)
            || self
                .flatpak_remote
                .as_deref()
                .is_some_and(|s| !valid_remote(s))
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// A configured remote is a name, never a path, URL, or option.
pub fn valid_remote(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn invalid() -> WaffleError {
    WaffleError::new(
        ErrorCode::InvalidInput,
        "Invalid configuration. Check documented fields, limits, and the request time budget.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_partial_config() -> Result<()> {
        assert_eq!(Config::parse("")?.max_connections, 8);
        assert_eq!(
            Config::parse("log_level = 'debug'")?.log_level,
            LogLevel::Debug
        );
        assert!(Config::default().flatpak_remote.is_none());
        assert_eq!(Config::parse("")?.flatpak_scope, InstallationScope::System);
        assert_eq!(
            Config::parse("flatpak_scope = 'user'")?.flatpak_scope,
            InstallationScope::User
        );
        Ok(())
    }
    #[test]
    fn invalid_config_is_rejected_without_echoing_values() {
        for text in [
            "unknown = 1",
            "max_connections = 0",
            "backend_timeout_ms = 30001",
            "request_timeout_ms = 1000",
            "log_level = 'secret'",
            "flatpak_remote = '--evil'",
            "flatpak_remote = '/tmp/repo'",
            "flatpak_scope = 'all'",
            "flatpak_scope = '--system'",
            "not toml",
        ] {
            let error = Config::parse(text).err();
            assert_eq!(
                error.as_ref().map(|e| e.code),
                Some(ErrorCode::InvalidInput)
            );
            assert!(!error.map(|e| e.message.contains("secret")).unwrap_or(true));
        }
        assert!(Config::parse(&" ".repeat(16385)).is_err());
        assert!(Config::load(Path::new("nonexistent-waffle-config.toml")).is_err());
    }
}
