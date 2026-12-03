# pursc

`pursc` compiles PureScript to a small native executable. It is a Rust program that reads the CoreFn produced by `purs`, emits machine code with Cranelift, and links it against a prebuilt Rust runtime. No Rust source is generated and no cargo build runs for user programs, so a compile takes milliseconds plus about 0.2 s of linking.

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how it works: the pipeline, the value representation, reference counting, and the HTTP server.
- [CHANGELOG.md](CHANGELOG.md) lists each milestone with what changed and what it measured.
- The design doc that set the direction is `purs-native/DESIGN.md` in Capy Drive.

## Results (fah-void, 8 cores)

These are compute benchmarks, median of 3. Node runs the `purs` JS output. purust is the earlier route that generates Rust source.

| Program | pursc | Node | purust |
|---|---|---|---|
| Fib 32 | 0.06 s, 3 MB | 0.18 s, 57 MB | 0.02 s, 7 MB |
| ListOps (2M) | **0.35 s, 63 MB** | 1.87 s, 455 MB | 0.71 s, 448 MB |
| MapBench (300k) | 2.28 s, **20 MB** | 2.02 s, 231 MB | 3.03 s, 39 MB |
| RBTree (1M) | 1.17 s, **47 MB** | 4.73 s, 244 MB | **0.70 s**, 67 MB |
| Records (20M updates) | **1.08 s, 3 MB** | 1.10 s, 60 MB | 3.67 s, 7 MB |

The HTTP server is one `Server.purs` program. wrk runs with 2 threads against the server, which is pinned to 4 cores:

| Route, connections | pursc | Same program on Node | purust |
|---|---|---|---|
| `/`, 50 | **56,570 req/s**, 2–3 MB | 29,567 req/s, 69–101 MB | 1,098 req/s |
| `/work`, 50 | **2,055 req/s**, p99 35 ms | 689 req/s, p99 977 ms | 411 req/s |
| `/`, 200 | **58,584 req/s**, p99 5.7 ms | 25,984 req/s, p99 463 ms | 3,115 req/s |

Binary sizes: the hello program is 0.37 MB and the server is 0.78 MB, both stripped.

## Quick start

You need `cargo` and `cc`. The examples also need `purs` 0.15 and `spago`, plus `node` for the reference runs and `wrk` for the load test.

```bash
cargo build --release
cd examples && spago build && cd ..
target/release/pursc examples/output/Tests/corefn.json -o tests --time && ./tests
scripts/test.sh          # Tests.purs output must match Node byte for byte, and a --checked build must leak 0 cells
scripts/bench-suite.sh   # the six benchmark programs: pursc vs Node, median of 3, outputs diffed, leaks checked
scripts/server-test.sh   # the HTTP server: both routes, stops after 4 requests, leaks 0 cells
scripts/load-bench.sh    # the wrk load test against pursc, the same program on Node, and node-es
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
- **Effects:** `Effect`, and an HTTP server through `Pursc.HTTP.serve`.

Not yet:
- `Number` and `Char`.
- `Aff` and async handlers.
- Multi-core serving.
- `Data.Array` functions.
- String functions that depend on UTF-16.
- Mutually recursive local functions.

Unsupported code fails at compile time with a message naming the construct.
