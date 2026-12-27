// SPDX-License-Identifier: Apache-2.0
//! Version-two read-only protocol shared by daemon and clients.
pub mod framing;
pub mod packages;
mod response;
pub use response::decode_response;

use packages::{
    FlatpakUpdateInfo, FlatpakUpdates, InstalledQuery, InstalledResults, PackageCandidate,
    PackageQuery, PackageSource, PackageUpdates, SearchResults, UpgradePreview, validate_id,
};
use serde::{Deserialize, Serialize};
use waffle_core::{ErrorCode, Result, WaffleError};

/// Protocol version. Unknown versions fail before dispatch.
pub const API_VERSION: u16 = 2;
/// Maximum request frame size including newline.
pub const MAX_REQUEST_BYTES: usize = 16384;
/// Maximum response frame size including newline.
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// One request per connection. No caller identity comes from this message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// Protocol version, independent of the binary version.
    pub version: u16,
    /// Correlation number chosen by the caller.
    pub id: u64,
    /// An explicitly allowlisted read operation.
    pub operation: Operation,
}

/// Mutation variants intentionally do not exist.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    /// Check readiness and supported capabilities.
    Health {},
    /// Return architecture, OS family, and build version, without host identifiers.
    SystemInfo {},
    /// List updates found in Arch's cached repository data.
    Updates {},
    /// Read application updates for the daemon's configured Flatpak remote.
    FlatpakUpdates {},
    /// Compare the full installed and catalog commits of one exact app.
    FlatpakUpdateInfo {
        /// Application/architecture/branch. Scope and remote are fixed by the daemon.
        id: String,
    },
    /// Read runtime updates from the same configured installation and remote.
    FlatpakRuntimeUpdates {},
    /// Compare a single deployed runtime with its cached catalog entry.
    FlatpakRuntimeUpdateInfo {
        /// Runtime/architecture/branch, without the runtime/ prefix.
        id: String,
    },
    /// List installed applications declaring this runtime in the configured scope.
    FlatpakRuntimeApps {
        /// Exact runtime name/architecture/branch.
        id: String,
    },
    /// Resolve a full system upgrade against existing Arch package data.
    UpgradePreview {},
    /// Search configured package sources.
    Search {
        /// Validated literal search text.
        query: PackageQuery,
    },
    /// Read metadata for an exact source-specific identifier.
    Metadata {
        /// Package source.
        source: PackageSource,
        /// Repository/name or Flatpak application/architecture/branch.
        id: String,
    },
    /// Enumerate a bounded page from local installed-package databases.
    Installed {
        /// Source selection and validated paging limits.
        query: InstalledQuery,
    },
}

impl Request {
    /// Validate before dispatch, including when constructed without JSON.
    pub fn validate(&self) -> Result<()> {
        if self.version != API_VERSION {
            return Err(WaffleError::new(
                ErrorCode::UnsupportedVersion,
                "This API version is not supported.",
            ));
        }
        match &self.operation {
            Operation::Search { query } => query.validate(),
            Operation::Metadata { source, id } => validate_id(*source, id),
            Operation::FlatpakUpdateInfo { id }
            | Operation::FlatpakRuntimeUpdateInfo { id }
            | Operation::FlatpakRuntimeApps { id } => validate_id(PackageSource::Flatpak, id),
            Operation::Installed { query } => query.validate(),
            _ => Ok(()),
        }
    }
}

/// Decode without echoing untrusted input or decoder diagnostics.
pub fn decode_request(frame: &[u8]) -> Result<Request> {
    // Decode the envelope first, so a future operation under a future version
    // returns UnsupportedVersion rather than a misleading malformed error.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope {
        version: u16,
        #[serde(rename = "id")]
        _id: u64,
        #[serde(rename = "operation")]
        _operation: serde::de::IgnoredAny,
    }
    if frame.len() >= MAX_REQUEST_BYTES {
        return Err(WaffleError::new(
            ErrorCode::InvalidInput,
            "The request is too large.",
        ));
    }
    let envelope: Envelope = serde_json::from_slice(frame).map_err(|_| malformed())?;
    if envelope.version != API_VERSION {
        return Err(WaffleError::new(
            ErrorCode::UnsupportedVersion,
            "This API version is not supported.",
        ));
    }
    // Decode directly from the wire. Collecting the operation into a JSON
    // map would silently keep only the last occurrence of a duplicate key.
    let request: Request = serde_json::from_slice(frame).map_err(|_| {
        WaffleError::new(
            ErrorCode::UnsupportedOperation,
            "Unknown operation or invalid operation fields.",
        )
    })?;
    request.validate()?;
    Ok(request)
}

/// Stable malformed-wire error.
pub fn malformed() -> WaffleError {
    WaffleError::new(
        ErrorCode::MalformedRequest,
        "The request must be a valid versioned JSON message.",
    )
}

/// Typed response with exactly one success value or error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    /// Server protocol version.
    pub version: u16,
    /// Correlation ID, or none when decoding/authentication failed.
    pub id: Option<u64>,
    /// Tagged result.
    pub outcome: Outcome,
}

impl Response {
    /// Build a successful response.
    pub fn success(id: u64, data: Data) -> Self {
        Self {
            version: API_VERSION,
            id: Some(id),
            outcome: Outcome::Ok { data },
        }
    }
    /// Build a failure without leaking implementation diagnostics.
    pub fn failure(id: Option<u64>, error: WaffleError) -> Self {
        Self {
            version: API_VERSION,
            id,
            outcome: Outcome::Error { error },
        }
    }
}

/// Wire result discriminant.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    /// Operation succeeded, possibly with explicit per-provider search errors.
    Ok {
        /// Result data.
        data: Data,
    },
    /// Operation failed.
    Error {
        /// Safe error.
        error: WaffleError,
    },
}

/// Read-only response payloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Data {
    /// Readiness and capabilities.
    Health {
        /// Foundation version.
        version: String,
        /// Always false in this slice.
        mutations_enabled: bool,
    },
    /// Harmless compile-time platform information; no hostname, username, or paths.
    SystemInfo {
        /// Target operating system.
        os: String,
        /// Target architecture.
        architecture: String,
        /// Foundation version.
        version: String,
    },
    /// App updates reported by the selected Flatpak remote in cached mode.
    FlatpakUpdates {
        /// Display-only commit prefixes, explicit scope and remote.
        results: FlatpakUpdates,
    },
    /// Observed commit identities for the same app on the same remote.
    FlatpakUpdateInfo {
        /// Both commit IDs are complete and may be equal.
        info: FlatpakUpdateInfo,
    },
    /// Runtime candidates are separate from application results.
    FlatpakRuntimeUpdates {
        /// Display-only runtime commit prefixes, scope and remote.
        results: FlatpakUpdates,
    },
    /// Full commit identities of one installed runtime and its catalog entry.
    FlatpakRuntimeUpdateInfo {
        /// Both IDs are complete and may be equal.
        info: FlatpakUpdateInfo,
    },
    /// Local applications declaring the requested runtime.
    FlatpakRuntimeApps {
        /// Bounded list of exact app identifiers and the inspected scope.
        results: packages::FlatpakRuntimeApps,
    },
    /// Update candidates found without refreshing any repository.
    Updates {
        /// Cached update candidates and an explicit truncation indicator.
        results: PackageUpdates,
    },
    /// Advisory cached-metadata upgrade preview.
    UpgradePreview {
        /// All resolved additions, removals and replacements.
        preview: UpgradePreview,
    },
    /// Search result with explicit partial failures.
    Search {
        /// Matches and provider diagnostics.
        results: SearchResults,
    },
    /// Basic source metadata.
    Metadata {
        /// The exact selected candidate.
        package: PackageCandidate,
    },
    /// Live installed-package inventory, with explicit paging and provider failures.
    Installed {
        /// Selected page and enumeration diagnostics.
        results: InstalledResults,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protocol_validation() -> Result<()> {
        let request = decode_request(br#"{"version":2,"id":7,"operation":{"type":"health"}}"#)?;
        assert_eq!(request.id, 7);
        let updates = decode_request(br#"{"version":2,"id":9,"operation":{"type":"updates"}}"#)?;
        assert!(matches!(updates.operation, Operation::Updates {}));
        let apps =
            decode_request(br#"{"version":2,"id":9,"operation":{"type":"flatpak_updates"}}"#)?;
        assert!(matches!(apps.operation, Operation::FlatpakUpdates {}));
        for field in [
            r#""apply":true"#,
            r#""remote":"foreign""#,
            r#""scope":"system""#,
            r#""refresh":true"#,
        ] {
            let body = format!(
                r#"{{"version":2,"id":9,"operation":{{"type":"flatpak_updates",{field}}}}}"#
            );
            assert_eq!(
                decode_request(body.as_bytes()).err().map(|e| e.code),
                Some(ErrorCode::UnsupportedOperation)
            );
        }
        let preview =
            decode_request(br#"{"version":2,"id":10,"operation":{"type":"upgrade_preview"}}"#)?;
        assert!(matches!(preview.operation, Operation::UpgradePreview {}));
        for (input, code) in [
            ("{}", ErrorCode::MalformedRequest),
            ("not json", ErrorCode::MalformedRequest),
            (
                r#"{"version":2,"id":1,"operation":{"type":"updates","type":"flatpak_updates"}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"installed","query":{"limit":9,"limit":1}}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"upgrade_preview","apply":true}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"updates","refresh":true}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"installed","source":"flatpak"}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"installed","query":{"limit":0}}}"#,
                ErrorCode::InvalidInput,
            ),
            (
                r#"{"version":1,"id":1,"operation":{"type":"installed"}}"#,
                ErrorCode::UnsupportedVersion,
            ),
            (
                r#"{"version":1,"id":1,"operation":{"type":"health"}}"#,
                ErrorCode::UnsupportedVersion,
            ),
            (
                r#"{"version":3,"id":1,"operation":{"type":"future"}}"#,
                ErrorCode::UnsupportedVersion,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"install","id":"bash"}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"health","username":"root"}}"#,
                ErrorCode::UnsupportedOperation,
            ),
            (
                r#"{"version":2,"id":1,"operation":{"type":"health"},"pid":1}"#,
                ErrorCode::MalformedRequest,
            ),
        ] {
            assert_eq!(
                decode_request(input.as_bytes()).err().map(|e| e.code),
                Some(code)
            );
        }
        assert!(decode_request(&vec![b' '; MAX_REQUEST_BYTES]).is_err());
        let response = Response::success(
            7,
            Data::Health {
                version: "test".into(),
                mutations_enabled: false,
            },
        );
        let serialized = serde_json::to_vec(&response).map_err(|_| malformed())?;
        let decoded: Response = serde_json::from_slice(&serialized).map_err(|_| malformed())?;
        assert_eq!(decoded.id, Some(7));
        let installed =
            decode_request(br#"{"version":2,"id":8,"operation":{"type":"installed","query":{}}}"#)?;
        assert!(matches!(installed.operation, Operation::Installed { .. }));
        Ok(())
    }
}
