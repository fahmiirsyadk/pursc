# Cross-Language HTTP Benchmarks

4 workers/threads pinned to cores 0-3; `wrk -t2 -c50 -d10s --latency` on cores 6-7.

- pursc: `pursc 0.1.0 (x86_64-unknown-linux-gnu)` (`--release`, `PURSC_WORKERS=4`, binary 1.4 MB)
- Go: `go version go1.27.3 linux/amd64` (`GOMAXPROCS=4`, binary 5.7 MB)
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`hyper` + `tokio`, 4 threads, binary 0.9 MB)
- Node.js: `v24.22.0` (`node:cluster`, `PURSC_WORKERS=4`)

| Variant | Route | Req/s | p50 | p99 | Peak PSS | Peak RSS | Errors |
|---|---|---:|---:|---:|---:|---:|---|
| pursc (4 workers) | `/` | 69938.79 | 349.00us | 1.78ms | 10 MB | 30 MB | none |
| Go (net/http) | `/` | 61178.21 | 390.00us | 4.16ms | 13 MB | 14 MB | none |
| Rust (hyper/tokio) | `/` | 61426.27 | 437.00us | 4.47ms | 2 MB | 4 MB | none |
| Node.js (4 workers) | `/` | 39414.42 | 724.00us | 12.41ms | 219 MB | 422 MB | none |
| pursc (4 workers) | `/work` | 8550.07 | 5.57ms | 11.77ms | 10 MB | 30 MB | none |
| Go (net/http) | `/work` | 623.19 | 76.42ms | 347.72ms | 14 MB | 17 MB | none |
| Rust (hyper/tokio) | `/work` | 1964.22 | 25.24ms | 50.28ms | 2 MB | 5 MB | none |
| Node.js (4 workers) | `/work` | 1276.88 | 34.91ms | 221.66ms | 448 MB | 650 MB | none |
