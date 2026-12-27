// SPDX-License-Identifier: Apache-2.0
//! Small diagnostic client; no installation/elevation commands.
use waffle_core::{ErrorCode, Result, WaffleError};
use waffle_system_api::{
    API_VERSION, Operation, Outcome, Request,
    packages::{InstalledQuery, PackageQuery, PackageSource},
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
        [command] if command == "updates" => Ok(Operation::Updates {}),
        [command, source] if command == "updates" && source == "flatpak" => {
            Ok(Operation::FlatpakUpdates {})
        }
        [command, source, kind]
            if command == "updates" && source == "flatpak" && kind == "runtime" =>
        {
            Ok(Operation::FlatpakRuntimeUpdates {})
        }
        [command, source, kind, id]
            if command == "update-info" && source == "flatpak" && kind == "runtime" =>
        {
            waffle_system_api::packages::validate_id(PackageSource::Flatpak, id)?;
            Ok(Operation::FlatpakRuntimeUpdateInfo { id: id.clone() })
        }
        [command, source, id] if command == "runtime-apps" && source == "flatpak" => {
            waffle_system_api::packages::validate_id(PackageSource::Flatpak, id)?;
            Ok(Operation::FlatpakRuntimeApps { id: id.clone() })
        }
        [command, selected, id] if command == "update-info" && selected == "flatpak" => {
            waffle_system_api::packages::validate_id(PackageSource::Flatpak, id)?;
            Ok(Operation::FlatpakUpdateInfo { id: id.clone() })
        }
        [command] if command == "upgrade-preview" => Ok(Operation::UpgradePreview {}),
        [command] if command == "installed" => Ok(Operation::Installed {
            query: InstalledQuery::default(),
        }),
        [command, selected] if command == "installed" => Ok(Operation::Installed {
            query: InstalledQuery {
                source: if selected == "all" {
                    None
                } else {
                    Some(source(selected)?)
                },
                ..InstalledQuery::default()
            },
        }),
        [command, selected, offset] if command == "installed" => Ok(Operation::Installed {
            query: InstalledQuery {
                source: if selected == "all" {
                    None
                } else {
                    Some(source(selected)?)
                },
                offset: offset.parse().map_err(|_| usage())?,
                ..InstalledQuery::default()
            },
        }),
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
        "Usage: waffle-client health | system-info | updates [flatpak [runtime]] | update-info flatpak [runtime] ID | runtime-apps flatpak ID | upgrade-preview | search [system|flatpak] TEXT | metadata system|flatpak ID | installed [all|system|flatpak [OFFSET]]",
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
    fn installed_cli_paging_and_source_validation() -> Result<()> {
        let Operation::Installed { query } =
            parse(&["installed".into(), "all".into(), "100".into()])?
        else {
            return Err(usage());
        };
        assert_eq!(query.offset, 100);
        assert_eq!(query.limit, 100);
        assert_eq!(query.source, None);
        for args in [
            vec!["installed", "aur"],
            vec!["installed", "system", "-1"],
            vec!["installed", "flatpak", "4294967296"],
            vec!["installed", "system", "--refresh"],
        ] {
            assert!(parse(&args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
        }
        Ok(())
    }
    #[test]
    fn installed_accepts_no_arguments() {
        assert!(matches!(
            parse(&["installed".into()]),
            Ok(Operation::Installed { .. })
        ));
        assert!(parse(&["installed".into(), "bash".into()]).is_err());
    }

    #[test]
    fn updates_accepts_only_the_named_flatpak_read() {
        assert!(matches!(
            parse(&["updates".into(), "flatpak".into()]),
            Ok(Operation::FlatpakUpdates {})
        ));
        for arg in ["system", "flathub", "--user", "--apply", "--refresh"] {
            assert!(parse(&["updates".into(), "flatpak".into(), arg.into()]).is_err());
        }
        assert!(matches!(
            parse(&["updates".into()]),
            Ok(Operation::Updates {})
        ));
        assert!(parse(&["updates".into(), "--refresh".into()]).is_err());
    }

    #[test]
    fn exact_app_info_rejects_extra_arguments_and_other_sources() {
        let id = "org.example.App/x86_64/stable";
        let query = |source: &str, id: &str| vec!["update-info".into(), source.into(), id.into()];
        assert!(matches!(
            parse(&query("flatpak", id)),
            Ok(Operation::FlatpakUpdateInfo { .. })
        ));
        assert!(parse(&query("system", id)).is_err());
        assert!(parse(&query("flatpak", "--apply")).is_err());
        let mut args = query("flatpak", id);
        args.push("--user".into());
        assert!(parse(&args).is_err());
    }

    #[test]
    fn runtime_reads_require_a_fixed_kind_and_complete_identifier() {
        let id = "org.example.Platform/x86_64/1";
        let args = |line: &str| {
            line.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert!(matches!(
            parse(&args("updates flatpak runtime")),
            Ok(Operation::FlatpakRuntimeUpdates {})
        ));
        assert!(
            matches!(parse(&args(&format!("update-info flatpak runtime {id}"))),
            Ok(Operation::FlatpakRuntimeUpdateInfo { id: value }) if value == id)
        );
        for line in [
            "updates runtime",
            "updates flatpak runtime --user",
            "updates system runtime",
            "update-info flatpak runtime",
            "update-info flatpak runtime runtime/org.example.Platform/x86_64/1",
            "update-info flatpak runtime --apply",
            "update-info flatpak runtime org.example.Platform/x86_64/1 other",
        ] {
            assert!(parse(&args(line)).is_err());
        }
    }

    #[test]
    fn runtime_apps_only_accepts_a_single_flatpak_runtime_id() {
        let id = "org.example.Platform/x86_64/1";
        let read =
            |source: &str, value: &str| vec!["runtime-apps".into(), source.into(), value.into()];
        assert!(
            matches!(parse(&read("flatpak",id)), Ok(Operation::FlatpakRuntimeApps { id: value }) if value == id)
        );
        for (source, value) in [
            ("system", id),
            ("flatpak", "--help"),
            ("flatpak", "org.example.Platform"),
            ("flatpak", "runtime/org.example.Platform/x86_64/1"),
        ] {
            assert!(parse(&read(source, value)).is_err());
        }
        let mut extra = read("flatpak", id);
        extra.push("--user".into());
        assert!(parse(&extra).is_err());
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
