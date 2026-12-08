# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.1 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.62 (44) | 2.04 (47) | 2.68 (67) | 0.71 (56) | 4.76 (238) | 7.7x | ok | none |
| RBTreeCk | 0.29 (26) | 0.97 (26) | 1.29 (36) | 3.02 (705) | 2.43 (151) | 8.4x | ok | none |
| Deriv | 0.23 (47) | 0.38 (87) | 0.53 (113) | 0.35 (62) | 0.89 (241) | 3.9x | ok | none |
| CFold | 0.21 (46) | 0.31 (66) | 0.33 (98) | 0.15 (11) | 0.97 (268) | 4.6x | ok | none |
| LogStats | 0.18 (35) | 0.11 (9) | 0.11 (24) | 0.23 (35) | 0.78 (104) | 4.3x | ok | none |
