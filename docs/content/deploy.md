A release build is one file. There is no runtime to install beside it, no bundler step to forget, and nothing to write into a container beyond the binary itself.

## Release builds

`pursc build --release` runs LLVM at `-O3` and writes optimized binaries to `bin/`. The HTTP server example comes out at about 1.4 MB.

```bash
pursc build --release      # optimized binaries in bin/
```

## Cross-compiling

```bash
CC=aarch64-linux-gnu-gcc pursc build --release --target aarch64-unknown-linux-gnu
```

- **Targets.** Linux `x86_64` and `aarch64`, glibc and static musl, and macOS `arm64`.
- **Runtimes.** pursc downloads each target's runtime from GitHub Releases on demand and checks its SHA-256 before linking.
- **Static.** A `-musl` target links statically, so the binary runs on any distribution of that architecture.

## One file

```bash
pursc build --release --embed dist
```

`--embed dist` links `dist/` into the binary, and `Pursc.HTTP.Static` serves that copy instead of reading the disk. The API and the web app then ship as one file, and it runs from an empty directory.

## Benchmark

In the README benchmark (4 workers, `wrk -t2 -c50 -d10s`, Intel i3-1315U), `GET /` ran at 69,939 req/s with a 1.78 ms p99 and a 1.4 MB binary. Full results are in `docs/BENCHMARKS.md` in the repository.
