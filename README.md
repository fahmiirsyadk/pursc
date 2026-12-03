# pursc

`pursc` compiles PureScript to a small native executable. It is a Rust program that reads the CoreFn produced by `purs`, emits machine code with Cranelift, and links it against a prebuilt Rust runtime. No Rust source is generated and no cargo build runs for user programs, so a compile takes milliseconds plus about 0.2 s of linking.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how it works: the pipeline, the value representation, reference counting, and the HTTP server.
- [CHANGELOG.md](CHANGELOG.md) lists each milestone with what changed and what it measured.

## Results (fah-void, 8 cores)

These are compute benchmarks, median of 3. Node runs the `purs` JS output. purust is the earlier route that generates Rust source. The 3.1 changes (typed scalars, untagged Ints, borrowed parameters) cut Fib's instructions by 23%, and the rows below are from before them; see [CHANGELOG.md](CHANGELOG.md) for the instruction counts. The 3.2 changes (decision-tree matching, inlining of `balance`-sized functions) cut RBTree's instructions by 21% and Records' by 8%. In the 3.2 session under load, RBTree's wall median went from 1.36 s to 1.05 s and Records' from 1.34 s to 0.92 s; the table below predates 3.2.

| Program | pursc | Node | purust |
|---|---|---|---|
| Fib 32 | 0.06 s, 3 MB | 0.18 s, 57 MB | 0.02 s, 7 MB |
| ListOps (2M) | **0.35 s, 63 MB** | 1.87 s, 455 MB | 0.71 s, 448 MB |
| MapBench (300k) | 2.28 s, **20 MB** | 2.02 s, 231 MB | 3.03 s, 39 MB |
| RBTree (1M) | 1.17 s, **47 MB** | 4.73 s, 244 MB | **0.70 s**, 67 MB |
| Records (20M updates) | **1.08 s, 3 MB** | 1.10 s, 60 MB | 3.67 s, 7 MB |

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

Async handlers, `AsyncServer.purs` with `serveAff`. `/sleep` holds each request for 10 ms, and `/proxy` fetches the server's own `/`. These ran in the same session as the rows above, under the same load, so compare within this table only.

| Route | pursc, 1 worker | pursc, 4 workers | Node, 1 process | Node, 4 workers |
|---|---|---|---|---|
| `/`, 50 | 10,943 req/s, p99 21 ms | 13,555 req/s, p99 25 ms | 6,228 req/s, p99 549 ms | 8,706 req/s, p99 43 ms |
| `/sleep`, 200 | 7,235 req/s, p99 73 ms | 9,380 req/s, p99 47 ms | 7,364 req/s, p99 353 ms | 12,646 req/s, p99 279 ms |
| `/proxy`, 50 | 4,138 req/s, p99 30 ms | 3,985 req/s, p99 44 ms | 697 req/s, p99 890 ms | 1,099 req/s, p99 515 ms |

The Aff handler costs about three times the synchronous `/` (33,461 req/s with one worker in this session). `/proxy` is latency-bound: four workers each run at about a quarter of their CPU and do no better than one.

Binary sizes: the hello program is 0.37 MB and the server is 0.78 MB, both stripped.

## Quick start

You need `cargo` and `cc`. The examples also need `purs` 0.15 and `spago`, plus `node` for the reference runs and `wrk` for the load test.

```bash
cargo build --release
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

## Supported

- **Program structure:** whole programs, including the real Prelude, `effect`, `console`, `lists`, `maybe` and `ordered-collections`.
- **Functions:** closures, partial application, and local recursive functions.
- **Type classes:** user and Prelude classes, derived `Eq`/`Ord`/`Functor`, superclasses and constrained instances.
- **Data:** `Int`, `Boolean`, records, ADTs, UTF-8 strings, Prelude-level arrays, and top-level constants.
- **Effects:** `Effect`, and `Aff` from the unmodified `aff` package (`pure`/`bind`, `delay`, `forkAff`/`joinFiber`, `killFiber`, `bracket`, `attempt`, `makeAff`) on one event loop per worker.
- **HTTP:** `Pursc.HTTP.serve` answers synchronously, `serveAff` takes an `Aff` handler, and `fetchText` is an `Aff` GET of an `http://` URL. Each runs one worker process per core (`PURSC_WORKERS` sets the count).

Not yet:
- `Number` arithmetic and `Char`. Number literals and `delay` work.
- `parallel`/`sequential`, `supervise`, `throwException`.
- `Data.Array` functions.
- String functions that depend on UTF-16.
- Mutually recursive local functions.

Unsupported code fails at compile time with a message naming the construct.
