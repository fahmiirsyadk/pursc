# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.2 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.62 (44) | 1.98 (47) | 2.67 (67) | 0.70 (56) | 4.56 (239) | 7.4x | ok | none |
| RBTreeCk | 0.28 (26) | 1.01 (26) | 1.29 (36) | 3.57 (705) | 2.83 (151) | 10.1x | ok | none |
| Deriv | 0.25 (47) | 0.38 (87) | 0.56 (114) | 0.51 (62) | 1.01 (241) | 4.0x | ok | none |
| CFold | 0.21 (46) | 0.36 (66) | 0.35 (97) | 0.15 (11) | 0.99 (268) | 4.7x | ok | none |
| LogStats | 0.16 (35) | 0.11 (9) | 0.12 (25) | 0.25 (35) | 0.82 (121) | 5.1x | ok | none |
