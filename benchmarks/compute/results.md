# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.0 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.62 (44) | 2.04 (47) | 2.71 (70) | 0.71 (56) | 4.56 (239) | 7.4x | ok | none |
| RBTreeCk | 0.28 (26) | 1.01 (26) | 1.33 (36) | 2.89 (705) | 2.42 (151) | 8.6x | ok | none |
| Deriv | 0.25 (47) | 0.36 (87) | 0.54 (115) | 0.34 (62) | 0.88 (240) | 3.5x | ok | none |
| CFold | 0.21 (46) | 0.32 (66) | 0.33 (96) | 0.14 (12) | 0.97 (268) | 4.6x | ok | none |
| LogStats | 0.26 (43) | 0.11 (9) | 0.11 (21) | 0.24 (35) | 0.84 (120) | 3.2x | ok | none |
