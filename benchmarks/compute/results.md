# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.0 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.61 (44) | 2.01 (47) | 2.84 (68) | 0.79 (56) | 4.90 (238) | 8.0x | ok | none |
| RBTreeCk | 0.31 (26) | 1.06 (26) | 1.43 (36) | 3.22 (705) | 2.71 (150) | 8.7x | ok | none |
| Deriv | 0.24 (47) | 0.42 (87) | 0.57 (111) | 0.38 (62) | 0.94 (240) | 3.9x | ok | none |
| CFold | 0.21 (46) | 0.32 (66) | 0.31 (93) | 0.16 (11) | 0.89 (267) | 4.2x | ok | none |
| LogStats | 0.59 (73) | 0.12 (9) | 0.11 (24) | 0.26 (35) | 0.91 (120) | 1.5x | ok | none |
