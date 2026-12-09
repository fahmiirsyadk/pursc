# pursc

Compile PureScript straight to fast, tiny native binaries — no Node.js, no `spago`, no GC pauses.

- **Fast & lightweight:** `--release` (LLVM `-O3`) builds small executables (~1.4 MB HTTP server) with predictable p99 latency and low memory.
- **Standalone CLI:** Manages `purs`, resolves registry package sets (`pursc.lock`), and builds projects with one binary.
- **Batteries included:** Typed HTTP routing, middleware, HTTPS/TLS & WebSockets (`pursc-http`), async file & TCP I/O (`pursc-io`), async PostgreSQL (`pursc-pg`), bundled SQLite (`pursc-sqlite`), SHA-256/HMAC/AES-256-GCM/scrypt/CSPRNG (`pursc-crypto`), async `Node.ChildProcess`, `Aff`/`ParAff`, JSON, regex, and `Node.*` stdlib.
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

Commands: `init [--example <name|dir|url>] [dir]`, `add [--test] <pkg>...`, `install`, `check`, `build [--web] [--release] [-o dir]`, `run`, `test`, `watch [mode]`, `serve [--port n]`, `--version`, `--help`.

## Examples

### HTTP Server, SSE & WebSockets (`pursc-http`)

```purescript
module Main where

import Prelude

import Data.Foldable (for_)
import Effect (Effect)
import Pursc.HTTP (acceptWebSocket, end, eventStream, noHandlers, sendEvent, sendText, serveReply, text)
import Pursc.HTTP.Routes (Handler, Path, Route, dispatch, get, int, lit, notFound, (</>))

userRoute :: forall r. Path (Int -> r) r
userRoute = lit "users" </> int "id"

events :: Handler
events _ r = do
  w <- eventStream r
  for_ [ "tick-1", "tick-2" ] \d -> sendEvent w { event: "tick", data: d }
  end w

echo :: Handler
echo _ r = acceptWebSocket r $ noHandlers
  { open = \ws -> void (sendText ws "connected")
  , message = \ws msg -> void (sendText ws msg)
  }

app :: Array (Route Handler)
app =
  [ get (lit "health") \_ r -> text r "ok"
  , get userRoute \id _ r -> text r ("user " <> show id)
  , get (lit "events") events
  , get (lit "ws") echo
  ]

main :: Effect Unit
main = serveReply 8080 (dispatch app notFound)
```

### Async File & TCP I/O (`pursc-io`)

```purescript
module Main where

import Prelude

import Effect (Effect)
import Effect.Aff (Aff, bracket, launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Pursc.IO as IO

withListener :: forall a. Int -> (IO.Listener -> Aff a) -> Aff a
withListener port = bracket (IO.listen port) IO.closeListener

withSocket :: forall a. Aff IO.Socket -> (IO.Socket -> Aff a) -> Aff a
withSocket acquire = bracket acquire IO.closeSocket

main :: Effect Unit
main = launchAff_ do
  IO.createDirectoryRecursive "tmp"
  IO.writeFile "tmp/hello.txt" "hello native PureScript\n"
  IO.readFile "tmp/hello.txt" >>= IO.writeStdout

  withListener 0 \listener -> do
    port <- IO.listenerPort listener
    withSocket (IO.connect "127.0.0.1" port) \client ->
      withSocket (IO.accept listener) \peer -> do
        IO.send client "ping"
        msg <- IO.receive peer 4
        liftEffect (log ("received: " <> msg))
```

### Bundled SQLite (`pursc-sqlite`)

```purescript
module Main where

import Prelude

import Data.Array (mapMaybe)
import Data.Foldable (traverse_)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Pursc.SQLite (Value, asInt, asText, exec, execBatch, query, toParam, withDB, withTransaction)

type Item = { id :: Int, name :: String }

decodeItem :: Array Value -> Maybe Item
decodeItem [ idV, nameV ] = { id: _, name: _ } <$> asInt idV <*> asText nameV
decodeItem _ = Nothing

main :: Effect Unit
main = withDB ":memory:" \db -> do
  execBatch db "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);"
  withTransaction db $ traverse_ (\name -> exec db "INSERT INTO items (name) VALUES (?)" [ toParam name ])
    [ "alpha", "beta" ]
  items <- mapMaybe decodeItem <$> query db "SELECT id, name FROM items ORDER BY id" []
  traverse_ (log <<< show) items
```

## Benchmarks

4 workers/threads on 4 CPU cores (`wrk -t2 -c50 -d10s`, Intel i3-1315U): `GET /` returns `"Hello, World!"`, `GET /work` builds a persistent 2,000-node BST.

| Runtime | `GET /` | `/` p99 | `GET /work` | `/work` p99 | Peak PSS | Binary |
|---|---:|---:|---:|---:|---:|---:|
| **pursc** (`--release`) | **69,939 req/s** | **1.78 ms** | **8,550 req/s** | **11.77 ms** | 10 MB | 1.4 MB |
| Rust (`hyper`) | 61,426 req/s | 4.47 ms | 1,964 req/s | 50.28 ms | 2 MB | 0.9 MB |
| Go (`net/http`) | 61,178 req/s | 4.16 ms | 623 req/s | 347.72 ms | 13–14 MB | 5.7 MB |
| Node.js (`cluster`) | 39,414 req/s | 12.41 ms | 1,277 req/s | 221.66 ms | 219–448 MB | — |

See [Benchmarks](docs/content/benchmarks.md) for compute, CLI, and async HTTP comparisons against Rust, Go, Haskell, and Node.js.

## Browser Apps

A project can ship a browser app from `web/`, sharing modules in `src/` with the native side. pursc compiles PureScript and serves it; bundling and CSS stay with your own tools (esbuild, Vite, purs-backend-es, Tailwind, ...), run from `node_modules/.bin`.

```bash
pursc init --example web my-app && cd my-app && npm install   # Halogen + Tailwind, from examples/web
pursc init --example fullstack my-app                          # the same app counting through a typed API
pursc serve                # dev server: unbundled ES modules, incremental rebuilds, live reload
pursc build --web          # output/pursc-web.js, then your web.build commands
```

```yaml
package:
  web:
    main: Web.Main          # module whose main starts the app
    dependencies: [halogen] # browser-only packages
    public: web/public      # served by pursc serve, copied into out
    out: dist
    api: 127.0.0.1:8080     # pursc serve rebuilds and restarts the run main, and forwards API requests to it
    dev:                    # run beside pursc serve
      - tailwindcss -i web/index.css -o dist/index.css --watch
    build:                  # run after pursc build --web
      - esbuild output/pursc-web.js --bundle --minify --outfile=dist/index.js
      - tailwindcss -i web/index.css -o dist/index.css --minify
```

Serve the built app from the same binary as the API with `Pursc.HTTP.Static`, and ship it as one file with `pursc build --embed dist`:

```purescript
main = serveReply 8080 (spa "dist" (dispatch api notFound))
```

`spaWith` and `staticWith` take headers of your own, which land on each file and on its `304`; `securityHeaders` is a starting point for a site behind HTTPS. Text files are served gzipped to a client that asks for it, with an ETag of their own, and `HEAD` answers with the length and no body.

Define an endpoint once in `src/` and both sides are typed by it: the server serves it with `Pursc.HTTP.Routes.handle`, and the browser (or any client) calls it with `Pursc.HTTP.Api.call`:

```purescript
greet :: Endpoint (String -> Int -> Aff String) Int String
greet = { method: "POST", path: lit "api" </> lit "greet" </> str "name", request: json int, response: json string }

api = [ handle greet \name times -> pure (power name times) ]  -- server
hello = call "" greet "Ada" 2                                    -- browser: Aff String
```

`Pursc.HTTP.Json` builds the codecs, records field by field, with errors that name the path to the bad value:

```purescript
user = object ado
  name <- field "name" _.name string
  tags <- field "tags" _.tags (array string)
  in { name, tags }
```

For smaller bundles, swap the esbuild line for `purs-backend-es bundle-app --main Web.Main --minify --to dist/index.js`.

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

- [Benchmarks](docs/content/benchmarks.md) — compute, CLI, and async HTTP results
- [Toolchain](docs/TOOLCHAIN.md) — package sets, `pursc.lock`, and distribution
- [Architecture](docs/ARCHITECTURE.md) — compiler pipeline and runtime internals
- [Website](docs/) — the pursc introduction and documentation, a browser app built and served with pursc itself
