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
| [crates/pursc/src/lower.rs](crates/pursc/src/lower.rs) | AST → Native IR. Lowers only declarations reachable from `main`; resolves methods of known instances, specializes functions on known dictionaries, inlines small leaf functions; the foreign table; ANF, saturated direct calls, local functions lifted to direct calls, closures and partial application, pattern matching → tests + join points |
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
scripts/bench-suite.sh        # six benchmark programs: pursc vs Node, median of 3 time and RSS
```

Flags: `--time` (phase timings), `--dump-ir` (IR after the rc pass), `--checked` (all allocation through the runtime so `PURSC_STATS=1` reports exact live cells at exit).

## How it works

- **Values** are one 64-bit word. Odd = immediate (`Int n` is `n<<1|1`, Booleans, nullary constructors, record labels); even = pointer to a heap cell `[rc:u32 | tag:u16 | nfields:u16][fields…]`.
- **Strings** are UTF-8 cells tagged `0xFFFD`: `[header][byte length][capacity][bytes…]`. `<>` consumes its left operand: a unique left string with room is extended in place, and otherwise the result gets double the room, so repeated appends are linear. Comparisons and `show` borrow their arguments. Comparison is by UTF-8 bytes, which is code point order. JS compares UTF-16 code units, so the two differ only between astral characters and U+E000–U+FFFF.
- **Arrays** are cells tagged `0xFFFC`: `[header][length, raw][elements…]`. Literals, the `[]`, `[x]`, `[x, y]` patterns (a length test, then borrowed elements), `map`, `>>=`, `<>`, `show`, `==` and `compare` (the Prelude's `ordArrayImpl` runs the element delta callback) are runtime calls. Callbacks borrow their function and receive owned arguments.
- **Records** are cells tagged `0xFFFE` holding `[label, value]` pairs, labels as immediates. The reference counter skips immediates, so no record-specific drop code exists. An accessor probes the slot where its label was last found (a per-label hint table, `HINTS`), and otherwise scans the pairs inline; an update of a unique record writes in place and copies a shared one. A dictionary of a known instance has its methods lifted to top-level functions, so a method call on a known instance is a direct call.
- **Int semantics** follow PureScript: 32-bit wrapping, Euclidean `div`/`mod`, division by zero is 0.
- **No GC.** The rc pass decides every increment and decrement at compile time: values die at their last use, fields read during pattern matching are borrowed (failed alternatives cost nothing), a dying unique cell hands its fields over without touching their counts, and its memory is reused by the next same-sized constructor. A borrowed field of a cell that dies without drop specialization (arrays) is duplicated before the cell is released.
- **Closures** are cells tagged `0xFFFF`: `[header][code address, not refcounted][captured values…]`. Every function value takes one argument at a time: a lambda's code receives its environment borrowed and the argument owned, and `rt_apply` calls an unknown function, then releases the closure. Captured values are duplicated when a closure is built, read as borrowed fields inside its body, and duplicated again when returned or stored. Partial application of a top-level function or constructor builds a closure over a generated stage function.
- **Local functions** (`let`/`where`) are lifted to declarations of their own: their free locals are passed first as parameters, so a saturated call is a direct call, and a self tail call is a loop. A lifted function used as a value is a closure over those captured values. Recursion in local functions therefore runs in constant stack, as it does in the purs JS output.
- **The real Prelude** is compiled like user code. Foreign imports go through one table in `lower.rs` (`foreign`): each maps to a primop or a runtime function; a reachable foreign that is not in the table is a compile error naming it, unreachable ones are ignored. Dictionary arguments that are known at compile time are resolved: a method of a known instance becomes the instance's function, and a function taking dictionaries is specialized on them (`Data.Ord.lessThan<Data.Ord.ordInt>`). One performance special case: the specializations of `<`, `<=`, `>`, `>=`, `max`, `min` on `Int` and `/=` on `Int` are in the foreign table as single compare instructions, because the Prelude's generic versions build an `Ordering` and branch on it, which doubled `fib`'s time.
- **`Effect a`** is a closure run by applying it to `unit`; `pureE`, `bindE`, `untilE`, `whileE`, `forE` and `log` build such closures in the runtime. Where an effect is run directly (`main`, and `do` blocks inside it), binds, `pure` and `log` are compiled to straight-line code, so no closures are built. Effects elsewhere (functions returning `Effect`, `when`, `for_`) are ordinary values.
- **Tail calls** to the same function, top-level or lifted local, become loops; other recursion runs on a 1 GB lazily committed stack.

## Supported subset

Several modules, the real Prelude included · top-level functions (saturated direct calls, partial and over-application, passing them as values) · lambdas capturing their free variables · local `let`/`where` functions, self-recursive ones included, as direct calls and loops · closures stored in ADT fields and returned from functions · Prelude classes and user instances of them (`Show`, `Eq`, `Ord`, `Functor`, `Semigroup`, …), derived `Eq`, `Ord` and `Functor`, `$`, `#`, `<<<`, `<$>`, `compare`, `max`/`min` · `Int` and `Boolean` · records (literals, accessors, updates, patterns) · arrays (literals, patterns, `show`, `==`, `compare`, `map`, `>>=`, `<>`) · strings: literals, `log`, `<>`, `==`/`/=`, `compare`/`<`/…, `show` on `String` and `Int`, literal patterns · top-level constants as static data or evaluated once · type classes with superclasses and constrained instances, a known instance's methods resolved at compile time · ADTs and nested patterns, literals, guards, `let`, `case`, `if` · `Effect`: `do`, `pure`, `when`/`unless`, `*>`, `forE`, `log`/`logShow`, effects returned from functions.

Not yet: mutually recursive local functions, `Char`, `Number`, `Array` functions beyond the Prelude's instances (`foldr`, `length` from `Data.Array`), foreigns outside the table (`warn`, `Effect.Uncurried`, …), `Aff`, string functions that depend on UTF-16 (`length`, `charAt`, …). Unsupported code fails at compile time with a message naming the construct.

## Results (fah-void, 8 cores)

`scripts/bench-suite.sh`, median of 3 runs, wall time and peak RSS. Node runs the purs JS output with `node --stack-size=65500`. purust is the Rust-source route, from its own results file, medians of 5.

| program | pursc | Node | purust |
|---|---|---|---|
| Hello | 0.01 s, 3 MB | 0.12 s, 52 MB | 0.00 s, 7 MB |
| Fib 32 | 0.09 s, 3 MB | 0.19 s, 57 MB | 0.02 s, 7 MB |
| ListOps | **0.38 s, 63 MB** | 2.10 s, 451 MB | 0.71 s, 448 MB |
| MapBench | **2.15 s, 20 MB** | 2.25 s, 231 MB | 3.03 s, 39 MB |
| RBTree | 1.12 s, 47 MB | 4.66 s, 244 MB | **0.70 s, 67 MB** |
| Records | **1.02 s, 3 MB** | 1.07 s, 60 MB | 3.67 s, 7 MB |

Before this round, pursc had Records at 3.98 s, ListOps at 2.21 s and 703 MB, and MapBench at 2.28 s. Hello, Fib and RBTree were unchanged within noise (Fib re-timed at 0.05 s).

Compiling Records takes about 40 ms plus 0.2 s to link; the 400-line test program takes about 0.5 s, mostly Cranelift codegen. The Rust-source route takes seconds to minutes for the same programs.

## What the numbers say

Local recursion was the largest loss: the list benchmark recursed through `rt_apply` and grew the stack to hundreds of megabytes, and lifting local functions to loops cut its time by about 6× and its memory by 11×. Records were paying a runtime call and a label scan per field access, which an inline probe removed. The tree benchmark is the one place purust still leads: its cost is typed, unboxed integers and cell reuse across calls, the first two items below.

Remaining work, in order of payoff:

1. **Typed, unboxed values** (DESIGN §4–5): every Int is tagged and every field is checked for "is pointer" before refcounting.
2. **Reuse across calls**: `ins` frees a cell and `balance` allocates one; inlining small functions lets the reuse pass connect them.
3. **Borrowed parameters** (Lean-style inference) to remove dup/drop on read-only arguments.
4. **LLVM for release builds**; Cranelift is tuned for compile speed.
