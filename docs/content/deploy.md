# Deploy

## Release builds

`pursc build --release` writes optimized binaries to `bin/` with LLVM `-O3`. The HTTP server example is about 1.4 MB, with no runtime to install alongside it.

```bash
pursc build --release      # optimized binaries in bin/
```

## Cross-compiling

```bash
CC=aarch64-linux-gnu-gcc pursc build --release --target aarch64-unknown-linux-gnu
```

Linux `x86_64` and `aarch64` (glibc and static musl) and macOS `arm64` are supported. pursc downloads each target's runtime from GitHub Releases on demand and checks its SHA-256. A `-musl` target links statically.

## One file

```bash
pursc build --release --embed dist
```

`--embed dist` links `dist/` into the binary, and `Pursc.HTTP.Static` serves that copy. One file then deploys the API and the web app, and it runs from an empty directory.

## Benchmark

In the README benchmark (4 workers, `wrk -t2 -c50 -d10s`, Intel i3-1315U), `GET /` ran at 69,939 req/s with a 1.78 ms p99 and a 1.4 MB binary. Full results are in `docs/BENCHMARKS.md` in the repository.
