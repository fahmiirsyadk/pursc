//! The project manifest: `spago.yaml`, or `purs.json` in the same shape (JSON is YAML). Only the package name,
//! dependencies, run, test and web entries, and the package set are read; spago's other fields are ignored.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{collections::{BTreeMap, BTreeSet}, fs, path::{Path, PathBuf}};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FfiLib {
    /// Path to a static library (`.a`), object (`.o`), or C source (`.c`), relative to the manifest directory.
    pub lib: String,
    #[serde(default)]
    pub link_flags: Vec<String>,
    pub foreigns: BTreeMap<String, FfiSpec>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FfiSpec {
    pub symbol: String,
    pub arity: usize,
}

#[derive(Clone, Debug)]
pub struct ResolvedFfiLib {
    pub lib: PathBuf,
    pub link_flags: Vec<String>,
    pub foreigns: BTreeMap<String, FfiSpec>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    package: Package,
    workspace: Option<Workspace>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Package {
    name: String,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    ffi: Vec<FfiLib>,
    #[serde(default)]
    test: Entry,
    #[serde(default)]
    run: Entry,
    #[serde(default)]
    web: WebEntry,
}

#[derive(Deserialize, Default)]
struct WebEntry {
    #[serde(flatten)]
    entry: Entry,
    public: Option<String>,
    out: Option<String>,
    api: Option<String>,
    #[serde(default)]
    bundled: bool,
    #[serde(default)]
    dev: Vec<String>,
    #[serde(default)]
    build: Vec<String>,
    #[serde(default)]
    hash: bool,
}

/// `package.web`: the browser app in `web/`. `public` (default `web/public`) is served and copied into `out`
/// (default `dist`); `build` commands run after each web build and `dev` commands run beside `pursc serve`.
/// `api` is the address (such as `127.0.0.1:8080`) the native `run` main serves on: `pursc serve` rebuilds and
/// restarts it with the web app and forwards the requests it has no file for to it. `bundled` says the page loads
/// `out`'s own `index.js`, built by a `dev` watcher such as `esbuild --watch`, instead of the unbundled modules.
/// `hash` gives the files the built pages reference content-hashed names after the `build` commands run.
pub struct Web {
    pub main: String,
    pub public: PathBuf,
    pub out: PathBuf,
    pub api: Option<String>,
    pub bundled: bool,
    pub dev: Vec<String>,
    pub build: Vec<String>,
    pub hash: bool,
}

/// `run`, `test` or `web`: the entry module and the dependencies only it needs.
#[derive(Deserialize, Default)]
struct Entry {
    #[serde(default)]
    dependencies: Vec<String>,
    main: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    package_set: PackageSet,
}

#[derive(Deserialize)]
struct PackageSet {
    registry: String,
}

pub struct Manifest {
    pub name: String,
    pub set: String,
    /// Dependencies of the package and of its run, test and web entries, sorted and without duplicates.
    pub direct: Vec<String>,
    pub run_main: String,
    pub test_main: String,
    pub web: Web,
    pub ffi: Vec<FfiLib>,
    pub file: PathBuf,
}

pub fn load(dir: &Path) -> Result<Manifest> {
    let file = ["spago.yaml", "purs.json"].iter().map(|f| dir.join(f)).find(|p| p.exists()).context("no spago.yaml or purs.json in this directory")?;
    let config: Config = serde_yaml_ng::from_str(&fs::read_to_string(&file)?).with_context(|| format!("reading {}", file.display()))?;
    let Some(workspace) = config.workspace else { bail!("{} needs workspace.packageSet.registry", file.display()) };
    let p = config.package;
    let direct = [p.dependencies, p.test.dependencies, p.run.dependencies, p.web.entry.dependencies].concat().into_iter().collect::<BTreeSet<_>>().into_iter().collect();
    Ok(Manifest {
        name: p.name,
        set: workspace.package_set.registry,
        direct,
        run_main: p.run.main.unwrap_or_else(|| "Main".into()),
        test_main: p.test.main.unwrap_or_else(|| "Test.Main".into()),
        web: Web {
            main: p.web.entry.main.unwrap_or_else(|| "Web.Main".into()),
            public: p.web.public.unwrap_or_else(|| "web/public".into()).into(),
            out: p.web.out.unwrap_or_else(|| "dist".into()).into(),
            api: p.web.api,
            bundled: p.web.bundled,
            dev: p.web.dev,
            build: p.web.build,
            hash: p.web.hash,
        },
        ffi: p.ffi,
        file,
    })
}

/// Reads `ffi` entries from a project manifest (`{ package: { ffi: [...] } }`), standalone `{ ffi: [...] }`,
/// or a raw list/single `FfiLib`, resolving every library path relative to the manifest's directory.
pub fn load_ffi(path: &Path) -> Result<Vec<ResolvedFfiLib>> {
    #[derive(Deserialize)]
    struct PkgWrap { #[serde(default)] ffi: Vec<FfiLib> }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum FfiDoc {
        Full { package: PkgWrap },
        Standalone { ffi: Vec<FfiLib> },
        List(Vec<FfiLib>),
        Single(FfiLib),
    }
    let raw = fs::read_to_string(path).with_context(|| format!("reading FFI manifest {}", path.display()))?;
    let libs = match serde_yaml_ng::from_str::<FfiDoc>(&raw).with_context(|| format!("parsing FFI manifest {}", path.display()))? {
        FfiDoc::Full { package } => package.ffi,
        FfiDoc::Standalone { ffi } => ffi,
        FfiDoc::List(v) => v,
        FfiDoc::Single(s) => vec![s],
    };
    let base = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    Ok(libs
        .into_iter()
        .map(|f| {
            let p = Path::new(&f.lib);
            ResolvedFfiLib {
                lib: if p.is_absolute() { p.to_path_buf() } else { base.join(p) },
                link_flags: f.link_flags,
                foreigns: f.foreigns,
            }
        })
        .collect())
}

fn merge_deps(existing: Vec<String>, pkgs: &[String]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let prev: BTreeSet<String> = existing.into_iter().collect();
    let mut next = prev.clone();
    let mut added = vec![];
    let mut already = vec![];
    for p in pkgs {
        if next.insert(p.clone()) {
            added.push(p.clone());
        } else if prev.contains(p) {
            already.push(p.clone());
        }
    }
    (next.into_iter().collect(), added, already)
}

/// Adds `pkgs` to `package.dependencies` (or `package.test.dependencies` when `test` is true) in sorted order,
/// returning `(newly_added, already_present)`.
pub fn add_deps(file: &Path, pkgs: &[String], test: bool) -> Result<(Vec<String>, Vec<String>)> {
    let raw = fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    if file.extension().and_then(|e| e.to_str()) == Some("json") {
        let mut doc: serde_json::Value = serde_json::from_str(&raw).with_context(|| format!("parsing {}", file.display()))?;
        let pkg = doc.get_mut("package").and_then(|v| v.as_object_mut()).with_context(|| format!("{} missing package object", file.display()))?;
        let target = if test {
            let t = pkg.entry("test").or_insert_with(|| serde_json::Value::Object(Default::default()));
            t.as_object_mut().with_context(|| format!("{} package.test must be an object", file.display()))?
        } else {
            pkg
        };
        let existing: Vec<String> = target
            .get("dependencies")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let (merged, added, already) = merge_deps(existing, pkgs);
        target.insert("dependencies".into(), serde_json::Value::Array(merged.into_iter().map(serde_json::Value::String).collect()));
        fs::write(file, serde_json::to_string_pretty(&doc)? + "\n")?;
        return Ok((added, already));
    }

    let mut doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).with_context(|| format!("parsing {}", file.display()))?;
    let root = doc.as_mapping_mut().with_context(|| format!("{} must be a YAML mapping", file.display()))?;
    let pkg = root
        .get_mut(serde_yaml_ng::Value::String("package".into()))
        .and_then(|v| v.as_mapping_mut())
        .with_context(|| format!("{} missing package mapping", file.display()))?;
    let target = if test {
        let t = pkg.entry(serde_yaml_ng::Value::String("test".into())).or_insert_with(|| serde_yaml_ng::Value::Mapping(Default::default()));
        t.as_mapping_mut().with_context(|| format!("{} package.test must be a YAML mapping", file.display()))?
    } else {
        pkg
    };
    let deps_key = serde_yaml_ng::Value::String("dependencies".into());
    let existing: Vec<String> = target
        .get(&deps_key)
        .and_then(|v| v.as_sequence())
        .map(|seq| seq.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let (merged, added, already) = merge_deps(existing, pkgs);
    target.insert(deps_key, serde_yaml_ng::Value::Sequence(merged.into_iter().map(serde_yaml_ng::Value::String).collect()));
    fs::write(file, serde_yaml_ng::to_string(&doc)?)?;
    Ok((added, already))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("pursc-manifest-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn add_deps_updates_spago_yaml_sorted_and_deduped() {
        let file = temp_file("spago.yaml");
        fs::write(&file, "package:\n  name: demo\n  dependencies:\n    - prelude\n    - console\n  ffi:\n    - lib: ffi/a.c\n      foreigns:\n        Mod.fn: { symbol: c_fn, arity: 1 }\nworkspace:\n  packageSet:\n    registry: 77.10.1\n").unwrap();
        let (added, already) = add_deps(&file, &["effect".into(), "prelude".into(), "arrays".into()], false).unwrap();
        assert_eq!(added, vec!["effect", "arrays"]);
        assert_eq!(already, vec!["prelude"]);

        let (t_added, t_already) = add_deps(&file, &["maybe".into()], true).unwrap();
        assert_eq!(t_added, vec!["maybe"]);
        assert!(t_already.is_empty());

        let m = load(file.parent().unwrap()).unwrap();
        assert_eq!(m.name, "demo");
        assert_eq!(m.set, "77.10.1");
        assert_eq!(m.ffi.len(), 1);
        assert_eq!(m.direct, vec!["arrays", "console", "effect", "maybe", "prelude"]);
        let _ = fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn add_deps_updates_purs_json_as_json() {
        let file = temp_file("purs.json");
        fs::write(&file, r#"{"package":{"name":"demo","dependencies":["prelude"]},"workspace":{"packageSet":{"registry":"77.10.1"}}}"#).unwrap();
        let (added, already) = add_deps(&file, &["lists".into(), "prelude".into()], false).unwrap();
        assert_eq!(added, vec!["lists"]);
        assert_eq!(already, vec!["prelude"]);
        let raw = fs::read_to_string(&file).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["package"]["dependencies"], serde_json::json!(["lists", "prelude"]));
        let _ = fs::remove_dir_all(file.parent().unwrap());
    }
}
