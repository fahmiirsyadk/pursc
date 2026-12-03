# Changelog

All work was done on fah-void (8 cores) on 2026-12-03, usually under load average 3–11, so times are approximate. Each entry is one commit. Every milestone was checked the same way: test output matches Node byte for byte, a `--checked` build leaks 0 cells, and Fib and RBTree don't slow down.

## Background

- **Research.** purust (PureScript to Rust source) proved the idea but needed a forked `purs` and minutes of cargo per build. It served 1,098 req/s because its Node-emulation layer sleeps 20 ms per poll.
- **Design v0.2:** compile straight to a binary with Rust as the compiler, not the target. That means Cranelift for codegen, a prebuilt Rust runtime, Perceus reference counting, and stock `purs` as the frontend.

## 3.2: decision-tree matching and reuse across calls (`9b1ee32`)

- **Decision trees** (`lower.rs`, `chain`) replace the clause-by-clause tests. A test on a path runs once, a constructor the path already excluded is not tested again, and the last constructor of a type is not tested at all, which needs the constructor count of each type. Field loads are shared along a path.
- **Clause bodies are join points, never duplicated.** Each body loads its own bindings from the scrutinees with `Cell` markers, so the shape is known to rc without a test and a dying matched cell is still reused in the body. A failing guard jumps to a tree over the remaining clauses. A join jumped to once is inlined at its jump. The tree is abandoned for the old scheme past 16 nodes per clause.
- **Reuse across calls** comes from inlining. Small functions may now have 120 nodes (`INLINE_NODES`, was 40), so `balance` inlines into `ins`, and the cell that `ins` consumes is reused for the cell `balance` builds. I did not add case-of-known-constructor: after inlining, `balance` matches a call result (`ins x a`), not a constructor, so there is nothing to fold.
- Callgrind instructions, base to final, same machine state: Fib 179.99M to 179.99M (0%), ListOps 1.043G to 1.016G (-2.6%), RBTree 4.255G to 3.365G (-20.9%), Records 5.843G to 5.363G (-8.2%), MapBench 7.413G to 7.283G (-1.7%). Steps: the decision tree took RBTree to 4.117G and ListOps to 1.013G; inlining took RBTree to 3.365G and Records to 5.363G. Inlining every single-use join made RBTree 3.978G, so only clause bodies are inlined at their jump.
- Wall medians of three, under load: Fib 57 to 58 ms, ListOps 493 to 357 ms, RBTree 1.36 to 1.05 s, MapBench 2.56 to 2.12 s, Records 1.34 to 0.92 s.
- Compile time, one run each under load, is within noise: Tests 1.37 s to 1.12 s, RBTree 0.31 s to 0.27 s. Binary size: Tests 533 KB to 578 KB (+8.6%, from the inlined `balance` and the new match cases), RBTree 435 KB to 439 KB (+0.9%), the other four within 1%.
- `Tests.purs` gained match-semantics cases: overlapping constructor clauses, guards that fall through to later clauses, nested constructor patterns with literals, named binders, record and array patterns mixed with constructors, string and Boolean literals, and multi-scrutinee `case`. They match Node.
- `test.sh`, `bench-suite.sh` and `server-test.sh` pass, with 0 live cells in `--checked` builds. `cargo build --release` has 0 warnings.
- Limits: the tree is built per `case`, so a match with many guards can fall back to the old scheme. Inlining covers only small functions that call no other top-level function, so `balance`-like code in recursive functions gains reuse but calls to other functions still do not. Field loads inside clause bodies are repeated for each clause that binds the same field.

## 3.1: typed values and cheaper RC (`8b74980`)

- **Representation analysis** (`repr.rs`) over the lowered IR finds the variables, parameters, returns and constructor fields that are always immediates (scalars), and the ones that are always Ints. Flow runs through calls, returns, constructor arguments and matched fields, with fields keyed by (tag, arity, index).
- **Scalars skip reference counting.** A scalar variable gets no `dup` or `drop`, and drop specialization skips scalar fields.
- **Borrowed parameters.** A parameter the body only reads is borrowed: callers don't dup it and the callee doesn't drop it. A fixpoint over the call graph decides; matched and tail-called parameters stay owned.
- **Untagged Ints.** An Int stays in a register untagged and is tagged only where it escapes into a constructor, closure, record or the runtime. Literal patterns and comparisons compare untagged operands directly.
- Callgrind instructions, base to final, same machine state for all rows: Fib 232.9M to 180.0M (-23%), RBTree 4.28G to 4.26G (-0.7%), ListOps 1.057G to 1.043G (-1.3%), MapBench 7.63G to 7.41G (-2.9%), Records 6.14G to 5.84G (-4.9%).
- Untagged Ints alone took Fib from 204.7M to 180.0M. Making fields tagged-only kept RBTree at 4.26G, against 4.19G for the scalar step alone.
- Wall medians of three, under load average 8: Fib 0.05 s both, RBTree 1.32 s to 1.30 s, Records 1.22 s to 1.28 s (noise), ListOps 0.52 s to 0.43 s, MapBench 2.88 s to 2.48 s.
- `test.sh`, `bench-suite.sh` and `server-test.sh` pass, with 0 live cells in `--checked` builds.

## 2.3: async handlers with Aff (`c319070`)

- `Effect.Aff` from the unmodified `aff` package runs on the program's event loop. `aff.rs` implements its foreign imports: Aff.js's fiber state machine ported over heap cells, with timers on tokio, `makeAff`, `bracket`, `forkAff`, `joinFiber` and `killFiber`. Not implemented: `parallel`/`sequential`, `supervise`, `throwException`, and Number arithmetic (literals and `delay` work).
- `Pursc.HTTP.serveAff` takes an `Aff` handler, and an uncaught error becomes a 500. `fetchText` is an `Aff` GET of an `http://` URL. `serve` stays synchronous.
- `AffTests.purs` matches Node byte for byte, and `--checked` reports 0 live cells. These checks found a leak in the delay cancel path (aborting the task left its guard unrun) and an interrupt cell that a closure ignored.
- `server-test.sh` hits `/`, `/work`, `/sleep`, `/proxy` and `/par` on both servers with 1 and 4 workers.
- `/` at 50 connections: the Aff server on one worker answers 10,943 req/s against Node's 6,228. The Aff path costs about 3 times the synchronous `/`.
- A same-session A/B against 2.2 under load shows the synchronous `/` and `/work` within noise (medians of three: `/` 15.6k vs 17.2k req/s at 1 worker, 21.8k vs 20.1k at 4; `/work` 1.22k vs 1.11k at 1, 3.13k vs 3.15k at 4).

## 2.2: multi-core serving (`4b60260`)

- `Pursc.HTTP.serve` runs one worker process per core (`PURSC_WORKERS`, default the core count, at most 64). The port is bound once per worker with SO_REUSEPORT before the first fork, so the kernel spreads connections over the workers with no dispatcher. Each worker is the 2.1 server on its own heap, so RC stays non-atomic and the generated fast paths are unchanged.
- Children die with the parent (`PR_SET_PDEATHSIG`). The parent forwards SIGINT and SIGTERM, reaps its children, and stops the server with status 1 when a worker crashes, logging which one. `PURSC_WORKERS=1` forks nothing.
- `PURSC_MAX_REQUESTS` counts per worker, and `--checked` prints one stats line per process, tagged with its pid. `server-test.sh` now runs 1 and 4 workers.
- `load-bench.sh` runs pursc with 1 and 4 workers, and the same program on Node with 1 and 4 `node:cluster` workers (`HTTP.js` reads `PURSC_WORKERS`). It reports CPU and RSS summed over each process tree, plus PSS.
- `/work` at 50 connections: 5,253 req/s with 4 workers, against 1,851 with one, 2.8 times. Node with 4 workers gets 2.3 times its single process.
- `/` is capped by wrk on two cores. With wrk on four cores, 4 workers reach 77,712 req/s against 50,159 for one.

## 2.1: HTTP server (`fc72dd4`)

- Added `Pursc.HTTP.serve`, served by hyper on a single-threaded tokio runtime inside `pursrt`.
- Added `examples/server` (`/` and `/work`), plus `scripts/server-test.sh` and `scripts/load-bench.sh`.
- `/` at 50 connections: 56,570 req/s at 2–3 MB. The same program on Node does 29,567 req/s at 69–101 MB, and purust 1,098 req/s.
- `/work`: 2,055 req/s against Node's 689. At 200 connections, p99 is 5.7 ms against Node's 463 ms.
- The hello binary didn't grow (0.37 MB) because `--gc-sections` drops hyper. The server binary is 0.78 MB.

## 1.5b: arrays and performance (`43a0955`)

- **Arrays:** literals, patterns, `show`, `==`, `compare`, `map`, `>>=`, `<>`.
- **Local functions** are lifted to top-level functions, so their self tail calls become loops. ListOps went from 2.21 s / 703 MB to 0.38 s / 63 MB.
- **Inline record access** with a per-label slot hint. Records went from 3.98 s to 1.02 s, on par with Node.
- **`<>`** appends in place to a unique left string, with doubling capacity.
- `scripts/bench-suite.sh` now runs all six programs against Node, median of 3, with outputs diffed and leaks checked.

## 1.5a: the benchmark programs compile (`fb8ed74`)

- The six original benchmark programs compile unmodified through `lists`, `maybe` and `ordered-collections`, and match Node.
- Added a unique record update in place. Records went from 6.3 s to 3.9 s.

## 1.4: the real Prelude (`a91ba23`)

- Whole-program loading, with only code reachable from `main` compiled.
- One foreign table for primops and runtime functions. The hand-written Prelude special cases are gone.
- Known dictionaries are specialized away, and small functions inlined. Fib's and RBTree's inner loops are still pure primops.
- `Effect` became real thunks, inlined when run directly.
- Tests were rewritten in idiomatic Prelude style across two modules: 116 lines matching Node.

## 1.3: strings and constants (`6d7cc7c`)

- UTF-8 strings: `<>`, comparisons, `show` matching JS byte for byte, and literal patterns.
- Constant data is emitted as static data, and other top-level constants run once before `main`. Both are immortal (rc 2^30).

## 1.2: records and type classes (`b9d36d7`)

- Records: literals, access, update, and patterns.
- User type classes with superclasses and constrained instances. A known instance's method is a direct call.

## 1.1: closures (`aeb8c53`)

- Lambdas, partial application and over-application, higher-order functions, and local recursive functions.

## 0: spike (`97255e7`)

- CoreFn to Native IR to Perceus RC to a Cranelift object, linked with `cc`, against the Rust runtime `pursrt`.
- Ints, Booleans, ADTs, `case`/guards/`let`, and `log`.
- RBTree went from 4.77 s to about 1.2 s once the reference-counting pass was rewritten for precise drops, borrowing and reuse.
- fib 35: 0.25 s / 2.4 MB, against Node's 0.45 s / 59 MB. A compile takes about 20 ms plus linking.
