use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Write;
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=PURSC_EMBED_RUNTIMES");
    println!("cargo:rustc-env=PURSC_HOST_TRIPLE={}", env::var("TARGET").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut src = String::from("pub static RUNTIMES: &[(&str, &str, &[u8])] = &[\n");
    if let Some(dir) = env::var_os("PURSC_EMBED_RUNTIMES") {
        let mut dirs: Vec<PathBuf> = fs::read_dir(&dir).expect("PURSC_EMBED_RUNTIMES").map(|e| e.unwrap().path()).collect();
        dirs.sort();
        for d in dirs {
            let lib = d.join("libpursrt.a");
            if !lib.is_file() { continue }
            println!("cargo:rerun-if-changed={}", lib.display());
            let triple = d.file_name().unwrap().to_str().unwrap().to_owned();
            let bytes = fs::read(&lib).unwrap();
            let digest = Sha256::digest(&bytes);
            let mut hash = String::with_capacity(16);
            for b in &digest[..8] { let _ = write!(hash, "{b:02x}"); }
            let gz = out.join(format!("{triple}.a.gz"));
            let mut enc = flate2::write::GzEncoder::new(fs::File::create(&gz).unwrap(), flate2::Compression::best());
            enc.write_all(&bytes).unwrap();
            enc.finish().unwrap();
            src += &format!("    ({triple:?}, {hash:?}, include_bytes!({:?})),\n", gz.display().to_string());
        }
    }
    src += "];\n";
    fs::write(out.join("runtimes.rs"), src).unwrap();
}
