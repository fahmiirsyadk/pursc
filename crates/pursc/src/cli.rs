//! The project commands: init, install, check, build, run and test. Each module with a `main` in `src/` becomes
//! `bin/<Module>`; the backend runs as a child process per binary, so the single-file invocation stays unchanged.
use crate::pkg::{self, Lock, manifest::{self, Manifest}, purs};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, UNIX_EPOCH},
};

pub const COMMANDS: [&str; 9] = ["init", "add", "install", "build", "run", "test", "check", "watch", "serve"];

const USAGE: &str = "usage: pursc <init [--web|--fullstack] [dir]|add [--test] <pkg>...|install|build|check|run|test|watch [run|test|build|check]|serve [--port <n>]> [--web] [--embed <dir>] [--release] [--debug] [--llvm] [--target <triple>] [-o <dir>] [-- args]";

pub const HELP: &str = "\
usage: pursc <command> [options] [-- args]

commands:
  init [--web] [dir]     create a new PureScript project (--web: plus a Halogen + Tailwind app in web/;
                         --fullstack: that app calling a typed API served by src/Main.purs)
  add [--test] <pkg>...  add dependencies from the package set or pursc builtins
  install                resolve dependencies and update pursc.lock
  check                  type-check the project into output/
  build                  compile every module with main into bin/
  build --web            compile src/ and web/ to ES modules in output/, copy web.public into dist/, then run web.build
  run                    build and run Main
  test                   build and run Test.Main
  watch [mode]           watch sources and re-run check, build, test, or run (default)
  serve [--port <n>]     dev server for web/ (default port 8000): unbundled ES modules, rebuilds and live reload,
                         with the web.dev commands running beside it

options:
  --release, --llvm      optimize via LLVM IR (clang -O3; requires Clang 15+)
  --debug                keep debug symbols in output binaries
  --target <triple>      cross-compile target (pursc build only)
  --embed <dir>          link <dir> (such as dist) into the binaries, where Pursc.HTTP.Static serves it
  -o <dir>               output directory for binaries
  -h, --help             show help
  -V, --version          show version and embedded runtime targets";

pub fn run(cmd: &str, args: &[String]) -> Result<()> {
    let dir = std::env::current_dir()?;
    if cmd == "init" {
        if matches!(args, [a] if a == "-h" || a == "--help") {
            println!("usage: pursc init [--web|--fullstack] [dir]");
            return Ok(());
        }
        let kind = args.first().map(String::as_str).filter(|a| matches!(*a, "--web" | "--fullstack"));
        let target = match &args[usize::from(kind.is_some())..] {
            [] => dir,
            [d] if !d.starts_with('-') => {
                let p = dir.join(d);
                fs::create_dir_all(&p)?;
                p
            }
            _ => bail!(USAGE),
        };
        return init(&target, kind);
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

fn run_action(dir: &Path, action: &str, opts: &Opts, spawn_run: bool) -> Result<Option<Child>> {
    ensure!(matches!(action, "check" | "build" | "run" | "test"), USAGE);
    ensure!(opts.target.is_none() || action == "build", "--target only applies to build: a cross binary can't run here");
    ensure!(!opts.web || (action == "build" && !opts.llvm && opts.target.is_none()), "--web only applies to build, without --release/--llvm or --target: web.build commands optimize");
    let p = Project::open(dir)?;
    let out_dir = p.compile(extra_dir(action, opts))?;
    if action == "check" {
        return Ok(None);
    }
    if opts.web {
        let web = &p.manifest.web;
        let out = opts.out.clone().unwrap_or_else(|| dir.join(&web.out));
        crate::web::build(dir, web, &out)?;
        eprintln!("pursc: built output/pursc-web.js (runs {}){}", web.main, if web.build.is_empty() { "; add web.build commands to bundle it" } else { "" });
        return Ok(None);
    }
    let ffi = p.ffi();
    let bin = opts.out.clone().unwrap_or_else(|| match &opts.target {
        Some(t) => dir.join("bin").join(t),
        None => dir.join("bin"),
    });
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
    if spawn_run && action == "run" {
        let child = Command::new(&exe).args(&opts.rest).spawn().with_context(|| format!("running {}", exe.display()))?;
        return Ok(Some(child));
    }
    exec(&exe, &opts.rest)?;
    Ok(None)
}

fn watch(dir: &Path, args: &[String]) -> Result<()> {
    let (action, rest) = match args.first().map(String::as_str) {
        Some(m @ ("run" | "test" | "build" | "check")) => (m, &args[1..]),
        _ => ("run", args),
    };
    let opts = parse(rest)?;
    ensure!(opts.target.is_none() || action == "build", "--target only applies to build: a cross binary can't run here");
    let extra = extra_dir(action, &opts);
    let mut snap = snapshot_project(dir, extra);
    let mut child: Option<Child> = None;
    loop {
        stop(&mut child);
        match run_action(dir, action, &opts, action == "run") {
            Ok(c) => {
                child = c;
                eprintln!("pursc: watching ({action})... Ctrl-C to stop");
            }
            Err(e) => eprintln!("pursc: {e:#}"),
        }
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let next = snapshot_project(dir, extra);
            if next != snap {
                std::thread::sleep(Duration::from_millis(50));
                snap = snapshot_project(dir, extra);
                break;
            }
        }
    }
}

/// `pursc serve`: compiles the web app, starts the `web.dev` commands and the dev server, then recompiles on
/// source changes and reloads the page after a rebuild or when `web.public` or the output directory changes.
fn serve(dir: &Path, args: &[String]) -> Result<()> {
    let opts = parse(args)?;
    let p = Project::open(dir)?;
    let web = &p.manifest.web;
    let out = opts.out.clone().unwrap_or_else(|| dir.join(&web.out));
    let mut api = None;
    let mut rebuild = || match p.compile(Some("web")).and_then(|output| {
        crate::web::entry(dir, web)?;
        if web.api.is_none() { return Ok(()) }
        stop(&mut api);
        let bin = dir.join("bin");
        link(&output, &bin, std::slice::from_ref(&p.manifest.run_main), p.ffi(), &opts)?;
        api = Some(Command::new(bin.join(&p.manifest.run_main)).args(&opts.rest).spawn()?);
        Ok(())
    }) {
        Ok(()) => true,
        Err(e) => { eprintln!("pursc: {e:#}"); false }
    };
    rebuild();
    let mut dev = web.dev.iter().map(|c| crate::web::shell(dir, c).spawn().map(|k| (c, Some(k))).with_context(|| format!("running {c}"))).collect::<Result<Vec<_>>>()?;
    let port = opts.port.unwrap_or(8000);
    let server = crate::web::listen(port, vec![dir.join(&web.public), out.clone()], dir.join("output"), web.api.clone())?;
    eprintln!("pursc: serving {} on http://127.0.0.1:{port}... Ctrl-C to stop", web.main);
    let assets = || {
        let mut m = BTreeMap::new();
        collect_tree(&dir.join(&web.public), &[], &mut m);
        collect_tree(&out, &[], &mut m);
        m
    };
    let (mut src, mut seen) = (snapshot_project(dir, Some("web")), assets());
    loop {
        std::thread::sleep(Duration::from_millis(250));
        for (cmd, child) in &mut dev {
            if let Some(status) = child.as_mut().and_then(|k| k.try_wait().ok().flatten()) {
                eprintln!("pursc: web.dev command exited ({status}): {cmd}");
                *child = None;
            }
        }
        let next = snapshot_project(dir, Some("web"));
        let rebuilt = next != src && { src = next; rebuild() };
        let now = assets();
        if rebuilt || now != seen {
            seen = now;
            server.reload();
        }
    }
}

fn stop(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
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
    rest: Vec<String>,
}

fn parse(args: &[String]) -> Result<Opts> {
    let (mut o, mut it) = (Opts::default(), args.iter());
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--release" | "--llvm" => o.llvm = true,
            "--debug" => o.debug = true,
            "--web" => o.web = true,
            "--embed" => o.embed = Some(it.next().context(USAGE)?.clone()),
            "--port" => o.port = Some(it.next().context(USAGE)?.parse().context("--port takes a number")?),
            "--target" => o.target = Some(it.next().context(USAGE)?.clone()),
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

fn exec(exe: &Path, args: &[String]) -> Result<()> {
    let status = Command::new(exe).args(args).status().with_context(|| format!("running {}", exe.display()))?;
    if !status.success() { std::process::exit(status.code().unwrap_or(1)) }
    Ok(())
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
        let sources = pkg::sources(&self.dir, &self.home, &self.lock, extra);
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
        let mut cmd = Command::new(&exe);
        cmd.arg(out.join(&m).join("corefn.json")).arg("-o").arg(bin.join(&m));
        if let Some(f) = ffi { cmd.arg("--ffi").arg(f); }
        if opts.debug { cmd.arg("--debug"); }
        if opts.llvm { cmd.arg("--llvm"); }
        if let Some(t) = &opts.target { cmd.arg("--target").arg(t); }
        if let Some(d) = &opts.embed { cmd.arg("--embed").arg(d); }
        let status = cmd.status()?;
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

/// A new project; `--web` adds the browser app in `web/`, and `--fullstack` turns `src/Main.purs` into the server
/// of a typed API (`src/Api.purs`) that the app calls.
fn init(dir: &Path, kind: Option<&str>) -> Result<()> {
    let (web, full) = (kind.is_some(), kind == Some("--fullstack"));
    ensure!(!dir.join("spago.yaml").exists() && !dir.join("purs.json").exists() && !dir.join("src").exists(), "{} already has a project", dir.display());
    let name: String = dir.file_name().and_then(|n| n.to_str()).unwrap_or("app").to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let web_entry = if full { WEB_ENTRY.replace("    main: Web.Main\n", "    main: Web.Main\n    api: 127.0.0.1:8080\n") } else if web { WEB_ENTRY.into() } else { String::new() };
    let deps = if full { FULLSTACK_DEPS } else { "" };
    fs::write(dir.join("spago.yaml"), format!("package:\n  name: {name}\n  dependencies:\n    - console\n    - effect\n    - prelude\n{deps}{web_entry}workspace:\n  packageSet:\n    registry: 77.10.1\n"))?;
    fs::create_dir_all(dir.join("src"))?;
    fs::create_dir_all(dir.join("test"))?;
    fs::write(dir.join("src/Main.purs"), "module Main where\n\nimport Prelude\n\nimport Effect (Effect)\nimport Effect.Console (log)\n\nmain :: Effect Unit\nmain = log \"Hello, world!\"\n")?;
    fs::write(dir.join("test/Main.purs"), "module Test.Main where\n\nimport Prelude\n\nimport Effect (Effect)\nimport Effect.Console (log)\n\nmain :: Effect Unit\nmain = log \"test passed\"\n")?;
    fs::write(dir.join(".gitignore"), if web { "output/\nbin/\ndist/\nnode_modules/\n" } else { "output/\nbin/\n" })?;
    if web {
        fs::create_dir_all(dir.join("web/Web"))?;
        fs::create_dir_all(dir.join("web/public"))?;
        fs::write(dir.join("src/Greeting.purs"), WEB_GREETING)?;
        fs::write(dir.join("web/Web/Main.purs"), WEB_MAIN)?;
        fs::write(dir.join("web/index.css"), "@import \"tailwindcss\";\n")?;
        fs::write(dir.join("web/public/index.html"), WEB_HTML.replace("{name}", &name))?;
        fs::write(dir.join("package.json"), WEB_PACKAGE)?;
    }
    if full {
        fs::write(dir.join("src/Api.purs"), FULLSTACK_API)?;
        fs::write(dir.join("src/Main.purs"), FULLSTACK_MAIN)?;
        let (imports, counter) = FULLSTACK_WEB;
        let main = WEB_MAIN.replace("import Halogen.VDom.Driver (runUI)\n", imports);
        let start = main.find("data Action").context("template")?;
        let end = main.find("  where\n").context("template")? + "  where\n".len();
        fs::write(dir.join("web/Web/Main.purs"), format!("{}{counter}{}", &main[..start], &main[end..]))?;
    }
    eprintln!("pursc: created {name}; run `pursc run` or `pursc test`{}", match kind {
        Some("--fullstack") => ", and `npm install` then `pursc serve` for the app and its API",
        Some(_) => ", and `npm install` then `pursc serve` for web/",
        None => "",
    });
    Ok(())
}

const WEB_ENTRY: &str = "  web:
    main: Web.Main
    dependencies:
      - halogen
    dev:
      - tailwindcss -i web/index.css -o dist/index.css --watch
    build:
      - esbuild output/pursc-web.js --bundle --minify --outfile=dist/index.js
      - tailwindcss -i web/index.css -o dist/index.css --minify
";

const FULLSTACK_DEPS: &str = "    - aff\n    - either\n    - integers\n    - pursc-http\n";

const FULLSTACK_API: &str = r#"-- | The API, typed once for the server in src/Main.purs and the browser app in web/: change an endpoint and
-- | both sides stop compiling until they agree.
module Api where

import Prelude

import Data.Either (note)
import Data.Int as Int
import Effect.Aff (Aff)
import Pursc.HTTP.Api (Codec, Endpoint)
import Pursc.HTTP.Path (lit, (</>))

int :: Codec Int
int = { encode: show, decode: note "expected an integer" <<< Int.fromString }

-- | The count after one more click.
click :: Endpoint (Int -> Aff Int) Int Int
click = { method: "POST", path: lit "api" </> lit "click", request: int, response: int }
"#;

const FULLSTACK_MAIN: &str = r#"-- | The API, in front of the web app's files: from dist/ after `pursc build --web`, or from the binary itself after
-- | `pursc build --release --embed dist`. Requests are spread over worker processes, so keep state in a database
-- | (`pursc-pg`, `pursc-sqlite`), not in memory.
module Main where

import Prelude

import Api (click)
import Effect (Effect)
import Pursc.HTTP (serveReply)
import Pursc.HTTP.Routes (dispatch, handle, notFound)
import Pursc.HTTP.Static (spa)

main :: Effect Unit
main = serveReply 8080 (spa "dist" (dispatch [ handle click \n -> pure (n + 1) ] notFound))
"#;

/// The `--web` app's counter, counting through the API: the imports it adds and its component, minus `render`.
const FULLSTACK_WEB: (&str, &str) = (
    "import Halogen.VDom.Driver (runUI)\nimport Api (click)\nimport Effect.Aff.Class (class MonadAff)\nimport Pursc.HTTP.Api (call)\n",
    r#"data Action = Click

counter :: forall q i o m. MonadAff m => H.Component q i o m
counter = H.mkComponent
  { initialState: const 0
  , render
  , eval: H.mkEval H.defaultEval { handleAction = \Click -> H.put =<< H.liftAff <<< call "" click =<< H.get }
  }
  where
"#,
);

const WEB_PACKAGE: &str = r#"{
  "private": true,
  "devDependencies": {
    "@tailwindcss/cli": "^4.3.5",
    "esbuild": "^0.28.2"
  }
}
"#;

const WEB_GREETING: &str = r#"-- | Shared by the native program in src/ and the browser app in web/.
module Greeting where

import Prelude

greeting :: Int -> String
greeting n = "Clicked " <> show n <> (if n == 1 then " time" else " times")
"#;

const WEB_MAIN: &str = r#"module Web.Main where

import Prelude

import Effect (Effect)
import Greeting (greeting)
import Halogen as H
import Halogen.Aff as HA
import Halogen.HTML as HH
import Halogen.HTML.Events as HE
import Halogen.HTML.Properties as HP
import Halogen.VDom.Driver (runUI)

main :: Effect Unit
main = HA.runHalogenAff (HA.awaitBody >>= runUI counter unit)

data Action = Click

counter :: forall q i o m. H.Component q i o m
counter = H.mkComponent
  { initialState: const 0
  , render
  , eval: H.mkEval H.defaultEval { handleAction = \Click -> H.modify_ (_ + 1) }
  }
  where
  render n =
    HH.main [ HP.class_ (HH.ClassName "grid min-h-screen place-items-center bg-slate-900") ]
      [ HH.button
          [ HP.class_ (HH.ClassName "rounded-xl bg-indigo-500 px-6 py-3 text-xl font-semibold text-white hover:bg-indigo-400")
          , HE.onClick \_ -> Click
          ]
          [ HH.text (greeting n) ]
      ]
"#;

const WEB_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{name}</title>
  <link rel="stylesheet" href="/index.css">
</head>
<body>
  <script type="module" src="/index.js"></script>
</body>
</html>
"#;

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
