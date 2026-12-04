# Changelog

All work was done on fah-void (8 cores) on 2026-12-03/04, usually under load average 3–11, so times are approximate. Each entry is one commit. Every milestone was checked the same way: test output matches Node byte for byte, a `--checked` build leaks 0 cells, and Fib and RBTree don't slow down.

## Background

- **Research.** purust (PureScript to Rust source) proved the idea but needed a forked `purs` and minutes of cargo per build. It served 1,098 req/s because its Node-emulation layer sleeps 20 ms per poll.
- **Design v0.2:** compile straight to a binary with Rust as the compiler, not the target. That means Cranelift for codegen, a prebuilt Rust runtime, Perceus reference counting, and stock `purs` as the frontend.

## 4.7: User/Project FFI (`package.ffi` / `--ffi` / `include/pursc.h`), `Pursc.HTTP.Request` headers & query, README cleanup

- **User/Project FFI.** Added `include/pursc.h`, `package.ffi` schema in `manifest.rs` (plus standalone `--ffi <manifest>` loading for `.c`, `.o`, and `.a` libraries with `linkFlags`), `Op::UserExt` lowering & selective library linking in `lower.rs`/`codegen.rs`/`main.rs`, and automatic forwarding in `pursc build`/`run`/`test`.
- **`Pursc.HTTP.Request` headers and query.** Expanded `SERVE_LABELS` to 8 fields (`method`, `path`, `query`, `body`, `status`, `headers`, `name`, `value`) across compiler, `pursrt-ext`, `Pursc.HTTP.purs`, and `Pursc.HTTP.js` so handlers receive `req.query` and `req.headers`.
- **README cleanup.** Rewrote `README.md` into a concise, scannable guide covering quick start, CLI commands, benchmarks, built-in libraries, custom native FFI, and limitations.
- **Measured.** `RUSTFLAGS="-D warnings" cargo build --release` and `cargo test --workspace` pass (10/10 unit tests). All 428 `EXT` foreigns match compiled archives (`core=286`, `ext=176`, `0` overlap, `0` arity mismatches). `Tests`, `AffTests`, `ParTests`, `StringTests`, `IoTests`, `Server`/`AsyncServer` (1 & 4 workers), a User FFI smoke test (`.c` + `.a` staticlib via `pursc run`/`test`/`--checked`), and an HTTP `Request` headers/query probe all pass with `live at exit=0`.

## 4.6: native JSON (`argonaut-core`), `Pursc.HTTP.fetch`, GitHub Actions CI (`a560e31`)

- **Native JSON (`argonaut-core`).** Implemented `Data.Argonaut.Core` (`jsonNull`, `fromBoolean`, `fromNumber`, `fromString`, `fromArray`, `fromObject`, `_caseJson`, `_compare`, `stringify`, `stringifyWithIndent`) and `Data.Argonaut.Parser` (`_jsonParser`) natively in `crates/pursrt/src/json.rs` using `nullable::NULLISH`, booleans, boxed numbers, UTF-16 strings, `ARR`, and `Foreign.Object` (`OBJ`), matching Node's `JSON.parse`/`JSON.stringify` semantics (RFC 8259 parser with 512-depth cap, lone/pair surrogates, indented formatting capped at 10, duplicate-key cleanup on error) with zero new dependencies in `pursrt`.
- **Full HTTP/HTTPS client (`Pursc.HTTP.fetch`).** Added `Pursc.HTTP.fetch` (`{ method, url, headers, body } -> Aff Response`) with request/response headers, non-2xx status passthrough (4xx/5xx returned as `Response` rather than thrown), `PURSC_FETCH_TIMEOUT_MS` timeouts, and `Aff` fiber cancellation via `effectCanceler` over both `http://` and `https://`.
- **CI.** Added `.github/workflows/ci.yml` running release builds, workspace unit tests, `pursc init`/`install`/`build`/`test`/`run`, the 5 example suites vs Node, the 1/4-worker server tests on Linux, and macOS release/test builds with `-D warnings`.
- **Measured.** `cargo build --release` and `cargo test --workspace` pass with 0 warnings (9/9 unit tests passing). All 428 `EXT` foreigns match compiled archives (`286` in `pursrt`, `176` in `pursrt-ext`, `0` shared symbols, `0` arity mismatches). `Tests`, `AffTests`, `ParTests`, `StringTests`, `IoTests`, `Server`/`AsyncServer` (1 & 4 workers), and an end-to-end `argonaut-core` + `Pursc.HTTP.fetch` smoke test match Node byte for byte with `live at exit=0`.

## 4.5: `Foreign.Object`, catchable `crashWith`/`assert`, `runSTFn5..10`, `Node.Process` env, `Pursc.IO` cancellation, `Pursc.HTTP` hardening & HTTPS (`2c96d6a`)

- **`Foreign.Object` and C ABI.** Added native `OBJ`/`STO` cells in `crates/pursrt/src/object.rs` covering `Foreign.Object`, `Foreign.Object.ST`, `Foreign.Object.ST.Unsafe`, and `Foreign.Object.Unsafe`, plus `rt_obj_new` and `rt_try_apply` on the C ABI (`abi.rs` / `sys.rs`).
- **Language core completion.** `Partial.crashWith` (`rt_crash_with`) and `rt_assert` now throw catchable `Error` cells instead of aborting; generalized `runSTFn1..10`; initialized CAF static slots to `UNIT`; guarded `G::Alias` against cyclic top-level aliases via `mentions_busy`.
- **`Node.Process` & macOS linking.** Added `getEnv`, `unsafeGetEnv`, `setEnvImpl`, `unsetEnvImpl`, `execPath`, `argv0`, `ppid`, and target-aware `platformStr`, plus macOS linker flags (`-Wl,-dead_strip`).
- **`Pursc.IO` cancellation & `Pursc.HTTP` hardening.** Wired real `tokio::select!` cancellation into `Pursc.IO` (`effectCanceler`, verified with `killFiber` on `accept`); added `PURSC_HOST`, `PURSC_MAX_BODY` (413), caught exceptions in sync `serve`, `PURSC_FETCH_TIMEOUT_MS`, and `https://` support via `ureq` (`rustls`).
- **Measured.** `cargo build --release` and `cargo test --workspace` (8/8 unit tests) passed with 0 warnings; all 5 example suites, sync/async HTTP servers (1 & 4 workers), and `Foreign.Object`/`Node.Process`/catchable `crashWith` parity tests matched Node with `live at exit=0`.

## 4.4a: recursive values, pattern-match failures, and two Aff crashes (`b5c9550`)

- **Recursive values.** A `let` or `where` value that refers to itself, such as `go = pure unit >>= \_ -> f go`, is bound to a one-field record cell before its right side is lowered, and the right side fills the cell. A read loads the cell, so a closure that captures the value sees what the binding wrote. This is what `Control.Lazy.fix` needs, and aff's `Lazy Aff` test matches Node with 0 leaks.
- **A failed pattern match throws.** A `Partial` function that no clause accepts, such as `head Nil`, calls `rt_pattern_fail`, which throws Node's `Error`. Before, the match ended in a trap, so `assertThrows` in the lists corpus killed the process. Now `try` and `catchException` catch it, and with neither open the program ends with status 1.
- **The kill walk ran each canceler twice.** `kill_walk` ran every killed fiber's canceler when it was returned, then ran the result again, so the table held `UNIT`, and `cancel` called that: a segfault in `kill/parallel/alt/finalizer`. It now counts the fibers first, then kills each one and keeps its canceler, as Aff.js does.
- **The fiber table was quadratic.** `parallel/stack` (100,000 branches) never finished, because the table of forked fibers was an association list with an O(n) insert. A `FORKED` node now holds its fiber, and the table is gone, so forking is O(1).
- **Measured.** `cargo build --release` has 0 warnings. `scripts/test.sh` prints "ok: output matches Node, no leaked cells". `scripts/bench-suite.sh` matches Node on all six with no leaks: Hello 0.01 s, Fib 0.06 s, ListOps 0.21 s, MapBench 1.08 s, RBTree 1.04 s, Records 0.84 s, against Node's 0.19, 0.20, 3.01, 2.51, 6.06 and 1.21 s. `scripts/server-test.sh` passes sync and async at 1 and 4 workers. The corpus has 19 packages matching Node's output and exit code, up from 17: `lists` (1.67 s against Node's 5.99 s) and `aff` (1.97 s against 3.22 s) are new. 16 of them leak no cells, as before. `lists` leaves 4168 cells live after 4 caught throws, the documented cost of catching a throw, and `aff` leaves 6 cells live that I did not trace.

## 4.4b: Node.FS complete, and a native IO surface (`b00a9b0`)

- **Node.FS.Sync is complete.** The corpus gap closed with `access`, `mkdtemp`, `chown`, `link`, `symlink`, `readlink`, `realpath`, `utimes` and the descriptor calls `openSync`, `readSync`, `writeSync`, `fsyncSync`, `closeSync`, plus `Constants.appendCopyMode`. A `Stats` value is still the fourteen-f64 buffer; `accessedTime`, `modifiedTime`, `statusChangedTime` and `birthTime` return a `JSDate`, which is now a boxed millisecond Number (`rt_date_to_instant`, `rt_date_from_instant`, `rt_date_is_valid`), so `Node.FS.Stats`'s date accessors work with no JSDate object.
- **Every fs call is a `Job`.** The synchronous and asynchronous foreigns share one `enum Job` and one `fn run`, which is the only place a file system call happens; the sync foreign runs it where it is called and the async one hands it to a single file-system thread. Its results come back to the event loop, where they become cells and call their callbacks, so no PureScript value ever crosses a thread and a slow file never holds the loop. One thread, in issue order, also makes the callbacks deterministic: Node's threadpool interleaves them, so this is the one place the two backends can disagree. `access`'s callback takes the error alone where every other takes `(error, value)`, so a queued job carries its callback's arity.
- **Failures are `Error` cells.** `fs.rs` and `io.rs` report Node's errno text through a new ABI entry, `rt_throw`, which builds an `Error` and throws it, so `catchException`, `try` and Aff's error channel all see it, and `Node.FS.Async` passes it to its callback as the `Left`. Before this, a failed call ended the process.
- **Streams.** `Node.Stream.pipeImpl`, `Node.FS.Stream.createReadStream` and `createWriteStream` work, which the node-fs test needs: it pipes a file and checks `end`. A stream is an emitter cell (tag `0xFFB7`) holding a listener array, a kind, its path and an open descriptor, and `Node.EventEmitter`'s `new`, `unsafeOn` and `unsafeOff` are its other half. `pipe` copies the file in a task on the event loop and then emits `finish` on the target and `end` on the source, so a listener added after `pipe` returns still hears it.
- **Calendar arithmetic.** The node-fs test prints `DateTime` values, so `Data.Date.canonicalDateImpl`, `calcWeekday`, `calcDiff` and `Data.DateTime.Instant`'s `toDateTimeImpl`/`fromDateTimeImpl` are now in pursrt's `date.rs` (civil-from-days, exact over an Int) rather than left as missing foreigns.
- **A native IO surface: `Pursc.IO`.** Not Node-shaped, and in the same archive: `readFile`, `writeFile`, `appendFile`, `listDirectory`, `createDirectory`, `createDirectoryRecursive`, `removeFile`, `removeDirectory`, `rename`, `exists`, `writeStdout`, `writeStderr`, `readStdin`, and `connect`/`send`/`receive`/`closeSocket` with `listen`/`listenerPort`/`accept`/`closeListener` for TCP. Every call is an `Aff`, file work runs on a task of its own and sockets on tokio, and a failure arrives in `Aff`'s error channel rather than as a thrown exception, so nothing unwinds and nothing leaks. `examples/src/IoTests.purs` exercises all of it and `examples/src/Pursc/IO.js` is the Node shim, so the test is diffed against Node on both stdout and stderr.
- **`scripts/corpus.sh` runs each binary in the package's own directory.** The node-fs test reads `test/Test.purs` and writes `tmp/`, both relative, so running from the repository root failed it at the first line.
- **Measured.** `cargo build --release` has 0 warnings, `scripts/test.sh` prints "ok: output matches Node, no leaked cells" (now including IoTests), `scripts/bench-suite.sh` matches Node on all six with no leaks (Hello 0.00 s, Fib 0.05 s, ListOps 0.33 s, MapBench 3.30 s, RBTree 1.10 s, Records 1.43 s, at load average 10 on 8 cores), and `scripts/server-test.sh` passes sync and async at 1 and 4 workers. Hello is 447,424 bytes and carries no `rt_fs_`, `rt_io_` or `rt_path_` symbol; it links with `libpursrt.a` alone, and a program that imports `Pursc.IO` fails to link without `libpursrt_ext.a`.
- **Corpus.** node-fs compiles and its exit code matches Node, with 0 missing foreigns. Its output cannot match byte for byte: the caught `readTextFile` error prints Node's stack trace, which a pursc `Error` has none of, and four of the printed `DateTime` values are the wall-clock times of a file the test just wrote, so they differ between any two runs, Node's included. Its async section's lines also come out in issue order, where Node's threadpool answers some of them in a different order. The `--checked` build reports 41 live cells after 6 caught throws, the documented cost of catching a throw. Sixteen packages match Node's output and exit code with 0 leaks, against the twelve recorded at 4.3a, and `refs` matches apart from its 2-cycle leak; `node-fs` compiles at all now, with no missing foreigns.

## 4.3b: ADT and dictionary specialization (`7508be7`)

- **Top-level values that are functions.** A declaration written as a value whose body resolves to a lambda (the `mkFnN`/`runFnN` style ordered-collections uses: `unsafeNode = mkFn4 \k v l r -> ...`, where `mkFn4` is an identity shim) was classified as a top-level constant, so it became a CAF holding a closure and every call went through `rt_apply`. Such a value now resolves (floating the closed lets the shim leaves behind), becomes a real top-level function, and its saturated calls are direct.
- **Beta reduction in `resolve`.** `runFn4 f a b c d` is `f a b c d` once the shim is inlined, but the head stayed a lambda, so lowering applied it one argument at a time. The head of a spine is now reduced with the arguments that are closed or locals the body cannot capture; the rest are applied as before. This is what turned the calls inside `unsafeBalancedNode`/`unsafeNode`/`rotateLeft` into direct calls to the lifted local functions.
- **Wrapper constructors cost nothing.** A type with exactly one constructor and one field (`data Id a = Id a`, `data Fns = Fns (Int -> Int)`) no longer has a cell: the constructor is its field and a pattern on it binds that field to the scrutinee. `newtype` already erased this way through `purs`; now a plain one-constructor one-field `data` does too. `Identity`-style wrappers, `Pair`-like two-field types are unaffected (they still need their cell).
- **Nullary constructors as immediates, everywhere.** A nullary constructor was already `imm(tag)` at a saturated use, but `call` still allocated a zero-field cell for the value path, and a partially applied one built a closure. Both now yield the immediate. Booleans used only as a branch condition are no longer materialized: `T::If` on a variable bound by a comparison branches on its flags, saving the tag (`uextend`, `shl`, `or`) and the compare against `TRUE`.
- **Callgrind instructions** (base is the main binary at `6f14e21`; every program is the same CoreFn, compiled by both):

  | program | main | 4.3b | ratio |
  |---|---|---|---|
  | Hello | 275,587 | 274,545 | 0.996 |
  | Fib | 180,030,595 | 180,029,546 | 1.000 |
  | ListOps | 643,625,248 | 633,624,454 | 0.984 |
  | MapBench | 7,692,513,642 | 1,795,713,734 | 0.233 |
  | RBTree | 3,171,872,970 | 3,166,872,169 | 0.998 |
  | Records | 5,362,859,247 | 5,262,858,382 | 0.981 |

  MapBench is where the dictionaries were: it is 76.7% cheaper and its wall time went from 2.35 s to 0.58 s. The profile before this change was 34% `rt_free` and 8% `rt_apply`, both from the closure every `unsafeNode` call allocated and freed; after it, `rt_apply` is gone from the map path entirely. The four smaller gains come from the branch-on-flags change (ListOps 1.6%, Records 1.9%, MapBench a further 2.3%, RBTree 0.16%).
- **Binary size** went down, since the CAF closures and their stages are gone: RBTree 476,064 to 443,296 bytes (-6.9%), MapBench 488,400 to 472,016 (-3.4%). Compile time for `Tests` is unchanged (ir 487 ms against 524 ms, codegen 521 against 485 ms, both within run-to-run noise on a loaded machine).
- **Checks, after merging onto 4.3a.** `cargo build --release` has 0 warnings, `scripts/test.sh` prints `ok: output matches Node, no leaked cells`, `scripts/bench-suite.sh` matches Node on all six with 0 leaks, `scripts/server-test.sh` passes sync and async at 1 and 4 workers, and the corpus holds at 17 packages matching Node, 16 with 0 leaks. Callgrind on the merged binaries against 4.3a: Hello 263,083, Fib 180,018,112, ListOps 630,279,339 (643.6M), MapBench 1,766,991,271 (7.32G), RBTree 3,169,860,468 (3,171.9M), Records 5,262,846,960 (5,362.9M).
- **Tried and reverted: untagged Int constructor fields.** Storing a field that `repr.rs` proves always an Int as a raw word (no tag) removed the tag on store and the untag on load, and it compiled, but it is unsound as designed: the runtime's free path walks every field word of a dying cell (`children` in `pursrt`), so an untagged even Int looks like a pointer and decrements an address. It crashed MapBench. A correct version needs a field mask in the cell header, which the header has no room for today; the field word stays tagged, as `docs/ARCHITECTURE.md` already says.
- **Tried and reverted: `select`-based boolean tagging.** Replacing `to_bool`'s `uextend`/`shl`/`or` with a two-constant `select` was 4.7% *worse* on RBTree (3.32G against 3.17G); branching on the comparison flags instead is what pays.
- **Limits.** Only the head of a spine is beta-reduced, and only with arguments that are closed or unshadowed locals, so an argument the callee uses more than once is never duplicated. A top-level value is only classified as a function when its resolved body is literally a lambda chain; a partial application stored in a value (`f = g a`) stays a constant. The decision-tree match compiler still re-tests the same constructors where `balance` is inlined four times into `ins`, which is most of RBTree's remaining cost.

## 4.3a: the FFI split into an external library (`933cf7e`)

- **Two libraries.** `pursrt` is now the language runtime and nothing else: cells and reference counting, closures, numbers, strings, arrays, records, ADTs, dictionaries, `Effect`, `Aff`, nullable. Everything Node-shaped moved to a new static library crate, `crates/pursrt-ext`: `path`, `process`, `buffer`, `fs` and `Pursc.HTTP`.
- **A real boundary.** `pursrt-ext` does not depend on `pursrt` as a Rust crate. It declares the core functions it calls in its own `sys.rs` as `extern "C-unwind"` and `pursrt/src/abi.rs` exports exactly those: `rt_alloc`, `rt_apply`, `rt_inc`/`rt_dec`, `rt_tag`/`rt_fields`/`rt_field`, `rt_elems`, `rt_new_str`/`rt_utf8`, `rt_effect`/`rt_cap`, `rt_uncaught`, and the event loop's `rt_spawn`/`rt_block_on`. The two archives define no common `rt_` symbol (216 in core, 99 in ext, intersection empty), so the linker never has to choose between them.
- **Helpers are copied, not shared.** The buffer encodings, the `Stats` field reads and Node's error text live in `pursrt-ext` alone, so the archives share no `rt_` symbol at all. A `Stats` value is still a buffer of fourteen f64s, read through the C ABI.
- **The compiler's table.** Each `Ext` entry grew a fifth column: `None` for the core runtime, `foreign::LIB` for `pursrt-ext`. `Op::Ext` still indexes the same flat list, so codegen is untouched. Lowering records the libraries of the foreigns it actually reaches, and `main.rs` adds `libpursrt_ext.a` beside `libpursrt.a` only for those. A program that needs the library without it there fails at link time: `uses foreigns from pursrt-ext, but .../libpursrt_ext.a is missing: build it with cargo build --release`.
- **Sizes.** `libpursrt.a` 45,322,308 to 43,343,308 bytes; `libpursrt_ext.a` 44,784,308 bytes. Hello 435,112 bytes before and after, Fib 439,200 before and after, the server binary 816,288 to 820,384 (+4,096). The binaries carry no ext symbols: `nm` on an unstripped Hello finds no `rt_fs_`, `rt_path_`, `rt_buffer_` or `rt_serve`, and its only `rt_` symbol is `rt_print`. Fib has four (`rt_alloc`, `rt_free`, `rt_print`, `rt_show_int`). The server links `rt_serve` from the ext archive and grows by one page: it carries the 14 `abi` trampolines its library calls (`rt_inc`, `rt_field`, `rt_utf8`, `rt_effect`, `rt_spawn` and the rest) and the ext objects it reaches.
- **Measured.** `cargo build --release` has 0 warnings, `scripts/test.sh` prints "ok: output matches Node, no leaked cells", `scripts/bench-suite.sh` matches Node on all six with no leaks (Hello 0.01 s, Fib 0.05 s, ListOps 0.21 s, MapBench 2.09 s, RBTree 0.90 s, Records 0.86 s), and `scripts/server-test.sh` passes sync and async at 1 and 4 workers with no leftover processes. `examples/cli` (Node.FS.Sync, Node.Process.argv) gives the same word count and copies byte for byte.
- **The shared registry.** The tag and label table 4.2a put in `crates/pursrt/src/registry.rs` moved to `crates/registry.rs`, and all three crates `include!` it, so the two archives and the compiler keep one numbering. Merging the two rounds took a pass over the labels: the par cells and the regex flag record now read the registry like everything else.
- **Corpus.** 17 packages match Node's output and exit code, 16 of them with 0 leaks: prelude, strings, integers, numbers, either, ordered-collections, unfoldable, control, tailrec, st, partial, enums, nonempty, unsafe-coerce, record and node-path, plus refs with its 2-cell cycle leak from `newWithSelf`. `node-buffer` compiles and runs through the new library but still diverges, because `slice` copies where Node shares the source's memory; that is older than this change.

## 4.2d-f: strings, records, parallel Aff, prelude, and a Char in a String position (`2878d4b`)

- **Strings.** `Data.String.Regex` runs on fancy-regex with JavaScript's semantics: the `g`, `i`, `m`, `s`, `u` and `y` flags, `test`, `_match`, `replace` with `$`-patterns, `_search` and `split`, with positions and substrings in UTF-16 code units so lone surrogates survive.
- **A Char in a String position.** The `strings` row then failed for a different reason: `Data.String.NonEmpty.CodeUnits.fromFoldable1` is `unsafeCoerce :: Char -> String` over a fold, and JavaScript coerces the Char to a one-unit string where pursc dereferenced the immediate as a cell and crashed. A Char in a String position is now read as one UTF-16 unit by every string operation, which is what that coercion means. `strings` passes.
- **Records.** `Record.Builder` and `Record.Unsafe.Union.unsafeUnionFn`, so `record` passes.
- **Parallel Aff.** `supervise`, `_killAll` and the `ParAff` combinators (`_parAffMap`, `_parAffApply`, `_parAffAlt`, `_sequential`) run on the fiber machine: a supervisor record threads through every fork, so a killed parent kills its children, and the applicative tree is built in cells mutated in place as `Aff.js` does. `examples/src/ParTests.purs` compares ten cases against Node byte for byte with zero leaks: both applicatives, `parTraverse`, `race`, and four `supervise` cases including a nested one.
- **Prelude.** Its generic-record test no longer leaks, so prelude matches Node's output, exit code and cell count.
- **Known gap.** `aff`'s own test still stops at `unbound go` in `Control.Lazy.fix`, a recursive *value* binding the lowerer does not lift yet. That is the next round.

## 4.2a: tag/label registry, MapBench regression, Data.Lazy, lowering fixes (`003cb25`)

- **Registry.** `crates/pursrt/src/registry.rs` holds every heap tag and every record label whose number the runtime reads. pursc includes it (`main.rs`, through `include!`), so one table serves both crates. Runtime code names the constants (`registry::REC`, `label::VALUE`); the literals are gone. Two `const` assertions check the tables for duplicate tags and duplicate labels at compile time, and `TAGS` and `label::ALL` are the only source of the numbers. Labels 1 to 21 keep their old numbers, so generated code and runtime agree without renumbering. Program labels start at `DYNAMIC_LABELS` (50): 22 to 29 are free, 30 to 39 are reserved for the exceptions and node area, 40 to 49 for the library area, and the comments say so until those labels join the table.
- **MapBench.** Callgrind on MapBench: 7.23G instructions at 4491ba8, 7.69G at 37c347e. The generated code is identical (3.20G in both), so the loss is in the runtime's release path: in 4491ba8 `fields`, `children` and `put` were inlined into `rt_free` (3.31G); the Number and array merges grew their match arms and LLVM stopped inlining them (3.77G, with `pursrt::children` 0.60G and `pursrt::put` 0.54G as calls). `#[inline(always)]` on those four functions, with the cell kinds whose word count is not in the header moved to a `#[cold]` slow path, brings it to 7.32G: +1.3% over 4491ba8 and -4.8% against 37c347e. The remaining 0.1G is inside `rt_free` itself.
- **Data.Lazy.** `defer` builds a memoizing cell `[rc | LAZY | 2][thunk, BUSY or UNIT once evaluated][value]`, and `force` runs the thunk once and returns the cached value owned; the cell counts the thunk and the value, and a force from inside its own thunk ends the program instead of overflowing the stack. Tag `0xFFF4`, from the registry.
- **Recursive local bindings.** A recursive binding that is an identity shim (`mkFn2`, `runFn2`) applied to a lambda is inlined, so the lambda is lifted with its own name in scope; this is what `go = mkFn2 \m z -> ...` needs. A recursive group of functions is now lifted together, sharing its free locals, so members can call each other; `Data.List.sortBy`'s `descending` and `ascending` were the case. Together these fix `unbound go` in ordered-collections and `unbound descending` in lists.
- **Prelude.** `Data.Show.Generic.intercalate`, `Data.EuclideanRing.intDegree`, the prelude test's `makeArray` and `throwErr`, `Effect.Random.random` (a clock-seeded xorshift) and quickcheck's `float32ToInt32` are native. Number's `<`, `>`, `<=` and `>=` are now JavaScript comparisons, where a comparison with NaN is false, rather than a `compare` that has to answer GT; and `negate` of a Number literal is folded at compile time, so `-0.0` keeps its sign, which the signum test checks.
- **Corpus.** ordered-collections passes (output, exit code, 0 leaks). prelude matches Node's output and exit code but its `--checked` build reports 1 live cell, in `testRecordInstances` or `testGenericRep`; not yet found, so it is not counted as passing. lists still stops at `Test.Assert.checkThrows`, which needs catching exceptions.
- **Benchmarks.** `bench-suite.sh` passes on all six programs with 0 leaks: MapBench 2.32 s, RBTree 1.36 s, Records 1.24 s, ListOps 0.29 s, Fib 0.06 s, Hello 0.04 s.
- **Tests.** `test.sh` matches Node byte for byte with 0 leaks, and the release build has 0 warnings.

## 4.2b: exceptions (catchException), quickcheck (`6f14e21`)

- **Throws unwind.** `throwException` resumes a Rust panic carrying a `Thrown` payload, and `catchException`, `try` and `Test.Assert.checkThrows` catch it with `catch_unwind`. Generated functions carry `.eh_frame` (Cranelift's `unwind_info` and `ObjectBuilder::unwind_info`), runtime entry points are `extern "C-unwind"`, and the release profile unwinds (`panic = "unwind"`), since `panic = "abort"` cannot be caught. A throw with no handler open still ends the program with the message on stderr and status 1, as Node does.
- **Aff.** `Aff`'s bind, synchronous-effect and async-start steps run inside the same handler, so a `throwException` in an effect run by a fiber becomes that fiber's `Left` error, and `attempt` sees it. Errors raised with `throwError` use Aff's own channel and never unwind.
- **Leaks.** The frames a throw skips run no cleanup, so the cells they owned stay live. `--checked` now prints `caught throws K` beside `live at exit`, and `scripts/corpus.sh` labels such a row `N live after K caught throws`, which is distinct from an ordinary leak. Recorded as a known gap in ARCHITECTURE.md: `Aff` errors do not leak, so a long-running program should raise errors in `Aff`.
- **Cost on the non-throwing path.** Callgrind instruction counts are unchanged: Fib 180,018,248 against main's 180,029,794, ListOps 643,612,889 against 643,624,413, RBTree 3,171,860,623 against 3,171,872,183, and Hello 263,264 against 274,821. The unwind tables cost binary size: Hello 443,328 bytes against 435,112, RBTree 455,608 against 443,296. Linking is `-no-pie`, because `.eh_frame` relocations in a PIE made `ld` warn and emit `DT_TEXTREL`.
- **quickcheck.** It compiles and runs now: `Effect.Exception.catchException` and `Test.Assert.checkThrows` were its blockers, and `Data.Show.Generic.intercalate` and `Effect.Random.random` were added. Its output cannot match Node byte for byte because it prints values from `randomSeed`, which Node draws from `Math.random`; the corpus row is compared with those lines masked. It reports 168 live cells after its caught throws, the leak above.
- **Node area.** Work on node-fs, node-buffer and Node.Process stopped on the owner's instruction and is not part of this entry. Buffer slices were found to copy where Node returns a view; that fix is not included.

## 4.1a: Effect, Ref, ST, exceptions, assert, console, Record.Unsafe (`1ab1e64`)

- **Effects as arguments.** A foreign that returns an `Effect` takes its `unit` as one more argument. Applied to its other arguments it is a closure, so `Effect` values, `ST` values and partial applications share one path. The runtime op does the work when the closure runs.
- **Ref and ST.** `Effect.Ref` and `Control.Monad.ST.Internal` share the representation: a ref cell with one field. `ST` `write` returns the value, as in its JS. `modifyImpl` is an expression over `read` and `write`. `ST`'s `pure_`, `bind_`, `while`, `for` and `run` reuse the `Effect` ops, and `map_` and `run` are shims.
- **Console.** `error`, `warn`, `info`, `debug`, `time`, `timeLog`, `timeEnd`, `clear`, `group`, `groupCollapsed` and `groupEnd`. Groups indent every line of later output, as Node does. `warn` and `error` go to stderr, the others to stdout.
- **Uncurried wrappers.** `mkEffectFnN`, `runEffectFnN` and `mkSTFnN` are shims over the curried functions. `runSTFn1` to `runSTFn4` belong to the array area.
- **Exceptions and assert.** `throwException` and a failing `assertImpl` end the program with status 1 and the message on stderr. `stackImpl` returns the name and message of the error, since errors carry no stack. `name` is always `Error`, because errors carry no name.
- **Records by name.** `Record.Unsafe.unsafeGet`, `unsafeSet`, `unsafeHas` and `unsafeDelete` look names up in a table of the program's labels that the compiler writes at the end of lowering. This is what the prelude's record `Eq` needs, since its names come from type-level symbols.
- **Fix.** A recursive local binding that resolves to a function is lifted with its own name in scope. `Control.Lazy.fix` through the Lazy instance for functions was the case: its binding is a partial application of an instance method.
- **Corpus.** Passing: either, control, tailrec, st, refs (see below), enums, unfoldable, nonempty, integers, numbers, partial and unsafe-coerce. `refs` matches Node and exits 0, but leaves 2 cells live from the `newWithSelf` cycle, so it is not counted as passing with 0 leaks. Still failing: record (`unsafeUnionFn` and the `Record.Builder` foreigns), aff (`Effect.Aff._killAll`, which `supervise` needs), parallel (the test's own Node `http` FFI). `exceptions` and `assert` have no `test/` directory at their tags.
- **Remaining.** `ParAff` (`parallel`, `sequential`, `_parAffMap`, `_parAffApply`, `_parAffAlt`, `_sequential`), `supervise` (`_killAll` and `_makeSupervisedFiber`), `catchException`, `checkThrows`, `showErrorImpl`, `errorWithCause`, and `errorWithName`. A `parallel` port of Aff.js's `runPar` is the next step. `runSTFn5` to `runSTFn10` are not implemented.
- **Timing.** The RBTree IR is identical to main's. Fifteen interleaved runs at load 8 to 15 give medians of 1.23 s on main and 1.17 s here, which is within noise, and Fib is 0.06 s on both. Instruction counts were not available (perf is locked down on this machine). `test.sh` and `bench-suite.sh` pass, and the release build has 0 warnings.

## 4.1e: Node.Path, Buffer, Process and FS natively (`fdca2ec`)

- **Node.Path** is fully native and the `node-path` corpus suite passes (output, exit code, 0 leaked cells).
- **Node.Buffer** is a new mutable byte-array cell (tag `0xFFF3`, bytes skipped by the RC walk), with UTF8, ASCII, Base64, Hex, Latin1 and UTF16LE conversions. **Node.FS.Sync** covers read/write/append (text and buffer), exists, stat, mkdir, readdir, unlink, rename and rm. Node errors map to exceptions with Node's messages. **Node.Process** covers argv, exit, cwd, chdir, platform and pid.
- `examples/cli` (word count and copy, using Node.FS.Sync and Node.Process.argv) gives the same output and exit codes on pursc and Node.
- Not done: Node.FS.Async/Aff, streams, env lookups and stdout/stderr writes. `node-fs` and `node-buffer` suites still need `Effect.Exception.catchException`, `Data.Date`/`JSDate` and some ST foreigns. `node-process` has no test suite at its pinned tag.
- Merging the parallel areas exposed hard-coded runtime label numbers and a tag collision (BUF and WSTR were both `0xFFFB`). Both are fixed. The fixed labels are aff 1–7, array 8–11, string 12–13, node 14–21.

## 4.1c: Char, UTF-16 strings, Data.String (`7ab6ede`)

- **Representation.** A string is a JavaScript string: its units are UTF-16 code units, lone surrogates included. A cell is one-byte (`STR`, every unit below 256, one byte each) or two-byte (`WSTR`, UTF-16 units). A string with a unit of 256 or more is always two-byte, so two strings are equal exactly when their units are, and indexing by unit is O(1) with no cache. ASCII and Latin-1 text costs one byte per unit. WTF-8 was rejected because a concatenation must merge a high and a low surrogate that end up next to each other, and every index into non-ASCII text needs a unit-offset cache. Pure UTF-16 was rejected because it doubles every ASCII string. Width is not measured here.
- **Output.** `log` and HTTP bodies write UTF-8, with lone surrogates as U+FFFD as Node prints them. `utf8()` borrows ASCII text, so writing a one-byte string is a copy.
- **Char.** A Char is an Int immediate holding its code unit. Literals lower as Int, so Eq and Ord use the Int ops. Bounded gives 0 and 65535, and `toCharCode` is the identity. `show` follows Prelude's `showCharImpl` and `showStringImpl`, including `\&` before a digit.
- **Foreigns.** Data.String.CodeUnits and CodePoints (code point indexes are checked against the unit length, as the JS iterator does). Common: `replace` and `replaceAll` expand `$$`, `$&`, `` $` `` and `$'`, `split` follows JS's empty-pattern rules, `toLower` and `toUpper` use Unicode full case mapping, `trim` uses the JS white space set, and `localeCompare` is code unit order. Unsafe. `splitAt` builds a record with the labels `before` and `after`, registered after array's.
- **Corpus.** Still failing. `strings` now stops at `Data.String.Regex` and `Record.Unsafe.unsafeGet`, and `prelude` at `Data.Show.Generic.intercalate`. `partial` and `unsafe-coerce` still pass.
- **Tests.** `examples/src/StringTests.purs` has 63 string and Char cases. Its output matches Node byte for byte, the `--checked` build leaks 0 cells, and `scripts/test.sh` runs it.
- **Remaining.** Data.String.Regex, which needs a RegExp value and JS flag semantics, and the regex crate has no lookaround. Unicode case mapping uses Rust's tables, which can differ from V8 on newly assigned characters. `localeCompare` is not locale order.
- **Timing.** Strings are not in the benchmarks. Minimum user time over five runs, against main at d968f91: Fib 0.048 s and 0.048 s, ListOps 0.183 s and 0.188 s, Records 1.375 s and 1.361 s, RBTree 1.335 s and 1.386 s. Within noise.

## 4.1d: Data.Array and array foreigns (`d968f91`)

- **Pure arrays** keep their `[header][length][elements]` cells. Every Data.Array foreign (range, replicate, fromFoldable, uncons, the index and find functions, insertAt, deleteAt, updateAt, reverse, concat, filter, partition, scanl and scanr, sortBy, slice, zipWith, any and all, unsafeIndex) is a runtime function. Callbacks are applied with borrowed arguments, so each function owns only what it returns. `length` is the inline length op. The Foldable, Traversable, Unfoldable, Unfoldable1, FunctorWithIndex, Apply and NonEmpty array foreigns are runtime functions too, and the Maybe results are built by the PureScript side (`just` and `nothing` are passed in), so the runtime needs no constructor tags.
- **Mutable arrays.** An ST array is a wrapper cell (`STW`) around a buffer (`STA`) with spare capacity, laid out `[header][length][capacity][elements]`. Growing moves the elements into a larger buffer and points the wrapper at it, so the identity the program holds survives a push. Reference counting treats only the elements past the length and capacity words as children, and slots past the length hold immediates. Freeze and thaw copy.
- **Labels.** `partition` and `toAssocArray` build records, so `yes`, `no`, `value` and `index` are registered after Aff's labels, and the runtime reads them as fixed numbers.
- **ST runners.** `runSTFn1` to `runSTFn4` are shims that turn an uncurried ST foreign into an action, a function of unit that calls it when run.
- **Corpus.** `unfoldable` and `nonempty` pass. `arrays`, `foldable-traversable`, `lists` and `ordered-collections` still fail, and the reasons are listed in the README table. Remaining in this area: in-place update of unique pure arrays (every `snoc`, `updateAt` and `insertAt` copies, which is the JavaScript cost too but not the fast path), and a consuming form of Ext arguments in rc.rs that would allow it.
- **Limits.** The Control.Monad.ST.Internal foreigns, the test-local FFI of `arrays` (`Test.Data.UndefinedOr`) and `foldable-traversable` (`Test.Main`), and a lowering error (`unbound go`) that blocks `ordered-collections` are outside this area. `lists` also needs `Data.Lazy.defer`.
- **Timing.** The bench programs match Node and leak nothing. Wall times moved within the spread of two runs on the loaded machine (MapBench 3.6 s and 4.1 s, Records 1.1 s and 1.0 s, RBTree 1.1 s and 2.1 s), so no change is claimed.

## 4.1b: Number, Int conversions, Math (`7235f19`)

- **Representation.** A Number is a boxed f64 cell `[rc | NUM | 1][f64 bits]`, the tag the literals already used. An immediate f64 would need NaN-boxing, and that clashes with the odd/even word scheme: a float's bits can look like an Int immediate or a pointer, so every word would need a second test. Boxing keeps Numbers as pointers, so reference counting frees them like any cell and Int words keep their tagged fast paths. Each Number op is a runtime call that allocates its result.
- **Foreigns.** `foreign/number.rs` maps Prelude's Number instances (numAdd, numSub, numMul, numDiv, eqNumberImpl, ordNumberImpl, showNumberImpl), Data.Number (the Math functions, isNaN, isFinite, fromStringImpl, nan and infinity as literals, and Data.Number.Format), Data.Int (toNumber, fromNumberImpl, fromStringAsImpl, toStringAs, quot, rem, pow) and Data.Int.Bits. The runtime is `pursrt/src/number.rs`.
- **JavaScript semantics.** `show` gives the shortest round-trip digits in JavaScript's layout, with exponents from 1e21 up and below 1e-6, and `.0` after a plain integer. `parseFloat` takes the longest numeric prefix. `Math.round`, `max`, `min`, `pow` and `sign` keep JavaScript's NaN and signed-zero rules. `| 0` is ToInt32. `toFixed`, `toPrecision` and `toExponential` round half up on the exact decimal expansion, as the specification says.
- **Literals and tests.** Integral Numbers beyond u64 load: purs writes `1.7976931348623157e308` as 309 digits, and serde_json now uses arbitrary_precision. Number literal patterns compare with `eqNumberImpl`. `Test.Assert.assertImpl`, `Effect.Console.error` and the prelude test's `testNumberShow` are native.
- **Corpus.** integers and numbers pass (integers was missing assertImpl, numbers was missing Number patterns and console error). prelude still stops at Char literals, and quickcheck at Data.Array foreigns; both are outside this area. partial and unsafe-coerce still pass.
- **Limits.** Int has no NaN, so `quot`, `rem` and `pow` results that JavaScript gives as NaN become 0. Math comes from Rust's libm, which can differ from V8 in the last bit for some inputs; the corpus does not hit one. `zshr` returns the unsigned value unwrapped, as a Number does.
- **Measured.** `test.sh` and `bench-suite.sh` pass with 0 leaks. The bench timings this session are not comparable to 2.4: load was 6 to 8 from other agents, and Node's own RBTree took 8.86 s here against 5.37 s before. The changes add runtime functions after the existing imports and new pattern arms, and do not touch the Int ops or their codegen; no callgrind run was made.

## 3.3: bump allocation for fresh cells (`c17e3eb`)

- New cells in the free-list size classes come from a 1 MB bump chunk when their free list is empty, so a net-new cell costs no malloc call. Freed cells still go back to their free list.
- Callgrind instructions: ListOps -38% (1,015.6M to 630.2M), RBTree -5.7% (3,364.8M to 3,171.8M), MapBench -0.8%, Fib and Records unchanged. Wall time: ListOps 0.35 s to 0.20 s and 62 to 48 MB; RBTree 47 to 40 MB.
- Found by a read-only RBTree analysis that also measured and rejected three other ideas: reuse tokens through Drop (+5.3% RBTree, from spills), a fused compare-and-branch (Fib -20% but RBTree +4.4%, from register pressure), and Cranelift's single-pass register allocator (+51%). A C version of the same hot loop takes 1.82G instructions under gcc -O2, against pursc's 3.17G, so most of the remaining gap to purust is code generation quality, not the algorithm.

## 5.0: pursc install/build/run without spago or Node (`799db75`)

- **Commands.** `pursc init`, `install`, `build [--release] [-o dir]`, `check`, `run [-- args]` and `test`. The single-file invocation is unchanged. Each module in `src/` with a `main` becomes `bin/<Module>`, and `run` and `test` run their one entry, with the exit code passed through.
- **Packages.** `spago.yaml` (or `purs.json` in the same shape) gives the name, dependencies, test dependencies and the package set. Resolution walks each tarball's `purs.json` breadth-first, checks each range against the set, and verifies every sha256 against the registry's metadata. Tarballs are fetched in parallel into `~/.cache/pursc` (`PURSC_HOME` overrides). `pursc.lock` records the purs version, the set version and each package's sha256, and a matching lock builds offline from the cache.
- **Frontend.** purs 0.15.16 is downloaded from its GitHub release, checked against the sha256 pinned in `pkg/purs.rs`, and cached. `PURSC_PURS` uses a local binary.
- **Dependencies.** ureq with rustls for HTTPS (no gzip feature, so checksums cover the bytes served), sha2, base64, flate2 and tar for archives, semver for purs version ranges, serde with serde_yaml_ng for `spago.yaml`, and serde_json for the lock.
- **Exit test.** The examples, bench and server projects each ran `pursc install && pursc build` with no node, npm or spago on PATH. `Tests` and `AffTests` match the Node reference byte for byte. `Fib` and `RBTree` match the binaries built from spago's CoreFn. All six bench programs match their reference binaries. `Server` and `AsyncServer` answer every route (`/`, `/work`, `/sleep`, `/proxy`, `/boom`) as the reference-built binaries do. They ran in a private network namespace, since their port is fixed at 8080. `pursc init` and `pursc test` pass on a new project.
- **Timings (fah-void, under other agents' load).** Cold install of the 42-package examples set into an empty cache: 0.46 s, 2.8 MB of archives. Cold build with the purs download and a full compile of 235 modules: 36 s. Warm build with no changes: 2.6 s. Incremental build after touching one file (`Fib.purs`): 5.5 s. Offline build from the lock and cache with the registry hosts pointed at an invalid host, after removing `output/`: 32 s, and an offline install with the lock present: 0.02 s.
- **Limits.** Package sets only, with no solver. No `pursc add`. No user FFI, so a project's own `foreign import` is a compile error unless the built-in table covers it. `--release` is accepted and changes nothing. The managed purs covers linux and macOS, x86_64 and arm64. Binaries link with the system `cc`. The examples' `pursc.lock` files are committed, and `output/` and `bin/` are ignored.

## 4.0: conformance corpus and modular foreign layer (`ed04ca1`)

- **Corpus.** `scripts/corpus.sh` clones 33 core packages at the tags of registry 77.10.1, builds each test `Main` with spago and purs 0.15.16, compiles it with pursc `--checked`, and runs it next to Node. The table is in the README. Ten packages have no `test/` directory at their tag.
- **`--list-missing`.** pursc lists every reachable missing foreign instead of stopping at the first. Lowering that hits an unsupported construct still stops, so those packages list nothing.
- **Modular foreign layer.** The foreign table is split into `pursc/src/foreign/` by area, and the runtime into `string.rs`, `array.rs`, `number.rs` and `effect.rs`. A pure move: the generated code is byte-identical to 3.2 with the same runtime, and callgrind instructions change by less than 0.001% (Fib 179,988,065 to 179,988,102; RBTree 3,364,812,777 to 3,364,812,805).
- **Limits.** The corpus lists 215 distinct missing foreigns (281 uses). The largest groups are the `assert` and `console` error imports, Number comparisons and arithmetic, `Effect.Ref`, `Control.Monad.ST`, the array folds and unfolds, and the `node-buffer` and `node-path` imports. Lowering also stops at `Char` and at a few other constructs, so those packages list no foreigns. The `quickcheck` corefn does not load (a number literal out of range), and `strings` fails to load a string literal with surrogate code units.

## 2.4: faster Aff handlers and pooled fetch (`1522d5a`)

- **Profile first.** Callgrind on one worker answering 2,000 keep-alive `/` requests, unstripped build: the Aff handler was 37.5M instructions (18.8k per request) against 24.4M (12.2k) for the synchronous `serve`. The Aff path allocated 48 cells per request against 8. The extra instructions were `rt_free` (3.5k per request against 0.6k: the per-cell cost is the same in both, so the cost was the cell count), `aff::run` (1.1k), the responder `HashMap` with SipHash and a oneshot per request (about 0.3k), a `Vec` allocated for every `node` (about 0.2k in malloc and free), and the `attempt` and `launchAff` wrapper that `serveAff` put around each handler.
- **Changes.** `node` takes arrays, so a cell allocates nothing beyond itself. `serveAff` runs its handler with a new primitive, `Pursc.HTTP.runAffFx` (`rt_run_aff`): a bare fiber with the join registered before the fiber runs, no `attempt`, no `launchAff`. The responder table is a `BTreeMap` with open, done and waiting states, so a handler that answers during its call returns its response with no oneshot. The Node reference runs `runAffFx` through `runAff_` in `HTTP.js`.
- **Result.** Aff `/` is 29.7M instructions (14.9k per request, 23 cells), still against 24.4M for `/` synchronous: 1.22 times, down from 1.54 times. The synchronous `/` is unchanged.
- **Pooled fetch.** `fetchText` keeps up to 8 idle connections per address in a per-process pool, with TCP_NODELAY. A reused connection that fails is retried once on a new connection. When the worker answers `PURSC_MAX_REQUESTS`, the pool closes, so a worker that is waiting to exit is not kept alive by its own idle connections to peers.
- **Measured.** Load average 4.4 to 5.8 on 8 cores, load-bench one session (`examples/server/bin/load-results.csv`), 15 s per run:

| Variant | `/`, 50 | `/sleep`, 200 | `/proxy`, 50 |
|---|---|---|---|
| pursc Aff, 1 worker | 63,833 req/s, p99 2.3 ms | 14,188 req/s, p99 18 ms | 11,863 req/s, p99 6.8 ms |
| pursc Aff, 4 workers | 70,422 req/s, p99 2.1 ms | 16,897 req/s, p99 13 ms | 38,475 req/s, p99 5.7 ms |
| pursc sync, 1 / 4 workers | 67,767 / 69,685 req/s | | |
| Node Aff, 1 process / 4 workers | 26,306 / 49,301 req/s | 15,917 / 16,700 req/s | 3,387 / 3,151 req/s |

  Before, in spot checks in the same session: Aff `/` at HEAD 54k to 63k req/s with one worker, Aff `/proxy` at HEAD 6.5k and 15.5k req/s at one and four workers, against 11.1k and 31.9k with pooling. The 2.3 figure of 10,943 req/s for Aff `/` did not reproduce, so it is not a baseline for this entry.
- **Compute benchmarks** (`bench-suite.sh`) are unchanged within noise: ListOps 0.36 s, MapBench 2.20 s, RBTree 1.06 s, Records 0.91 s, Fib 0.05 s.
- **Tests.** `test.sh` matches Node and leaks nothing. `server-test.sh` passes with one and four workers. It gained a `/boom` route, which checks that a failing handler gets a 500 and the worker keeps serving. Four-worker runs of the async server with the routes cycled leaked 3 of 12 runs during development and 0 of 12 after the fix: a fiber that failed during its first run queued an uncaught-error check, and the worker stopped before the check ran.
- **Load-bench.** The `/proxy` row once showed one process at four workers. That did not reproduce in three runs of the base binary or in the 2.4 session, where it showed four. The script now reports the peak process count sampled during each run.
- **Limits.** Pure and bind chains are not lowered at compile time. The target was met without it, and the example's `route` is not a known chain. The remaining Aff cost is the cell count and the reference counting of each run-loop step, and `rt_free` costs about 75 instructions per freed cell in both paths. The pool is per process, with no TLS, and only `http://` URLs are fetched.

## 3.2: decision-tree matching and reuse across calls (`9b1ee32`)

- **Decision trees** (`lower.rs`, `chain`) replace the clause-by-clause tests. A test on a path runs once, a constructor the path already excluded is not tested again, and the last constructor of a type is not tested at all, which needs the constructor count of each type. Field loads are shared along a path.
- **Clause bodies are join points, never duplicated.** Each body loads its own bindings from the scrutinees with `Cell` markers, so the shape is known to rc without a test and a dying matched cell is still reused in the body. A failing guard jumps to a tree over the remaining clauses. A join jumped to once is inlined at its jump. The tree is abandoned for the old scheme past 16 nodes per clause.
- **Reuse across calls** comes from inlining. Small functions may now have 120 nodes (`INLINE_NODES`, was 40), so `balance` inlines into `ins`, and the cell that `ins` consumes is reused for the cell `balance` builds. I did not add case-of-known-constructor: after inlining, `balance` matches a call result (`ins x a`), not a constructor, so there is nothing to fold.
- Callgrind instructions, base to final, same machine state: Fib 179.99M to 179.99M (0%), ListOps 1.043G to 1.016G (-2.6%), RBTree 4.255G to 3.365G (-20.9%), Records 5.843G to 5.363G (-8.2%), MapBench 7.413G to 7.283G (-1.7%). Steps: the decision tree took RBTree to 4.117G and ListOps to 1.013G; inlining took RBTree to 3.365G and Records to 5.363G. Inlining every single-use join made RBTree 3.978G, so only clause bodies are inlined at their jump.
- Wall medians of three, under load: Fib 57 to 58 ms, ListOps 493 to 357 ms, RBTree 1.36 to 1.05 s, MapBench 2.56 to 2.12 s, Records 1.34 to 0.92 s.
- Compile time, one run each under load, is within noise: Tests 1.37 s to 1.12 s, RBTree 0.31 s to 0.27 s. Binary size: Tests 533 KB to 578 KB (+8.6%, from the inlined `balance` and the new match cases), RBTree 435 KB to 439 KB (+0.9%), the other four within 1%.
- `Tests.purs` gained match-semantics cases: overlapping constructor clauses, guards that fall through to later clauses, nested constructor patterns with literals, named binders, record and array patterns mixed with constructors, string and Boolean literals, and multi-scrutinee `case`. They match Node.
- `test.sh`, `bench-suite.sh` and `server-test.sh` pass, with 0 live cells in `--checked` builds. `cargo build --release` has 0 warnings.
- Limits: the tree is built per `case`, so a match with many guards can fall back to the old scheme. Inlining covers only small functions that call no other top-level function, so `balance`-like code in recursive functions gains reuse but calls to other functions still do not. Field loads inside clause bodies are repeated for each clause that binds the same field.

## 3.1: typed values and cheaper RC (`8b74980`)

- **Representation analysis** (`repr.rs`) over the lowered IR finds the variables, parameters, returns and constructor fields that are always immediates (scalars), and the ones that are always Ints. Flow runs through calls, returns, constructor arguments and matched fields, with fields keyed by (tag, arity, index).
- **Scalars skip reference counting.** A scalar variable gets no `dup` or `drop`, and drop specialization skips scalar fields.
- **Borrowed parameters.** A parameter the body only reads is borrowed: callers don't dup it and the callee doesn't drop it. A fixpoint over the call graph decides; matched and tail-called parameters stay owned.
- **Untagged Ints.** An Int stays in a register untagged and is tagged only where it escapes into a constructor, closure, record or the runtime. Literal patterns and comparisons compare untagged operands directly.
- Callgrind instructions, base to final, same machine state for all rows: Fib 232.9M to 180.0M (-23%), RBTree 4.28G to 4.26G (-0.7%), ListOps 1.057G to 1.043G (-1.3%), MapBench 7.63G to 7.41G (-2.9%), Records 6.14G to 5.84G (-4.9%).
- Untagged Ints alone took Fib from 204.7M to 180.0M. Making fields tagged-only kept RBTree at 4.26G, against 4.19G for the scalar step alone.
- Wall medians of three, under load average 8: Fib 0.05 s both, RBTree 1.32 s to 1.30 s, Records 1.22 s to 1.28 s (noise), ListOps 0.52 s to 0.43 s, MapBench 2.88 s to 2.48 s.
- `test.sh`, `bench-suite.sh` and `server-test.sh` pass, with 0 live cells in `--checked` builds.

## 2.3: async handlers with Aff (`c319070`)

- `Effect.Aff` from the unmodified `aff` package runs on the program's event loop. `aff.rs` implements its foreign imports: Aff.js's fiber state machine ported over heap cells, with timers on tokio, `makeAff`, `bracket`, `forkAff`, `joinFiber` and `killFiber`. Not implemented: `parallel`/`sequential`, `supervise`, `throwException`, and Number arithmetic (literals and `delay` work).
- `Pursc.HTTP.serveAff` takes an `Aff` handler, and an uncaught error becomes a 500. `fetchText` is an `Aff` GET of an `http://` URL. `serve` stays synchronous.
- `AffTests.purs` matches Node byte for byte, and `--checked` reports 0 live cells. These checks found a leak in the delay cancel path (aborting the task left its guard unrun) and an interrupt cell that a closure ignored.
- `server-test.sh` hits `/`, `/work`, `/sleep`, `/proxy` and `/par` on both servers with 1 and 4 workers.
- `/` at 50 connections: the Aff server on one worker answers 10,943 req/s against Node's 6,228. The Aff path costs about 3 times the synchronous `/`.
- A same-session A/B against 2.2 under load shows the synchronous `/` and `/work` within noise (medians of three: `/` 15.6k vs 17.2k req/s at 1 worker, 21.8k vs 20.1k at 4; `/work` 1.22k vs 1.11k at 1, 3.13k vs 3.15k at 4).

## 2.2: multi-core serving (`4b60260`)

- `Pursc.HTTP.serve` runs one worker process per core (`PURSC_WORKERS`, default the core count, at most 64). The port is bound once per worker with SO_REUSEPORT before the first fork, so the kernel spreads connections over the workers with no dispatcher. Each worker is the 2.1 server on its own heap, so RC stays non-atomic and the generated fast paths are unchanged.
- Children die with the parent (`PR_SET_PDEATHSIG`). The parent forwards SIGINT and SIGTERM, reaps its children, and stops the server with status 1 when a worker crashes, logging which one. `PURSC_WORKERS=1` forks nothing.
- `PURSC_MAX_REQUESTS` counts per worker, and `--checked` prints one stats line per process, tagged with its pid. `server-test.sh` now runs 1 and 4 workers.
- `load-bench.sh` runs pursc with 1 and 4 workers, and the same program on Node with 1 and 4 `node:cluster` workers (`HTTP.js` reads `PURSC_WORKERS`). It reports CPU and RSS summed over each process tree, plus PSS.
- `/work` at 50 connections: 5,253 req/s with 4 workers, against 1,851 with one, 2.8 times. Node with 4 workers gets 2.3 times its single process.
- `/` is capped by wrk on two cores. With wrk on four cores, 4 workers reach 77,712 req/s against 50,159 for one.

## 2.1: HTTP server (`fc72dd4`)

- Added `Pursc.HTTP.serve`, served by hyper on a single-threaded tokio runtime inside `pursrt`.
- Added `examples/server` (`/` and `/work`), plus `scripts/server-test.sh` and `scripts/load-bench.sh`.
- `/` at 50 connections: 56,570 req/s at 2–3 MB. The same program on Node does 29,567 req/s at 69–101 MB, and purust 1,098 req/s.
- `/work`: 2,055 req/s against Node's 689. At 200 connections, p99 is 5.7 ms against Node's 463 ms.
- The hello binary didn't grow (0.37 MB) because `--gc-sections` drops hyper. The server binary is 0.78 MB.

## 1.5b: arrays and performance (`43a0955`)

- **Arrays:** literals, patterns, `show`, `==`, `compare`, `map`, `>>=`, `<>`.
- **Local functions** are lifted to top-level functions, so their self tail calls become loops. ListOps went from 2.21 s / 703 MB to 0.38 s / 63 MB.
- **Inline record access** with a per-label slot hint. Records went from 3.98 s to 1.02 s, on par with Node.
- **`<>`** appends in place to a unique left string, with doubling capacity.
- `scripts/bench-suite.sh` now runs all six programs against Node, median of 3, with outputs diffed and leaks checked.

## 1.5a: the benchmark programs compile (`fb8ed74`)

- The six original benchmark programs compile unmodified through `lists`, `maybe` and `ordered-collections`, and match Node.
- Added a unique record update in place. Records went from 6.3 s to 3.9 s.

## 1.4: the real Prelude (`a91ba23`)

- Whole-program loading, with only code reachable from `main` compiled.
- One foreign table for primops and runtime functions. The hand-written Prelude special cases are gone.
- Known dictionaries are specialized away, and small functions inlined. Fib's and RBTree's inner loops are still pure primops.
- `Effect` became real thunks, inlined when run directly.
- Tests were rewritten in idiomatic Prelude style across two modules: 116 lines matching Node.

## 1.3: strings and constants (`6d7cc7c`)

- UTF-8 strings: `<>`, comparisons, `show` matching JS byte for byte, and literal patterns.
- Constant data is emitted as static data, and other top-level constants run once before `main`. Both are immortal (rc 2^30).

## 1.2: records and type classes (`b9d36d7`)

- Records: literals, access, update, and patterns.
- User type classes with superclasses and constrained instances. A known instance's method is a direct call.

## 1.1: closures (`aeb8c53`)

- Lambdas, partial application and over-application, higher-order functions, and local recursive functions.

## 0: spike (`97255e7`)

- CoreFn to Native IR to Perceus RC to a Cranelift object, linked with `cc`, against the Rust runtime `pursrt`.
- Ints, Booleans, ADTs, `case`/guards/`let`, and `log`.
- RBTree went from 4.77 s to about 1.2 s once the reference-counting pass was rewritten for precise drops, borrowing and reuse.
- fib 35: 0.25 s / 2.4 MB, against Node's 0.45 s / 59 MB. A compile takes about 20 ms plus linking.
