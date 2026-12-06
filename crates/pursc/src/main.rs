//! pursc: PureScript CoreFn -> native binary (stage 0 spike).
#[allow(dead_code)]
mod registry {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../registry.rs"));
}
mod codegen;
mod llvm;
mod eh;
mod corefn;
mod foreign;
mod ir;
mod lower;
mod opt;
mod outline;
mod trmc;
mod rc;
mod repr;
mod unbox;
mod cli;
mod pkg;

use anyhow::{bail, ensure, Context, Result};
use std::{path::{Path, PathBuf}, process::Command, time::Instant};

const USAGE: &str = "usage: pursc <output/Main/corefn.json> -o <output> [--ffi <manifest>] [--checked] [--debug] [--release] [--llvm] [--target <triple>] [--dump-ir] [--time] [--list-missing]";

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

/// The runtime archive for a cross `--target`: where `cargo build --release --target <triple>` puts it, beside the
/// host `target/release/` that holds this pursc.
fn cargo_target_runtime(triple: &str) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let lib = exe.parent().and_then(Path::parent).map(|t| t.join(triple).join("release/libpursrt.a"));
    match lib {
        Some(lib) if lib.is_file() => Ok(lib),
        _ => bail!("no runtime for {triple}: run `cargo build --release -p pursrt --target {triple}` or set PURSC_RUNTIME"),
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(cmd) = args.first().filter(|c| cli::COMMANDS.contains(&c.as_str())) { return cli::run(cmd, &args[1..]) }
    let (mut out, mut input, mut ffi_paths, mut checked, mut dump_ir, mut time, mut list, mut debug, mut use_llvm) = (None, None, vec![], false, false, false, false, false, false);
    let mut target = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" => out = Some(it.next().context(USAGE)?.clone()),
            "--ffi" => ffi_paths.push(PathBuf::from(it.next().context(USAGE)?)),
            "--target" => target = Some(it.next().context(USAGE)?.clone()),
            "--checked" => checked = true,
            "--debug" => debug = true,
            "--release" | "--llvm" => use_llvm = true,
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
    let prog = opt::optimize(prog);
    let repr = repr::analyze(&prog);
    let (prog, unboxed) = unbox::run(prog, &repr);
    let prog = if unboxed { opt::optimize(prog) } else { prog };
    let repr = if unboxed { repr::analyze(&prog) } else { repr };
    let mut rc = rc::Rc::new(prog.nvars, repr, &prog.funcs);
    let mut prog = ir::Program { funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(), ..prog };
    trmc::run(&mut prog, &mut rc);
    outline::run(&mut prog, &mut rc);
    if dump_ir {
        for f in &prog.funcs { eprintln!("fn {}({:?}) =\n{:#?}\n", f.name, f.params, f.body); }
    }
    let t1 = Instant::now();
    let obj_path = PathBuf::from(format!("{out}.o"));
    if use_llvm {
        let ir = llvm::emit(&prog, &rc, !checked)?;
        let ll_path = PathBuf::from(format!("{out}.ll"));
        std::fs::write(&ll_path, ir)?;
        let clang = std::env::var("PURSC_CLANG").unwrap_or_else(|_| "clang".into());
        let st = match Command::new(&clang)
            .args(["-O3", "-fPIC", "-Wno-override-module", "-c", "-x", "ir"])
            .args(target.iter().map(|t| format!("--target={t}")))
            .arg(&ll_path)
            .arg("-o")
            .arg(&obj_path)
            .status()
        {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bail!("--llvm requires clang on PATH (install clang or set PURSC_CLANG)");
            }
            Err(e) => return Err(e).context("running clang for --llvm"),
        };
        if !st.success() {
            bail!("clang failed compiling {} (kept for inspection)", ll_path.display());
        }
        let _ = std::fs::remove_file(&ll_path);
    } else {
        let obj = codegen::emit(&prog, &rc, !checked, target.as_deref())?;
        std::fs::write(&obj_path, obj)?;
    }
    let t2 = Instant::now();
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

    let runtime = match (std::env::var_os("PURSC_RUNTIME"), &target) {
        (Some(p), _) => PathBuf::from(p),
        (None, None) => std::env::current_exe()?.with_file_name("libpursrt.a"),
        (None, Some(t)) => cargo_target_runtime(t)?,
    };
    let macos = match &target {
        Some(t) => t.contains("-apple-"),
        None => cfg!(target_os = "macos"),
    };
    let mut link_flags: Vec<&str> = if macos {
        vec!["-o", &out, "-Wl,-dead_strip", "-liconv"]
    } else {
        vec!["-o", &out, "-s", "-Wl,--gc-sections", "-lpthread", "-ldl", "-lm"]
    };
    if debug { link_flags.retain(|f| *f != "-s"); }
    let status = Command::new(&cc)
        .arg(&obj_path).args(&user_inputs).arg(&runtime).args(&link_flags).args(&extra_flags)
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
