# Test-local foreigns for the corpus

Some corpus packages import JavaScript from their own test code (`test/**/*.js`), which pursc cannot load. Each directory here holds a C source and an `ffi.yaml` manifest for those foreigns, passed to pursc as `--ffi corpus/ffi/<package>/ffi.yaml` by `scripts/corpus.sh`. The C side uses only `include/pursc.h`, and each function matches its `.js` file's behaviour.

| package | foreigns | manifest |
|---|---|---|
| arrays | `Test.Data.UndefinedOr.{undefined, defined, eqUndefinedOrImpl, compareUndefinedOrImpl}` | `arrays/ffi.yaml` |
| foldable-traversable | `Test.Main.{arrayFrom1UpTo, arrayReplicate, mkNEArray, foldMap1NEArray}` | `foldable-traversable/ffi.yaml` |
| transformers | `Example.RWS.t` (`Date.valueOf`, Effect Number) | `transformers/ffi.yaml` |

Not implemented: **parallel** (`Test.Main.getImpl`). Its test JS calls Node's `http.request` against `www.purescript.org` and other live hosts. Reproducing that means writing an HTTP client in C that stands in for Node's `http` module, which would not be the test's behaviour, so the package stays unmanaged and its corpus row reports the missing foreign.
