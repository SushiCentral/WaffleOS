// SPDX-License-Identifier: Apache-2.0
use super::*;
use tokio::io::{AsyncWriteExt, BufReader};
use waffle_package_engine::{
    NativeProvider, Task,
    process::{CommandRunner, ReadCommand},
};
use waffle_system_api::{API_VERSION, Operation, Outcome, Request, packages::PackageSource};

struct Fixture;
impl CommandRunner for Fixture {
    fn run(&self, command: ReadCommand) -> Task<'_, String> {
        Box::pin(async move {
            match command {
                ReadCommand::FlatpakRuntimeApps { .. } => Ok(
                    "org.example.Calculator/x86_64/stable\torg.example.Platform/x86_64/1\n".into(),
                ),
                ReadCommand::PacmanInstalled => Ok("zlib 1:1.3-1\nbash 5.3-1\n".into()),
                ReadCommand::FlatpakUpdates {
                    remote,
                    kind: FlatpakKind::Runtime,
                    ..
                } if remote == "example" => Ok(
                    "runtime/org.example.Calculator/x86_64/stable\texample\t123456789abc\n".into(),
                ),
                ReadCommand::FlatpakDeployment {
                    id,
                    kind: FlatpakKind::Runtime,
                    ..
                } => Ok(format!("runtime/{id} example {}\n", "a".repeat(64))),
                ReadCommand::FlatpakCatalogCommit {
                    id,
                    remote,
                    kind: FlatpakKind::Runtime,
                    ..
                } if remote == "example" => Ok(format!("runtime/{id} {}\n", "b".repeat(64))),
                ReadCommand::FlatpakUpdates { remote, .. } if remote == "example" => {
                    Ok("app/org.example.Calculator/x86_64/stable\texample\t123456789abc\n".into())
                }
                ReadCommand::FlatpakDeployment { id, .. } => {
                    Ok(format!("app/{id} example {}\n", "a".repeat(64)))
                }
                ReadCommand::FlatpakCatalogCommit { id, remote, .. } if remote == "example" => {
                    Ok(format!("app/{id} {}\n", "b".repeat(64)))
                }
                ReadCommand::FlatpakActive { .. } => {
                    Ok("org.example.Calculator/x86_64/stable\texample\t000000000001\n".into())
                }
                ReadCommand::PacmanUpdates => Ok("bash 5.3-1 -> 5.3-2\n".into()),
                ReadCommand::PacmanSearch { .. } => Ok("core/bash 5.3-1\n    GNU shell\n".into()),
                ReadCommand::PacmanMetadata { .. } => Ok(
                    "Repository : core\nName : bash\nVersion : 5.3-1\nDescription : GNU shell\n"
                        .into(),
                ),
                _ => Err(WaffleError::new(
                    ErrorCode::BackendUnavailable,
                    "Fixture source unavailable.",
                )),
            }
        })
    }

    fn run_upgrade_preview(&self) -> Task<'_, String> {
        Box::pin(async {
            Ok(concat!(
                "add\tbash\t5.3-1\t5.3-2\tcore\n",
                "add\tlibexample\t\t1.0-1\tcore\n",
                "remove\tlibold\t2.0-1\n",
                "replace\tlibold\tlibexample\n",
            )
            .into())
        })
    }
}
fn service() -> Result<Arc<Service>> {
    let engine = PackageEngine::new(vec![
        Arc::new(NativeProvider::pacman(Arc::new(Fixture))),
        Arc::new(NativeProvider::flatpak(
            "example".into(),
            Arc::new(Fixture),
        )?),
    ])?;
    Ok(Arc::new(Service::new(Arc::new(engine), 1000)))
}

#[tokio::test]
async fn read_only_vertical_slice_over_framed_transport()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    for operation in [
        Operation::Health {},
        Operation::SystemInfo {},
        Operation::Updates {},
        Operation::FlatpakRuntimeApps {
            id: "org.example.Platform/x86_64/1".into(),
        },
        Operation::FlatpakRuntimeUpdates {},
        Operation::FlatpakRuntimeUpdateInfo {
            id: "org.example.Calculator/x86_64/stable".into(),
        },
        Operation::FlatpakUpdates {},
        Operation::FlatpakUpdateInfo {
            id: "org.example.Calculator/x86_64/stable".into(),
        },
        Operation::UpgradePreview {},
        Operation::Search {
            query: waffle_system_api::packages::PackageQuery {
                query: "bash".into(),
                source: Some(PackageSource::System),
            },
        },
        Operation::Metadata {
            source: PackageSource::System,
            id: "core/bash".into(),
        },
        Operation::Installed {
            query: waffle_system_api::packages::InstalledQuery {
                source: Some(PackageSource::System),
                ..Default::default()
            },
        },
    ] {
        let service = service()?;
        let (client, server) = tokio::io::duplex(65536);
        let task = tokio::spawn(async move { service.serve_one(server, Some(1000)).await });
        let mut client = BufReader::new(client);
        let request = Request {
            version: API_VERSION,
            id: 42,
            operation: operation.clone(),
        };
        write_frame(client.get_mut(), &request, MAX_REQUEST_BYTES).await?;
        let response = waffle_system_api::decode_response(
            &read_frame(&mut client, MAX_RESPONSE_BYTES).await?,
            &request,
        )?;
        assert_eq!(response.id, Some(42));
        let Outcome::Ok { data } = response.outcome else {
            return Err("Unexpected service failure".into());
        };
        match (operation, data) {
            (
                Operation::FlatpakRuntimeUpdateInfo { id },
                Data::FlatpakRuntimeUpdateInfo { info },
            )
            | (Operation::FlatpakUpdateInfo { id }, Data::FlatpakUpdateInfo { info }) => {
                assert_eq!(info.id, id);
                assert_eq!(info.remote, "example");
                assert_eq!(info.installed_commit, "a".repeat(64));
                assert_eq!(info.available_commit, "b".repeat(64));
            }
            (Operation::FlatpakRuntimeUpdates {}, Data::FlatpakRuntimeUpdates { results })
            | (Operation::FlatpakUpdates {}, Data::FlatpakUpdates { results }) => {
                assert_eq!(
                    results.scope,
                    waffle_system_api::packages::InstallationScope::System
                );
                assert_eq!(results.remote, "example");
                assert!(!results.truncated);
                assert_eq!(results.packages.len(), 1);
                assert_eq!(
                    results.packages[0].id,
                    "org.example.Calculator/x86_64/stable"
                );
                assert_eq!(results.packages[0].installed_commit_prefix, "000000000001");
                assert_eq!(results.packages[0].available_commit_prefix, "123456789abc");
            }
            (Operation::Updates {}, Data::Updates { results }) => {
                assert_eq!(results.packages.len(), 1);
                assert_eq!(results.packages[0].name, "bash");
                assert_eq!(results.packages[0].installed_version, "5.3-1");
                assert_eq!(results.packages[0].available_version, "5.3-2");
                assert!(!results.packages[0].ignored);
            }
            (Operation::FlatpakRuntimeApps { id }, Data::FlatpakRuntimeApps { results }) => {
                assert_eq!(results.id, id);
                assert_eq!(results.apps, ["org.example.Calculator/x86_64/stable"]);
                assert!(!results.truncated);
            }
            (Operation::UpgradePreview {}, Data::UpgradePreview { preview }) => {
                assert_eq!(preview.additions.len(), 2);
                assert_eq!(preview.additions[0].name, "bash");
                assert_eq!(
                    preview.additions[0].installed_version.as_deref(),
                    Some("5.3-1")
                );
                assert_eq!(preview.additions[1].installed_version, None);
                assert_eq!(preview.removals[0].name, "libold");
                assert_eq!(preview.replacements[0].new_name, "libexample");
            }
            (Operation::Search { .. }, Data::Search { results }) => {
                assert_eq!(results.candidates[0].id, "core/bash")
            }
            (Operation::Metadata { .. }, Data::Metadata { package }) => {
                assert_eq!(package.name, "bash")
            }
            (Operation::Installed { .. }, Data::Installed { results }) => {
                assert_eq!(results.packages[0].id, "bash");
                assert_eq!(results.packages[0].origin, None);
                assert_eq!(results.total, 2);
                assert_eq!(results.packages.len(), 2);
                assert_eq!(results.packages[0].name, "bash");
                assert_eq!(results.packages[0].version.as_deref(), Some("5.3-1"));
                assert_eq!(results.next_offset, None);
                assert!(results.failures.is_empty());
            }
            (
                Operation::Health {},
                Data::Health {
                    mutations_enabled, ..
                },
            ) => assert!(!mutations_enabled),
            (Operation::SystemInfo {}, Data::SystemInfo { architecture, .. }) => {
                assert!(!architecture.is_empty())
            }
            _ => return Err("Mismatched response type".into()),
        }
        task.await??;
    }
    Ok(())
}

#[tokio::test]
async fn authorization_precedes_decoding_and_root_is_refused() -> Result<()> {
    let service = service()?;
    for uid in [None, Some(0), Some(1001)] {
        let response = service.handle(b"malformed", uid).await;
        assert!(matches!(
            response.outcome,
            Outcome::Error {
                error: WaffleError {
                    code: ErrorCode::Unauthorized,
                    ..
                }
            }
        ));
    }
    let root = Service::new(Arc::new(PackageEngine::new(vec![])?), 0);
    assert!(root.authorize(Some(0)).is_err());
    Ok(())
}

#[tokio::test]
async fn malformed_oversized_and_unavailable_requests_are_structured()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let service = service()?;
    for frame in [b"not-json".to_vec(), vec![b'x'; MAX_REQUEST_BYTES + 1],
        br#"{"version":2,"id":1,"operation":{"type":"install"}}"#.to_vec(),
        br#"{"version":99,"id":1,"operation":{"type":"health"}}"#.to_vec(),
        br#"{"version":2,"id":1,"operation":{"type":"metadata","source":"flatpak","id":"org.test.App/x86_64/stable"}}"#.to_vec()] {
        assert!(matches!(service.handle(&frame, Some(1000)).await.outcome, Outcome::Error { .. }));
    }
    let (mut client, server) = tokio::io::duplex(65536);
    let task = tokio::spawn(async move { service.serve_one(server, Some(1000)).await });
    client.write_all(&vec![b'x'; MAX_REQUEST_BYTES + 1]).await?;
    let response = read_frame(&mut BufReader::new(client), MAX_RESPONSE_BYTES).await?;
    assert!(matches!(
        serde_json::from_slice::<Response>(&response)?.outcome,
        Outcome::Error {
            error: WaffleError {
                code: ErrorCode::InvalidInput,
                ..
            }
        }
    ));
    task.await??;
    Ok(())
}

#[tokio::test]
async fn idle_connection_deadline_is_enforceable() -> Result<()> {
    let service = service()?;
    let (_client, server) = tokio::io::duplex(64);
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        service.serve_one(server, Some(1000)),
    )
    .await;
    assert!(result.is_err());
    Ok(())
}
