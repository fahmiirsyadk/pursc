# pursc

`pursc` compiles PureScript to a small native executable. It reads the CoreFn that `purs` emits, generates machine code with Cranelift, and links it against a prebuilt Rust runtime. It generates no Rust source and runs no cargo build on user programs, so a compile takes milliseconds plus about 0.2 s of linking. Building a project needs no spago, npm or Node.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): the pipeline, value representation, reference counting, the runtime libraries and the HTTP server.
- [docs/TOOLCHAIN.md](docs/TOOLCHAIN.md): how `pursc` resolves, fetches and builds packages without spago or Node.
- [docs/BENCHMARKS.md](docs/BENCHMARKS.md): how the numbers are measured, and the full HTTP load tests.
- [CHANGELOG.md](CHANGELOG.md): each milestone, with what changed and what it measured.

## Status

- 19 of the 23 core-package test suites that exist run under pursc with the same output and exit code as Node, and 16 of them leak no cells. See [Conformance corpus](#conformance-corpus).
- The test programs in `examples/src` (`Tests`, `AffTests`, `ParTests`, `StringTests`, `IoTests`) match Node byte for byte, and their `--checked` builds end with 0 live cells.
- A hello-world binary is 0.44 MB, stripped.

## Results

Compute programs from `scripts/bench-suite.sh` at 4.3b, median of 3, on a loaded machine (load average above 10 on 8 cores), so both columns are slowed. Outputs match Node and no program leaks. purust, the earlier route that generated Rust source, is from its own results file at lower load.

| Program | pursc | Node | purust |
|---|---|---|---|
| Fib 32 | 0.06 s, 3 MB | 0.18 s, 57 MB | 0.02 s, 7 MB |
| ListOps (2M) | **0.21 s, 48 MB** | 2.17 s, 449 MB | 0.71 s, 448 MB |
| MapBench (300k) | **0.67 s, 18 MB** | 2.59 s, 230 MB | 3.03 s, 39 MB |
| RBTree (1M) | 0.94 s, **40 MB** | 6.21 s, 244 MB | **0.70 s**, 67 MB |
| Records (20M updates) | **1.06 s, 3 MB** | 1.43 s, 60 MB | 3.67 s, 7 MB |

HTTP, one `Server.purs` program on cores 0 to 3 with wrk on cores 6 and 7. `PURSC_WORKERS=4` runs one process per worker; Node's 4 workers use `node:cluster`.

| `/work` (CPU-bound), 50 connections | req/s | p99 | PSS peak |
|---|---|---|---|
| pursc, 1 worker | 1,851 | 31 ms | 1 MB |
| pursc, 4 workers | **5,253** | 19 ms | 2 MB |
| Node, 1 process | 546 | 969 ms | 209 MB |
| Node, 4 workers | 1,240 | 123 ms | 429 MB |

On `/`, wrk saturates before pursc does, at 56k to 78k req/s against Node's 24k to 49k. The async server, `serveAff` with `fetchText` over pooled connections, reaches 38k req/s proxying at 4 workers against Node's 3k. The full tables are in [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

## Quick start

You need `cargo` and `cc`. `pursc` downloads the pinned `purs` (0.15.16) on first use and fetches packages from the PureScript registry.

```bash
cargo build --release
cd examples
../target/release/pursc install       # resolves the package set, fetches into ~/.cache/pursc, writes pursc.lock
../target/release/pursc build         # one binary per module with a main, in bin/
cd .. && target/release/pursc init hello && cd hello
../../target/release/pursc test       # builds test/Main.purs (module Test.Main) and runs it
../../target/release/pursc run        # builds and runs src/Main.purs
```

The commands are `pursc init [dir]`, `install`, `build [--release] [-o dir]`, `check`, `run [-- args]` and `test`. `PURSC_HOME` moves the cache, and `PURSC_PURS` uses a local `purs` instead of the managed one. Compiler flags: `--time` prints phase timings, `--dump-ir` prints the IR after the reference-counting pass, and `--checked` routes every allocation through the runtime so that `PURSC_STATS=1` reports the cells still live at exit.

## Development

The verification scripts compare pursc against Node, so they need `spago`, `purs` and `node` on the path. The product does not.

```bash
scripts/test.sh          # examples/src test programs: output must match Node byte for byte, --checked builds leak 0 cells
scripts/bench-suite.sh   # the six compute programs against Node: median of 3, outputs diffed, leaks checked
scripts/server-test.sh   # the sync and async HTTP servers at 1 and 4 workers: every route answered, 0 cells leaked
scripts/load-bench.sh    # the wrk load test behind docs/BENCHMARKS.md
scripts/corpus.sh        # the conformance corpus below; name packages to run only those
```

## What works

- **Language:** whole programs with the real Prelude; closures, partial application and local recursive functions, including mutually recursive ones; type classes with superclasses and constrained instances; ADTs, records, `Int`, `Number`, `Char`, `Boolean`, arrays and strings with UTF-16 semantics.
- **Libraries:** `effect`, `console`, `refs`, `st` (including `runSTFn1`–`runSTFn10`), `exceptions` (`throwException`/`catchException`), `arrays`, `strings` including `Data.String.Regex`, strict `Data.List`, `ordered-collections`, `record` (`Record.Builder`), `foreign-object` (`Foreign.Object` / `ST`), `argonaut-core` (`Data.Argonaut.Core` / `Parser`), `lazy`, `quickcheck`.
- **Aff:** the unmodified `aff` package on one event loop per worker: `forkAff`/`joinFiber`/`killFiber`, `bracket`, `attempt`, `makeAff`, `delay`, `supervise`, and `parallel`/`sequential` through `ParAff`.
- **HTTP:** `Pursc.HTTP.serve` (synchronous) and `serveAff` (Aff handler), one worker process per core, with `PURSC_HOST` and `PURSC_MAX_BODY`; `fetchText` and `fetch` (`Aff Response`, custom method/headers/body, fiber cancellation) over `http://` (pooled keep-alive) and `https://` (rustls).
- **Native IO:** `Pursc.IO` reads and writes files and directories, stdin, stdout and stderr, and TCP sockets. Every call is an `Aff` with real fiber cancellation, and failures arrive on Aff's error channel.
- **Node-shaped libraries:** `Node.Path`, `Node.Process` (argv, env, pid, ppid, cwd, chdir, execPath, platform), `Node.Buffer`, `Node.FS` (Sync, Async, Aff and streams) and `Node.EventEmitter`, in a separate archive (`pursrt-ext`) that a program links only when it uses them.

## Not yet

- Packages that ship their own JavaScript FFI. Only the foreigns built into pursc are available.
- `Node.Buffer.slice` copies where Node shares memory, and a pursc `Error` carries no stack trace.
- Cycles are not collected, so a self-referential value (`Ref.newWithSelf`) leaks. A caught `throwException` leaks the cells of the frames it skips; errors raised in `Aff` do not.
- A version solver for packages outside a package set, and `pursc add`.

Anything unsupported fails at compile time with a message naming the construct or the missing foreign; `pursc --list-missing` lists every missing foreign a program reaches.

## Conformance corpus

`scripts/corpus.sh` runs the test suites of 33 core packages. Each is cloned at the tag registry 77.10.1 pins and its test `Main` built with spago and purs 0.15.16. pursc compiles it with `--checked`, and the binary's output and exit code are compared with Node's. Results go to the gitignored `corpus/results.md`.

Ten packages have no `test/` directory at their tag: maybe, tuples, exceptions, assert, newtype, identity, lazy, bifunctors, functions and node-process. The other 23, at 4.4a:

| Package | Status |
|---|---|
| prelude, strings, integers, numbers, either, ordered-collections, unfoldable, control, tailrec, st, partial, enums, nonempty, unsafe-coerce, record, node-path | pass: output and exit code match Node, 0 leaks |
| refs | passes; 2 cells leak from the self-referential cycle `newWithSelf` builds |
| quickcheck | exit code matches, output matches with the `randomSeed` lines masked; 168 cells live after 6 caught throws |
| lists | passes; 4,168 cells live after 4 caught throws |
| aff | passes; 6 cells live, not yet traced |
| arrays | missing foreign `Test.Data.UndefinedOr.defined` |
| foldable-traversable, parallel | the test ships its own JS FFI |
| node-fs | exit code matches; output differs only in Node's stack trace and in wall-clock times of files the test writes; 41 cells live after 6 caught throws |
| node-buffer | runs, but `slice` copies where Node shares |
