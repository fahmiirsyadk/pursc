# How pursc works

```mermaid
flowchart LR
  A[.purs] -->|purs 0.15| B[corefn.json for Main and every import]
  B --> C[corefn.rs: load and parse]
  C --> D[lower.rs: reachable code only, resolve dictionaries, foreigns, ANF]
  D --> E[rc.rs: Perceus reference counting]
  E --> F[codegen.rs: Cranelift object]
  F -->|cc, --gc-sections, -s| G[native binary]
  R[pursrt: Rust staticlib, built once] --> G
```

`purs` stays the frontend: it handles parsing, type checking and CoreFn output. Everything after that is about 2,700 lines of Rust in two crates:

| Crate / file | Job |
|---|---|
| [pursc/src/corefn.rs](../crates/pursc/src/corefn.rs) | Loads `output/<Module>/corefn.json` for Main and its imports, dependencies first. Turns JSON into an AST with module-qualified names and erases newtypes. |
| [pursc/src/lower.rs](../crates/pursc/src/lower.rs) | Turns the AST into Native IR. Details below. |
| [pursc/src/rc.rs](../crates/pursc/src/rc.rs) | Inserts every reference count increment and decrement at compile time. |
| [pursc/src/codegen.rs](../crates/pursc/src/codegen.rs) | Emits a Cranelift object. Allocation, refcounting and record access are inline machine code. |
| [pursrt/src/lib.rs](../crates/pursrt/src/lib.rs) | The runtime: free-list allocator, refcount slow paths, strings, arrays, `Effect` foreigns, and a 1 GB-stack main thread. |
| [pursrt/src/http.rs](../crates/pursrt/src/http.rs) | `Pursc.HTTP.serve`: hyper and tokio, one process per worker. |

## Lowering

What `lower.rs` does, in order:

1. **Lowers only what `main` reaches.** Prelude is about 2 MB of CoreFn, but unused declarations and foreigns cost nothing and are never checked.
2. **Removes type class overhead when the instance is known.** That covers most code.
   - A method of a known instance becomes that instance's function, lifted to the top level.
   - A function that takes dictionaries is specialized on them, for example `Data.Ord.max<ordInt>`.
   - Small leaf functions are inlined.
   - So `x < y` on `Int` compiles to one compare instruction, with no dictionary lookup.
3. **Maps foreign imports through one table.** Each foreign becomes either a primop (`intAdd` becomes `Add`) or a runtime function. A reachable foreign that isn't in the table is a compile error naming it.
4. **Compiles functions.**
   - Saturated calls are direct calls, and self tail calls become loops.
   - `let`/`where` functions are lifted to top-level functions, with their free variables as extra parameters.
   - Partial application builds a closure over a generated stage function.
   - Unknown functions are applied one argument at a time through `rt_apply`.
5. **Compiles pattern matching** to tests plus join points, so failing alternatives share code.
6. **Runs `Effect`s inline where it can.** An `Effect` is a closure applied to `unit`. Where one is run directly, as in `main`'s `do` block, binds compile to straight-line code with no closures.
7. **Builds top-level constants once.** Constant data becomes static data in the binary. Every other top-level constant is evaluated once before `main`.

## Values

Every value is one 64-bit word:

- **Odd words are immediates.** `Int n` is `n<<1 | 1`. Booleans, nullary constructors and record labels are immediates too.
- **Even words point to a heap cell** laid out as `[rc:u32 | tag:u16 | nfields:u16][fields…]`.

| Cell | Layout |
|---|---|
| Constructor | tag = constructor index, fields = arguments |
| Closure `0xFFFF` | `[code address][captured values…]` |
| Record `0xFFFE` | `[label, value]` pairs. An accessor first probes the slot where its label was last found, then scans inline. |
| String `0xFFFD` | `[length][capacity][UTF-8 bytes]` |
| Array `0xFFFC` | `[length][elements…]` |

Int semantics follow PureScript: 32-bit wrapping, Euclidean `div`/`mod`, and division by zero gives 0.

## Memory: Perceus reference counting

There is no garbage collector. `rc.rs` places every `dup` and `drop` at compile time:

- A value is dropped right after its last use.
- Fields read in a pattern match are borrowed, so trying alternatives costs nothing.
- When a unique cell dies, its fields move to the new owner without refcount traffic (drop specialization).
- The memory of that dying cell is reused for the next constructor of the same size, so `ins` in a tree rebuilds nodes in place.
- A record update on a unique record writes in place, and `<>` on a unique string appends in place with doubling capacity.
- Static data and top-level constants get a reference count of 2^30. They never reach zero, so the inline fast path needs no special check for them.

`--checked` builds count every cell, and every test script requires 0 live cells at exit. This is how each milestone proved it leaks nothing.

## HTTP server

```purescript
type Request  = { method :: String, path :: String, body :: String }
type Response = { status :: Int, headers :: Array { name :: String, value :: String }, body :: String }
foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit
```

`serve` is a foreign op. Each worker runs hyper's HTTP/1 server on its own single-threaded tokio runtime, on the program's own thread. Reference counts and the allocator aren't thread-safe, so PureScript values only ever exist on that thread of one process, and no value is held across an `await`.

For each request, the runtime:
1. reads the request in full;
2. builds the request record;
3. applies the handler and runs the effect it returns;
4. copies out the status, headers and body;
5. releases the response record before writing the reply.

The compiler passes the seven record labels the runtime needs as arguments to the op, so the runtime keeps no label table.

### Workers

With `PURSC_WORKERS` = N (default: one per core, at most 64), `serve` binds N listeners on 127.0.0.1 with SO_REUSEPORT and forks N-1 children before any tokio runtime exists. Each process then serves its own listener, so the kernel spreads new connections across the workers by hash and no user-space dispatcher is involved. Forking from the program's thread is safe because that thread is the only one that allocates or prints, and the main thread only waits in join, so no lock is held by a thread the child lacks. A child inherits the CAFs and static data copy-on-write, and it counts only its own cells for `--checked`.

- **Supervision.** A child sets `PR_SET_PDEATHSIG` to SIGTERM and exits at once if its parent is already gone. The parent reaps children on a watcher thread. A child that exits with status 0 is finished. Any other exit is logged to stderr and stops the server with status 1, which takes the other workers down with it. The server exits rather than restarting the worker, so a crash is not hidden behind a healthy-looking server.
- **Shutdown.** SIGINT and SIGTERM go to every child, the parent waits for them, and it exits with 128 plus the signal number.
- **Requests.** `PURSC_MAX_REQUESTS` counts per worker. The last answer of each worker closes its connection, and the parent exits once every worker has answered its share. Each process prints one `--checked` stats line tagged with its pid.
- **One worker.** `PURSC_WORKERS=1` forks nothing and sets no SO_REUSEPORT, so the server is the single process it was before. Non-Linux builds always run one worker.

The same `Server.purs` also runs on Node through a small `HTTP.js`, so the load test compares one program on two backends. With `PURSC_WORKERS` set, `HTTP.js` runs the same number of workers through `node:cluster`. hyper and tokio sit in the runtime library, and `--gc-sections` drops them from programs that never call `serve`.

## Why it's fast and small

- **No VM and no GC heap.** Memory use is the live data plus the allocator's free lists. The server sits at 2–3 MB, where Node uses 70–100 MB.
- **Type class dictionaries vanish at compile time** when instances are known, so hot loops are plain machine code.
- **In-place reuse** turns persistent-data-structure updates into mutation whenever the value is unique.
- **The compiler goes straight to machine code**, so a build is milliseconds of compiler work plus about 0.2 s of linking. The Rust-source route took 1–3.5 minutes of cargo.

## Known gaps

- **Ints are tagged and fields untyped.** Every refcount checks whether the word is a pointer. Typed, unboxed values are the fix, and would close the 1.7x gap with purust on RBTree.
- **Workers share nothing.** Each worker is single-threaded and synchronous with its own heap, so any state a handler keeps lives in one process. Next steps are `Aff` on tokio, then a shared-state design if a server needs one.
- **Cranelift only.** An LLVM release mode is planned.
