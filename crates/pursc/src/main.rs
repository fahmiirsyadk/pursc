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
mod reuse;
mod cli;
mod dev;
mod pkg;
mod runtime;
mod web;
mod mime {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../mime.rs"));
}

use anyhow::{bail, ensure, Context, Result};
use std::{path::{Path, PathBuf}, process::Command, time::Instant};

const USAGE: &str = "usage: pursc <output/Main/corefn.json> -o <output> [--ffi <manifest>] [--embed <dir>] [--checked] [--debug] [--dev] [--release] [--llvm] [--target <triple>] [--dump-ir] [--reuse-report] [--time] [--list-missing]";

fn include_dirs() -> Result<Vec<PathBuf>> {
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
    if dirs.is_empty() { dirs.push(runtime::include_dir()?) }
    Ok(dirs)
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

fn fast_linker_flag_with(cc: &str, macos: bool, musl: bool, override_val: Option<&str>) -> Option<&'static str> {
    if macos || musl { return None }
    match override_val {
        Some("default" | "ld") => return None,
        Some("lld") => return Some("-fuse-ld=lld"),
        Some("mold") => return Some("-fuse-ld=mold"),
        _ => {}
    }
    if on_path("ld.lld") { Some("-fuse-ld=lld") }
    else if on_path("mold") && cc.to_ascii_lowercase().contains("clang") { Some("-fuse-ld=mold") }
    else { None }
}

/// The files under `dir` for `Pursc.HTTP.Static`: `[u64 size of the rest][u32 n][dir]`, then per file
/// `[u32 n][path relative to dir][u64 n][bytes][u64 n][gzip bytes]`, the gzip copy empty for a file not worth
/// compressing. Without a directory, only the empty size.
fn embedded(dir: Option<&str>) -> Result<Vec<u8>> {
    fn walk(base: &Path, rel: &str, out: &mut Vec<u8>) -> Result<()> {
        let mut entries = std::fs::read_dir(base.join(rel)).with_context(|| format!("embedding {}", base.join(rel).display()))?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = format!("{rel}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() { walk(base, &format!("{name}/"), out)?; continue }
            let bytes = std::fs::read(entry.path())?;
            let gz = gzipped(&name, &bytes);
            out.extend((name.len() as u32).to_le_bytes());
            out.extend(name.as_bytes());
            out.extend((bytes.len() as u64).to_le_bytes());
            out.extend(&bytes);
            out.extend((gz.as_ref().map_or(0, Vec::len) as u64).to_le_bytes());
            out.extend(gz.as_deref().unwrap_or_default());
        }
        Ok(())
    }
    let mut out = vec![0; 8];
    if let Some(dir) = dir {
        let root = dir.trim_start_matches("./").trim_end_matches('/');
        out.extend((root.len() as u32).to_le_bytes());
        out.extend(root.as_bytes());
        walk(Path::new(root), "", &mut out)?;
    }
    let size = (out.len() - 8) as u64;
    out[..8].copy_from_slice(&size.to_le_bytes());
    Ok(out)
}

/// The gzip copy of a file, for the names `mime::compressible` lists and only when it is smaller.
fn gzipped(name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    if !mime::compressible(name) || bytes.len() < 256 { return None }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    std::io::Write::write_all(&mut gz, bytes).ok()?;
    gz.finish().ok().filter(|g| g.len() < bytes.len())
}

fn run_link(cc: &str, obj: &Path, user_inputs: &[PathBuf], runtime: &Path, link_flags: &[&str], ld_flag: Option<&str>, extra: &[String]) -> Result<std::process::ExitStatus> {
    Command::new(cc)
        .arg(obj)
        .args(user_inputs)
        .arg(runtime)
        .args(link_flags)
        .args(ld_flag)
        .args(extra)
        .status()
        .context("running the system linker (cc)")
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(cmd) = args.first().filter(|c| cli::COMMANDS.contains(&c.as_str())) { return cli::run(cmd, &args[1..]) }
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{}\n\n{USAGE}", cli::HELP);
        return Ok(());
    }
    if matches!(args[0].as_str(), "-V" | "--version") {
        let embedded = runtime::embedded_targets();
        if embedded.is_empty() {
            println!("pursc {} ({})", env!("CARGO_PKG_VERSION"), runtime::HOST);
        } else {
            println!("pursc {} ({}; embedded: {})", env!("CARGO_PKG_VERSION"), runtime::HOST, embedded.join(", "));
        }
        return Ok(());
    }
    backend(&args)
}

/// The backend: one CoreFn module and everything it imports to one binary. `pursc build` runs it as a child process
/// per binary; `pursc watch` runs it in its own process, where `corefn::load` keeps the modules it parsed.
pub fn backend(args: &[String]) -> Result<()> {
    let (mut out, mut input, mut ffi_paths, mut checked, mut dump_ir, mut time, mut list, mut debug, mut use_llvm) = (None, None, vec![], false, false, false, false, false, false);
    let (mut target, mut embed, mut dev, mut reuse_report) = (None, None, false, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" => out = Some(it.next().context(USAGE)?.clone()),
            "--ffi" => ffi_paths.push(PathBuf::from(it.next().context(USAGE)?)),
            "--embed" => embed = Some(it.next().context(USAGE)?.clone()),
            "--target" => target = Some(it.next().context(USAGE)?.clone()),
            "--checked" => checked = true,
            "--debug" => debug = true,
            "--dev" => dev = true,
            "--release" | "--llvm" => use_llvm = true,
            "--dump-ir" => dump_ir = true,
            "--reuse-report" => reuse_report = true,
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
    if reuse_report {
        let module = Path::new(&input).parent().and_then(|d| d.file_name()).map_or("Main".into(), |m| m.to_string_lossy().into_owned());
        let path = format!("{out}.reuse.txt");
        std::fs::write(&path, reuse::report(&prog, &rc, &module))?;
        eprintln!("pursc: reuse report in {path}");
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
            bail!("clang failed compiling {} (kept for inspection; --release requires Clang 15+, set PURSC_CLANG to choose another binary)", ll_path.display());
        }
        let _ = std::fs::remove_file(&ll_path);
    } else {
        let obj = codegen::emit(&prog, &rc, !checked, target.as_deref())?;
        std::fs::write(&obj_path, obj)?;
    }
    let t2 = Instant::now();
    let cc = std::env::var("CC").unwrap_or("cc".into());
    let inc_dirs = if prog.user_libs.is_empty() { vec![] } else { include_dirs()? };
    let embed_obj = PathBuf::from(format!("{out}.embed.o"));
    std::fs::write(&embed_obj, codegen::data_object(target.as_deref(), "pursc_embed", embedded(embed.as_deref())?)?)?;
    let mut user_inputs = vec![embed_obj.clone()];
    let mut temp_objs = vec![embed_obj];
    let mut extra_flags = vec![];
    for (i, ul) in prog.user_libs.iter().enumerate() {
        ensure!(ul.path.exists(), "{out} uses FFI from {}, which does not exist", ul.path.display());
        if ul.path.extension().and_then(|e| e.to_str()) == Some("c") {
            let uo = PathBuf::from(format!("{out}.ffi{i}.o"));
            let mut cmd = Command::new(&cc);
            cmd.args(["-O2", "-c"]);
            if let Some(t) = &target {
                let is_clang = Path::new(&cc).file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().contains("clang"));
                if is_clang { cmd.arg(format!("--target={t}")); }
            }
            cmd.arg(&ul.path).arg("-o").arg(&uo);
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

    let archive = runtime::archive(target.as_deref())?;
    let effective = target.as_deref().unwrap_or(runtime::HOST);
    let macos = effective.contains("-apple-");
    let musl = effective.contains("-musl");
    // Linked under another name and renamed, so a build can replace a binary that is running (`pursc watch`).
    let linked = format!("{out}.linking{}", std::process::id());
    let mut link_flags: Vec<&str> = if macos {
        vec!["-o", &linked, "-Wl,-dead_strip", "-Wl,-S", "-liconv"]
    } else if musl {
        vec!["-o", &linked, "-static", "-s", "-Wl,--gc-sections", "-lpthread", "-ldl", "-lm"]
    } else {
        vec!["-o", &linked, "-s", "-Wl,--gc-sections", "-lpthread", "-ldl", "-lm"]
    };
    if debug { link_flags.retain(|f| *f != "-s" && *f != "-Wl,-S"); }
    let ld_override = std::env::var("PURSC_LINKER").ok();
    let fast_ld = fast_linker_flag_with(&cc, macos, musl, ld_override.as_deref());
    // --dev (pursc watch and serve): on Linux, link against the runtime as a shared library, found through the
    // binary's rpath. The binary only runs here, beside the cache, so it doesn't need to stand alone.
    let shared = (dev && !macos && !musl && target.is_none()).then(|| runtime::shared(&archive, &cc, fast_ld)).flatten();
    let rpath = shared.as_ref().and_then(|so| so.parent()).map(|d| format!("-Wl,-rpath,{}", d.display()));
    if shared.is_some() {
        link_flags.retain(|f| *f != "-s" && *f != "-Wl,--gc-sections");
        link_flags.extend(rpath.as_deref());
    }
    let runtime = match shared {
        Some(so) => so,
        None => if macos || debug || fast_ld.is_some() { None } else { runtime::prelinked(&archive, &cc) }.unwrap_or(archive),
    };
    let mut status = run_link(&cc, &obj_path, &user_inputs, &runtime, &link_flags, fast_ld, &extra_flags)?;
    if !status.success() && fast_ld.is_some() && ld_override.is_none() {
        status = run_link(&cc, &obj_path, &user_inputs, &runtime, &link_flags, None, &extra_flags)?;
    }
    std::fs::remove_file(&obj_path)?;
    for uo in temp_objs { let _ = std::fs::remove_file(uo); }
    if status.success() {
        std::fs::rename(&linked, &out).with_context(|| format!("replacing {out}"))?;
    } else {
        let _ = std::fs::remove_file(&linked);
    }
    if !status.success() {
        if let Some(t) = target.as_deref().filter(|t| *t != runtime::HOST) && std::env::var_os("CC").is_none() {
            let hint = if t.contains("-musl") { "musl-gcc" } else { "aarch64-linux-gnu-gcc" };
            bail!("linking for {t} failed (hint: set CC to a cross-compiler for {t}, e.g. CC={hint})");
        }
        bail!("linking failed");
    }
    if time {
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f64() * 1e3;
        eprintln!("pursc: load {:.1} ms, ir {:.1} ms, codegen {:.1} ms, link {:.1} ms", ms(t0, tl), ms(tl, t1), ms(t1, t2), ms(t2, Instant::now()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fast_linker_flag_with;

    #[test]
    fn fast_linker_selection_respects_targets_and_overrides() {
        assert_eq!(fast_linker_flag_with("cc", true, false, Some("lld")), None);
        assert_eq!(fast_linker_flag_with("musl-gcc", false, true, Some("lld")), None);
        assert_eq!(fast_linker_flag_with("cc", false, false, Some("default")), None);
        assert_eq!(fast_linker_flag_with("cc", false, false, Some("lld")), Some("-fuse-ld=lld"));
        assert_eq!(fast_linker_flag_with("clang", false, false, Some("mold")), Some("-fuse-ld=mold"));
    }
}
