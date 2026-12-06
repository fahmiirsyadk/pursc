# pursc

`pursc` compiles PureScript CoreFn directly into small, fast native binaries using [Cranelift](https://cranelift.dev/) and Perceus reference counting — with no generated Rust intermediate code, no tracing GC, and no Node.js or `spago` runtime dependency.

## Highlights

- **Native performance:** Unboxed `Int`, monomorphic scalar record layout, mid-level IR simplification, dictionary & higher-order specialization, direct saturated calls, TCO loops, Perceus in-place memory reuse, and a generational cycle collector.
- **Standalone toolchain:** Manages `purs` (`0.15.16`), resolves PureScript registry package sets, builds binaries rapidly, and links only modules reachable from `main`.
- **Batteries included:** `Aff` / `ParAff`, native `argonaut-core` JSON, `Foreign.Object`, UTF-16 strings & regex, `Pursc.IO` (files & TCP sockets with cancellation), multi-worker `Pursc.HTTP` server + `https://` client, and Node-compatible stdlib modules.
- **Custom C / staticlib FFI:** Link project `.c` sources or `.a`/`.o` archives directly from `spago.yaml` or `--ffi` using [`include/pursc.h`](include/pursc.h).

## Quick Start

Requires `cargo` and a system C linker (`cc`). `pursc` downloads the pinned `purs` binary and PureScript packages automatically on first use.

```bash
cargo build --release

target/release/pursc init hello && cd hello
../target/release/pursc run        # build and run src/Main.purs
../target/release/pursc test       # build and run test/Main.purs
```

### CLI Commands

| Command | Purpose |
|---|---|
| `pursc init [dir]` | Scaffold a new PureScript project (`spago.yaml`, `src/Main.purs`, `test/Main.purs`) |
| `pursc install` | Resolve dependencies from the package set and write `pursc.lock` |
| `pursc check` | Type-check modules into `output/` using managed `purs` |
| `pursc build [-o dir]` | Compile every `src/` module with `main` into `bin/` (or `-o dir`) |
| `pursc run [-- args]` | Build and run `Main` |
| `pursc test [-- args]` | Build and run `Test.Main` |
| `pursc <corefn.json> -o <bin>` | Lower & link a single CoreFn graph (`--llvm` compiles via `clang -O3`, `--ffi`, `--checked`, `--debug` keeps symbols, `--time`, `--list-missing`) |

**Environment variables:** `PURSC_HOME` (cache directory), `PURSC_PURS` (custom `purs` binary), `PURSC_CLANG` (C compiler for `--llvm`, default `clang`), `PURSC_STATS=1|2` (exit allocation/leak stats with `--checked`), `PURSC_STACK_SIZE` (program thread stack, e.g. `64m`; default 1 GiB, retried smaller when the system refuses it), `PURSC_KEEP_CHUNKS` (retired 1 MiB bump chunks kept cached before returning empty slabs to the OS, default `4`), `PURSC_TRACE` / `PURSC_TRACE_MAX_SIZE` (flight recorder trace path and rotation cap when `pursrt` is built with `--features dial9`), and HTTP tuning (`PURSC_WORKERS`, `PURSC_HOST`, `PURSC_MAX_BODY`, `PURSC_FETCH_TIMEOUT_MS`).

The prebuilt runtime `pursrt` defaults to `mimalloc` (`--no-default-features` reverts to system `malloc`).

## Custom Native FFI

Projects can link custom `.c` files or prebuilt `.a`/`.o` libraries via `package.ffi` in `spago.yaml` (or `--ffi <manifest>`):

```yaml
package:
  name: my-app
  dependencies: [prelude, effect, console]
  ffi:
    - lib: ffi/native.c
      linkFlags: []
      foreigns:
        Native.cAdd:
          symbol: ps_c_add
          arity: 2
```

```c
#include <pursc.h>

uint64_t ps_c_add(uint64_t a, uint64_t b) {
  return pursc_int(pursc_to_int(a) + pursc_to_int(b));
}
```

Arguments are borrowed; return values must be owned (`include/pursc.h` declares `rt_alloc`, `rt_new_str`, `rt_utf8`, `rt_effect`, `rt_throw`, and helpers).

## Project Layout & Contributing

- [`crates/pursc`](crates/pursc) — compiler CLI, CoreFn loader, toolchain manager, and compilation pipeline (`lower` → `opt` → `repr` → `rc` → `codegen`)
- [`crates/pursrt`](crates/pursrt) — core runtime (allocator, Perceus RC, generational cycle collector, primitives, HTTP, I/O, JSON, objects)
- [`crates/pursrt-ext`](crates/pursrt-ext) — optional Node-compatible stdlib FFI (`Node.FS`, `Node.Buffer`, `Node.Process`, `Node.Path`, `Node.EventEmitter`)
- [`include/pursc.h`](include/pursc.h) — C FFI header
- [`examples/`](examples) — sample PureScript suites, HTTP server tests, and benchmarks

### Building & Testing

```bash
# Build with strict warnings
RUSTFLAGS="-D warnings" cargo build --release

# Run Rust workspace unit tests
cargo test --workspace

# Run end-to-end PureScript parity, server, and benchmark suites
# (requires purs, spago, node, and curl in PATH; pass --llvm for the LLVM backend)
scripts/test.sh
scripts/server-test.sh
scripts/bench-suite.sh
```

## Known Limitations

- **Platform:** Currently targets Linux (`x86_64`).
- **JS FFI:** Arbitrary `.js` foreign modules not provided by the built-in runtime require C/Rust bindings via `package.ffi` / `--ffi`.
- **Package solver:** Dependency installation resolves curated registry package sets rather than arbitrary semver ranges.
- **Cycle & exception edge cases:** The cycle collector handles cycles closed through `Ref` writes, ST arrays/objects, recursive boxes, and shared forced `Lazy` thunks (not unshared `Lazy` thunks). Caught exceptions unwind generated frames cleanly and runtime callback paths (`array`, `object`, `record`, `regex`, `Data.Lazy`, `catchException`) guard live cells with `Own`, while remaining unguarded callbacks (e.g., async I/O/Aff/JSON helpers) can still leak on a throw and `Error` values do not carry stack traces.

## Documentation

- [Architecture](docs/ARCHITECTURE.md) — lowering pipeline, Perceus RC, value representation, and C ABI boundary
- [Toolchain](docs/TOOLCHAIN.md) — standalone `purs` and package management
- [Benchmarks](docs/BENCHMARKS.md) — compute & HTTP benchmark methodology and setup
