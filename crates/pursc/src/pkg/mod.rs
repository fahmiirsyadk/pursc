//! Packages from the PureScript registry: resolve a project's dependencies against a package set, fetch the
//! tarballs into the global cache, and record what was used in `pursc.lock`.
pub mod builtin;
pub mod http;
pub mod manifest;
pub mod purs;

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use manifest::Manifest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
};

const LOCK: &str = "pursc.lock";
const JOBS: usize = 8;

#[derive(Serialize, Deserialize)]
pub struct Lock {
    pub purs: String,
    #[serde(rename = "packageSet")]
    pub package_set: String,
    pub direct: Vec<String>,
    pub packages: BTreeMap<String, Locked>,
}

#[derive(Serialize, Deserialize)]
pub struct Locked {
    pub version: String,
    pub sha256: String,
}

#[derive(Deserialize)]
struct PursJson {
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

/// `PURSC_HOME`, else `$XDG_CACHE_HOME/pursc`, else `~/.cache/pursc`.
pub fn home() -> Result<PathBuf> {
    let dir = if let Some(dir) = std::env::var_os("PURSC_HOME") {
        PathBuf::from(dir)
    } else if let Some(cache) = std::env::var_os("XDG_CACHE_HOME") {
        PathBuf::from(cache).join("pursc")
    } else {
        PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".cache/pursc")
    };
    Ok(std::path::absolute(dir)?)
}

/// Brings the project's packages in place. A lock that matches the manifest, the package set and the purs
/// version is used as it is, so a cached project builds with no network. Otherwise the packages are resolved
/// again and the lock is rewritten.
pub fn install(dir: &Path, m: &Manifest, home: &Path) -> Result<Lock> {
    let fresh = read_lock(dir)?.filter(|l| {
        let builtins_current = l.packages.iter().all(|(name, p)| builtin::get(name).is_none_or(|b| b.version() == p.version));
        l.purs == purs::VERSION && l.package_set == m.set && l.direct == m.direct && builtins_current
    });
    if let Some(lock) = fresh {
        par_map(lock.packages.iter().collect(), |(name, l)| ensure_package(home, name, &l.version, &l.sha256))?;
        return Ok(lock);
    }
    let lock = resolve(m, home)?;
    fs::write(dir.join(LOCK), serde_json::to_string_pretty(&lock)? + "\n")?;
    Ok(lock)
}

fn read_lock(dir: &Path) -> Result<Option<Lock>> {
    let file = dir.join(LOCK);
    if !file.exists() { return Ok(None) }
    let lock = serde_json::from_slice(&fs::read(&file)?).with_context(|| format!("reading {}; delete it to relock", file.display()))?;
    Ok(Some(lock))
}

/// Breadth-first over the package set: each wave fetches its packages in parallel, and each package's purs.json
/// names the next wave. A dependency must be in the set, at a version that its range allows. pursc's builtin
/// packages give no ranges, and take whatever the set has.
fn resolve(m: &Manifest, home: &Path) -> Result<Lock> {
    let set = package_set(&m.set, home)?;
    let mut seen: BTreeSet<String> = m.direct.iter().cloned().collect();
    let mut wave = m.direct.clone();
    let mut packages = BTreeMap::new();
    while !wave.is_empty() {
        let fetched = par_map(std::mem::take(&mut wave), |name| {
            if let Some(b) = builtin::get(&name) {
                let (version, sha256) = (b.version(), b.sha256());
                ensure_package(home, &name, &version, &sha256)?;
                return Ok((name, version, sha256, b.dependencies().into_iter().map(|d| (d, String::new())).collect()));
            }
            let version = set.get(&name).with_context(|| format!("{name} is not in package set {}", m.set))?;
            let sha256 = registry_sha256(&name, version)?;
            ensure_package(home, &name, version, &sha256)?;
            let purs: PursJson = serde_json::from_slice(&fs::read(package_dir(home, &name, version).join("purs.json"))?)?;
            Ok((name, version.clone(), sha256, purs.dependencies))
        })?;
        for (name, version, sha256, deps) in fetched {
            for (dep, range) in deps {
                let have = set.get(&dep).with_context(|| format!("{name} needs {dep}, which is not in package set {}", m.set))?;
                if !range.is_empty() {
                    let req = semver::VersionReq::parse(&range.split_whitespace().collect::<Vec<_>>().join(", "))?;
                    ensure!(req.matches(&semver::Version::parse(have)?), "{name} needs {dep} {range}, but package set {} has {have}", m.set);
                }
                if seen.insert(dep.clone()) { wave.push(dep) }
            }
            packages.insert(name, Locked { version, sha256 });
        }
    }
    Ok(Lock { purs: purs::VERSION.into(), package_set: m.set.clone(), direct: m.direct.clone(), packages })
}

pub fn package_set(set: &str, home: &Path) -> Result<BTreeMap<String, String>> {
    #[derive(Deserialize)]
    struct Set { packages: BTreeMap<String, String> }
    let file = home.join("registry").join(format!("{set}.json"));
    let text = if file.exists() {
        fs::read(&file)?
    } else {
        let bytes = http::get(&format!("{}/package-sets/{set}.json", registry_url()))?;
        store(&file, &bytes)?;
        bytes
    };
    Ok(serde_json::from_slice::<Set>(&text).with_context(|| format!("package set {set}"))?.packages)
}

/// The sha256 that the registry lists for one published version, as lowercase hex.
fn registry_sha256(name: &str, version: &str) -> Result<String> {
    let meta: serde_json::Value = serde_json::from_slice(&http::get(&format!("{}/metadata/{name}.json", registry_url()))?)?;
    let hash = meta["published"][version]["hash"].as_str().with_context(|| format!("no hash for {name} {version} in the registry"))?;
    let digest = STANDARD.decode(hash.strip_prefix("sha256-").with_context(|| format!("unexpected hash {hash}"))?)?;
    Ok(hex(&digest))
}

fn ensure_package(home: &Path, name: &str, version: &str, sha256: &str) -> Result<()> {
    let dir = package_dir(home, name, version);
    if let Some(b) = builtin::get(name) { return b.unpack(&dir) }
    if dir.exists() { return Ok(()) }
    let archive = home.join("archives").join(format!("{name}-{version}.tar.gz"));
    download(&format!("{}/{name}/{version}.tar.gz", packages_url()), &archive, sha256)?;
    unpack(&archive, &dir)
}

fn package_dir(home: &Path, name: &str, version: &str) -> PathBuf {
    home.join("pkg").join(format!("{name}-{version}"))
}

/// Source globs for purs: the project's `src/` and `extra` directory (`test` or `web`), then every locked package's.
pub fn sources(dir: &Path, home: &Path, lock: &Lock, extra: Option<&str>) -> Vec<PathBuf> {
    srcs(dir, home, lock, &extra.into_iter().collect::<Vec<_>>())
}

/// Every glob a compiler or an IDE needs: `src/`, `test/` and `web/` where they exist, then the locked packages.
pub fn all_sources(dir: &Path, home: &Path, lock: &Lock) -> Vec<PathBuf> {
    srcs(dir, home, lock, &["test", "web"])
}

fn srcs(dir: &Path, home: &Path, lock: &Lock, extras: &[&str]) -> Vec<PathBuf> {
    let mut globs = vec![dir.join("src/**/*.purs")];
    globs.extend(extras.iter().filter(|d| dir.join(d).is_dir()).map(|d| dir.join(d).join("**/*.purs")));
    globs.extend(lock.packages.iter().map(|(name, l)| package_dir(home, name, &l.version).join("src/**/*.purs")));
    globs
}

/// Downloads `url` to `file` unless `file` already holds the expected sha256. The file is written under a temporary
/// name and renamed, so an interrupted run leaves no partial archive behind.
pub fn download(url: &str, file: &Path, sha256: &str) -> Result<()> {
    if file.exists() && hex(&Sha256::digest(fs::read(file)?)) == sha256 { return Ok(()) }
    let bytes = http::get(url)?;
    let got = hex(&Sha256::digest(&bytes));
    ensure!(got == sha256, "sha256 of {url} is {got}, expected {sha256}");
    store(file, &bytes)
}

fn store(file: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir_all(file.parent().context("path has no parent")?)?;
    let tmp = PathBuf::from(format!("{}.{}.part", file.display(), std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))
}

/// Unpacks a `.tar.gz` whose single top-level folder becomes `dest`. The archive is extracted beside `dest`
/// and renamed into place, so a half-extracted package never appears under its final name.
pub fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    let stage = PathBuf::from(format!("{}.{}.stage", dest.display(), std::process::id()));
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage)?;
    tar::Archive::new(GzDecoder::new(fs::File::open(archive)?)).unpack(&stage).with_context(|| format!("unpacking {}", archive.display()))?;
    let root = fs::read_dir(&stage)?.next().with_context(|| format!("{} is empty", archive.display()))??.path();
    if !dest.exists() {
        fs::create_dir_all(dest.parent().context("path has no parent")?)?;
        if let Err(e) = fs::rename(root, dest) {
            if !dest.exists() { return Err(e).with_context(|| format!("installing {}", dest.display())) }
        }
    }
    fs::remove_dir_all(&stage)?;
    Ok(())
}

/// Runs `f` over `items` on up to `JOBS` threads and returns the results in input order. The threads get the
/// main thread's 8 MiB of stack, since CoreFn parsing and codegen recurse as deep as the program's expressions.
pub fn par_map<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> Result<R> + Sync) -> Result<Vec<R>> {
    let n = items.len();
    let queue = Mutex::new(items.into_iter().enumerate().collect::<Vec<_>>());
    let results = Mutex::new((0..n).map(|_| None).collect::<Vec<Option<Result<R>>>>());
    thread::scope(|s| {
        for _ in 0..JOBS.min(n) {
            let _ = thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, || loop {
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop();
                let Some((i, item)) = next else { break };
                let r = f(item);
                results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|r| r.unwrap_or_else(|| Err(anyhow!("worker lost")))).collect()
}

fn registry_url() -> String {
    std::env::var("PURSC_REGISTRY_URL").unwrap_or_else(|_| "https://raw.githubusercontent.com/purescript/registry/main".into())
}

fn packages_url() -> String {
    std::env::var("PURSC_PACKAGES_URL").unwrap_or_else(|_| "https://packages.registry.purescript.org".into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
