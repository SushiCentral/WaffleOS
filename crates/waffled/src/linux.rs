// SPDX-License-Identifier: Apache-2.0
//! Linux-only peer authentication and socket lifecycle. No root/system service yet.
use crate::Service;
use nix::unistd::geteuid;
use std::{
    fs,
    future::Future,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{net::UnixListener, sync::Semaphore, task::JoinSet};
use waffle_config::Config;
use waffle_core::{
    ErrorCode, Result, WaffleError,
    runtime::{SOCKET_NAME, runtime_directory, verify_private_directory},
};
use waffle_package_engine::{NativeProvider, PackageEngine, Provider, process::NativeRunner};

struct SocketGuard {
    path: PathBuf,
    device: u64,
    inode: u64,
}
impl Drop for SocketGuard {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && metadata.dev() == self.device
            && metadata.ino() == self.inode
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn bind(directory: &Path) -> Result<(UnixListener, SocketGuard)> {
    verify_private_directory(directory, geteuid().as_raw())?;
    let path = directory.join(SOCKET_NAME);
    // bind never replaces an existing path, including stale sockets or symlinks.
    let listener = UnixListener::bind(&path).map_err(|_| {
        WaffleError::new(
            ErrorCode::Io,
            "Cannot bind the service socket. An existing path is never replaced automatically.",
        )
    })?;
    let metadata = fs::symlink_metadata(&path).map_err(|_| socket_error())?;
    let guard = SocketGuard {
        path: path.clone(),
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|_| socket_error())?;
    Ok((listener, guard))
}

/// Start with secure XDG discovery and stop when the supplied shutdown signal resolves.
pub async fn run(config: Config, shutdown: impl Future<Output = ()>) -> Result<()> {
    config.validate()?;
    let directory = runtime_directory(true)?;
    let runner = Arc::new(NativeRunner {
        timeout: Duration::from_millis(config.backend_timeout_ms),
    });
    let mut providers: Vec<Arc<dyn Provider>> =
        vec![Arc::new(NativeProvider::pacman(runner.clone()))];
    if let Some(remote) = &config.flatpak_remote {
        providers.push(Arc::new(NativeProvider::flatpak_scoped(
            remote.clone(),
            config.flatpak_scope,
            runner,
        )?));
    } else {
        providers.push(Arc::new(NativeProvider::flatpak_inventory(
            config.flatpak_scope,
            runner,
        )));
    }
    let service = Arc::new(Service::new(
        Arc::new(PackageEngine::new(providers)?),
        geteuid().as_raw(),
    ));
    let (listener, _socket_guard) = bind(&directory)?;
    serve(
        listener,
        service,
        config.max_connections,
        Duration::from_millis(config.request_timeout_ms),
        shutdown,
    )
    .await
}

async fn serve(
    listener: UnixListener,
    service: Arc<Service>,
    max_connections: usize,
    deadline: Duration,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let slots = Arc::new(Semaphore::new(max_connections));
    let mut tasks = JoinSet::new();
    tokio::pin!(shutdown);
    tracing::info!(
        event = "service_started",
        api_version = waffle_system_api::API_VERSION,
        mutations_enabled = false
    );
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break Ok(()),
            Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                if result.is_err() { tracing::warn!(event = "connection_task_failed"); }
            }
            accepted = listener.accept() => {
                let (stream, _) = match accepted {
                    Ok(pair) => pair,
                    Err(_) => break Err(socket_error()),
                };
                let permit = match slots.clone().try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(_) => { tracing::debug!(event = "connection_limit"); continue; }
                };
                let uid = stream.peer_cred().ok().map(|credentials| credentials.uid());
                let service = service.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let outcome = tokio::time::timeout(deadline, service.serve_one(stream, uid)).await;
                    if !matches!(outcome, Ok(Ok(()))) { tracing::debug!(event = "connection_failed_or_timed_out"); }
                });
            }
        }
    };
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    tracing::info!(event = "service_stopped");
    result
}

/// Wait for SIGINT or SIGTERM; signal setup failure is an explicit startup error.
pub fn shutdown_signal() -> Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| socket_error())?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|_| socket_error())?;
    Ok(async move {
        tokio::select! { _ = interrupt.recv() => (), _ = terminate.recv() => () }
    })
}

fn socket_error() -> WaffleError {
    WaffleError::new(
        ErrorCode::Io,
        "The service socket or lifecycle operation failed.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixStream;
    use waffle_system_api::{
        API_VERSION, MAX_RESPONSE_BYTES, Operation, Request, Response,
        framing::{read_frame, write_frame},
    };

    #[tokio::test]
    async fn real_socket_permissions_peer_credentials_and_cleanup()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        // Root is allowed only in this isolated bind test; production run refuses it.
        let directory = tempfile::tempdir()?;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
        let path = directory.path().join(SOCKET_NAME);
        let (listener, guard) = bind(directory.path())?;
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o600);
        assert!(bind(directory.path()).is_err());
        let service = Arc::new(Service::new(Arc::new(PackageEngine::new(vec![])?), 1000));
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(serve(
            listener,
            service,
            2,
            Duration::from_millis(200),
            async {
                let _ = stop_rx.await;
            },
        ));
        let stream = UnixStream::connect(&path).await?;
        assert_eq!(stream.peer_cred()?.uid(), geteuid().as_raw());
        let mut stream = tokio::io::BufReader::new(stream);
        write_frame(
            stream.get_mut(),
            &Request {
                version: API_VERSION,
                id: 1,
                operation: Operation::Health {},
            },
            16384,
        )
        .await?;
        let bytes = read_frame(&mut stream, MAX_RESPONSE_BYTES).await?;
        let response: Response = serde_json::from_slice(&bytes)?;
        // A synthetic service owner permits only actual UID 1000; everyone else fails closed.
        assert_eq!(
            matches!(response.outcome, waffle_system_api::Outcome::Ok { .. }),
            geteuid().as_raw() == 1000
        );
        let _ = stop_tx.send(());
        server.await??;
        drop(guard);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn reject_symlinks_and_world_accessible_runtime()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755))?;
        assert!(verify_private_directory(directory.path(), geteuid().as_raw()).is_err());
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))?;
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(directory.path(), &link)?;
        assert!(verify_private_directory(&link, geteuid().as_raw()).is_err());
        Ok(())
    }
}
