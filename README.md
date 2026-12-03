# pursc

`pursc` compiles PureScript to a small native executable. It is a Rust program that reads the CoreFn produced by `purs`, emits machine code with Cranelift, and links it against a prebuilt Rust runtime. No Rust source is generated and no cargo build runs for user programs, so a compile takes milliseconds plus about 0.2 s of linking.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how it works: the pipeline, the value representation, reference counting, and the HTTP server.
- [CHANGELOG.md](CHANGELOG.md) lists each milestone with what changed and what it measured.

## Results (fah-void, 8 cores)

These are compute benchmarks, median of 3, measured after 3.2 at load average about 5. Node runs the `purs` JS output. purust is the earlier route that generates Rust source; its numbers come from its own results file. Instruction counts per milestone are in [CHANGELOG.md](CHANGELOG.md).

| Program | pursc | Node | purust |
|---|---|---|---|
| Fib 32 | 0.05 s, 3 MB | 0.18 s, 57 MB | 0.02 s, 7 MB |
| ListOps (2M) | **0.35 s, 62 MB** | 2.25 s, 451 MB | 0.71 s, 448 MB |
| MapBench (300k) | **2.20 s, 20 MB** | 2.32 s, 230 MB | 3.03 s, 39 MB |
| RBTree (1M) | 1.07–1.21 s, **47 MB** | 5.37 s, 244 MB | **0.70 s**, 67 MB |
| Records (20M updates) | **0.90 s, 3 MB** | 1.26 s, 60 MB | 3.67 s, 7 MB |

The HTTP server is one `Server.purs` program. Each server is pinned to cores 0–3 and wrk runs `-t2` on cores 6–7, 15 s per run. "pursc, 4 workers" is `PURSC_WORKERS=4`. "Node, 4 workers" is the same program through `node:cluster`, and node-es is purust's reference server.

| Route, connections | pursc, 1 worker | pursc, 4 workers | Node, 1 process | Node, 4 workers | node-es |
|---|---|---|---|---|---|
| `/`, 50 | 56,027 req/s, p99 2.8 ms | **58,205 req/s**, p99 4.2 ms | 24,082 req/s, p99 5.1 ms | 43,701 req/s, p99 8.6 ms | 21,938 req/s, p99 5.8 ms |
| `/work`, 50 | 1,851 req/s, p99 31 ms | **5,253 req/s**, p99 19 ms | 546 req/s, p99 969 ms | 1,240 req/s, p99 123 ms | 594 req/s, p99 1.04 s |
| `/`, 200 | 49,846 req/s, p99 7.2 ms | **58,570 req/s**, p99 8.4 ms | 18,873 req/s, p99 183 ms | 29,560 req/s, p99 211 ms | 16,983 req/s, p99 53 ms |

No errors, except that Node on one process and node-es each timed out 6 or 7 requests on `/work`, 50.

Memory, summed over every process of the variant. PSS counts shared pages once, so it is the honest figure for forked workers.

| Variant | CPU | Processes | RSS idle | RSS peak | PSS peak |
|---|---|---|---|---|---|
| pursc, 1 worker, `/work` 50 | 100% | 1 | 2 MB | 3 MB | 1 MB |
| pursc, 4 workers, `/work` 50 | 383% | 4 | 7 MB | 8 MB | 2 MB |
| Node, 1 process, `/work` 50 | 103% | 1 | 69 MB | 211 MB | 209 MB |
| Node, 4 workers, `/work` 50 | 342% | 5 | 349 MB | 640 MB | 429 MB |

wrk limits the `/` rows. `wrk -t2` used 191% of its two cores while pursc with 4 workers was running, so it was saturated before the server was. With wrk on cores 4–7 (`-t4`, 200 connections, server still on 0–3), one worker reaches 50,159 req/s and four reach 77,712 req/s, p99 6.8 ms and 7.7 ms. On the CPU-bound `/work` route, four workers reach 2.8 times one worker's throughput.

Async handlers, `AsyncServer.purs` with `serveAff`, measured in the 2.4 session. `/sleep` holds each request for 10 ms, and `/proxy` fetches the server's own `/` over pooled keep-alive connections. Load average was 4.4 to 5.8 on 8 cores, and the synchronous rows from the same session are below the table.

| Route | pursc, 1 worker | pursc, 4 workers | Node, 1 process | Node, 4 workers |
|---|---|---|---|---|
| `/`, 50 | 63,833 req/s, p99 2.3 ms | 70,422 req/s, p99 2.1 ms | 26,306 req/s, p99 6.1 ms | 49,301 req/s, p99 11.0 ms |
| `/sleep`, 200 | 14,188 req/s, p99 18 ms | 16,897 req/s, p99 13 ms | 15,917 req/s, p99 21 ms | 16,700 req/s, p99 58 ms |
| `/proxy`, 50 | 11,863 req/s, p99 6.8 ms | 38,475 req/s, p99 5.7 ms | 3,387 req/s, p99 168 ms | 3,151 req/s, p99 134 ms |

The synchronous `serve` rows from that session are `/`, 50 at 67,767 req/s with one worker and 69,685 with four, and `/work`, 50 at 2,402 and 6,751. The Aff `/` is 6% behind the synchronous `/` at one worker, and its instruction count is 1.2 times the synchronous one (14.9k against 12.2k per request, callgrind). The 2.3 table's 10,943 req/s for this route does not reproduce here: the 2.3 build measured 54k to 63k req/s in spot checks this session with the same wrk settings, so the earlier gap was not the current Aff cost. Pooling is what moved `/proxy`: at four workers it went from 15.5k req/s (a connection per fetch, A/B in this session) to 31.9k in the A/B run and 38.5k in the table, which is 12 times the Node cluster on the same route.

Binary sizes: the hello program is 0.37 MB and the server is 0.78 MB, both stripped.

## Quick start

You need `cargo` and `cc`. `pursc` downloads the pinned `purs` (0.15.16) on first use and fetches packages from the PureScript registry, so no spago, npm or Node is needed for building or running a project.

```bash
cargo build --release
cd examples
../target/release/pursc install       # resolves the package set, fetches into ~/.cache/pursc, writes pursc.lock
../target/release/pursc build         # one binary per module with a main, in bin/
cd .. && target/release/pursc init hello && cd hello
../../target/release/pursc test       # builds test/Main.purs (module Test.Main) and runs it
../../target/release/pursc run        # builds and runs src/Main.purs
```

The commands are `pursc init`, `install`, `build [--release] [-o dir]`, `check`, `run [-- args]` and `test`. `PURSC_HOME` moves the cache, and `PURSC_PURS` uses a local `purs` instead of the managed one.

The manual single-file invocation still works, and the test and benchmark scripts still use spago and node for their Node reference side:

```bash
cd examples && spago build && cd ..
target/release/pursc examples/output/Tests/corefn.json -o tests --time && ./tests
scripts/test.sh          # Tests.purs and AffTests.purs output must match Node byte for byte, and a --checked build must leak 0 cells
scripts/bench-suite.sh   # the six benchmark programs: pursc vs Node, median of 3, outputs diffed, leaks checked
scripts/server-test.sh   # the sync and async HTTP servers with 1 and 4 workers: every route, each worker stops after 4 answers, leaks 0 cells
scripts/load-bench.sh    # the wrk load test: the sync and async servers on pursc with 1 and 4 workers and on Node with 1 and 4, and node-es (set NODE_ES)
```

Flags:
- `--time` prints phase timings.
- `--dump-ir` prints the IR after the reference-counting pass.
- `--checked` routes every allocation through the runtime, so that `PURSC_STATS=1` reports exact live cells at exit.

## Conformance corpus

`scripts/corpus.sh` runs the test suites of 33 core packages through pursc. Each package is cloned at the tag that registry 77.10.1 pins, and its test `Main` is built with spago and purs 0.15.16. pursc compiles that `Main` with `--checked`, and the binary's output and exit code are compared with the same `Main` on Node. The results go to `corpus/results.md`, which is gitignored with the clones. Run it with `scripts/corpus.sh`, or name packages to run only those: `scripts/corpus.sh arrays strings`. The script needs `git`, `python3`, `purs` and `spago` on the path.

The table below is the state at 4.4b. A package reports the first reason pursc cannot compile its test, or `passes` when its output matches Node. The histogram of missing foreigns across the corpus is printed by the script, and `pursc --list-missing` lists every reachable missing foreign of one program.

| Package | Status at 4.4b |
|---|---|
| prelude | passes: output and exit code match Node, no leaks |
| arrays | no: foreign import Test.Data.UndefinedOr.defined is not implemented |
| strings | passes: output and exit code match Node, no leaks |
| integers | passes: output and exit code match Node, no leaks |
| numbers | passes: output and exit code match Node, no leaks |
| maybe | no test/ directory at v6.0.0 |
| either | passes: output and exit code match Node, no leaks |
| tuples | no test/ directory at v7.0.0 |
| foldable-traversable | no: foreign import Test.Main.arrayFrom1UpTo is not implemented |
| lists | no: in Control.Lazy.fix<Data.List.Lazy.Types.lazyList>: unbound go |
| ordered-collections | passes: output and exit code match Node, no leaks |
| unfoldable | passes: output and exit code match Node, no leaks |
| control | passes: output and exit code match Node, no leaks |
| tailrec | passes: output and exit code match Node, no leaks |
| refs | passes: output and exit code match Node; 2 cells leak from the self-referential cycle in `newWithSelf` |
| st | passes: output and exit code match Node, no leaks |
| exceptions | no test/ directory at v6.1.0 |
| partial | passes: output and exit code match Node, no leaks |
| assert | no test/ directory at v6.0.0 |
| enums | passes: output and exit code match Node, no leaks |
| newtype | no test/ directory at v5.0.0 |
| identity | no test/ directory at v6.0.0 |
| lazy | no test/ directory at v6.0.0 |
| nonempty | passes: output and exit code match Node, no leaks |
| bifunctors | no test/ directory at v6.1.0 |
| functions | no test/ directory at v6.0.0 |
| unsafe-coerce | passes: output and exit code match Node, no leaks |
| record | passes: output and exit code match Node, no leaks |
| quickcheck | compiles, exit code matches Node, output matches with the `randomSeed` lines masked; 168 cells live after 6 caught throws |
| node-fs | compiles, exit code matches Node; output differs in Node's stack-trace lines and in the wall-clock `DateTime` values it prints; 41 cells live after 6 caught throws |
| node-process | no test/ directory at v11.2.0 |
| node-buffer | compiles, but diverges: `slice` copies where Node shares the source's memory |
| node-path | passes: output and exit code match Node, no leaks |
| aff | no: in Test.Main.test_lazy: unbound go |
| parallel | no: in Test.Main.get: foreign import Test.Main.getImpl is not implemented |

Ten packages have no `test/` directory at their tag, so the corpus has no test for them. Sixteen pass with 0 leaks, and `refs` matches Node apart from its 2-cell cycle.

## Supported

- **Program structure:** whole programs, including the real Prelude, `effect`, `console`, `lists`, `maybe` and `ordered-collections`.
- **Functions:** closures, partial application, and local recursive functions.
- **Type classes:** user and Prelude classes, derived `Eq`/`Ord`/`Functor`, superclasses and constrained instances.
- **Data:** `Int`, `Boolean`, records, ADTs, UTF-8 strings, Prelude-level arrays, and top-level constants.
- **Effects:** `Effect`, and `Aff` from the unmodified `aff` package (`pure`/`bind`, `delay`, `forkAff`/`joinFiber`, `killFiber`, `bracket`, `attempt`, `makeAff`) on one event loop per worker.
- **Files and sockets:** the whole of `Node.FS` — `Sync`, `Async`, `Aff`, `Stats` and the file streams — plus `Pursc.IO`, a small `Aff` surface of its own for files, directories, the three standard streams and TCP. `Node.FS.Async` runs each call on a file-system thread and calls back on the event loop.
- **HTTP:** `Pursc.HTTP.serve` answers synchronously, `serveAff` takes an `Aff` handler, and `fetchText` is an `Aff` GET of an `http://` URL over keep-alive connections pooled per worker. Each runs one worker process per core (`PURSC_WORKERS` sets the count).

Not yet:
- `Number` arithmetic and `Char`. Number literals and `delay` work.
- `parallel`/`sequential`, `supervise`, `throwException`.
- `Data.Array` functions.
- String functions that depend on UTF-16.
- Mutually recursive local functions.

Unsupported code fails at compile time with a message naming the construct.
