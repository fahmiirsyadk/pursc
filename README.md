# pursc: PureScript → native binary (stage 0 spike)

`pursc` is a compiler written in Rust that turns PureScript into a native executable **without generating Rust source**: CoreFn in, Cranelift machine code out, linked against a small prebuilt runtime. It is the stage 0 spike of the design doc (`purs-native/DESIGN.md` in Capy Drive), built to test two claims: compiles take milliseconds, not minutes, and Perceus-style reference counting gives a small, steady memory footprint.

## Pipeline

```mermaid
flowchart LR
  A[.purs] -->|purs 0.15| B[corefn.json of Main + every imported module]
  B --> C[lower: from main only, resolve known dictionaries, foreigns → primops, ANF, match → tests + joins]
  C --> D[rc: dup/drop, borrowed fields, drop spec, reuse]
  D --> E[codegen: Cranelift → .o]
  E -->|cc| F[native binary]
  R[pursrt: Rust staticlib, built once] --> F
```

| File | Role |
|---|---|
| [crates/pursc/src/corefn.rs](crates/pursc/src/corefn.rs) | Loads `output/<Module>/corefn.json` for Main and its imports, dependencies first; CoreFn JSON → AST with module-qualified globals |
| [crates/pursc/src/lower.rs](crates/pursc/src/lower.rs) | AST → Native IR. Lowers only declarations reachable from `main`; resolves methods of known instances, specializes functions on known dictionaries, inlines small leaf functions; the foreign table; ANF, saturated direct calls, closures and partial application, pattern matching → tests + join points |
| [crates/pursc/src/rc.rs](crates/pursc/src/rc.rs) | Perceus pass: precise dup/drop, borrowed fields, drop specialization, cell reuse |
| [crates/pursc/src/codegen.rs](crates/pursc/src/codegen.rs) | Native IR → Cranelift → object file; inline refcount and free-list fast paths |
| [crates/pursrt/src/lib.rs](crates/pursrt/src/lib.rs) | Runtime: allocator, refcount slow paths, strings, `Effect` foreigns, printing, 1 GB-stack main thread |

## Quick start

Needs `cargo`, `cc`, and for the examples `purs` 0.15 + `spago` (+ `node` for the reference run).

```bash
cargo build --release
cd examples && spago build && cd ..
target/release/pursc examples/output/RBTree/corefn.json -o rbtree --time
./rbtree                      # 1000000
scripts/test.sh               # output must match Node; --checked build must leak 0 cells
scripts/bench.sh              # pursc vs Node: time and peak RSS
```

Flags: `--time` (phase timings), `--dump-ir` (IR after the rc pass), `--checked` (all allocation through the runtime so `PURSC_STATS=1` reports exact live cells at exit).

## How it works

- **Values** are one 64-bit word. Odd = immediate (`Int n` is `n<<1|1`, Booleans, nullary constructors, record labels); even = pointer to a heap cell `[rc:u32 | tag:u16 | nfields:u16][fields…]`.
- **Strings** are UTF-8 cells tagged `0xFFFD`: `[header][byte length, raw][bytes…]`. `<>`, `show`, and comparisons are runtime calls that borrow their arguments. Comparison is by UTF-8 bytes, which is code point order. JS compares UTF-16 code units, so the two differ only between astral characters and U+E000–U+FFFF.
- **Top-level constants** built only from literals, constructors, records, strings, and top-level functions are static data in the object file. Other constants are evaluated once, eagerly, before `main` in declaration order, as JS module initialization does. Both are immortal: their reference count starts at 2³⁰, so it never comes down to 1, and inc/dec need no extra check. A reference to one is borrowed, so reading it costs nothing until it is stored or returned. With `PURSC_STATS=1`, cells kept alive by constants are reported as `immortal` and excluded from `live at exit`.
- **Records** are cells tagged `0xFFFE` holding `[label, value]` pairs, labels as immediates. The reference counter skips immediates, so no record-specific drop code exists. An accessor scans the labels at runtime (`rt_select`), and an update copies the record and replaces the field (`rt_copy`, `rt_set`), so the original stays intact. A dictionary of a known instance has its methods lifted to top-level functions, so a method call on a known instance is a direct call.
- **Int semantics** follow PureScript: 32-bit wrapping, Euclidean `div`/`mod`, division by zero is 0.
- **No GC.** The rc pass decides every increment and decrement at compile time: values die at their last use, fields read during pattern matching are borrowed (failed alternatives cost nothing), a dying unique cell hands its fields over without touching their counts, and its memory is reused by the next same-sized constructor.
- **Closures** are cells tagged `0xFFFF`: `[header][code address, not refcounted][captured values…]`. Every function value takes one argument at a time: a lambda's code receives its environment borrowed and the argument owned, and `rt_apply` calls an unknown function, then releases the closure. Captured values are duplicated when a closure is built, read as borrowed fields inside its body, and duplicated again when returned or stored. Partial application of a top-level function or constructor builds a closure over a generated stage function; a local `let`/`where` function captures its free variables, and a self-reference inside its own body reads the environment instead of capturing itself, so there are no reference cycles.
- **The real Prelude** is compiled like user code. Foreign imports go through one table in `lower.rs` (`foreign`): each maps to a primop or a runtime function; a reachable foreign that is not in the table is a compile error naming it, unreachable ones are ignored. Dictionary arguments that are known at compile time are resolved: a method of a known instance becomes the instance's function, and a function taking dictionaries is specialized on them (`Data.Ord.lessThan<Data.Ord.ordInt>`). One performance special case: the specializations of `<`, `<=`, `>`, `>=`, `max`, `min` on `Int` and `/=` on `Int` are in the foreign table as single compare instructions, because the Prelude's generic versions build an `Ordering` and branch on it, which doubled `fib`'s time.
- **`Effect a`** is a closure run by applying it to `unit`; `pureE`, `bindE`, `untilE`, `whileE`, `forE` and `log` build such closures in the runtime. Where an effect is run directly (`main`, and `do` blocks inside it), binds, `pure` and `log` are compiled to straight-line code, so no closures are built. Effects elsewhere (functions returning `Effect`, `when`, `for_`) are ordinary values.
- **Tail calls** to the same function become loops; other recursion runs on a 1 GB lazily committed stack.

## Supported subset

Several modules, the real Prelude included · top-level functions (saturated direct calls, partial and over-application, passing them as values) · lambdas capturing their free variables · local `let`/`where` functions, including self-recursive ones · closures stored in ADT fields and returned from functions · Prelude classes and user instances of them (`Show`, `Eq`, `Ord`, `Functor`, `Semigroup`, …), derived `Eq`, `Ord` and `Functor`, `$`, `#`, `<<<`, `<$>`, `compare`, `max`/`min` · `Int` and `Boolean` · records (literals, accessors, updates, patterns) · strings: literals, `log`, `<>`, `==`/`/=`, `compare`/`<`/…, `show` on `String` and `Int`, literal patterns · top-level constants as static data or evaluated once · type classes with superclasses and constrained instances, a known instance's methods resolved at compile time · ADTs and nested patterns, literals, guards, `let`, `case`, `if` · `Effect`: `do`, `pure`, `when`/`unless`, `*>`, `forE`, `log`/`logShow`, effects returned from functions.

Not yet: mutually recursive local functions, self tail-call loops for local functions (they recurse through `rt_apply`), in-place reuse of record cells on update, string functions that depend on UTF-16 (`length`, `charAt`, …, which need `Data.String` imports anyway), `Char`, `Number`, arrays (and the Prelude's array instances), foreigns outside the table (`warn`, `Effect.Uncurried`, …), `Aff`. Unsupported code fails at compile time with a message naming the construct.

## Results (fah-void, 8 cores, load average ≈ 6)

| | pursc | purust (Rust source + cargo) | Node, `purs-backend-es` |
|---|---|---|---|
| Red-black tree, 1M inserts | 1.1–1.6 s, **49 MB** | **0.64–1.05 s**, 68 MB | 3.5–4.0 s, 256 MB |
| `fib 35` | **0.25–0.29 s, 2.4 MB** | | 0.45 s, 59 MB |
| Compile, after `purs` | **≈ 30–60 ms + ≈ 0.2 s link** | ≈ 25 s backend + 1–3.5 min cargo | < 1 s |
| Binary size (stripped) | **≈ 0.36 MB** | ≈ 0.8 MB | needs Node |

`scripts/test.sh` passes: all 116 output lines of `Tests.purs` match Node byte for byte, and the checked build ends with 0 live cells. Node needs `--stack-size` and `ulimit -s unlimited` for the 100,000-element list test that the native binary runs as is.

## What the numbers say

Build time and memory claims hold already: compiles are hundreds of times faster than the Rust-source route, 5× less memory than Node, and 28% less than purust. Throughput beats Node 3× but trails purust about 1.7× on the tree benchmark. The gap is expected at stage 0 and maps to known work, in order of payoff:

1. **Typed, unboxed values** (DESIGN §4–5): today every Int is tagged and every field is checked for "is pointer" before refcounting.
2. **Reuse across calls**: `ins` frees a cell and `balance` allocates one; inlining small functions lets the reuse pass connect them.
3. **Borrowed parameters** (Lean-style inference) to remove dup/drop on read-only arguments.
4. **LLVM for release builds**; Cranelift is tuned for compile speed.
