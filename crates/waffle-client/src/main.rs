// SPDX-License-Identifier: Apache-2.0
//! Small diagnostic client; no installation/elevation commands.
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::{
    API_VERSION, Operation, Outcome, Request,
    packages::{PackageQuery, PackageSource},
};

fn parse(args: &[String]) -> Result<Operation> {
    fn source(value: &str) -> Result<PackageSource> {
        match value {
            "system" => Ok(PackageSource::System),
            "flatpak" => Ok(PackageSource::Flatpak),
            _ => Err(usage()),
        }
    }
    match args {
        [command] if command == "health" => Ok(Operation::Health {}),
        [command] if command == "system-info" => Ok(Operation::SystemInfo {}),
        [command] if command == "installed" => Ok(Operation::Installed {}),
        [command] if command == "updates" => Ok(Operation::Updates {}),
        [command] if command == "upgrade-preview" => Ok(Operation::UpgradePreview {}),
        [command, query] if command == "search" => Ok(Operation::Search {
            query: PackageQuery {
                query: query.clone(),
                source: None,
            },
        }),
        [command, selected, query] if command == "search" => Ok(Operation::Search {
            query: PackageQuery {
                query: query.clone(),
                source: Some(source(selected)?),
            },
        }),
        [command, selected, id] if command == "metadata" => Ok(Operation::Metadata {
            source: source(selected)?,
            id: id.clone(),
        }),
        _ => Err(usage()),
    }
}
fn usage() -> WaffleError {
    WaffleError::new(
        ErrorCode::InvalidInput,
        "Usage: waffle-client health | system-info | installed | updates | upgrade-preview | search [system|flatpak] TEXT | metadata system|flatpak ID",
    )
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let result = async {
        let args: Vec<_> = std::env::args().skip(1).collect();
        if args == ["--version"] {
            println!("waffle-client {}", waffle_core::VERSION);
            return Ok(());
        }
        let operation = parse(&args)?;
        let response = waffle_client::Client::default()
            .call(&Request {
                version: API_VERSION,
                id: 1,
                operation,
            })
            .await?;
        let json = serde_json::to_string_pretty(&response)
            .map_err(|_| WaffleError::new(ErrorCode::Io, "Cannot format the response."))?;
        println!("{json}");
        if let Outcome::Error { error } = response.outcome {
            return Err(error);
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_rejects_mutations_and_unknown_sources() {
        assert!(parse(&["install".into(), "bash".into()]).is_err());
        assert!(parse(&["search".into(), "aur".into(), "bash".into()]).is_err());
        assert!(parse(&["health".into()]).is_ok());
    }

    #[test]
    fn installed_accepts_no_arguments() {
        assert!(matches!(
            parse(&["installed".into()]),
            Ok(Operation::Installed {})
        ));
        assert!(parse(&["installed".into(), "bash".into()]).is_err());
    }

    #[test]
    fn updates_accepts_no_arguments() {
        assert!(matches!(
            parse(&["updates".into()]),
            Ok(Operation::Updates {})
        ));
        assert!(parse(&["updates".into(), "--refresh".into()]).is_err());
    }

    #[test]
    fn upgrade_preview_accepts_no_arguments() {
        assert!(matches!(
            parse(&["upgrade-preview".into()]),
            Ok(Operation::UpgradePreview {})
        ));
        assert!(parse(&["upgrade-preview".into(), "--apply".into()]).is_err());
    }
}
