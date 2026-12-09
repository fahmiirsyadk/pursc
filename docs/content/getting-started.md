pursc fetches the compiler and your packages, builds a project, and runs it. A project is a manifest, a `src/` and a `test/`; nothing else is needed to start.

## Install

It needs `cc`, and Clang 15 or newer for a `--release` build. The script installs the binary; the Releases page has archives if you would rather place it yourself.

```bash
curl -fsSL https://github.com/fahmiirsyadk/pursc/releases/latest/download/install.sh | sh
```

## Create a project

```bash
pursc init my-app && cd my-app
pursc add pursc-http
pursc run                  # dev build + run src/Main.purs
pursc test                 # build + run test/Main.purs
pursc build --release      # optimized binaries in bin/
```

- **`pursc init`** writes a `spago.yaml`, a `src/Main.purs` with a `main`, and a `test/Main.purs`.
- **`pursc add`** takes packages from the project's package set and records them in `pursc.lock`, so a build reproduces offline.
- **`pursc run`** builds and runs `src/Main.purs`. `pursc test` does the same for `test/Main.purs`.
- **`pursc build --release`** writes optimized binaries to `bin/`, one per module with a `main`.

## Where things live

All state is in the project, meaning the manifest, the lock and `bin/`, and in the global package cache. Nothing goes in `node_modules` or `.spago`, so the tree stays small enough to read.
