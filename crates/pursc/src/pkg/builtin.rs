//! Packages that ship inside pursc: the PureScript side of runtime libraries (`pursc-http`, `pursc-io`), whose
//! foreign functions only pursc's runtime implements. A project depends on one by name, as on a registry package.
//! It resolves ahead of the package set and is written to the cache under a version that carries a hash of its
//! files, so one pursc build never reuses another's copy.
use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub struct Builtin {
    pub name: &'static str,
    /// `spago.yaml`, then the sources, as paths relative to the package root.
    files: &'static [(&'static str, &'static str)],
}

macro_rules! package {
    ($name:literal, $($path:literal),*) => {
        Builtin { name: $name, files: &[$(($path, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lib/", $name, "/", $path)))),*] }
    };
}

const PACKAGES: &[Builtin] = &[
    package!("pursc-http", "spago.yaml", "src/Pursc/HTTP.purs", "src/Pursc/HTTP.js"),
    package!("pursc-io", "spago.yaml", "src/Pursc/IO.purs", "src/Pursc/IO.js"),
];

pub fn get(name: &str) -> Option<&'static Builtin> { PACKAGES.iter().find(|b| b.name == name) }

impl Builtin {
    /// The sha256 of the package's paths and contents, as lowercase hex.
    pub fn sha256(&self) -> String {
        let mut h = Sha256::new();
        for (path, text) in self.files {
            h.update(path.as_bytes());
            h.update([0]);
            h.update(text.as_bytes());
            h.update([0]);
        }
        super::hex(&h.finalize())
    }

    /// pursc's own version, with the first 12 hex digits of `sha256` as build metadata.
    pub fn version(&self) -> String { format!("{}+{}", env!("CARGO_PKG_VERSION"), &self.sha256()[..12]) }

    /// The packages its `spago.yaml` depends on, all from the package set.
    pub fn dependencies(&self) -> Vec<String> {
        #[derive(Deserialize)]
        struct Doc { package: Package }
        #[derive(Deserialize)]
        struct Package { dependencies: Vec<String> }
        let doc: Doc = serde_yaml_ng::from_str(self.files[0].1).expect("a builtin package's spago.yaml is valid");
        doc.package.dependencies
    }

    /// Writes the package to `dir` unless it is there already.
    pub fn unpack(&self, dir: &Path) -> Result<()> {
        if dir.exists() { return Ok(()) }
        let stage = dir.with_extension(format!("{}.stage", std::process::id()));
        for (path, text) in self.files {
            let file = stage.join(path);
            fs::create_dir_all(file.parent().context("path has no parent")?)?;
            fs::write(&file, text)?;
        }
        if let Err(e) = fs::rename(&stage, dir) {
            let _ = fs::remove_dir_all(&stage);
            if !dir.exists() { return Err(e).with_context(|| format!("installing {}", dir.display())) }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_packages_unpack_with_their_dependencies() {
        let http = get("pursc-http").unwrap();
        assert!(http.dependencies().contains(&"aff".to_string()));
        assert!(http.version().starts_with(env!("CARGO_PKG_VERSION")));
        let dir = std::env::temp_dir().join(format!("pursc-builtin-{}", std::process::id())).join("pursc-http");
        let _ = fs::remove_dir_all(dir.parent().unwrap());
        http.unpack(&dir).unwrap();
        assert!(fs::read_to_string(dir.join("src/Pursc/HTTP.purs")).unwrap().contains("module Pursc.HTTP"));
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }
}
