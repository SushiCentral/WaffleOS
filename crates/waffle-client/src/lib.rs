// SPDX-License-Identifier: Apache-2.0
//! Typed one-shot client for the authenticated per-user Linux socket.
use std::time::Duration;
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::{Request, Response};

/// Client-side whole-request deadline; no fallback TCP transport exists.
pub struct Client {
    timeout: Duration,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(20),
        }
    }
}

impl Client {
    /// Construct a client with a positive, at-most-one-minute timeout.
    pub fn new(timeout: Duration) -> Result<Self> {
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Client timeout must be positive and at most one minute.",
            ));
        }
        Ok(Self { timeout })
    }

    /// Validate the request, verify service credentials, and exchange one framed message.
    pub async fn call(&self, request: &Request) -> Result<Response> {
        request.validate()?;
        #[cfg(target_os = "linux")]
        {
            use nix::unistd::geteuid;
            use std::os::unix::fs::{FileTypeExt, MetadataExt};
            use tokio::{io::BufReader, net::UnixStream};
            use waffle_system_api::{
                API_VERSION, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
                framing::{read_frame, write_frame},
            };
            let directory = waffle_core::runtime::runtime_directory(false)?;
            let socket = directory.join(waffle_core::runtime::SOCKET_NAME);
            let metadata = std::fs::symlink_metadata(&socket).map_err(|_| transport_error())?;
            let uid = geteuid().as_raw();
            if !metadata.file_type().is_socket()
                || metadata.uid() != uid
                || metadata.mode() & 0o7777 != 0o600
            {
                return Err(WaffleError::new(
                    ErrorCode::Unauthorized,
                    "The service socket has unsafe ownership or permissions.",
                ));
            }
            tokio::time::timeout(self.timeout, async {
                let stream = UnixStream::connect(&socket)
                    .await
                    .map_err(|_| transport_error())?;
                let peer = stream.peer_cred().map_err(|_| unauthorized())?;
                if peer.uid() != uid {
                    return Err(unauthorized());
                }
                let mut stream = BufReader::new(stream);
                write_frame(stream.get_mut(), request, MAX_REQUEST_BYTES).await?;
                let bytes = read_frame(&mut stream, MAX_RESPONSE_BYTES).await?;
                let response: Response =
                    serde_json::from_slice(&bytes).map_err(|_| transport_error())?;
                if response.version != API_VERSION
                    || (response.id != Some(request.id) && response.id.is_some())
                {
                    return Err(transport_error());
                }
                if response.id.is_none()
                    && matches!(response.outcome, waffle_system_api::Outcome::Ok { .. })
                {
                    return Err(transport_error());
                }
                Ok(response)
            })
            .await
            .map_err(|_| {
                WaffleError::new(
                    ErrorCode::Timeout,
                    "The local service took too long to respond.",
                )
            })?
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = self.timeout;
            Err(WaffleError::new(
                ErrorCode::UnsupportedOperation,
                "The local service transport requires Linux. No network fallback is enabled.",
            ))
        }
    }
}

#[cfg(target_os = "linux")]
fn transport_error() -> WaffleError {
    WaffleError::new(
        ErrorCode::Io,
        "Cannot communicate with the local Waffle service.",
    )
}
#[cfg(target_os = "linux")]
fn unauthorized() -> WaffleError {
    WaffleError::new(
        ErrorCode::Unauthorized,
        "Cannot verify the service identity.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_deadline_bounds() {
        assert!(Client::new(Duration::ZERO).is_err());
        assert!(Client::new(Duration::from_secs(61)).is_err());
        assert!(Client::new(Duration::from_secs(20)).is_ok());
    }

    #[cfg(not(target_os = "linux"))]
    #[tokio::test]
    async fn unsupported_transport_has_no_network_fallback() {
        let request = Request {
            version: waffle_system_api::API_VERSION,
            id: 1,
            operation: waffle_system_api::Operation::Health {},
        };
        assert_eq!(
            Client::default()
                .call(&request)
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::UnsupportedOperation)
        );
    }
}
