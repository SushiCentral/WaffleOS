// SPDX-License-Identifier: Apache-2.0
//! Build the isolated preview process on native Arch hosts.
use std::{env, fs, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = "native/upgrade_preview.c";
    println!("cargo:rerun-if-changed={source}");
    if cfg!(feature = "packaged-preview")
        || !cfg!(target_os = "linux")
        || env::var("HOST")? != env::var("TARGET")?
    {
        return Ok(());
    }
    println!("cargo:rerun-if-changed=/etc/os-release");
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    if !release
        .lines()
        .any(|line| matches!(line, "ID=arch" | "ID=\"arch\""))
    {
        return Ok(());
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Missing Cargo output directory")?)
        .join("waffle-upgrade-preview");
    let status = Command::new("cc")
        .args([
            "-std=c17", "-Wall", "-Wextra", "-Werror", "-O2", source, "-o",
        ])
        .arg(&output)
        .arg("-lalpm")
        .status()?;
    if !status.success() {
        return Err("Could not build the native libalpm preview helper".into());
    }
    println!(
        "cargo:rustc-env=WAFFLE_BUILT_PREVIEW_HELPER={}",
        output.display()
    );
    Ok(())
}
