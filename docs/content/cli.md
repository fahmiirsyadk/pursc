Every command works on the project in the current directory, and prints what it did. There is no daemon and no state outside the project and the package cache.

## Commands

```bash
pursc init [--example <name|dir|url>] [dir]
pursc add [--test] <pkg>...
pursc install
pursc check
pursc build [--web] [--release] [-o dir]
pursc run [-- args]
pursc test [--filter <text>]
pursc watch [run|test|build|check]
pursc serve [--port n]
pursc sources
pursc --version
pursc --help
```

- **`init`** writes a new project. With `--example`, it copies a template instead: the name of one of the examples in the repository, a GitHub tree URL, or a directory on disk.
- **`add`** writes a dependency into the manifest and resolves it into `pursc.lock`. `--test` adds it to the test dependencies.
- **`install`** downloads the packages the lock names. Builds run it for you, so it is mostly for warming a cache.
- **`build`** writes a binary per module with a `main`. `-o` moves the output directory; `run` and `test` build and then execute.
- **`test`** with `--filter <text>` builds and runs only the programs under `test/` whose module name contains `<text>` (case-sensitive), printing each name before it runs. It runs them all, then exits 1 if any of them fails.
- **`watch`** rebuilds on save. `watch run` restarts the program each time. A program that serves HTTP is replaced without closing its port: the new build takes the listening socket over and the old one finishes its open requests, so no request is refused during a restart, and a build that fails to compile leaves the old one serving. When one module changed and its interface didn't, `purs ide` recompiles it alone, and on Linux the build links against the runtime as a shared library, so a save shows in the next response in about a quarter of a second.
- **`serve`** is the web loop: incremental browser builds, live reload, and the API restarted beside them.
- **`sources`** prints the globs a compiler or an editor needs: `src/`, `test/` and `web/` where they exist, then every locked package.

## Editors

`purescript-language-server` shells out to `purs`, so point it at pursc and let pursc name the files:

```json
{ "purescript.buildCommand": "pursc check" }
```

`pursc sources` prints the same globs it compiles, one per line, for an editor that wants the list itself. Both need the project's packages installed once, which `pursc install` does.

## Flags

- **`--release`.** An LLVM `-O3` build, and the optimized binaries in `bin/`.
- **`--web`.** Compiles `web/` to `output/pursc-web.js`, then runs the project's `web.build` commands.
- **`--embed <dir>`.** Links `<dir>`, such as `dist`, into the binary, where `Pursc.HTTP.Static` serves it.
- **`--target <triple>`.** Cross-compiles for that triple. A `-musl` triple links statically.
- **`--llvm` and `--debug`.** Choose the LLVM backend, or a debug build with checks left in.
- **`--reuse-report`.** Writes `bin/<Module>.reuse.txt` beside each binary: what happens to memory in each of your declarations. See below.

## The reuse report

pursc has no garbage collector. When a pattern match takes apart a cell that nothing else refers to, and the clause builds a cell of the same size, the new cell is written into the old one's memory. That is what makes code like `insert` on a tree or `map` on a list update in place. The report shows where this happens, so you can see why a function allocates:

```
RBTree.ins  src/RBTree.purs:17:1
  reuses  T as T ×19 (10 write all 4 fields, 9 write fewer)
  fresh   T

ProdApi.decodeItem  src/ProdApi.purs:50:1
  reuses  IntVal as Just ×2 (each writes its field)
  reuses  Just as Just ×4 (each writes its field)
  reuses  TextVal as Just ×2 (each writes its field)
  frees   Just ×6: no 1-field cell is built after it
  frees   TextVal ×2: no 1-field cell is built after it
  fresh   record
```

(From `examples/src/RBTree.purs` and `examples/server/src/ProdApi.purs`.)

- **`reuses A as B`.** A matched `A` dies and its memory becomes a `B`. Fields that keep their value are not written again.
- **`frees A`.** A matched `A` dies, and the clause builds nothing of its size, so its memory goes back to the allocator. Building a cell of the same size later in that clause would turn this into a reuse.
- **`fresh`.** Cells built in new memory: nothing of their size died before them.

The report lists the declarations in your `src/` and `test/`, in source order, and counts the packages' declarations in one line. A cell with a field count that several of your constructors share shows as `A or B`, or as `2-field cell` when more do.

A reuse happens only when the matched cell is not shared at run time. To count the ones that do happen, build with `--checked` and run with `PURSC_STATS=1`: the line it prints at exit has `reused=` beside `allocated=` and `freed=`. The red-black tree in `examples/src/RBTree.purs` reuses 29.8 million cells and allocates 1 million.
