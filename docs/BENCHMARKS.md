# Benchmarks

Every number here was measured on x86_64 Linux (Intel Core i3-1315U, 6 cores / 8 threads, 37 GiB RAM; Node.js v24.22.0, Clang 22.1.8). Because the machine is shared and load varies, wall times are approximate. Performance work is judged by callgrind instruction counts, which are recorded per milestone in [CHANGELOG.md](../CHANGELOG.md). Node runs the `purs` JavaScript output of the same program.

## Cross-Language Comparison

Measured against **Rust 1.97.1** (`-C opt-level=3` / `hyper` + `tokio`), **Go 1.27.3**, **Haskell GHC 9.10.3** (`-O2`), and **Node.js v24.22.0**.

### Compute & CLI (`scripts/compare-bench.sh`)

Five workloads covering persistent functional data structures (`RBTree`, `RBTreeCk` with shared snapshots), symbolic AST rewriting (`Deriv`, `CFold`), and a real file-reading CLI (`LogStats` parsing 200,000 log lines via `Pursc.IO` + `Data.Map`). Each entry is the median wall time and peak RSS of 3 runs; all outputs match byte-for-byte (`ok`) and exit with `0` leaked cells under `--checked`.

| Program | pursc `--release` s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| `RBTree` | **0.62** (44) | 2.04 (47) | 2.68 (67) | 0.71 (56) | 4.76 (238) | 7.7x | ok | none |
| `RBTreeCk` | **0.29** (26) | 0.97 (26) | 1.29 (36) | 3.02 (705) | 2.43 (151) | 8.4x | ok | none |
| `Deriv` | **0.23** (47) | 0.38 (87) | 0.53 (113) | 0.35 (62) | 0.89 (241) | 3.9x | ok | none |
| `CFold` | 0.21 (46) | 0.31 (66) | 0.33 (98) | **0.15** (11) | 0.97 (268) | 4.6x | ok | none |
| `LogStats` | 0.18 (35) | **0.11** (9) | **0.11** (24) | 0.23 (35) | 0.78 (104) | 4.3x | ok | none |

### HTTP Server (`scripts/compare-http.sh`)

4 workers/threads pinned to cores `0–3`; `wrk -t2 -c50 -d10s --latency` on cores `6–7`. All four servers implement the exact same `/` (`Hello, World!`) and `/work` (persistent 2,000-node BST per request) routes. Binary sizes: `pursc` **1.4 MB**, Rust (`hyper`/`tokio`) **0.9 MB**, Go (`net/http`) **5.7 MB**.

| Variant | Route | Req/s | p50 | p99 | Peak PSS | Peak RSS | Errors |
|---|---|---:|---:|---:|---:|---:|---|
| `pursc` (4 workers) | `/` | **69,938.79** | 349.00us | **1.78ms** | 10 MB | 30 MB | none |
| Rust (`hyper`/`tokio`) | `/` | 61,426.27 | 437.00us | 4.47ms | 2 MB | 4 MB | none |
| Go (`net/http`) | `/` | 61,178.21 | 390.00us | 4.16ms | 13 MB | 14 MB | none |
| Node.js (4 workers) | `/` | 39,414.42 | 724.00us | 12.41ms | 219 MB | 422 MB | none |
| `pursc` (4 workers) | `/work` | **8,550.07** | 5.57ms | **11.77ms** | 10 MB | 30 MB | none |
| Rust (`hyper`/`tokio`) | `/work` | 1,964.22 | 25.24ms | 50.28ms | 2 MB | 5 MB | none |
| Node.js (4 workers) | `/work` | 1,276.88 | 34.91ms | 221.66ms | 448 MB | 650 MB | none |
| Go (`net/http`) | `/work` | 623.19 | 76.42ms | 347.72ms | 14 MB | 17 MB | none |

Reproduce both tables from the repo root:

```bash
bash scripts/compare-bench.sh
bash scripts/compare-http.sh
```

## Compute (Dev vs LLVM vs Node)

`scripts/bench-suite.sh` (pass `--llvm` for the LLVM backend) builds the eight programs in `examples/bench`, runs each 3 times on `pursc` and on Node, reports the median wall time and peak RSS, diffs the outputs and checks that a `--checked` build leaks no cells.

### Current Compute Snapshot (Milestone 4.33, median of 3 runs)

Measured with `--llvm` (`clang -O3`), Cranelift default, `mimalloc`, and `trim_heaps`: all 8 programs match Node output and exit with `0` live cells under `--checked`.

| program | Cranelift s | Cranelift MB | LLVM s | LLVM MB | Node s | Node MB | output | leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| Hello | 0.01 | 6 | 0.01 | 7 | 0.09 | 47 | ok | none |
| Fib | 0.04 | 6 | 0.04 | 6 | 0.16 | 52 | ok | none |
| ListOps | 0.15 | 52 | 0.15 | 52 | 1.88 | 444 | ok | none |
| MapBench | 0.34 | 22 | 0.35 | 22 | 2.08 | 227 | ok | none |
| RBTree | 0.67 | 44 | 0.62 | 44 | 4.57 | 239 | ok | none |
| Records | 0.05 | 7 | 0.05 | 7 | 1.06 | 55 | ok | none |
| NumBench | 0.11 | 7 | 0.05 | 6 | 0.26 | 56 | ok | none |
| EffBench | 0.02 | 7 | 0.01 | 7 | 1.36 | 60 | ok | none |

## HTTP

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

### Keep-Alive HTTP Snapshot (Milestone 4.30, `--llvm`, `mimalloc`, 50 conns, 5 s)

| Route | 1 worker | 4 workers | errors |
|---|---|---|---|
| `Server` `/` | `55,720 req/s`, p50 `823 us`, p99 `2.09 ms` | `116,132 req/s`, p50 `339 us`, p99 `2.34 ms` | 0 |
| `Server` `/work` | — | `14,370 req/s`, p50 `2.89 ms`, p99 `6.07 ms` | 0 |
| `AsyncServer` `/` | — | `113,823 req/s`, p50 `318 us`, p99 `2.37 ms` | 0 |
| `AsyncServer` `/sleep` (10 ms) | — | `4,264 req/s`, p50 `11.79 ms`, p99 `12.67 ms` | 0 |

## Reproducing

```bash
scripts/bench-suite.sh [--llvm]  # compute programs
scripts/server-test.sh           # correctness of the sync and async servers at 1 and 4 workers
scripts/load-bench.sh            # the wrk tables above; set NODE_ES for the node-es column
```
