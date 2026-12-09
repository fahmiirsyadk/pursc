# Command line

## Commands

```bash
pursc init [--example <name|dir|url>] [dir]
pursc add [--test] <pkg>...
pursc install
pursc check
pursc build [--web] [--release] [-o dir]
pursc run [-- args]
pursc test
pursc watch [run|test|build|check]
pursc serve [--port n]
pursc --version
pursc --help
```

## Flags

- `--release`: LLVM `-O3` build, the optimized binaries in `bin/`.
- `--web`: compile `web/` to `output/pursc-web.js` and run the project's `web.build` commands.
- `--embed <dir>`: link `<dir>` (such as `dist`) into the binaries, where `Pursc.HTTP.Static` serves it.
- `--target <triple>`: cross-compile for that triple. A `-musl` triple links statically.
- `--llvm` and `--debug`: choose the LLVM backend and a debug build.

## Examples

`pursc init --example <e>` copies a template. The name is one of the examples in the pursc repository, a GitHub tree URL, or a local directory.
