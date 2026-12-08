# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.1 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.65 (44) | 2.12 (47) | 2.72 (69) | 0.71 (56) | 4.79 (239) | 7.4x | ok | none |
| RBTreeCk | 0.28 (26) | 0.97 (26) | 1.27 (36) | 2.90 (705) | 2.60 (150) | 9.3x | ok | none |
| Deriv | 0.23 (47) | 0.36 (87) | 0.51 (116) | 0.35 (62) | 0.88 (241) | 3.8x | ok | none |
| CFold | 0.21 (46) | 0.32 (66) | 0.32 (96) | 0.15 (11) | 0.95 (268) | 4.5x | ok | none |
| LogStats | 0.16 (35) | 0.11 (9) | 0.10 (22) | 0.24 (35) | 0.84 (121) | 5.2x | ok | none |
