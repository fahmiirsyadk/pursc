# Cross-Language Compute & CLI Benchmarks

- pursc: `pursc 0.1.2 (x86_64-unknown-linux-gnu)` (`--release` / LLVM `clang -O3`)
- Haskell: `The Glorious Glasgow Haskell Compilation System, version 9.10.3` (`-O2`)
- Go: `go version go1.27.3 linux/amd64`
- Rust: `rustc 1.97.1 (8bab26f4f 2026-07-14) (built from a source tarball)` (`-C opt-level=3`)
- Node.js: `v24.22.0`

| Program | pursc s (MB) | Rust s (MB) | Go s (MB) | Haskell s (MB) | Node.js s (MB) | vs Node | Output | Leaks |
|---|---:|---:|---:|---:|---:|---:|:---:|:---:|
| RBTree | 0.63 (44) | 2.03 (47) | 2.96 (65) | 0.73 (56) | 4.54 (239) | 7.2x | ok | none |
| RBTreeCk | 0.30 (26) | 1.26 (26) | 1.36 (37) | 2.84 (705) | 2.42 (152) | 8.1x | ok | none |
| Deriv | 0.22 (47) | 0.39 (87) | 0.55 (113) | 0.35 (62) | 0.90 (241) | 4.1x | ok | none |
| CFold | 0.24 (46) | 0.33 (66) | 0.35 (97) | 0.15 (11) | 0.88 (268) | 3.7x | ok | none |
| LogStats | 0.16 (35) | 0.10 (9) | 0.12 (24) | 0.25 (35) | 0.88 (120) | 5.5x | ok | none |
