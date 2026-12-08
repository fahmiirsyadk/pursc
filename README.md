# pursc

Compile PureScript straight to fast, tiny native binaries — no Node.js, no `spago`, no GC pauses.

- **Fast & lightweight:** `--release` (LLVM `-O3`) builds small executables (~1.4 MB HTTP server) with predictable p99 latency and low memory.
- **Standalone CLI:** Manages `purs`, resolves registry package sets (`pursc.lock`), and builds projects with one binary.
- **Batteries included:** Typed HTTP routing, SSE & WebSockets (`pursc-http`), async file & TCP I/O (`pursc-io`), bundled SQLite (`pursc-sqlite`), `Aff`/`ParAff`, JSON, regex, and `Node.*` stdlib.
- **Cross-platform:** Linux (`x86_64`, `aarch64`) and macOS (`arm64`), `--target` cross-compilation, PureScript error stack traces, and C FFI.

## Quick Start

Install `pursc` (requires `cc`, plus Clang 15+ for `--release`; manual archives on [Releases](https://github.com/fahmiirsyadk/pursc/releases)):

```bash
curl -fsSL https://github.com/fahmiirsyadk/pursc/releases/latest/download/install.sh | sh
```

Create and run a project:

```bash
pursc init my-app && cd my-app
pursc add pursc-http
pursc run                  # dev build + run src/Main.purs
pursc test                 # build + run test/Main.purs
pursc build --release      # optimized binaries in bin/
```

Commands: `init [dir]`, `add [--test] <pkg>...`, `install`, `check`, `build [--release] [-o dir]`, `run`, `test`, `watch [mode]`, `--version`, `--help`.

## Examples

### HTTP Server, SSE & WebSockets (`pursc-http`)

```purescript
module Main where

import Prelude
import Effect (Effect)
import Pursc.HTTP (acceptWebSocket, end, eventStream, noHandlers, sendEvent, sendText, serveReply, text)
import Pursc.HTTP.Routes (Handler, Path, Route, dispatch, get, int, lit, notFound, (</>))

userRoute :: forall r. Path (Int -> r) r
userRoute = lit "users" </> int "id"

app :: Array (Route Handler)
app =
  [ get (lit "health") \_ r -> text r "ok"
  , get userRoute \id _ r -> text r ("user " <> show id)
  , get (lit "events") \_ r -> do
      w <- eventStream r
      _ <- sendEvent w { event: "tick", data: "hello" }
      end w
  , get (lit "ws") \_ r -> acceptWebSocket r noHandlers
      { open = \ws -> void (sendText ws "connected")
      , message = \ws msg -> void (sendText ws msg)
      }
  ]

main :: Effect Unit
main = serveReply 8080 (dispatch app notFound)
```

### Async File & TCP I/O (`pursc-io`)

```purescript
module Main where

import Prelude
import Effect (Effect)
import Effect.Aff (launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Pursc.IO as IO

main :: Effect Unit
main = launchAff_ do
  IO.createDirectoryRecursive "tmp"
  IO.writeFile "tmp/hello.txt" "hello native PureScript\n"
  contents <- IO.readFile "tmp/hello.txt"
  IO.writeStdout contents

  listener <- IO.listen 0
  port <- IO.listenerPort listener
  client <- IO.connect "127.0.0.1" port
  IO.send client "ping"
  peer <- IO.accept listener
  msg <- IO.receive peer 4
  liftEffect (log ("received: " <> msg))
  IO.closeSocket peer
  IO.closeSocket client
  IO.closeListener listener
```

## Benchmarks

4 workers/threads on 4 CPU cores (`wrk -t2 -c50 -d10s`, Intel i3-1315U): `GET /` returns `"Hello, World!"`, `GET /work` builds a persistent 2,000-node BST.

| Runtime | `GET /` | `/` p99 | `GET /work` | `/work` p99 | Peak PSS | Binary |
|---|---:|---:|---:|---:|---:|---:|
| **pursc** (`--release`) | **69,939 req/s** | **1.78 ms** | **8,550 req/s** | **11.77 ms** | 10 MB | 1.4 MB |
| Rust (`hyper`) | 61,426 req/s | 4.47 ms | 1,964 req/s | 50.28 ms | 2 MB | 0.9 MB |
| Go (`net/http`) | 61,178 req/s | 4.16 ms | 623 req/s | 347.72 ms | 13–14 MB | 5.7 MB |
| Node.js (`cluster`) | 39,414 req/s | 12.41 ms | 1,277 req/s | 221.66 ms | 219–448 MB | — |

See [Benchmarks](docs/BENCHMARKS.md) for compute, CLI, and async HTTP comparisons against Rust, Go, Haskell, and Node.js.

## Cross-Compiling

```bash
CC=aarch64-linux-gnu-gcc pursc build --release --target aarch64-unknown-linux-gnu
```

## C FFI

```yaml
# spago.yaml
package:
  name: my-app
  dependencies: [prelude, effect, console]
  ffi:
    - lib: ffi/native.c
      linkFlags: []
      foreigns:
        Native.cAdd: { symbol: ps_c_add, arity: 2 }
```

```c
// ffi/native.c
#include <pursc.h>

uint64_t ps_c_add(uint64_t a, uint64_t b) {
  return pursc_int(pursc_to_int(a) + pursc_to_int(b));
}
```

## Docs

- [Benchmarks](docs/BENCHMARKS.md) — compute, CLI, and async HTTP results
- [Toolchain](docs/TOOLCHAIN.md) — package sets, `pursc.lock`, and distribution
- [Architecture](docs/ARCHITECTURE.md) — compiler pipeline and runtime internals
