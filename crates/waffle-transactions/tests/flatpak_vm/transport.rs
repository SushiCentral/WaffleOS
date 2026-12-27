// SPDX-License-Identifier: Apache-2.0
//! Isolated one-request-per-connection transport for the guest test client.
use super::protocol::{
    Command, Failure, MAX_REQUEST_BYTES, Reply, Request, VERSION, authorized, dispatch,
};
use nix::unistd::{getegid, geteuid, getgid, getuid};
use std::{
    fs, io,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::BufReader,
    net::{UnixListener, UnixStream},
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};
use waffle_system_api::framing::{read_frame, write_frame};
use waffle_transactions::{
    Coordinator, Intent, Observation, Progress, Record, State, TransactionId,
};

const MAX_REPLY: usize = 128 * 1024;
// Repair can require separate inventory and resolution reads of up to 30s each.
const DEADLINE: Duration = Duration::from_secs(70);

fn owner() -> io::Result<u32> {
    let uid = geteuid();
    if uid.is_root() || uid != getuid() || getgid() != getegid() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(uid.as_raw())
}

fn verify_directory(dir: &Path, uid: u32) -> io::Result<()> {
    if !dir.is_absolute() || fs::canonicalize(dir)? != dir {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    waffle_core::runtime::verify_private_directory(dir, uid)
        .map_err(|_| io::ErrorKind::PermissionDenied.into())
}

struct Endpoint {
    path: PathBuf,
    identity: (u64, u64),
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Ok(info) = fs::symlink_metadata(&self.path)
            && info.file_type().is_socket()
            && (info.dev(), info.ino()) == self.identity
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) struct TestServer {
    pub client: Client,
    stop: oneshot::Sender<()>,
    task: JoinHandle<io::Result<()>>,
}

impl TestServer {
    pub fn start(dir: &Path, coordinator: Arc<Coordinator>) -> io::Result<Self> {
        let uid = owner()?;
        verify_directory(dir, uid)?;
        let path = dir.join("transactions-test.sock");
        let listener = UnixListener::bind(&path)?;
        let info = fs::symlink_metadata(&path)?;
        let socket = Endpoint {
            path: path.clone(),
            identity: (info.dev(), info.ino()),
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let (stop, mut shutdown) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _socket = socket;
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    Some(done) = connections.join_next(), if !connections.is_empty() => {
                        done.map_err(io::Error::other)?;
                    }
                    next = listener.accept() => {
                        let (stream, _) = next?;
                        let peer = stream.peer_cred().ok().map(|cred| cred.uid());
                        if !authorized(uid, peer) || connections.len() >= 4 {
                            continue;
                        }
                        let service = coordinator.clone();
                        connections.spawn(async move {
                            let _ = tokio::time::timeout(DEADLINE, async {
                                let mut stream = BufReader::new(stream);
                                let frame = read_frame(&mut stream, MAX_REQUEST_BYTES).await?;
                                let response = dispatch(&service, uid, peer, &frame).await;
                                write_frame(stream.get_mut(), &response, MAX_REPLY).await
                            }).await;
                        });
                    }
                }
            }
            connections.shutdown().await;
            Ok(())
        });
        Ok(Self {
            client: Client {
                path,
                sequence: AtomicU64::new(1),
            },
            stop,
            task,
        })
    }

    pub async fn close(self) -> io::Result<()> {
        let _ = self.stop.send(());
        self.task.await.map_err(io::Error::other)?
    }
}

pub(super) struct Client {
    pub path: PathBuf,
    sequence: AtomicU64,
}

impl Client {
    pub async fn call(&self, command: Command) -> Result<Record, Failure> {
        self.exchange(command)
            .await
            .map_err(|_| Failure::Transport)?
            .result
            .map(|r| *r)
    }

    pub async fn snapshot(&self, id: TransactionId) -> Result<(Record, Option<Progress>), Failure> {
        let reply = self
            .exchange(Command::Status { id })
            .await
            .map_err(|_| Failure::Transport)?;
        let record = *reply.result?;
        if record.id != id
            || reply.progress.as_ref().is_some_and(|sample| {
                record.state != State::Executing
                    || sample.id != id
                    || sample.revision != record.revision
                    || sample.total != record.plan.changes.len()
                    || sample.sequence == 0
                    || sample.operation == 0
                    || sample.operation > sample.total
                    || !record
                        .plan
                        .changes
                        .iter()
                        .any(|c| c.reference == sample.reference && c.action == sample.action)
            })
        {
            return Err(Failure::Transport);
        }
        Ok((record, reply.progress))
    }

    pub async fn prepare(&self, key: &str, intent: Intent) -> Result<Record, Failure> {
        self.call(Command::Prepare {
            key: key.into(),
            intent,
        })
        .await
    }

    pub async fn prepare_repair(&self, key: &str, id: TransactionId) -> Result<Record, Failure> {
        let record = self
            .call(Command::PrepareRepair {
                key: key.into(),
                id,
            })
            .await?;
        if record.repair_of != Some(id) || record.key != key || record.id <= id {
            return Err(Failure::Transport);
        }
        Ok(record)
    }

    pub async fn status(&self, id: TransactionId) -> Result<Record, Failure> {
        self.call(Command::Status { id }).await
    }

    pub async fn execute(&self, id: TransactionId, revision: u64) -> Result<Record, Failure> {
        self.call(Command::Execute { id, revision }).await
    }

    pub async fn approve(&self, displayed: &Record) -> Result<Record, Failure> {
        let reviewed = displayed.review()?;
        let approved = self
            .call(Command::Approve {
                reviewed: Box::new(reviewed.clone()),
            })
            .await?;
        if approved.state != State::Approved || approved.review()? != reviewed {
            return Err(Failure::Transport);
        }
        Ok(approved)
    }

    pub async fn inspect(&self, id: TransactionId) -> Result<(Record, Vec<Observation>), Failure> {
        let reply = self
            .exchange(Command::Inspect { id })
            .await
            .map_err(|_| Failure::Transport)?;
        let record = *reply.result?;
        let observations = reply.observations.ok_or(Failure::Transport)?;
        if record.id != id
            || !matches!(record.state, State::OutcomeUnknown { .. })
            || reply.progress.is_some()
            || !record.plan.covers(&observations)
        {
            return Err(Failure::Transport);
        }
        Ok((record, observations))
    }

    pub async fn reconcile(&self, id: TransactionId) -> Result<Record, Failure> {
        self.call(Command::Reconcile { id }).await
    }

    pub async fn cancel(&self, id: TransactionId, revision: u64) -> Result<Record, Failure> {
        self.call(Command::Cancel { id, revision }).await
    }

    async fn connect(&self) -> io::Result<UnixStream> {
        let uid = owner()?;
        verify_directory(self.path.parent().ok_or(io::ErrorKind::InvalidInput)?, uid)?;
        let info = fs::symlink_metadata(&self.path)?;
        if !info.file_type().is_socket() || info.uid() != uid || info.mode() & 0o7777 != 0o600 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let stream = UnixStream::connect(&self.path).await?;
        if !authorized(uid, Some(stream.peer_cred()?.uid())) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(stream)
    }

    async fn send(&self, command: Command) -> io::Result<(UnixStream, u64)> {
        let mut socket = self.connect().await?;
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        let request = Request {
            version: VERSION,
            sequence,
            command,
        };
        write_frame(&mut socket, &request, MAX_REQUEST_BYTES)
            .await
            .map_err(io::Error::other)?;
        Ok((socket, sequence))
    }

    pub async fn disconnect(&self, command: Command) -> io::Result<()> {
        let _ = tokio::time::timeout(DEADLINE, self.send(command)).await??;
        Ok(())
    }

    async fn exchange(&self, command: Command) -> io::Result<Reply> {
        tokio::time::timeout(DEADLINE, async {
            let inspection = matches!(command, Command::Inspect { .. });
            let (socket, sequence) = self.send(command).await?;
            let bytes = read_frame(&mut BufReader::new(socket), MAX_REPLY)
                .await
                .map_err(io::Error::other)?;
            let reply: Reply = serde_json::from_slice(&bytes)?;
            if reply.version != VERSION
                || reply.sequence != Some(sequence)
                || reply.observations.is_some() != (inspection && reply.result.is_ok())
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(reply)
        })
        .await?
    }
}
