// SPDX-License-Identifier: Apache-2.0
//! Shared, transport-independent errors and build identity.
use serde::{Deserialize, Serialize};
use std::fmt;

#[cfg(target_os = "linux")]
pub mod runtime;

/// Foundation build version (not an OS image version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Stable machine-readable error categories; messages contain no raw backend output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Request or configuration failed validation.
    InvalidInput,
    /// Wire data could not be decoded.
    MalformedRequest,
    /// The requested protocol is not supported.
    UnsupportedVersion,
    /// Operation is unavailable in this slice or on this platform.
    UnsupportedOperation,
    /// Operating-system credentials or permissions were unacceptable.
    Unauthorized,
    /// A required executable or provider is unavailable.
    BackendUnavailable,
    /// A provider failed, returned invalid data, or exceeded output limits.
    BackendFailure,
    /// Package metadata could not resolve a complete upgrade preview.
    ResolutionFailed,
    /// A bounded operation took too long.
    Timeout,
    /// The requested package was not found.
    NotFound,
    /// Work is already at its configured concurrency limit.
    Busy,
    /// An operating-system I/O operation failed.
    Io,
}

/// Public error with a plain-language, non-sensitive summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaffleError {
    /// Stable category for clients.
    pub code: ErrorCode,
    /// Safe summary for people; do not place command output or secrets here.
    pub message: String,
}

impl WaffleError {
    /// Construct an error from a safe summary.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for WaffleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for WaffleError {}

/// Result convention across Foundation crates.
pub type Result<T> = std::result::Result<T, WaffleError>;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_has_safe_display_and_version_is_present() {
        let error = WaffleError::new(ErrorCode::Unauthorized, "Access denied.");
        assert_eq!(error.to_string(), "Access denied.");
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    }
}
