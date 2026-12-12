//! Packages that ship inside pursc (`pursc-http`, `pursc-io`, `pursc-sqlite`). Their cached version carries a hash of their files,
//! so one pursc build never reuses another's copy.
use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

pub struct Builtin {
    pub name: &'static str,
    files: &'static [(&'static str, &'static str)],
}

macro_rules! package {
    ($name:literal, $($path:literal),*) => {
        Builtin { name: $name, files: &[$(($path, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../lib/", $name, "/", $path)))),*] }
    };
}

const PACKAGES: &[Builtin] = &[
    package!("pursc-crypto", "spago.yaml", "src/Pursc/Crypto.purs", "src/Pursc/Crypto.js", "src/Pursc/Crypto/JWT.purs"),
    package!("pursc-http", "spago.yaml", "src/Pursc/HTTP.purs", "src/Pursc/HTTP.js", "src/Pursc/HTTP/Client.purs", "src/Pursc/HTTP/Client.js", "src/Pursc/HTTP/Path.purs", "src/Pursc/HTTP/Api.purs", "src/Pursc/HTTP/Json.purs", "src/Pursc/HTTP/Routes.purs", "src/Pursc/HTTP/Multipart.purs", "src/Pursc/HTTP/Multipart.js", "src/Pursc/URL.purs", "src/Pursc/URL.js", "src/Pursc/HTTP/Middleware.purs", "src/Pursc/HTTP/Static.purs", "src/Pursc/HTTP/Static.js", "src/Pursc/HTTP/Workers.purs", "src/Pursc/HTTP/Workers.js", "src/Pursc/HTTP/Wire.purs", "src/Pursc/HTTP/Wire.js"),
    package!("pursc-io", "spago.yaml", "src/Pursc/IO.purs", "src/Pursc/IO.js"),
    package!("pursc-pg", "spago.yaml", "src/Pursc/PG.purs", "src/Pursc/PG.js"),
    package!("pursc-sqlite", "spago.yaml", "src/Pursc/SQLite.purs", "src/Pursc/SQLite.js"),
];

pub fn get(name: &str) -> Option<&'static Builtin> { PACKAGES.iter().find(|b| b.name == name) }

impl Builtin {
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

    pub fn version(&self) -> String { format!("{}+{}", env!("CARGO_PKG_VERSION"), &self.sha256()[..12]) }

    pub fn dependencies(&self) -> Vec<String> {
        #[derive(Deserialize)]
        struct Doc { package: Package }
        #[derive(Deserialize)]
        struct Package { dependencies: Vec<String> }
        let doc: Doc = serde_yaml_ng::from_str(self.files[0].1).expect("a builtin package's spago.yaml is valid");
        doc.package.dependencies
    }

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
        let pg = get("pursc-pg").unwrap();
        assert!(pg.dependencies().contains(&"aff".to_string()));
        assert!(pg.dependencies().contains(&"arrays".to_string()));
        let sqlite = get("pursc-sqlite").unwrap();
        assert!(sqlite.dependencies().contains(&"effect".to_string()));
        assert!(sqlite.dependencies().contains(&"arrays".to_string()));
        let crypto = get("pursc-crypto").unwrap();
        assert!(crypto.dependencies().contains(&"effect".to_string()));
        let dir = std::env::temp_dir().join(format!("pursc-builtin-{}", std::process::id())).join("pursc-http");
        let _ = fs::remove_dir_all(dir.parent().unwrap());
        http.unpack(&dir).unwrap();
        assert!(fs::read_to_string(dir.join("src/Pursc/HTTP.purs")).unwrap().contains("module Pursc.HTTP"));
        let sdir = dir.parent().unwrap().join("pursc-sqlite");
        sqlite.unpack(&sdir).unwrap();
        assert!(fs::read_to_string(sdir.join("src/Pursc/SQLite.purs")).unwrap().contains("module Pursc.SQLite"));
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }
}
