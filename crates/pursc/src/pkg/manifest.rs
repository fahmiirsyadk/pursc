//! The project manifest: `spago.yaml`, or `purs.json` in the same shape (JSON is YAML). Only the package name,
//! dependencies, test and run entries, and the package set are read; spago's other fields are ignored.
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::{collections::BTreeSet, fs, path::Path};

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
    })
}
