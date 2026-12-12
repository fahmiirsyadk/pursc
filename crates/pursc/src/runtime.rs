//! Where the runtime archive and C header come from. A release build embeds `libpursrt.a` for the host
//! (`PURSC_EMBED_RUNTIMES`), unpacked into the cache on first use, and downloads cross-target runtimes on demand
//! (SHA-256 verified). A build from the repo finds them beside the executable or in cargo's target directory.
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

include!(concat!(env!("OUT_DIR"), "/runtimes.rs"));

pub const HOST: &str = env!("PURSC_HOST_TRIPLE");
const HEADER: &str = include_str!("../../../include/pursc.h");
const RELEASE_TARGETS: &[&str] = &[
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
    "aarch64-unknown-linux-musl",
    "aarch64-apple-darwin",
];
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
    if RELEASE_TARGETS.contains(&triple) && (!RUNTIMES.is_empty() || std::env::var_os("PURSC_RELEASE_URL").is_some()) {
        return fetch_runtime(&crate::pkg::home()?, triple, &release_url());
    }
    let built = embedded_targets();
    if built.is_empty() {
        bail!("no runtime for {triple}: run `cargo build --release -p pursrt{}` or set PURSC_RUNTIME", if triple == HOST { String::new() } else { format!(" --target {triple}") })
    }
    bail!("this pursc has no runtime for {triple}; it has {} (supported release targets: {}). Set PURSC_RUNTIME to a libpursrt.a for {triple}", built.join(", "), RELEASE_TARGETS.join(", "))
}

fn release_url() -> String {
    std::env::var("PURSC_RELEASE_URL")
        .unwrap_or_else(|_| format!("https://github.com/fahmiirsyadk/pursc/releases/download/v{}", env!("CARGO_PKG_VERSION")))
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    if let Some(p) = url.strip_prefix("file://") {
        return fs::read(p).with_context(|| format!("reading {p}"));
    }
    crate::pkg::http::get(url)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) { let _ = write!(out, "{b:02x}"); }
    out
}

fn fetch_runtime(home: &Path, triple: &str, base_url: &str) -> Result<PathBuf> {
    let lib = home.join("runtime").join(env!("CARGO_PKG_VERSION")).join(triple).join("libpursrt.a");
    if lib.is_file() { return Ok(lib); }
    let base = base_url.trim_end_matches('/');
    let gz_url = format!("{base}/pursrt-{triple}.a.gz");
    let sha_url = format!("{gz_url}.sha256");
    let gz = fetch_bytes(&gz_url).with_context(|| format!("downloading runtime for {triple}"))?;
    let sha_bytes = fetch_bytes(&sha_url).with_context(|| format!("downloading checksum for {triple} runtime"))?;
    let expected = std::str::from_utf8(&sha_bytes).context("invalid utf-8 in runtime checksum")?.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let actual = sha256_hex(&gz);
    ensure!(!expected.is_empty() && expected == actual, "runtime checksum mismatch for {triple}: expected {expected}, got {actual}");
    unpack(&gz, &lib).with_context(|| format!("unpacking downloaded runtime for {triple}"))?;
    Ok(lib)
}

/// `archive` linked once into one relocatable object (an ELF `ld -r` through `cc`) that holds only what the
/// runtime's own exported symbols reach, without debug info, so a program's link reads a
/// fraction of the archive. Cached beside it until the archive changes; `None` when it cannot be built, and the
/// caller links the archive itself.
pub fn prelinked(archive: &Path, cc: &str) -> Option<PathBuf> {
    use object::{read::archive::ArchiveFile, Object, ObjectSymbol};
    let obj = archive.with_extension("o");
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    if modified(&obj).is_some_and(|o| Some(o) >= modified(archive)) { return Some(obj) }
    let bytes = fs::read(archive).ok()?;
    let mut roots = std::collections::BTreeSet::new();
    for m in ArchiveFile::parse(&*bytes).ok()?.members() {
        let m = m.ok()?;
        if !m.name().starts_with(b"pursrt") { continue }
        for s in object::File::parse(m.data(&*bytes).ok()?).ok()?.symbols() {
            let name = s.name().ok()?;
            if s.is_global() && s.is_definition() && !name.starts_with("_ZN") && !name.starts_with("_R") { roots.insert(format!("-Wl,-u,{name}")); }
        }
    }
    let tmp = obj.with_extension(format!("o.{}.{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let ok = std::process::Command::new(cc)
        .args(["-r", "-nostdlib", "-Wl,-S", "-Wl,--gc-sections", "-Wl,--whole-archive"])
        .arg(archive)
        .arg("-Wl,--no-whole-archive")
        .args(&roots)
        .arg("-o")
        .arg(&tmp)
        .status()
        .is_ok_and(|s| s.success());
    if ok && fs::rename(&tmp, &obj).is_ok() { return Some(obj) }
    let _ = fs::remove_file(&tmp);
    None
}

/// The runtime as a shared library beside `archive`, for dev builds on Linux: linking a program against it takes a
/// few milliseconds instead of the 100+ ms that pulling the needed members out of the 70 MB archive does. Built once
/// per archive (rebuilt when the archive is newer), atomically, so parallel links can race on it.
pub fn shared(archive: &Path, cc: &str, linker_flag: Option<&str>) -> Option<PathBuf> {
    let so = archive.with_extension("so");
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    if modified(&so).is_some_and(|o| Some(o) >= modified(archive)) { return Some(so) }
    let tmp = so.with_extension(format!("so.{}.{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let ok = std::process::Command::new(cc)
        .args(["-shared", "-Wl,--whole-archive"])
        .arg(archive)
        .args(["-Wl,--no-whole-archive", "-lpthread", "-ldl", "-lm", "-o"])
        .arg(&tmp)
        .args(linker_flag)
        .status()
        .is_ok_and(|s| s.success());
    if ok && fs::rename(&tmp, &so).is_ok() { return Some(so) }
    let _ = fs::remove_file(&tmp);
    None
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

    #[test]
    fn fetch_runtime_downloads_verifies_sha256_and_caches() {
        let home = temp_dir("fetch-home");
        let dist = temp_dir("fetch-dist");
        fs::create_dir_all(&dist).unwrap();
        let payload = b"!<arch>\nfetched archive bytes";
        let mut gz = Vec::new();
        {
            let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            enc.write_all(payload).unwrap();
            enc.finish().unwrap();
        }
        let triple = "x86_64-unknown-linux-musl";
        let gz_name = format!("pursrt-{triple}.a.gz");
        fs::write(dist.join(&gz_name), &gz).unwrap();
        fs::write(dist.join(format!("{gz_name}.sha256")), format!("{}  {gz_name}\n", sha256_hex(&gz))).unwrap();

        let url = format!("file://{}", dist.display());
        let lib = fetch_runtime(&home, triple, &url).unwrap();
        assert_eq!(fs::read(&lib).unwrap(), payload);

        // Repeat call hits cache without re-downloading.
        fs::remove_file(dist.join(&gz_name)).unwrap();
        assert_eq!(fetch_runtime(&home, triple, &url).unwrap(), lib);

        // Tampered checksum fails cleanly.
        let home2 = temp_dir("fetch-home-bad");
        fs::write(dist.join(&gz_name), &gz).unwrap();
        fs::write(dist.join(format!("{gz_name}.sha256")), format!("{}  {gz_name}\n", "0".repeat(64))).unwrap();
        assert!(fetch_runtime(&home2, triple, &url).is_err());
        assert!(!home2.exists());

        fs::remove_dir_all(&home).unwrap();
        let _ = fs::remove_dir_all(&home2);
        fs::remove_dir_all(&dist).unwrap();
    }
}
