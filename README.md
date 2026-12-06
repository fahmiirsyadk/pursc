# pursc

`pursc` compiles PureScript CoreFn directly into small, fast native binaries using [Cranelift](https://cranelift.dev/) (or `--llvm` via `clang -O3`) and Perceus reference counting — no generated Rust intermediate code, no tracing GC, and no Node.js or `spago` runtime dependency.

## Features

- **Fast native codegen:** Cranelift default backend and `--llvm` (`clang -O3`) backend, unboxed `Int`, monomorphic scalar record layout, IR simplification, dictionary & higher-order specialization, direct saturated calls, and TCO loops.
- **Deterministic memory:** Perceus reference counting with in-place reuse, `mimalloc`, bounded bump-chunk reclamation, and a generational cycle collector.
- **Standalone toolchain:** Downloads and manages `purs` (`0.15.16`), resolves PureScript registry package sets (`pursc.lock`), and links only modules reachable from `main`.
- **Batteries-included runtime:** `Aff` / `ParAff`, native `argonaut-core` JSON, `Foreign.Object`, UTF-16 strings & regex, `Pursc.IO` (files & TCP with cancellation), multi-worker `Pursc.HTTP` server + `https://` client, and Node-compatible stdlib modules (`Node.FS`, `Node.Buffer`, `Node.Process`, `Node.Path`, `Node.EventEmitter`).
- **Custom C / staticlib FFI:** Link project `.c` sources or `.a`/`.o` archives from `spago.yaml` or `--ffi` via [`include/pursc.h`](include/pursc.h).

## Benchmarks

Measured on `x86_64` Linux (Intel Core i3-1315U, 6 cores / 8 threads, 37 GiB RAM), comparing `pursc` (Cranelift and `--llvm` with Clang 22.1.8) against Node.js v24.22.0 running `purs` JS output.

### Compute

Median of 3 runs; all 8 programs match Node output with `0` leaked cells under `--checked`:

| Program | Cranelift | LLVM | Node.js | Peak RSS (`pursc` / Node) |
|---|---:|---:|---:|---:|
| `Hello` | 0.01 s | 0.01 s | 0.14 s | 7 MB / 47 MB |
| `Fib` | 0.06 s | 0.05 s | 0.23 s | 7 MB / 52 MB |
| `ListOps` | 0.16 s | 0.20 s | 2.21 s | 53 MB / 448 MB |
| `MapBench` | 0.70 s | 0.67 s | 2.62 s | 25 MB / 225 MB |
| `RBTree` | 0.61 s | 0.57 s | 5.05 s | 49 MB / 239 MB |
| `Records` | 0.05 s | 0.05 s | 1.21 s | 7 MB / 55 MB |
| `NumBench` | 0.12 s | 0.05 s | 0.28 s | 7 MB / 56 MB |
| `EffBench` | 0.03 s | 0.01 s | 1.56 s | 7 MB / 60 MB |

### HTTP

`Pursc.HTTP` (`--llvm`, 4 workers, 50 keep-alive connections, 0 errors):

| Route | Throughput | p50 | p99 |
|---|---:|---:|---:|
| `Server` `/` | **116,132 req/s** | 339 us | 2.34 ms |
| `Server` `/work` | **14,370 req/s** | 2.89 ms | 6.07 ms |
| `AsyncServer` `/` (`Aff`) | **113,823 req/s** | 318 us | 2.37 ms |
| `AsyncServer` `/sleep` (10 ms) | **4,264 req/s** | 11.79 ms | 12.67 ms |

A 4-worker `pursc` HTTP server peaks at ~2 MB PSS vs 429 MB PSS for a 4-worker Node cluster. See [Benchmarks](docs/BENCHMARKS.md) for Node comparisons, methodology, and reproduction commands.

## Quick Start

Targets Linux (`x86_64`). Requires `cargo` and a system C linker (`cc`); `pursc` downloads the pinned `purs` binary and PureScript packages automatically on first use.

```bash
cargo build --release
target/release/pursc init hello && cd hello
../target/release/pursc run        # build and run src/Main.purs
../target/release/pursc test       # build and run test/Main.purs
```

| Command | Purpose |
|---|---|
| `pursc init [dir]` | Scaffold a new PureScript project (`spago.yaml`, `src/Main.purs`, `test/Main.purs`) |
| `pursc install` | Resolve dependencies from the package set and write `pursc.lock` |
| `pursc check` | Type-check modules into `output/` using managed `purs` |
| `pursc build [-o dir]` | Compile every `src/` module with `main` into `bin/` (or `-o dir`) |
| `pursc run [-- args]` | Build and run `Main` |
| `pursc test [-- args]` | Build and run `Test.Main` |
| `pursc <corefn.json> -o <bin>` | Lower & link a single CoreFn graph (`--llvm`, `--ffi`, `--checked`, `--debug`) |

## Custom Native FFI

Link custom `.c` sources or prebuilt `.a`/`.o` archives via `package.ffi` in `spago.yaml` (or `--ffi <manifest>`):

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

Arguments are borrowed; return values must be owned.

## Documentation

- [Architecture](docs/ARCHITECTURE.md) — lowering pipeline, Perceus RC, value representation, and C ABI boundary
- [Toolchain](docs/TOOLCHAIN.md) — standalone `purs` and package management
- [Benchmarks](docs/BENCHMARKS.md) — compute & HTTP benchmark methodology and setup
