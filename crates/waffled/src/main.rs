// SPDX-License-Identifier: Apache-2.0
//! waffled process entry point. Unsupported hosts fail closed.
use waffle_config::Config;
use waffle_core::{ErrorCode, Result, WaffleError};

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match start().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn start() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        println!("waffled {}", waffle_core::VERSION);
        return Ok(());
    }
    let config = match args.as_slice() {
        [] => Config::default(),
        [flag, path] if flag == "--config" => Config::load(std::path::Path::new(path))?,
        _ => {
            return Err(WaffleError::new(
                ErrorCode::InvalidInput,
                "Usage: waffled [--config FILE] | --version",
            ));
        }
    };
    config.validate()?;
    waffle_logging::init(config.log_level)?;
    #[cfg(target_os = "linux")]
    {
        waffled::linux::run(config, waffled::linux::shutdown_signal()?).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(WaffleError::new(
            ErrorCode::UnsupportedOperation,
            "waffled requires Linux peer credentials. No insecure fallback is enabled.",
        ))
    }
}
