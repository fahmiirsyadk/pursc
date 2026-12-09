# Getting started

## Install

pursc needs `cc`, and Clang 15 or newer for `--release`. Install it with the script, or take a manual archive from the Releases page.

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

A project is a `spago.yaml`, `src/` and `test/`. `pursc add` takes packages from the project's package set and records them in `pursc.lock`, so builds reproduce offline.

All state lives in the project (manifest, lock, `bin/`) and the global cache. Nothing goes in `node_modules` or `.spago`.
