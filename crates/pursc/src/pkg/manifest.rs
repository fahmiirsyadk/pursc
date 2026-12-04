//! The project manifest: `spago.yaml`, or `purs.json` in the same shape (JSON is YAML). Only the package name,
//! dependencies, test and run entries, and the package set are read; spago's other fields are ignored.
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
    test: Test,
    #[serde(default)]
    run: Run,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Test {
    #[serde(default)]
    dependencies: Vec<String>,
    main: Option<String>,
}

#[derive(Deserialize, Default)]
struct Run {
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
    /// Dependencies and test dependencies, sorted and without duplicates.
    pub direct: Vec<String>,
    pub run_main: String,
    pub test_main: String,
    pub ffi: Vec<FfiLib>,
    pub file: PathBuf,
}

pub fn load(dir: &Path) -> Result<Manifest> {
    let file = ["spago.yaml", "purs.json"].iter().map(|f| dir.join(f)).find(|p| p.exists()).context("no spago.yaml or purs.json in this directory")?;
    let config: Config = serde_yaml_ng::from_str(&fs::read_to_string(&file)?).with_context(|| format!("reading {}", file.display()))?;
    let Some(workspace) = config.workspace else { bail!("{} needs workspace.packageSet.registry", file.display()) };
    let p = config.package;
    let direct = p.dependencies.into_iter().chain(p.test.dependencies).collect::<BTreeSet<_>>().into_iter().collect();
    Ok(Manifest {
        name: p.name,
        set: workspace.package_set.registry,
        direct,
        run_main: p.run.main.unwrap_or_else(|| "Main".into()),
        test_main: p.test.main.unwrap_or_else(|| "Test.Main".into()),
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
