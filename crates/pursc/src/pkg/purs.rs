//! The purs frontend: the pinned release from github.com/purescript/purescript, checksum-verified and cached.
//! `PURSC_PURS` names a local binary to use instead.
use super::{download, unpack};
use anyhow::{Context, Result, bail};
use std::{path::{Path, PathBuf}, process::Command};

pub const VERSION: &str = "0.15.16";

pub fn binary(home: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("PURSC_PURS") { return Ok(path.into()) }
    let (asset, sha256) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => ("linux64", "44da9efb8a4e14519e8fd5350acc377a4b981e42351a78c53e9f84045bf38e22"),
        ("linux", "aarch64") => ("linux-arm64", "b8d153c5c6e0d8c9618a90824eb342b5818e14a92b0b6cdff753d9b353a927f3"),
        ("macos", "x86_64") => ("macos", "9f5bfdb7a468241c7106660bc6bd0209ce3f19ad197516ccdcd5c17df81958b6"),
        ("macos", "aarch64") => ("macos-arm64", "63f15a13e226efc260fb025c4a4ad7f66429b6685da607040b7bcc209332fcc4"),
        (os, arch) => bail!("no managed purs {VERSION} for {os} {arch}; set PURSC_PURS"),
    };
    let dir = home.join("purs").join(VERSION);
    if !dir.join("purs").exists() {
        let url = format!("https://github.com/purescript/purescript/releases/download/v{VERSION}/{asset}.tar.gz");
        let archive = home.join("archives").join(format!("purs-{VERSION}-{asset}.tar.gz"));
        download(&url, &archive, sha256).context("downloading purs")?;
        unpack(&archive, &dir)?;
    }
    Ok(dir.join("purs"))
}

/// `purs compile` into `<dir>/output`: CoreFn, the layout the native backend reads, and ES modules too when `js`.
pub fn compile(purs: &Path, dir: &Path, sources: &[PathBuf], js: bool) -> Result<()> {
    let codegen = if js { "js,corefn" } else { "corefn" };
    let status = Command::new(purs).current_dir(dir).args(["compile", "--codegen", codegen, "--output", "output"]).args(sources).status().context("running purs")?;
    if !status.success() { bail!("purs compile failed") }
    Ok(())
}
