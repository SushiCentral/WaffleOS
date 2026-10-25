// SPDX-License-Identifier: Apache-2.0
//! JSON logging to stderr, with explicit verbosity and no payload logging.
use waffle_config::LogLevel;
use waffle_core::{ErrorCode, Result, WaffleError};

/// Install the process-wide subscriber. Repeated initialization returns an error.
pub fn init(level: LogLevel) -> Result<()> {
    let level = match level {
        LogLevel::Error => tracing::Level::ERROR,
        LogLevel::Warn => tracing::Level::WARN,
        LogLevel::Info => tracing::Level::INFO,
        LogLevel::Debug => tracing::Level::DEBUG,
        LogLevel::Trace => tracing::Level::TRACE,
    };
    tracing_subscriber::fmt()
        .json()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .with_target(false)
        .try_init()
        .map_err(|_| {
            WaffleError::new(
                ErrorCode::Io,
                "Logging is already initialized or unavailable.",
            )
        })
}
