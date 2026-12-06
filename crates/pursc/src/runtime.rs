//! Where the runtime archive and C header come from. A release build embeds `libpursrt.a` for each target it was
//! built with (`PURSC_EMBED_RUNTIMES`), unpacked into the cache on first use. A build from the repo finds them
//! beside the executable or in cargo's target directory instead.
use anyhow::{bail, Context, Result};
use std::{fs, io, path::{Path, PathBuf}};

include!(concat!(env!("OUT_DIR"), "/runtimes.rs"));

pub const HOST: &str = env!("PURSC_HOST_TRIPLE");
const HEADER: &str = include_str!("../../../include/pursc.h");

pub fn archive(target: Option<&str>) -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("PURSC_RUNTIME") { return Ok(PathBuf::from(p)) }
    let triple = target.unwrap_or(HOST);
    if let Some((_, hash, gz)) = RUNTIMES.iter().find(|(t, ..)| *t == triple) {
        let lib = crate::pkg::home()?.join("runtime").join(format!("{}-{hash}", env!("CARGO_PKG_VERSION"))).join(triple).join("libpursrt.a");
        if !lib.is_file() { unpack(gz, &lib).with_context(|| format!("unpacking the runtime for {triple}"))? }
        return Ok(lib);
    }
    let exe = std::env::current_exe()?;
    let dev = if triple == HOST {
        exe.with_file_name("libpursrt.a")
    } else {
        exe.parent().and_then(Path::parent).map(|t| t.join(triple).join("release/libpursrt.a")).unwrap_or_default()
    };
    if dev.is_file() { return Ok(dev) }
    let built: Vec<_> = RUNTIMES.iter().map(|(t, ..)| *t).collect();
    if built.is_empty() {
        bail!("no runtime for {triple}: run `cargo build --release -p pursrt{}` or set PURSC_RUNTIME", if triple == HOST { String::new() } else { format!(" --target {triple}") })
    }
    bail!("this pursc has no runtime for {triple}; it has {}. Set PURSC_RUNTIME to a libpursrt.a for {triple}", built.join(", "))
}

/// A directory holding `pursc.h`, for C FFI sources.
pub fn include_dir() -> Result<PathBuf> {
    let dir = crate::pkg::home()?.join("include").join(env!("CARGO_PKG_VERSION"));
    let h = dir.join("pursc.h");
    if fs::read_to_string(&h).ok().as_deref() != Some(HEADER) {
        fs::create_dir_all(&dir)?;
        fs::write(&h, HEADER)?;
    }
    Ok(dir)
}

fn unpack(gz: &[u8], lib: &Path) -> Result<()> {
    let dir = lib.parent().unwrap();
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("libpursrt.a.{}", std::process::id()));
    io::copy(&mut flate2::read::GzDecoder::new(gz), &mut fs::File::create(&tmp)?)?;
    fs::rename(&tmp, lib)?;
    Ok(())
}
