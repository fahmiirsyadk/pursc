# pursc

`pursc` compiles PureScript CoreFn directly into small, fast native binaries using [Cranelift](https://cranelift.dev/) and Perceus reference counting — with no generated Rust intermediate code, no runtime GC, and no Node.js or `spago` required.

## Highlights

- **Fast native code:** Unboxed `Int`, specialized type class dictionaries, direct saturated calls, TCO loops, and Perceus memory reuse.
- **Standalone toolchain:** `pursc` manages `purs` (0.15.16), resolves PureScript registry package sets, builds binaries in milliseconds, and links only what `main` reaches.
- **Production batteries included:** `Aff` / `ParAff`, native `argonaut-core` JSON, `Foreign.Object`, UTF-16 strings & regex, `Pursc.IO` (files & TCP sockets with cancellation), multi-worker `Pursc.HTTP` server + `https://` client, and Node-compatible stdlib modules.
- **Custom C / staticlib FFI:** Link project `.c` sources or `.a`/`.o` archives directly from `spago.yaml` or `--ffi` using [`include/pursc.h`](include/pursc.h).

## Quick Start

Requires `cargo` and a system C linker (`cc`). `pursc` automatically downloads the pinned `purs` binary and PureScript packages on first use.

```bash
cargo build --release

target/release/pursc init hello && cd hello
../target/release/pursc run        # builds and runs src/Main.purs
../target/release/pursc test       # builds and runs test/Main.purs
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
| `pursc <corefn.json> -o <bin>` | Lower & link a single CoreFn graph (`--ffi`, `--checked`, `--time`, `--list-missing`) |

Environment variables: `PURSC_HOME` (cache directory), `PURSC_PURS` (custom `purs` binary), `PURSC_STATS=1` (print allocation/leak stats on exit when built with `--checked`), `PURSC_STATS=2` (the same, plus one line per live cell: address, tag, reference count, words, and text of strings), `PURSC_WORKERS` / `PURSC_HOST` / `PURSC_MAX_BODY` / `PURSC_FETCH_TIMEOUT_MS` (HTTP tuning).

## Benchmarks vs Node.js

Measured with [`scripts/bench-suite.sh`](scripts/bench-suite.sh) and [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md) on an 8-core Linux machine:

| Workload | pursc | Node.js |
|---|---|---|
| Fib 32 | **0.06 s**, 3 MB | 0.18 s, 57 MB |
| ListOps (2M) | **0.21 s**, 48 MB | 2.17 s, 449 MB |
| MapBench (300k) | **0.67 s**, 18 MB | 2.59 s, 230 MB |
| RBTree (1M) | **0.94 s**, 40 MB | 6.21 s, 244 MB |
| HTTP `/work` (4 workers) | **5,253 req/s**, p99 19 ms, 2 MB PSS | 1,240 req/s, p99 123 ms, 429 MB PSS |
| HTTP `/proxy` (4 workers, `serveAff`) | **38,475 req/s**, p99 5.7 ms | 3,151 req/s, p99 134 ms |

## What's Included

- **Language & Core:** Prelude, ADTs, records (`Record.Unsafe`, `Record.Builder`), closures, TCO, `Int`/`Number`/`Char`/`Boolean`, UTF-16 `String`, `Data.String.Regex`, `Data.Lazy`, `Data.Date`/`DateTime`, `Data.Nullable`, `Effect`/`Ref`/`ST` (`runSTFn1`–`runSTFn10`), `throwException`/`catchException`, `Partial.crashWith`.
- **Concurrency & IO:** Full `Aff` & `ParAff` (`forkAff`, `killFiber`, `supervise`, `race`, `parTraverse`), `Pursc.IO` (files, dirs, stdio, TCP sockets with real cancellation).
- **JSON & Maps:** Native `Foreign.Object` (`ST`) and `argonaut-core` (`Data.Argonaut.Core` + `Data.Argonaut.Parser`, powering `argonaut`, `argonaut-codecs`, `argonaut-generic`).
- **HTTP:** `Pursc.HTTP.serve` / `serveAff` (`Request` includes `method`, `path`, `query`, `headers`, `body`) and `fetch` / `fetchText` over `http://` & `https://`.
- **Node-compatible modules** (linked only when used via `pursrt-ext`): `Node.Path`, `Node.Process` (argv, env, pid, ppid, cwd, chdir, execPath, platform), `Node.Buffer`, `Node.FS` (Sync, Async, Aff, Streams), `Node.EventEmitter`.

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

## Current Limitations

- **Platform:** Linux (x86_64) is the supported platform for now; macOS support is planned.
- **Cycles & unwind coverage:** The cycle collector (`crates/pursrt/src/cycle.rs`) frees the reference cycles closed through `Ref` writes, recursive-value boxes and shared forced Lazies. Cycles closed only through ST array or object writes, or by forcing a Lazy that nothing else references, are not collected. A throw caught by `catchException` releases the cells of the generated frames it unwinds through. Rust runtime frames release theirs only where they are guarded, so a throw through an unguarded runtime callback (JSON, regex, date, string, number, nullable, and parts of Aff and the I/O foreigns) can still leak. `Error` values do not carry stack traces.
- **Arbitrary JS FFI:** JavaScript `.js` foreign files still need C/Rust bindings wired via `package.ffi` / `--ffi` if not covered by the built-in runtime.
- **Solver:** package installs resolve curated registry package sets rather than arbitrary semver ranges.

## Documentation & Tests

- [Architecture](docs/ARCHITECTURE.md) — lowering pipeline, Perceus RC, value representation, and C ABI boundary
- [Toolchain](docs/TOOLCHAIN.md) — standalone `purs` and package management
- [Benchmarks](docs/BENCHMARKS.md) — methodology and full HTTP/compute tables
- [Changelog](CHANGELOG.md) — milestone history and measurements

Verification scripts (require `spago`, `purs`, `node`, `curl` for Node parity diffs): `scripts/test.sh`, `scripts/server-test.sh`, `scripts/bench-suite.sh`, `scripts/corpus.sh`.
