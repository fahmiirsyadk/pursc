# pursc

`pursc` compiles PureScript directly into small, fast native binaries — no tracing garbage collector, no generated Rust intermediate code, and no Node.js or `spago` runtime dependency.

## Features

- **Small, fast native binaries:** Compiles PureScript straight to native machine code, with fast default dev builds and `--release` (LLVM `-O3`) optimization.
- **Low memory & no GC pauses:** Memory is freed deterministically without a tracing garbage collector, keeping tail latency predictable and memory usage ~5–10× lower than Node.js.
- **Standalone toolchain:** Downloads and manages `purs` (`0.15.16`), resolves PureScript registry package sets (`pursc.lock`), and links only modules reachable from `main`.
- **Batteries-included runtime:** `Aff` / `ParAff`, native `argonaut-core` JSON, `Foreign.Object`, UTF-16 strings & regex, `Pursc.IO` (files & TCP with cancellation), multi-worker `Pursc.HTTP` server with streamed bodies, server-sent events and WebSockets, an `https://` client, and Node-compatible stdlib modules (`Node.FS`, `Node.Buffer`, `Node.Process`, `Node.Path`, `Node.EventEmitter`).
- **Stack traces:** every `Error` records the PureScript declarations it was created in, shown by `Effect.Exception.stack` and on uncaught exceptions, even in stripped binaries.
- **Linux and macOS:** runs on Linux `x86_64` and `aarch64` and on macOS `arm64`, and `--target` cross-compiles.
- **Custom C / staticlib FFI:** Link project `.c` sources or `.a`/`.o` archives from `spago.yaml` or `--ffi` via [`include/pursc.h`](include/pursc.h).

## Benchmarks

Measured on `x86_64` Linux (Intel Core i3-1315U, 6 cores / 8 threads, 37 GiB RAM), comparing `pursc` (`--llvm` with Clang 22.1.8, and the default Cranelift dev backend) against Node.js v24.22.0 running `purs` JS output.

### Compute

Median of 3 runs; all 8 programs match Node output with `0` leaked cells under `--checked`:

| Program | LLVM | Dev (Cranelift) | Node.js | Peak RSS (`pursc` / Node) |
|---|---:|---:|---:|---:|
| `Hello` | 0.01 s | 0.01 s | 0.09 s | 7 MB / 47 MB |
| `Fib` | 0.04 s | 0.04 s | 0.16 s | 6 MB / 52 MB |
| `ListOps` | 0.15 s | 0.15 s | 1.88 s | 52 MB / 444 MB |
| `MapBench` | 0.35 s | 0.34 s | 2.08 s | 22 MB / 227 MB |
| `RBTree` | 0.62 s | 0.67 s | 4.57 s | 44 MB / 239 MB |
| `Records` | 0.05 s | 0.05 s | 1.06 s | 7 MB / 55 MB |
| `NumBench` | 0.05 s | 0.11 s | 0.26 s | 6 MB / 56 MB |
| `EffBench` | 0.01 s | 0.02 s | 1.36 s | 7 MB / 60 MB |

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

Runs on Linux (`x86_64`, `aarch64`) and macOS (`arm64`). Download `pursc` for your platform from the [releases](https://github.com/fahmiirsyadk/pursc/releases); it's one binary with the runtime inside. It needs a system C linker (`cc`), and `clang` for `--release`. On first use it downloads the pinned `purs` binary and the PureScript packages.

```bash
tar -xzf pursc-x86_64-unknown-linux-gnu.tar.gz && mv pursc ~/.local/bin/
pursc init hello && cd hello
pursc run        # build and run src/Main.purs
pursc test       # build and run test/Main.purs
```

From a checkout, `cargo build --release` builds `target/release/pursc`, which finds the runtime beside it.

| Command | Purpose |
|---|---|
| `pursc init [dir]` | Scaffold a new PureScript project (`spago.yaml`, `src/Main.purs`, `test/Main.purs`) |
| `pursc add [--test] <pkg>...` | Add package-set dependencies, or pursc's own `pursc-http` / `pursc-io`, to `spago.yaml` / `purs.json` and update `pursc.lock` |
| `pursc install` | Resolve dependencies from the package set and write `pursc.lock` |
| `pursc check` | Type-check modules into `output/` using managed `purs` |
| `pursc build [--release] [-o dir]` | Compile every `src/` module with `main` into `bin/` (`--release` uses LLVM `-O3`) |
| `pursc run [--release] [-- args]` | Build and run `Main` |
| `pursc test [--release] [-- args]` | Build and run `Test.Main` |
| `pursc <corefn.json> -o <bin>` | Lower & link a single CoreFn graph (`--release` / `--llvm`, `--target <triple>`, `--ffi`, `--checked`, `--debug`) |

## HTTP

`pursc add pursc-http` brings in `Pursc.HTTP`, which ships with pursc. `serveAff` answers each request with a whole response; `serveReply` hands the handler the request's `Reply`, which can also stream:

```purescript
handle :: Request -> Reply -> Effect Unit
handle req r = case req.path of
  "/events" -> do
    w <- eventStream r
    _ <- sendEvent w { event: "tick", data: "hello" }
    end w
  "/ws" -> acceptWebSocket r noHandlers
    { open = \ws -> void (sendText ws "hi")
    , message = \ws msg -> void (sendText ws msg)
    }
  _ -> reply r { status: 200, headers: [], body: "Hello, World!" }

main = serveReply 8080 handle
```

`Pursc.HTTP.Routes` declares routes as plain values. One `Path` matches requests, builds links and documents itself. Paths compose with `</>`, `segment` defines new capture types, and `mount` puts a list of routes under a prefix:

```purescript
userPost :: forall r. Path (Int -> String -> r) r
userPost = lit "users" </> int "id" </> lit "posts" </> str "slug"

app :: Array (Route Handler)
app =
  [ get userPost showPost
  , get (lit "health") \_ r -> text r "ok"
  ]

showPost :: Int -> String -> Handler
showPost id slug _ r = text r (show id <> "/" <> slug)

main = serveReply 8080 (dispatch app notFound)
-- link userPost 7 "hi" == "/users/7/posts/hi"; describe app == ["GET /users/:id/posts/:slug"]
```

A streamed body or WebSocket buffers at most `PURSC_SEND_BUFFER` bytes (4 MiB) for a client that is behind; a write past that drops the client. To send more than that, write a chunk and continue in `onDrain w` (`onSocketDrain ws` for a WebSocket), which runs once the client has taken everything written so far.

## Cross-compiling

A release `pursc` carries the runtime for `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and `aarch64-apple-darwin`. `--target` builds for one of them into `bin/<triple>/`, with the linker for it in `CC`:

```bash
CC=aarch64-linux-gnu-gcc pursc build --target aarch64-unknown-linux-gnu
```

From a checkout, build the runtime for the target first (`cargo build --release -p pursrt --target <triple>`), or point `PURSC_RUNTIME` at a `libpursrt.a`.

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
