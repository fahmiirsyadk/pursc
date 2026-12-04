//! pursc: PureScript CoreFn -> native binary (stage 0 spike).
#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}
mod codegen;
mod corefn;
mod foreign;
mod lower;
mod rc;
mod repr;
mod cli;
mod pkg;

use anyhow::{bail, ensure, Context, Result};
use std::{path::{Path, PathBuf}, process::Command, time::Instant};

const USAGE: &str = "usage: pursc <output/Main/corefn.json> -o <output> [--checked] [--dump-ir] [--time] [--list-missing]";

/// A library's archive beside the core runtime's: Cargo names `pursrt-ext` `libpursrt_ext.a`.
fn archive(runtime: &Path, lib: &str) -> PathBuf { runtime.with_file_name(format!("lib{}.a", lib.replace('-', "_"))) }

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(cmd) = args.first().filter(|c| cli::COMMANDS.contains(&c.as_str())) { return cli::run(cmd, &args[1..]) }
    let flag = |f: &str| args.iter().any(|a| a == f);
    let out = args.iter().position(|a| a == "-o").and_then(|i| args.get(i + 1)).context(USAGE)?;
    let input = args.iter().find(|a| a.ends_with(".json")).context(USAGE)?;

    let t0 = Instant::now();
    let modules = corefn::load(Path::new(input))?;
    let tl = Instant::now();
    let list = flag("--list-missing");
    let prog = lower::lower(&modules, list)?;
    if list {
        for f in &prog.missing { println!("{f}") }
        return Ok(());
    }
    let repr = repr::analyze(&prog);
    let mut rc = rc::Rc::new(prog.nvars, repr, &prog.funcs);
    let prog = lower::Program { funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(), ..prog };
    if flag("--dump-ir") {
        for f in &prog.funcs { eprintln!("fn {}({:?}) =\n{:#?}\n", f.name, f.params, f.body); }
    }
    let t1 = Instant::now();
    let obj = codegen::emit(&prog, &rc, !flag("--checked"))?;
    let t2 = Instant::now();

    let obj_path = PathBuf::from(format!("{out}.o"));
    std::fs::write(&obj_path, obj)?;
    let runtime = match std::env::var_os("PURSC_RUNTIME") {
        Some(p) => PathBuf::from(p),
        None => std::env::current_exe()?.with_file_name("libpursrt.a"),
    };
    let mut libs = vec![];
    for lib in &prog.libs {
        let path = archive(&runtime, lib);
        ensure!(path.exists(), "{out} uses foreigns from {lib}, but {} is missing: build it with `cargo build --release`", path.display());
        libs.push(path);
    }
    let link_flags: &[&str] = if cfg!(target_os = "macos") {
        &["-o", out, "-Wl,-dead_strip"]
    } else {
        &["-o", out, "-s", "-no-pie", "-Wl,--gc-sections", "-lpthread", "-ldl", "-lm"]
    };
    let status = Command::new(std::env::var("CC").unwrap_or("cc".into()))
        .arg(&obj_path).args(&libs).arg(&runtime).args(link_flags)
        .status().context("running the system linker (cc)")?;
    std::fs::remove_file(&obj_path)?;
    if !status.success() { bail!("linking failed") }
    if flag("--time") {
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1e3;
        eprintln!("pursc: load {:.1} ms, ir {:.1} ms, codegen {:.1} ms, link {:.1} ms", ms(t0, tl), ms(tl, t1), ms(t1, t2), ms(t2, Instant::now()));
    }
    Ok(())
}
