//! Where the runtime archive and C header come from. A release build embeds `libpursrt.a` for each target it was
//! built with (`PURSC_EMBED_RUNTIMES`), unpacked into the cache on first use. A build from the repo finds them
//! beside the executable or in cargo's target directory instead.
use anyhow::{bail, Context, Result};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

include!(concat!(env!("OUT_DIR"), "/runtimes.rs"));

pub const HOST: &str = env!("PURSC_HOST_TRIPLE");
const HEADER: &str = include_str!("../../../include/pursc.h");
static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn embedded_targets() -> Vec<&'static str> {
    RUNTIMES.iter().map(|(t, ..)| *t).collect()
}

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
    let built = embedded_targets();
    if built.is_empty() {
        bail!("no runtime for {triple}: run `cargo build --release -p pursrt{}` or set PURSC_RUNTIME", if triple == HOST { String::new() } else { format!(" --target {triple}") })
    }
    bail!("this pursc has no runtime for {triple}; it has {}. Set PURSC_RUNTIME to a libpursrt.a for {triple}", built.join(", "))
}

/// A directory holding `pursc.h`, for C FFI sources.
pub fn include_dir() -> Result<PathBuf> {
    include_dir_in(&crate::pkg::home()?)
}

fn include_dir_in(home: &Path) -> Result<PathBuf> {
    let dir = home.join("include").join(env!("CARGO_PKG_VERSION"));
    let h = dir.join("pursc.h");
    if fs::read_to_string(&h).ok().as_deref() != Some(HEADER) {
        fs::create_dir_all(&dir)?;
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("pursc.h.{}.{seq}", std::process::id()));
        if let Err(e) = fs::write(&tmp, HEADER).and_then(|()| fs::rename(&tmp, &h)) {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    Ok(dir)
}

fn unpack(gz: &[u8], lib: &Path) -> Result<()> {
    let dir = lib.parent().context("runtime path has no parent")?;
    fs::create_dir_all(dir)?;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!("libpursrt.a.{}.{seq}", std::process::id()));
    let res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        io::copy(&mut flate2::read::GzDecoder::new(gz), &mut f)?;
        drop(f);
        fs::rename(&tmp, lib)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pursc-runtime-{name}-{}-{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn include_dir_writes_atomically_and_is_idempotent() {
        let home = temp_dir("include");
        let dir = include_dir_in(&home).unwrap();
        assert_eq!(fs::read_to_string(dir.join("pursc.h")).unwrap(), HEADER);
        let entries: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(include_dir_in(&home).unwrap(), dir);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn unpack_writes_archive_and_cleans_up_on_corrupt_gzip() {
        let home = temp_dir("unpack");
        let payload = b"!<arch>\nfake archive bytes";
        let mut gz = Vec::new();
        {
            let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            enc.write_all(payload).unwrap();
            enc.finish().unwrap();
        }
        let lib = home.join("runtime/x86_64/libpursrt.a");
        unpack(&gz, &lib).unwrap();
        assert_eq!(fs::read(&lib).unwrap(), payload);
        let entries: Vec<_> = fs::read_dir(lib.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries.len(), 1);

        let bad = home.join("bad/libpursrt.a");
        assert!(unpack(b"not valid gzip", &bad).is_err());
        assert!(!bad.exists());
        let bad_entries: Vec<_> = fs::read_dir(bad.parent().unwrap()).unwrap().collect();
        assert!(bad_entries.is_empty());

        fs::remove_dir_all(&home).unwrap();
    }
}
