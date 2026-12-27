// SPDX-License-Identifier: Apache-2.0
use super::{
    protocol::{Command, Failure, MAX_REQUEST_BYTES, Reply, Request, VERSION, dispatch},
    transport::TestServer,
};
use nix::unistd::geteuid;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};
use waffle_system_api::framing::read_frame;
use waffle_transactions::{
    ApplyOutcome, Backend, Coordinator, Error, Intent, Plan, Record, Task, TransactionId,
    journal::Journal,
};

struct Empty;
impl Journal for Empty {
    fn load(&mut self) -> waffle_transactions::Result<Vec<Record>> {
        Ok(vec![])
    }
    fn append(&mut self, _: &Record) -> waffle_transactions::Result<()> {
        panic!("invalid request reached the journal")
    }
}
impl Backend for Empty {
    fn plan<'a>(&'a self, _: &'a Intent) -> Task<'a, waffle_core::Result<Plan>> {
        panic!("invalid request reached the backend")
    }
    fn apply<'a>(&'a self, _: &'a Plan) -> Task<'a, ApplyOutcome> {
        panic!("invalid request reached execution")
    }
}

fn service() -> waffle_transactions::Result<Arc<Coordinator>> {
    Coordinator::open(Arc::new(Empty), Box::new(Empty))
}

#[tokio::test]
async fn missing_wrong_and_root_peer_credentials_are_denied_before_decoding()
-> waffle_transactions::Result<()> {
    let service = service()?;
    for (owner, peer) in [
        (0, Some(0)),
        (10001, Some(0)),
        (10001, None),
        (10001, Some(10002)),
    ] {
        let response = dispatch(&service, owner, peer, b"not JSON").await;
        assert_eq!(response.result, Err(Failure::Unauthorized));
        assert_eq!(response.sequence, None);
    }
    Ok(())
}

#[tokio::test]
async fn malformed_wrong_version_and_forged_fields_fail_closed() -> waffle_transactions::Result<()>
{
    let service = service()?;
    for message in [
        r#"{"version":2,"sequence":9,"command":{"operation":"approve","id":1,"revision":1}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"approve","reviewed":{},"approved":true}}"#,
        r#"{"version":2,"sequence":9,"uid":10001,"command":{"operation":"status","id":1}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"apply","plan":{}}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"prepare_repair","id":1,"key":"k","plan":{}}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"prepare_repair","id":1,"key":"k","approved":true}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"prepare_repair","id":1,"key":"k","repair_of":2}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"execute","id":9,"revision":1,"approved":true}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"reconcile","id":1,"effect":"applied"}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"inspect","id":1,"observations":[]}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"status","id":1,"id":2}}"#,
        r#"{"version":2,"sequence":9,"command":{"operation":"status","id":-2}}"#,
    ] {
        let reply = dispatch(&service, 10001, Some(10001), message.as_bytes()).await;
        assert_eq!(reply.result, Err(Failure::Malformed));
        assert_eq!(reply.sequence, None);
    }
    let message = serde_json::to_vec(&Request {
        version: VERSION + 1,
        sequence: 45,
        command: Command::Status {
            id: TransactionId(1),
        },
    })
    .map_err(|_| Error::InvalidInput)?;
    let reply = dispatch(&service, 10001, Some(10001), &message).await;
    assert_eq!(reply.result, Err(Failure::UnsupportedVersion));
    assert_eq!(reply.sequence, Some(45));
    Ok(())
}

#[tokio::test]
async fn socket_rejects_bad_frames_and_preserves_replacement()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let dir = directory.path();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let coordinator = service().map_err(|_| "coordinator")?;
    if geteuid().is_root() {
        assert!(TestServer::start(dir, coordinator).is_err());
        return Ok(());
    }
    let server = TestServer::start(dir, coordinator.clone())?;
    let path = server.client.path.clone();
    assert_eq!(fs::symlink_metadata(&path)?.mode() & 0o7777, 0o600);
    assert!(TestServer::start(dir, coordinator.clone()).is_err());
    let mut socket = UnixStream::connect(&path).await?;
    socket.write_all(b"garbage\n").await?;
    let reply = read_frame(&mut BufReader::new(socket), 2048).await?;
    let malformed: Reply = serde_json::from_slice(&reply)?;
    assert_eq!(malformed.result, Err(Failure::Malformed));

    let mut excessive = UnixStream::connect(&path).await?;
    excessive
        .write_all(&vec![b' '; MAX_REQUEST_BYTES + 1])
        .await?;
    let mut response = vec![];
    let end =
        tokio::time::timeout(Duration::from_secs(2), excessive.read_to_end(&mut response)).await?;
    assert!(end.is_err() || response.is_empty());
    let id = TransactionId(1);
    assert_eq!(server.client.status(id).await, Err(Failure::NotFound));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
    assert_eq!(server.client.status(id).await, Err(Failure::Transport));
    fs::remove_file(&path)?;
    fs::write(&path, b"other")?;
    assert_eq!(server.client.status(id).await, Err(Failure::Transport));
    server.close().await?;
    assert_eq!(fs::read(&path)?, b"other");
    assert!(TestServer::start(dir, coordinator.clone()).is_err());
    fs::remove_file(&path)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    assert!(TestServer::start(dir, coordinator).is_err());
    Ok(())
}
