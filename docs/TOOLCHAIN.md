# Toolchain design: pursc without spago or Node (draft)

Status: steps 1 and 4 are built (5.0 in CHANGELOG.md): `pursc install`, `add`, `build`, `check`, `run` and `test` work with no Node, npm or spago. User FFI is built (4.7 in CHANGELOG.md). The analyzer frontend is not started. Goal: one `pursc` binary takes a PureScript project from source to native executable. It needs no Node, npm, or spago at any step: fetching, resolving, compiling, testing, or running.

## What exists today, and what each step depends on

| Step | Today | Depends on |
|---|---|---|
| Resolve and fetch packages | spago | Node |
| Type-check and emit CoreFn | `purs` (installed via npm) | Node only for installing it; `purs` itself is a native Haskell binary |
| CoreFn → binary | pursc | nothing |
| Reference runs and tests | node | Node; this is only for verification, not part of the product |

So the Node dependency comes from three things: spago, npm installing `purs`, and packages shipping JavaScript FFI. The design removes each one.

## 1. Packages: talk to the registry directly

The PureScript registry is plain data over HTTPS and git, so no package manager is needed to use it:
- Tarballs: `https://packages.registry.purescript.org/<name>/<version>.tar.gz`. Every tarball contains a `purs.json` manifest (name, version, dependency ranges, files), even if the package was published from a spago.yaml.
- Metadata: `metadata/<name>.json` in github.com/purescript/registry lists published versions with their sha256 hashes.
- Package sets: `package-sets/<version>.json` in the same repo; each pins one version per package and is known to build together.

pursc does:
- **Resolve**: the default is a package set (the project names a set version; every dependency comes from it). A version-range solver over purs.json manifests comes later, for packages outside sets.
- **Fetch**: download tarballs in parallel, verify each sha256 against metadata, and unpack into a global cache (`~/.cache/pursc/pkg/<name>-<version>/`) shared by all projects.
- **Lock**: write `pursc.lock` (name, version, sha256 per package, plus the purs version and set version), so builds reproduce offline.

## 2. Frontend: `purs` as a managed binary, analyzer later

- pursc pins one `purs` version and downloads its official release binary from github.com/purescript/purescript/releases (linux64, macos, win64 tarballs), checksum-verified, into the cache. No npm.
- Build = `purs compile --codegen corefn --output <cache>/output '<pkg dirs>/src/**/*.purs' 'src/**/*.purs'`, followed by pursc's backend. purs already rebuilds incrementally from its output dir and externs.
- Later (DESIGN §stage 5): replace the `purs` subprocess with purescript-analyzer as a library. That's a single binary with no subprocess and a shared cache. The CLI and package layer stay the same.

## 3. Foreign code: the real problem

Library FFI is JavaScript (`Data/Array.js`) and can't run natively. pursc reads foreign declarations from CoreFn and ignores the .js files. Every reachable foreign needs a native implementation, found in this order:

1. **Built-in overlay**: native implementations shipped inside pursc's runtime for registry packages, keyed by `(package, module, name)` and tied to version ranges. This is what we are building now: the foreign table plus pursrt. It covers core libraries, aff, the node-* APIs (fs, process, buffer, path, as native code), http, and so on. The conformance corpus decides what goes in.
2. **Project FFI**: the user's own foreign functions. *Decision needed* (see below).
3. **Missing**: `pursc build` fails with the full list of missing foreigns and the packages they come from, never a runtime crash.

Packages that are thin JS wrappers (DOM, React, etc.) are out of scope for native binaries, since a native program has no browser; code under `web/` uses them through `pursc build --web`.

## 4. CLI

```
pursc init                  new project (manifest, src/Main.purs, test/Main.purs)
pursc add <pkg>...          add dependencies from the project's package set
pursc install               resolve + fetch + lock
pursc build [--release]     install if needed, purs → CoreFn → native binary in ./bin
pursc run [-- args]         build and run
pursc test                  build test/Main.purs and run it
pursc check                 type-check only
```

All state lives in the project (manifest, lock, `bin/`) plus the global cache. Nothing goes in node_modules or .spago.

## 5. Distribution

pursc ships as one static binary with the runtime library embedded for each supported target (linux x86_64/aarch64 musl first). Cranelift can target other architectures, so `--target` gives cross-compiled static binaries without the host toolchain. Linking currently uses the system `cc`; the long-term option is to ship a bundled linker (e.g. invoke lld or mold, or a minimal static link) so no C toolchain is needed.

Built so far: pursc runs on Linux `x86_64`/`aarch64` (glibc and static `musl` targets) and macOS `arm64`. A `--profile dist` release build (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`) embeds only the host's debug-stripped, gzip-compressed `libpursrt.a` (`PURSC_EMBED_RUNTIMES` at build time), keyed by a deterministic SHA-256 prefix and unpacked atomically into `<cache>/runtime/<version>-<hash>/<triple>/` on first use, along with `pursc.h`. Cross-target runtimes (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`) are downloaded on demand from GitHub Releases (`PURSC_RELEASE_URL` overrides the base URL), SHA-256 verified, and unpacked into `<cache>/runtime/<version>/<triple>/`. `pursc --version` prints the host triple and embedded targets, and `pursc --help` (or bare `pursc`) prints the project commands and flags. `--target <triple>`, on `pursc build` or the single-file invocation, selects the Cranelift ISA (or clang's `--target` under `--llvm`), adds `-static` for `-musl` targets, and links that target's runtime with `$CC`. `PURSC_RUNTIME` overrides the archive, and a build without embedded runtimes falls back to `libpursrt.a` beside the executable, or `target/<triple>/release/` for a cross target. `.github/workflows/release.yml` builds all 5 runtimes on `ubuntu-22.04` / `ubuntu-22.04-arm` and `macos-latest` (`MACOSX_DEPLOYMENT_TARGET=11.0`), then a host-embedded pursc per platform, smoke-tests `--version`, `--help`, `init`, `run`, `test`, `run --release`, and `pursc-http` linking outside the repo, and tests on-demand cross-builds (Cranelift, `--release`, and `musl-gcc` static builds). A `v*` tag publishes the archives, `pursrt-*.a.gz` runtime packs, and `install.sh`.

## Decisions needed

1. **Project manifest**: (a) read `spago.yaml`, so existing projects work unchanged, or (b) a new small `pursc.toml`/`purs.json`-based manifest, which is cleaner and has no spago heritage. Recommendation: read spago.yaml (the dependencies and package set parts only) and accept purs.json, and write our own lock.
2. **Project FFI**: (a) Rust in `ffi/`, compiled once to a cached staticlib by cargo, but only when FFI files change; user PureScript never goes through rustc. (b) A C ABI, where any object file or static lib is linked in. (c) No user FFI at first, only the built-in overlay. Recommendation: (c) now, and (a) when a real project needs it, with (b) as the underlying ABI.
3. **Frontend timing**: keep `purs` as a managed binary until the toolchain works end to end, or move to purescript-analyzer sooner. Recommendation: purs first.

## Built in 5.0

The manifest is `spago.yaml` (or `purs.json` in the same shape). Resolution uses the package set only, the lock is `pursc.lock` (JSON), and the cache is `~/.cache/pursc` or `PURSC_HOME`. Decisions taken: option 1a (read spago.yaml, lock our own), no user FFI (option 2c), purs first (option 3). Test entry is `Test.Main`, and every module with `main` in `src/` is built into `bin/`.

Since then, pursc ships its own packages (`pkg/builtin.rs`): `pursc-http` and `pursc-io`, the PureScript halves of `Pursc.HTTP` and `Pursc.IO`, whose sources live in `lib/`. A dependency with one of these names resolves to the embedded copy ahead of the package set. It is unpacked into the cache as `<name>-<pursc version>+<hash>`, and its own dependencies come from the set at whatever version the set has.

## Order of work

1. `pursc install` / `build` / `run` against package sets, with the managed purs binary. The examples and benchmarks then build with no spago and no Node.
2. Conformance corpus and native overlay growth (already running as 4.0/4.1). The corpus harness switches to `pursc test` once step 1 lands.
3. Project FFI, solver, cross targets, bundled linker, analyzer frontend.
