//! The project commands: init, install, check, build, run and test. Each module with a `main` in `src/` becomes
//! `bin/<Module>`; the backend runs as a child process per binary, so the single-file invocation stays unchanged.
use crate::pkg::{self, Lock, manifest::{self, Manifest}, purs};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::{Duration, UNIX_EPOCH},
};

pub const COMMANDS: [&str; 10] = ["init", "add", "install", "build", "run", "test", "check", "watch", "serve", "sources"];

const USAGE: &str = "usage: pursc <init [--example <name|dir|url>] [dir]|add [--test] <pkg>...|install|build|check|run|test [--filter <text>]|watch [run|test|build|check]|serve [--port <n>]> [--web] [--embed <dir>] [--release] [--debug] [--reuse-report] [--llvm] [--target <triple>] [-o <dir>] [-- args]";

pub const HELP: &str = "\
usage: pursc <command> [options] [-- args]

commands:
  init [dir]             create a new PureScript project
  init --example <e> [dir]
                         start from an example: a name in this version's examples/ (web, fullstack, ...),
                         a directory, or a GitHub https://github.com/<owner>/<repo>/tree/<ref>/<path> URL
  add [--test] <pkg>...  add dependencies from the package set or pursc builtins
  install                resolve dependencies and update pursc.lock
  check                  type-check the project into output/
  build                  compile every module with main into bin/
  build --web            compile src/ and web/ to ES modules in output/, copy web.public into dist/, then run web.build
  run                    build and run Main
  test                   build and run Test.Main
  test --filter <text>   build and run each test program under test/ whose module name contains <text>,
                         printing its name first; exits 1 if any fails
  watch [mode]           watch sources and re-run check, build, test, or run (default)
  serve [--port <n>]     dev server for web/ (default port 8000): unbundled ES modules, rebuilds and live reload,
                         with the web.dev commands running beside it
  sources                print the globs compiled: src/, test/ and web/ where they exist, then the locked packages

options:
  --release, --llvm      optimize via LLVM IR (clang -O3; requires Clang 15+)
  --debug                keep debug symbols in output binaries
  --reuse-report         write bin/<Module>.reuse.txt: per declaration of yours, the matched cells reused in place,
                         the ones freed, and the cells built in fresh memory
  --target <triple>      cross-compile target (pursc build only)
  --embed <dir>          link <dir> (such as dist) into the binaries, where Pursc.HTTP.Static serves it
  -o <dir>               output directory for binaries
  -h, --help             show help
  -V, --version          show version and embedded runtime targets";

pub fn run(cmd: &str, args: &[String]) -> Result<()> {
    let dir = std::env::current_dir()?;
    if cmd == "init" {
        if matches!(args, [a] if a == "-h" || a == "--help") {
            println!("usage: pursc init [--example <name|dir|url>] [dir]");
            return Ok(());
        }
        let (example, rest) = match args {
            [flag, e, rest @ ..] if flag == "--example" => (Some(e.as_str()), rest),
            _ => (None, args),
        };
        let target = match rest {
            [] => dir,
            [d] if !d.starts_with('-') => {
                let p = dir.join(d);
                fs::create_dir_all(&p)?;
                p
            }
            _ => bail!(USAGE),
        };
        return init(&target, example);
    }
    if cmd == "add" {
        if has_help(args) {
            println!("usage: pursc add [--test] <pkg>...");
            return Ok(());
        }
        return add(&dir, args);
    }
    if cmd == "serve" {
        return serve(&dir, args);
    }
    if cmd == "sources" {
        if has_help(args) {
            println!("usage: pursc sources");
            return Ok(());
        }
        let p = Project::open(&dir)?;
        for glob in pkg::sources(&dir, &p.home, &p.lock, &["test", "web"]) {
            println!("{}", glob.display());
        }
        return Ok(());
    }
    if cmd == "watch" {
        if has_help(args) {
            println!("usage: pursc watch [run|test|build|check] [options] [-- args]");
            return Ok(());
        }
        return watch(&dir, args);
    }
    if has_help(args) {
        println!("{HELP}");
        return Ok(());
    }
    if cmd == "install" {
        let m = manifest::load(&dir)?;
        let lock = pkg::install(&dir, &m, &pkg::home()?)?;
        eprintln!("pursc: {} locked {} packages in pursc.lock", m.name, lock.packages.len());
        return Ok(());
    }
    let opts = parse(args)?;
    let _ = run_action(&dir, cmd, &opts, false)?;
    Ok(())
}

/// The source directory compiled beside `src/`: `test/` for test, `web/` for a web build.
fn extra_dir(action: &str, opts: &Opts) -> Option<&'static str> {
    if action == "test" { Some("test") } else if opts.web { Some("web") } else { None }
}

fn has_help(args: &[String]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help")
}

/// With `build_only`, `run` builds and returns the binary to run instead of running it.
fn run_action(dir: &Path, action: &str, opts: &Opts, build_only: bool) -> Result<Option<PathBuf>> {
    run_action_with(dir, action, opts, build_only, None, &[])
}

/// `run_action`, rebuilding through `purs ide` (see `dev::Ide`) when `changed` allows.
fn run_action_with(dir: &Path, action: &str, opts: &Opts, build_only: bool, ide: Option<&mut crate::dev::Ide>, changed: &[PathBuf]) -> Result<Option<PathBuf>> {
    ensure!(matches!(action, "check" | "build" | "run" | "test"), USAGE);
    check_flags(action, opts)?;
    ensure!(action != "test" || dir.join("test").is_dir(), "pursc test runs the programs under test/, and there is no test/ directory");
    ensure!(!opts.web || (action == "build" && !opts.llvm && opts.target.is_none()), "--web only applies to build, without --release/--llvm or --target: web.build commands optimize");
    let p = Project::open(dir)?;
    let mut ide = ide;
    let rebuilt = !opts.web && ide.as_deref_mut().is_some_and(|i| i.rebuild(changed));
    let out_dir = match ide {
        _ if rebuilt => dir.join("output"),
        ide => {
            let out = p.compile(extra_dir(action, opts))?;
            if let Some(ide) = ide { ide.compiled() }
            out
        }
    };
    if action == "check" {
        return Ok(None);
    }
    if opts.web {
        let web = &p.manifest.web;
        let out = opts.out.clone().unwrap_or_else(|| dir.join(&web.out));
        let renamed = crate::web::build(dir, web, &out)?;
        eprintln!("pursc: built output/pursc-web.js (runs {}){}", web.main, if web.build.is_empty() { "; add web.build commands to bundle it" } else { "" });
        for (from, to) in renamed {
            eprintln!("pursc: {from} -> {to}");
        }
        return Ok(None);
    }
    let ffi = p.ffi();
    let bin = opts.out.clone().unwrap_or_else(|| match &opts.target {
        Some(t) => dir.join("bin").join(t),
        None => dir.join("bin"),
    });
    if let (Some(text), "test") = (&opts.filter, action) {
        let selected: Vec<String> = with_main(dir, &dir.join("test"), &out_dir)?.into_iter().filter(|m| m.contains(text.as_str())).collect();
        ensure!(!selected.is_empty(), "no test program under test/ matches '{text}'");
        link(&out_dir, &bin, &selected, ffi, opts)?;
        let mut failed = vec![];
        for m in &selected {
            eprintln!("pursc: test {m}");
            if !exec(&bin.join(m), &opts.rest)?.success() { failed.push(m.as_str()) }
        }
        if !failed.is_empty() {
            eprintln!("pursc: {} of {} test programs failed: {}", failed.len(), selected.len(), failed.join(", "));
            std::process::exit(1);
        }
        return Ok(None);
    }
    let mains = match action {
        "build" => with_main(dir, &dir.join("src"), &out_dir)?,
        "run" => vec![p.manifest.run_main.clone()],
        _ => vec![p.manifest.test_main.clone()],
    };
    link(&out_dir, &bin, &mains, ffi, opts)?;
    if action == "build" {
        return Ok(None);
    }
    let exe = bin.join(&mains[0]);
    if build_only && action == "run" {
        return Ok(Some(exe));
    }
    let status = exec(&exe, &opts.rest)?;
    if !status.success() { std::process::exit(status.code().unwrap_or(1)) }
    Ok(None)
}

fn check_flags(action: &str, opts: &Opts) -> Result<()> {
    ensure!(opts.target.is_none() || action == "build", "--target only applies to build: a cross binary can't run here");
    ensure!(opts.filter.is_none() || action == "test", "--filter only applies to test: it picks the test programs under test/ to run");
    Ok(())
}

fn watch(dir: &Path, args: &[String]) -> Result<()> {
    let (action, rest) = match args.first().map(String::as_str) {
        Some(m @ ("run" | "test" | "build" | "check")) => (m, &args[1..]),
        _ => ("run", args),
    };
    let mut opts = parse(rest)?;
    check_flags(action, &opts)?;
    opts.dev = true;
    let extra = extra_dir(action, &opts);
    let mut changes = crate::dev::Changes::new(dir, &watched(dir, extra), || snapshot_project(dir, extra));
    let mut program = crate::dev::Program::default();
    let mut ide = None;
    let mut changed = vec![];
    loop {
        // A build that fails leaves the running one serving, so the page still loads while the error is fixed.
        if action != "run" { program.stop() }
        let built = run_action_with(dir, action, &opts, true, ide.as_mut(), &changed);
        // Started after the first build, which writes the externs it loads, and kept for the rest of the session.
        if ide.is_none() && built.is_ok() && !opts.web {
            if let Ok(p) = Project::open(dir) && let Ok(purs) = purs::binary(&p.home) {
                ide = crate::dev::Ide::start(&purs, dir, &pkg::sources(dir, &p.home, &p.lock, extra.as_slice()));
            }
        }
        match built {
            Ok(Some(exe)) => match program.restart(&exe, &opts.rest) {
                Ok(()) => eprintln!("pursc: watching ({action})... Ctrl-C to stop"),
                Err(e) => eprintln!("pursc: {e:#}"),
            },
            Ok(None) => eprintln!("pursc: watching ({action})... Ctrl-C to stop"),
            Err(e) => eprintln!("pursc: {e:#}"),
        }
        changed = changes.wait(None).unwrap_or_default();
    }
}

/// The directories whose files `snapshot_project` reads.
fn watched(dir: &Path, extra: Option<&str>) -> Vec<PathBuf> {
    ["src", "ffi"].into_iter().chain(extra).map(|d| dir.join(d)).collect()
}

/// `pursc serve`: compiles the web app, starts the `web.dev` commands and the dev server, then recompiles on
/// source changes and reloads the page after a rebuild or when `web.public` or the output directory changes.
fn serve(dir: &Path, args: &[String]) -> Result<()> {
    let mut opts = parse(args)?;
    check_flags("serve", &opts)?;
    opts.dev = true;
    let p = Project::open(dir)?;
    let web = &p.manifest.web;
    let out = opts.out.clone().unwrap_or_else(|| dir.join(&web.out));
    let mut api = crate::dev::Program::default();
    let mut rebuild = || match p.compile(Some("web")).and_then(|output| {
        crate::web::entry(dir, web)?;
        if web.api.is_none() { return Ok(()) }
        let bin = dir.join("bin");
        link(&output, &bin, std::slice::from_ref(&p.manifest.run_main), p.ffi(), &opts)?;
        api.restart(&bin.join(&p.manifest.run_main), &opts.rest)
    }) {
        Ok(()) => true,
        Err(e) => { eprintln!("pursc: {e:#}"); false }
    };
    rebuild();
    let mut dev = web.dev.iter().map(|c| crate::web::shell(dir, c).spawn().map(|k| (c, Some(k))).with_context(|| format!("running {c}"))).collect::<Result<Vec<_>>>()?;
    let port = opts.port.unwrap_or(8000);
    let mut roots = vec![dir.join(&web.public), out.clone()];
    if web.bundled { roots.reverse() }
    let server = crate::web::listen(port, roots, dir.join("output"), web.api.clone(), web.bundled)?;
    eprintln!("pursc: serving {} on http://127.0.0.1:{port}... Ctrl-C to stop", web.main);
    let assets = || {
        let mut m = BTreeMap::new();
        collect_tree(&dir.join(&web.public), &[], &mut m);
        collect_tree(&out, &[], &mut m);
        m
    };
    let mut src = crate::dev::Changes::new(dir, &watched(dir, Some("web")), || snapshot_project(dir, Some("web")));
    let mut seen = assets();
    loop {
        // Source changes wake this at once. The assets and the web.dev commands are looked at every 250 ms.
        let changed = src.wait(Some(Duration::from_millis(250))).is_some();
        for (cmd, child) in &mut dev {
            if let Some(status) = child.as_mut().and_then(|k| k.try_wait().ok().flatten()) {
                eprintln!("pursc: web.dev command exited ({status}): {cmd}");
                *child = None;
            }
        }
        let rebuilt = changed && rebuild();
        let now = assets();
        if rebuilt || now != seen {
            let changed = now.iter().filter(|(p, s)| seen.get(*p) != Some(s)).map(|(p, _)| p).chain(seen.keys().filter(|p| !now.contains_key(*p)));
            let css_only = !rebuilt && changed.into_iter().all(|p| p.extension().is_some_and(|e| e == "css"));
            seen = now;
            if css_only { server.restyle() } else { server.reload() }
        }
    }
}

fn record_stamp(p: PathBuf, m: &fs::Metadata, out: &mut BTreeMap<PathBuf, (u128, u64)>) {
    let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    out.insert(p, (t, m.len()));
}

fn collect_tree(dir: &Path, exts: &[&str], out: &mut BTreeMap<PathBuf, (u128, u64)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_tree(&p, exts, out);
        } else if exts.is_empty() || p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.contains(&e)) {
            if let Ok(m) = entry.metadata() {
                record_stamp(p, &m, out);
            }
        }
    }
}

fn snapshot_project(dir: &Path, extra: Option<&str>) -> BTreeMap<PathBuf, (u128, u64)> {
    let mut out = BTreeMap::new();
    for manifest in ["spago.yaml", "purs.json"] {
        let p = dir.join(manifest);
        if let Ok(m) = fs::metadata(&p) {
            record_stamp(p, &m, &mut out);
        }
    }
    collect_tree(&dir.join("src"), &["purs"], &mut out);
    collect_tree(&dir.join("ffi"), &["c", "h"], &mut out);
    if let Some(d) = extra {
        collect_tree(&dir.join(d), &["purs", "js"], &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_detects_edits_and_new_files() {
        let dir = std::env::temp_dir().join(format!("pursc-watch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/Sub")).unwrap();
        fs::create_dir_all(dir.join("test")).unwrap();
        fs::write(dir.join("spago.yaml"), "package:\n  name: demo\n").unwrap();
        fs::write(dir.join("src/Main.purs"), "module Main where\n").unwrap();
        fs::write(dir.join("test/Main.purs"), "module Test.Main where\n").unwrap();

        let s1 = snapshot_project(&dir, None);
        assert!(s1.contains_key(&dir.join("spago.yaml")));
        assert!(s1.contains_key(&dir.join("src/Main.purs")));
        assert!(!s1.contains_key(&dir.join("test/Main.purs")));

        fs::write(dir.join("src/Sub/Mod.purs"), "module Sub.Mod where\n").unwrap();
        let s2 = snapshot_project(&dir, Some("test"));
        assert_ne!(s1, s2);
        assert!(s2.contains_key(&dir.join("src/Sub/Mod.purs")));
        assert!(s2.contains_key(&dir.join("test/Main.purs")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_parses_and_only_applies_to_test() {
        let args: Vec<String> = ["--filter", "Alpha"].iter().map(|a| a.to_string()).collect();
        assert_eq!(parse(&args).unwrap().filter.as_deref(), Some("Alpha"));
        assert!(parse(&["--filter".to_string()]).is_err());
        assert!(check_flags("test", &parse(&args).unwrap()).is_ok());
        let err = check_flags("build", &parse(&args).unwrap()).unwrap_err();
        assert!(err.to_string().starts_with("--filter only applies to test"));
    }
}

/// `--release` (alias `--llvm`) compiles via LLVM (`clang -O3`); default builds use Cranelift.
/// `--debug` keeps symbols in the binaries; arguments after `--` go to the program.
#[derive(Default)]
struct Opts {
    out: Option<PathBuf>,
    debug: bool,
    llvm: bool,
    target: Option<String>,
    web: bool,
    port: Option<u16>,
    embed: Option<String>,
    filter: Option<String>,
    rest: Vec<String>,
    reuse: bool,
    /// Set by watch and serve: link against the shared runtime (`--dev`), since the binary only runs here.
    dev: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let (mut o, mut it) = (Opts::default(), args.iter());
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--release" | "--llvm" => o.llvm = true,
            "--debug" => o.debug = true,
            "--reuse-report" => o.reuse = true,
            "--web" => o.web = true,
            "--embed" => o.embed = Some(it.next().context(USAGE)?.clone()),
            "--port" => o.port = Some(it.next().context(USAGE)?.parse().context("--port takes a number")?),
            "--target" => o.target = Some(it.next().context(USAGE)?.clone()),
            "--filter" => o.filter = Some(it.next().context(USAGE)?.clone()),
            "-o" => o.out = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--" => {
                o.rest = it.cloned().collect();
                break;
            }
            _ => bail!("unknown argument {arg}\n{USAGE}"),
        }
    }
    Ok(o)
}

fn exec(exe: &Path, args: &[String]) -> Result<ExitStatus> {
    Command::new(exe).args(args).status().with_context(|| format!("running {}", exe.display()))
}

struct Project {
    dir: PathBuf,
    home: PathBuf,
    manifest: Manifest,
    lock: Lock,
}

impl Project {
    fn open(dir: &Path) -> Result<Self> {
        let manifest = manifest::load(dir)?;
        let home = pkg::home()?;
        let lock = pkg::install(dir, &manifest, &home)?;
        Ok(Project { dir: dir.into(), home, manifest, lock })
    }

    /// Type-checks the project and its packages into `<dir>/output`, with the CoreFn the backend reads.
    fn compile(&self, extra: Option<&str>) -> Result<PathBuf> {
        let sources = pkg::sources(&self.dir, &self.home, &self.lock, extra.as_slice());
        purs::compile(&purs::binary(&self.home)?, &self.dir, &sources, extra == Some("web"))?;
        Ok(self.dir.join("output"))
    }

    /// The manifest, when it declares C FFI libraries for the backend.
    fn ffi(&self) -> Option<&Path> {
        (!self.manifest.ffi.is_empty()).then_some(self.manifest.file.as_path())
    }

}

/// One binary per module, each built by this same executable from the module's CoreFn.
fn link(out: &Path, bin: &Path, modules: &[String], ffi: Option<&Path>, opts: &Opts) -> Result<()> {
    ensure!(!modules.is_empty(), "no module with a main in src/");
    crate::runtime::archive(opts.target.as_deref())?;
    fs::create_dir_all(bin)?;
    let exe = std::env::current_exe()?;
    pkg::par_map(modules.to_vec(), |m| {
        let mut args = vec![out.join(&m).join("corefn.json").display().to_string(), "-o".into(), bin.join(&m).display().to_string()];
        if let Some(f) = ffi { args.extend(["--ffi".into(), f.display().to_string()]); }
        if opts.debug { args.push("--debug".into()); }
        if opts.reuse { args.push("--reuse-report".into()); }
        if opts.dev && !opts.llvm { args.push("--dev".into()); }
        if opts.llvm { args.push("--llvm".into()); }
        if let Some(t) = &opts.target { args.extend(["--target".into(), t.clone()]); }
        if let Some(d) = &opts.embed { args.extend(["--embed".into(), d.clone()]); }
        // Under watch, one binary is built in this process, which keeps the CoreFn it parsed for the next build.
        if opts.dev && modules.len() == 1 {
            crate::corefn::keep_parsed();
            // A bug in the backend that panics is reported like a failed build, and the watcher carries on.
            let built = std::panic::catch_unwind(|| crate::backend(&args)).unwrap_or_else(|_| Err(anyhow::anyhow!("the backend panicked")));
            return built.with_context(|| format!("building {m}")).map(|()| eprintln!("pursc: built {}", bin.join(&m).display()));
        }
        let status = Command::new(&exe).args(&args).status()?;
        ensure!(status.success(), "linking {m} failed");
        eprintln!("pursc: built {}", bin.join(&m).display());
        Ok(())
    })?;
    Ok(())
}

fn add(dir: &Path, args: &[String]) -> Result<()> {
    let mut test = false;
    let mut pkgs = vec![];
    for arg in args {
        if arg == "--test" {
            test = true;
        } else if arg.starts_with('-') {
            bail!("unknown argument {arg}\nusage: pursc add [--test] <pkg>...");
        } else {
            pkgs.push(arg.clone());
        }
    }
    ensure!(!pkgs.is_empty(), "usage: pursc add [--test] <pkg>...");
    let mut m = manifest::load(dir)?;
    let home = pkg::home()?;
    let set = pkg::package_set(&m.set, &home)?;
    for p in &pkgs {
        ensure!(set.contains_key(p) || pkg::builtin::get(p).is_some(), "{p} is not in package set {}", m.set);
    }
    m.direct = m.direct.into_iter().chain(pkgs.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect();
    let lock = pkg::install(dir, &m, &home)?;
    let (added, already) = manifest::add_deps(&m.file, &pkgs, test)?;
    if added.is_empty() {
        eprintln!("pursc: {} already has {}; {} packages locked", m.name, already.join(", "), lock.packages.len());
    } else if already.is_empty() {
        eprintln!("pursc: {} added {}; {} packages locked", m.name, added.join(", "), lock.packages.len());
    } else {
        eprintln!("pursc: {} added {} (already had {}); {} packages locked", m.name, added.join(", "), already.join(", "), lock.packages.len());
    }
    Ok(())
}

/// A new project: a hello world, or a copy of `example` (see `fetch_example`) with its package renamed.
fn init(dir: &Path, example: Option<&str>) -> Result<()> {
    ensure!(!dir.join("spago.yaml").exists() && !dir.join("purs.json").exists() && !dir.join("src").exists(), "{} already has a project", dir.display());
    let name: String = dir.file_name().and_then(|n| n.to_str()).unwrap_or("app").to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let Some(example) = example else {
        fs::write(dir.join("spago.yaml"), format!("package:\n  name: {name}\n  dependencies:\n    - console\n    - effect\n    - prelude\nworkspace:\n  packageSet:\n    registry: 77.10.1\n"))?;
        fs::create_dir_all(dir.join("src"))?;
        fs::create_dir_all(dir.join("test"))?;
        fs::write(dir.join("src/Main.purs"), "module Main where\n\nimport Prelude\n\nimport Effect (Effect)\nimport Effect.Console (log)\n\nmain :: Effect Unit\nmain = log \"Hello, world!\"\n")?;
        fs::write(dir.join("test/Main.purs"), "module Test.Main where\n\nimport Prelude\n\nimport Effect (Effect)\nimport Effect.Console (log)\n\nmain :: Effect Unit\nmain = log \"test passed\"\n")?;
        fs::write(dir.join(".gitignore"), "output/\nbin/\n")?;
        eprintln!("pursc: created {name}; run `pursc run` or `pursc test`");
        return Ok(());
    };
    fetch_example(example, dir)?;
    let manifest = dir.join("spago.yaml");
    let yaml = fs::read_to_string(&manifest).with_context(|| format!("example {example} has no spago.yaml"))?;
    let start = yaml.find("\n  name: ").context("spago.yaml has no package.name")? + "\n  name: ".len();
    let end = yaml[start..].find('\n').map_or(yaml.len(), |n| start + n);
    fs::write(&manifest, format!("{}{name}{}", &yaml[..start], &yaml[end..]))?;
    eprintln!("pursc: created {name} from {example}{}", if dir.join("README.md").is_file() { "; see its README.md" } else { "" });
    Ok(())
}

/// Copies an example into `to`: `src` is a directory path such as `./my-example` (without its build output), a GitHub
/// `https://github.com/<owner>/<repo>/tree/<ref>/<path>` URL, or a name in this version's `examples/`, both
/// read from GitHub's tarball of the ref, as `create-next-app --example` does.
fn fetch_example(src: &str, to: &Path) -> Result<()> {
    if src.contains('/') && !src.starts_with("https://") {
        return copy_example(Path::new(src), to).with_context(|| format!("copying {src}"));
    }
    let (url, prefix) = match src.strip_prefix("https://github.com/") {
        Some(rest) => match rest.trim_end_matches('/').splitn(5, '/').collect::<Vec<_>>()[..] {
            [owner, repo, "tree", r#ref, path] => (format!("https://codeload.github.com/{owner}/{repo}/tar.gz/{ref}"), PathBuf::from(path)),
            _ => bail!("expected https://github.com/<owner>/<repo>/tree/<ref>/<path>, got {src}"),
        },
        None => (format!("https://codeload.github.com/fahmiirsyadk/pursc/tar.gz/v{}", env!("CARGO_PKG_VERSION")), Path::new("examples").join(src)),
    };
    let gz = pkg::http::get(&url)?;
    let mut found = false;
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(&gz[..])).entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry.path()?.components().skip(1).collect();
        let Ok(rel) = path.strip_prefix(&prefix) else { continue };
        if !entry.header().entry_type().is_file() { continue }
        ensure!(rel.components().all(|c| matches!(c, std::path::Component::Normal(_))), "unsafe path {} in {url}", path.display());
        let out = to.join(rel);
        fs::create_dir_all(out.parent().unwrap_or(to))?;
        entry.unpack(&out)?;
        found = true;
    }
    ensure!(found, "no example at {} in {url}", prefix.display());
    Ok(())
}

fn copy_example(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let (entry, name) = { let e = entry?; let n = e.file_name(); (e, n) };
        if ["output", "bin", "dist", "node_modules", ".spago"].iter().any(|b| name == *b) { continue }
        if entry.file_type()?.is_dir() { copy_example(&entry.path(), &to.join(&name))? } else { fs::copy(entry.path(), to.join(&name))?; }
    }
    Ok(())
}

/// Module names of `.purs` files under `src` that define a `main`, read from their CoreFn in `out`.
fn with_main(dir: &Path, src: &Path, out: &Path) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Module { module_name: Vec<String>, module_path: String, decls: Vec<Decl> }
    #[derive(Deserialize)]
    struct Decl { identifier: Option<String>, #[serde(default)] binds: Vec<Decl> }
    let src_files = purs_files(src)?;
    let mut mains = vec![];
    for entry in fs::read_dir(out)? {
        let path = entry?.path().join("corefn.json");
        if !path.is_file() { continue }
        let corefn: Module = serde_json::from_slice(&fs::read(&path)?)?;
        let Ok(mod_path) = fs::canonicalize(dir.join(&corefn.module_path)) else { continue };
        if !src_files.contains(&mod_path) { continue }
        let defines_main = corefn.decls.iter().any(|d| d.identifier.as_deref() == Some("main") || d.binds.iter().any(|b| b.identifier.as_deref() == Some("main")));
        if defines_main { mains.push(corefn.module_name.join(".")) }
    }
    mains.sort();
    Ok(mains)
}

fn purs_files(dir: &Path) -> Result<HashSet<PathBuf>> {
    let mut found = HashSet::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(purs_files(&path)?);
        } else if path.extension().is_some_and(|e| e == "purs") {
            found.insert(fs::canonicalize(path)?);
        }
    }
    Ok(found)
}
