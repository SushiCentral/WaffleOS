// SPDX-License-Identifier: Apache-2.0
//! Reply validation at the client boundary.
use crate::{
    API_VERSION, Data, MAX_RESPONSE_BYTES, Operation, Outcome, Request, Response,
    packages::{
        MAX_PACKAGE_UPDATES, MAX_SEARCH_RESULTS, PackageSource, ProviderFailure, safe_text,
        valid_flatpak_info, valid_flatpak_update, valid_package_update, valid_remote,
        validate_candidate, validate_installed, validate_upgrade_preview,
    },
};
use waffle_core::{ErrorCode, Result, WaffleError};

/// Decode the payload of one response frame, without its newline. The server
/// must return exactly the kind of data requested for this correlation ID.
pub fn decode_response(frame: &[u8], request: &Request) -> Result<Response> {
    request.validate()?;
    if frame.len() >= MAX_RESPONSE_BYTES {
        return Err(invalid());
    }
    let reply: Response = serde_json::from_slice(frame).map_err(|_| invalid())?;
    let matches_request = match &reply.outcome {
        Outcome::Ok { data } => {
            reply.id == Some(request.id) && valid_data(&request.operation, data)
        }
        Outcome::Error { error } => {
            // Authentication, framing and request decoding precede dispatch.
            let pre_dispatch = matches!(
                error.code,
                ErrorCode::Unauthorized
                    | ErrorCode::InvalidInput
                    | ErrorCode::MalformedRequest
                    | ErrorCode::UnsupportedVersion
                    | ErrorCode::UnsupportedOperation
                    | ErrorCode::Io
            );
            valid_error(error)
                && (reply.id == Some(request.id) || (reply.id.is_none() && pre_dispatch))
        }
    };
    if reply.version != API_VERSION || !matches_request {
        return Err(invalid());
    }
    Ok(reply)
}

fn invalid() -> WaffleError {
    WaffleError::new(
        ErrorCode::Io,
        "Invalid response from the local Waffle service.",
    )
}

fn valid_error(error: &WaffleError) -> bool {
    !error.message.trim().is_empty() && safe_text(&error.message, 1024)
}

fn valid_failures(selected: Option<PackageSource>, failures: &[ProviderFailure]) -> bool {
    (selected.is_none() || failures.is_empty())
        && failures.len() <= 2
        && failures.is_sorted_by(|a, b| a.source < b.source)
        && failures.iter().all(|failure| valid_error(&failure.error))
}

fn available(
    source: PackageSource,
    selected: Option<PackageSource>,
    failures: &[ProviderFailure],
) -> bool {
    selected.is_none_or(|expected| source == expected)
        && failures.iter().all(|failure| failure.source != source)
}

fn bounded(count: usize, truncated: bool, cap: usize) -> bool {
    count <= cap && (!truncated || count == cap)
}

fn valid_data(operation: &Operation, data: &Data) -> bool {
    match (operation, data) {
        (
            Operation::Health {},
            Data::Health {
                version,
                mutations_enabled,
            },
        ) => !mutations_enabled && !version.is_empty() && safe_text(version, 128),
        (
            Operation::SystemInfo {},
            Data::SystemInfo {
                os,
                architecture,
                version,
            },
        ) => [os, architecture, version]
            .iter()
            .all(|s| !s.is_empty() && safe_text(s, 128)),
        (Operation::Metadata { source, id }, Data::Metadata { package }) => {
            id == &package.id && validate_candidate(package, *source).is_ok()
        }
        (Operation::Search { query }, Data::Search { results }) => {
            valid_failures(query.source, &results.failures)
                && bounded(
                    results.candidates.len(),
                    results.truncated,
                    MAX_SEARCH_RESULTS,
                )
                && results
                    .candidates
                    .is_sorted_by(|a, b| (a.source, a.scope, &a.id) < (b.source, b.scope, &b.id))
                && results.candidates.iter().all(|item| {
                    available(item.source, query.source, &results.failures)
                        && validate_candidate(item, item.source).is_ok()
                })
        }
        (Operation::Installed { query }, Data::Installed { results }) => {
            let count = results
                .total
                .saturating_sub(query.offset)
                .min(u32::from(query.limit));
            let end = query.offset.saturating_add(count);
            results.offset == query.offset
                && results.packages.len() == count as usize
                && results.next_offset == (end < results.total).then_some(end)
                && valid_failures(query.source, &results.failures)
                && (results.failures.len() < 2 || results.total == 0)
                && results
                    .packages
                    .is_sorted_by(|a, b| (a.source, a.scope, &a.id) < (b.source, b.scope, &b.id))
                && results.packages.iter().all(|item| {
                    available(item.source, query.source, &results.failures)
                        && validate_installed(item, item.source).is_ok()
                })
        }
        (Operation::Updates {}, Data::Updates { results }) => {
            bounded(
                results.packages.len(),
                results.truncated,
                MAX_PACKAGE_UPDATES,
            ) && results.packages.is_sorted_by(|a, b| a.name < b.name)
                && results.packages.iter().all(valid_package_update)
        }
        (Operation::FlatpakUpdateInfo { id }, Data::FlatpakUpdateInfo { info })
        | (Operation::FlatpakRuntimeUpdateInfo { id }, Data::FlatpakRuntimeUpdateInfo { info }) => {
            valid_flatpak_info(info, id)
        }
        (Operation::FlatpakUpdates {}, Data::FlatpakUpdates { results })
        | (Operation::FlatpakRuntimeUpdates {}, Data::FlatpakRuntimeUpdates { results }) => {
            valid_remote(&results.remote)
                && bounded(
                    results.packages.len(),
                    results.truncated,
                    MAX_PACKAGE_UPDATES,
                )
                && results.packages.is_sorted_by(|a, b| a.id < b.id)
                && results.packages.iter().all(valid_flatpak_update)
        }
        (Operation::FlatpakRuntimeApps { id }, Data::FlatpakRuntimeApps { results }) => {
            crate::packages::valid_runtime_apps(results, id)
        }
        (Operation::UpgradePreview {}, Data::UpgradePreview { preview }) => {
            validate_upgrade_preview(preview).is_ok()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
