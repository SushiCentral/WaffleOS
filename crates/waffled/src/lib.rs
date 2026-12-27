// SPDX-License-Identifier: Apache-2.0
//! Minimal read-only service. Caller identity belongs to the trusted transport layer.
#[cfg(target_os = "linux")]
pub mod linux;

use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use waffle_core::{ErrorCode, Result, VERSION, WaffleError};
use waffle_package_engine::{FlatpakKind, PackageEngine};
use waffle_system_api::{
    Data, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Operation, Response, decode_request,
    framing::{read_frame, write_frame},
};

/// Request dispatcher with explicit OS-derived service owner identity.
pub struct Service {
    engine: Arc<PackageEngine>,
    owner_uid: u32,
}

impl Service {
    /// Transport code must obtain owner_uid from the OS, never from client input.
    pub fn new(engine: Arc<PackageEngine>, owner_uid: u32) -> Self {
        Self { engine, owner_uid }
    }

    /// Fail closed unless kernel credentials identify the non-root service owner.
    pub fn authorize(&self, kernel_uid: Option<u32>) -> Result<()> {
        if self.owner_uid == 0 || kernel_uid != Some(self.owner_uid) {
            return Err(WaffleError::new(
                ErrorCode::Unauthorized,
                "The local caller is not authorized.",
            ));
        }
        Ok(())
    }

    /// Dispatch a frame only after credentials have been checked.
    pub async fn handle(&self, frame: &[u8], kernel_uid: Option<u32>) -> Response {
        if let Err(error) = self.authorize(kernel_uid) {
            return Response::failure(None, error);
        }
        let request = match decode_request(frame) {
            Ok(request) => request,
            Err(error) => return Response::failure(None, error),
        };
        let result = match request.operation {
            Operation::Health {} => Ok(Data::Health {
                version: VERSION.into(),
                mutations_enabled: false,
            }),
            Operation::SystemInfo {} => Ok(Data::SystemInfo {
                os: std::env::consts::OS.into(),
                architecture: std::env::consts::ARCH.into(),
                version: VERSION.into(),
            }),
            Operation::Updates {} => self
                .engine
                .updates()
                .await
                .map(|results| Data::Updates { results }),
            Operation::FlatpakUpdateInfo { id } => self
                .engine
                .flatpak_update_info(FlatpakKind::App, &id)
                .await
                .map(|info| Data::FlatpakUpdateInfo { info }),
            Operation::FlatpakUpdates {} => self
                .engine
                .flatpak_updates(FlatpakKind::App)
                .await
                .map(|results| Data::FlatpakUpdates { results }),
            Operation::FlatpakRuntimeUpdateInfo { id } => self
                .engine
                .flatpak_update_info(FlatpakKind::Runtime, &id)
                .await
                .map(|info| Data::FlatpakRuntimeUpdateInfo { info }),
            Operation::FlatpakRuntimeUpdates {} => self
                .engine
                .flatpak_updates(FlatpakKind::Runtime)
                .await
                .map(|results| Data::FlatpakRuntimeUpdates { results }),
            Operation::FlatpakRuntimeApps { id } => self
                .engine
                .flatpak_runtime_apps(&id)
                .await
                .map(|results| Data::FlatpakRuntimeApps { results }),
            Operation::UpgradePreview {} => self
                .engine
                .upgrade_preview()
                .await
                .map(|preview| Data::UpgradePreview { preview }),
            Operation::Search { query } => self
                .engine
                .search(&query)
                .await
                .map(|results| Data::Search { results }),
            Operation::Metadata { source, id } => self
                .engine
                .metadata(source, &id)
                .await
                .map(|package| Data::Metadata { package }),
            Operation::Installed { query } => self
                .engine
                .installed(&query)
                .await
                .map(|results| Data::Installed { results }),
        };
        match result {
            Ok(data) => Response::success(request.id, data),
            Err(error) => Response::failure(Some(request.id), error),
        }
    }

    /// Exchange one bounded request/response. The listener supplies a whole-connection deadline.
    pub async fn serve_one<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        kernel_uid: Option<u32>,
    ) -> Result<()> {
        let mut stream = BufReader::new(stream);
        let response = match self.authorize(kernel_uid) {
            Err(error) => Response::failure(None, error),
            Ok(()) => match read_frame(&mut stream, MAX_REQUEST_BYTES).await {
                Ok(frame) => self.handle(&frame, kernel_uid).await,
                Err(error) => Response::failure(None, error),
            },
        };
        write_frame(stream.get_mut(), &response, MAX_RESPONSE_BYTES).await
    }
}

#[cfg(test)]
mod tests;
