//! pursc: PureScript CoreFn -> native binary (stage 0 spike).
#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}
mod codegen;
mod eh;
mod corefn;
mod foreign;
mod lower;
mod rc;
mod repr;
mod cli;
mod pkg;

use anyhow::{bail, ensure, Context, Result};
use std::{path::{Path, PathBuf}, process::Command, time::Instant};

const USAGE: &str = "usage: pursc <output/Main/corefn.json> -o <output> [--ffi <manifest>] [--checked] [--dump-ir] [--time] [--list-missing]";

/// A library's archive beside the core runtime's: Cargo names `pursrt-ext` `libpursrt_ext.a`.
fn archive(runtime: &Path, lib: &str) -> PathBuf { runtime.with_file_name(format!("lib{}.a", lib.replace('-', "_"))) }

fn include_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent().map(|p| p.join("include")) {
            if d.join("pursc.h").is_file() { dirs.push(d); }
        }
        if let Some(d) = exe.parent().and_then(|p| p.parent()).and_then(|p| p.parent()).map(|p| p.join("include")) {
            if d.join("pursc.h").is_file() { dirs.push(d); }
        }
    }
    let cwd_inc = PathBuf::from("include");
    if cwd_inc.join("pursc.h").is_file() && !dirs.contains(&cwd_inc) { dirs.push(cwd_inc); }
    dirs
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(cmd) = args.first().filter(|c| cli::COMMANDS.contains(&c.as_str())) { return cli::run(cmd, &args[1..]) }
    let (mut out, mut input, mut ffi_paths, mut checked, mut dump_ir, mut time, mut list) = (None, None, vec![], false, false, false, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" => out = Some(it.next().context(USAGE)?.clone()),
            "--ffi" => ffi_paths.push(PathBuf::from(it.next().context(USAGE)?)),
            "--checked" => checked = true,
            "--dump-ir" => dump_ir = true,
            "--time" => time = true,
            "--list-missing" => list = true,
            s if s.ends_with(".json") && input.is_none() => input = Some(s.to_string()),
            _ => bail!("unknown argument {arg}\n{USAGE}"),
        }
    }
    let out = if list { out.unwrap_or_default() } else { out.context(USAGE)? };
    let input = input.context(USAGE)?;

    let mut ffi = vec![];
    for p in &ffi_paths { ffi.extend(pkg::manifest::load_ffi(p)?); }

    let t0 = Instant::now();
    let modules = corefn::load(Path::new(&input))?;
    let tl = Instant::now();
    let prog = lower::lower_with_ffi(&modules, list, &ffi)?;
    if list {
        for f in &prog.missing { println!("{f}") }
        return Ok(());
    }
    let repr = repr::analyze(&prog);
    let mut rc = rc::Rc::new(prog.nvars, repr, &prog.funcs);
    let prog = lower::Program { funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(), ..prog };
    if dump_ir {
        for f in &prog.funcs { eprintln!("fn {}({:?}) =\n{:#?}\n", f.name, f.params, f.body); }
    }
    let t1 = Instant::now();
    let obj = codegen::emit(&prog, &rc, !checked)?;
    let t2 = Instant::now();

    let obj_path = PathBuf::from(format!("{out}.o"));
    std::fs::write(&obj_path, obj)?;
    let cc = std::env::var("CC").unwrap_or("cc".into());
    let inc_dirs = include_dirs();
    let mut user_inputs = vec![];
    let mut temp_objs = vec![];
    let mut extra_flags = vec![];
    for (i, ul) in prog.user_libs.iter().enumerate() {
        ensure!(ul.path.exists(), "{out} uses FFI from {}, which does not exist", ul.path.display());
        if ul.path.extension().and_then(|e| e.to_str()) == Some("c") {
            let uo = PathBuf::from(format!("{out}.ffi{i}.o"));
            let mut cmd = Command::new(&cc);
            cmd.args(["-O2", "-c"]).arg(&ul.path).arg("-o").arg(&uo);
            for d in &inc_dirs { cmd.arg("-I").arg(d); }
            let st = cmd.status().with_context(|| format!("compiling FFI source {}", ul.path.display()))?;
            if !st.success() { bail!("compiling FFI source {} failed", ul.path.display()) }
            user_inputs.push(uo.clone());
            temp_objs.push(uo);
        } else {
            user_inputs.push(ul.path.clone());
        }
        extra_flags.extend(ul.link_flags.iter().cloned());
    }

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
        &["-o", &out, "-Wl,-dead_strip"]
    } else {
        &["-o", &out, "-s", "-no-pie", "-Wl,--gc-sections", "-lpthread", "-ldl", "-lm"]
    };
    let status = Command::new(&cc)
        .arg(&obj_path).args(&user_inputs).args(&libs).arg(&runtime).args(link_flags).args(&extra_flags)
        .status().context("running the system linker (cc)")?;
    std::fs::remove_file(&obj_path)?;
    for uo in temp_objs { let _ = std::fs::remove_file(uo); }
    if !status.success() { bail!("linking failed") }
    if time {
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1e3;
        eprintln!("pursc: load {:.1} ms, ir {:.1} ms, codegen {:.1} ms, link {:.1} ms", ms(t0, tl), ms(tl, t1), ms(t1, t2), ms(t2, Instant::now()));
    }
    Ok(())
}
