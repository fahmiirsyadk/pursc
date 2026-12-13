# How pursc works

```mermaid
flowchart LR
  A[.purs] -->|purs 0.15| B[corefn.json for Main and every import]
  B --> C[corefn.rs: load and parse]
  C --> D[lower/: reachable code only, resolve dictionaries, foreigns, ANF]
  D --> E[rc.rs: Perceus reference counting]
  E --> F[codegen.rs: Cranelift object]
  F -->|cc, --gc-sections, -s| G[native binary]
  R[libpursrt.a: pursrt with pursrt-ext inside, built once] --> G
```

`purs` stays the frontend: it handles parsing, type checking and CoreFn output. Everything after that is about 30,000 lines of Rust in three crates:

| Crate / file | Job |
|---|---|
| [pursc/src/corefn.rs](../crates/pursc/src/corefn.rs) | Loads `output/<Module>/corefn.json` for Main and its imports, dependencies first. Turns JSON into an AST with module-qualified names and erases newtypes. |
| [pursc/src/ir.rs](../crates/pursc/src/ir.rs) | The Native IR that every later pass reads and rewrites: terms, primitive ops with what each one does (arity, allocation, unwinding), static data. |
| [pursc/src/lower/](../crates/pursc/src/lower/) | Turns the AST into Native IR. Details below. `mod.rs` drives it and does ANF and calls, `specialize.rs` resolves dictionaries, specializes and inlines, `pattern.rs` compiles pattern matching, and `expr.rs` holds the expression utilities they share. |
| [pursc/src/repr.rs](../crates/pursc/src/repr.rs) | Representation analysis: which values are always immediates, and which are always Ints. |
| [pursc/src/rc.rs](../crates/pursc/src/rc.rs) | Inserts every reference count increment and decrement at compile time, and infers which parameters are borrowed. |
| [pursc/src/codegen.rs](../crates/pursc/src/codegen.rs) | Emits a Cranelift object for the host or for `--target` (`x86_64` and `aarch64`, ELF and arm64 Mach-O). Allocation, refcounting and record access are inline machine code. |
| [pursc/src/eh.rs](../crates/pursc/src/eh.rs) | Writes `.eh_frame` for the generated code, with the personality and LSDAs of functions that have cleanup pads. |
| [pursc/src/foreign/](../crates/pursc/src/foreign/) | The foreign imports, one file per area: `core` (Booleans, coercions, shims), `number`, `string`, `array`, `effect`, `aff` (Aff, exceptions, `Partial`), `object` (`Foreign.Object`), `json` (`argonaut-core`), `node`, `buffer`, `fs`, `http`. `mod.rs` chains them in `lookup`, and each runtime import is a `Foreign` entry in its area: name, symbol and arity, plus whether the call passes the program's label table after the arguments, the argument it consumes, and whether it reads records the compiler cannot see. |
| [crates/registry.rs](../crates/registry.rs) | Every heap tag and every record label whose number the runtime reads, shared by all three crates through `include!`, with compile-time checks that no tag or label repeats. |
| [pursrt/src/lib.rs](../crates/pursrt/src/lib.rs) | The runtime: free-list allocator, refcount slow paths, entry point and a 1 GB-stack main thread. |
| [pursrt/src/string.rs](../crates/pursrt/src/string.rs), [array.rs](../crates/pursrt/src/array.rs), [number.rs](../crates/pursrt/src/number.rs), [effect.rs](../crates/pursrt/src/effect.rs), [aff.rs](../crates/pursrt/src/aff.rs), [date.rs](../crates/pursrt/src/date.rs), [object.rs](../crates/pursrt/src/object.rs), [json.rs](../crates/pursrt/src/json.rs) | The language's own foreigns: Latin-1 (`STR`) / UTF-16 (`WSTR`) strings, arrays, Int and Number, `Effect` with console output, `Aff` with its fiber run loop, event loop and timers, `Data.Date`/`Data.DateTime` calendar arithmetic, `Foreign.Object` (`OBJ`/`STO`), and `argonaut-core` JSON. |
| [pursrt/src/abi.rs](../crates/pursrt/src/abi.rs) | The C ABI the external libraries build on, and nothing else new. |
| [pursrt-ext/src/sys.rs](../crates/pursrt-ext/src/sys.rs) | The same ABI, declared by hand: the external library depends on no Rust crate of the core. |
| [pursrt-ext/src/](../crates/pursrt-ext/src/) | The libraries a program links only when it uses them: `node` (path, process, `EventEmitter`), `buffer`, `fs`, `stream` (file streams), `io` (`Pursc.IO`) and `http`. |

## Libraries

One static library, `libpursrt.a`, which every program links. It is built from two crates that share one copy of `std` and `tokio`.

- **`pursrt`** is the language: cells and reference counting, closures, numbers, strings, arrays, records, ADTs,
  dictionaries, `Effect`, `Aff`, nullable, lazy, `Foreign.Object` and `argonaut-core` JSON. Every program links it.
- **`pursrt-ext`** is everything Node-shaped plus the native IO surface: `path`, `process`, `buffer`, `fs`, `EventEmitter` and the file streams, `Pursc.IO` and `Pursc.HTTP`. It is an rlib that `pursrt` links with `extern crate`, so it adds no second archive. Only the code a program reaches survives `--gc-sections`.

The boundary between the two is still the C ABI, not a Rust dependency. `pursrt-ext` declares the core functions it calls in its own
`sys.rs` (`rt_alloc`, `rt_apply`/`rt_apply2`, `rt_inc`/`rt_dec`, `rt_tag`/`rt_fields`/`rt_field`, `rt_elems`, `rt_new_str`/
`rt_utf8`, `rt_effect`/`rt_cap`, `rt_uncaught`, the event loop's `rt_spawn`/`rt_block_on`), and `pursrt/src/abi.rs`
exports exactly those. Because both crates link into one archive, each symbol is defined once and `std` and `tokio` exist once,
so a socket or timer that `pursrt-ext` creates is polled by the event loop in `pursrt`. A library written in C or Zig could
provide foreigns the same way.

The foreign tables list each import's symbol and arity; `Op::Ext` indexes that flat list, and codegen does not depend on the library.

Projects can also supply their own `.c`, `.o`, or `.a` FFI libraries through `package.ffi` in `spago.yaml` (or `--ffi`). Reachable user foreigns lower to `Op::UserExt`, link against the C ABI declared in `include/pursc.h`, and unused libraries are skipped at link time.

## Lowering

What `lower/` does, in order:

1. **Lowers only what `main` reaches.** Prelude is about 2 MB of CoreFn, but unused declarations and foreigns cost nothing and are never checked.
2. **Removes type class overhead when the instance is known.** That covers most code.
   - A method of a known instance becomes that instance's function, lifted to the top level.
   - A function that takes dictionaries is specialized on them, for example `Data.Ord.max<ordInt>`.
   - Small leaf functions are inlined at saturated calls, up to 120 nodes (`INLINE_NODES`). So `balance` is inlined into `ins`, and the matched cell that `ins` consumes is reused for the cell `balance` builds.
   - A spine whose head is a lambda is beta-reduced with the arguments that are closed or a local the body cannot capture, so the rest of the arguments apply to the body rather than one at a time to a closure.
   - A nested instance's dictionary, `Tag (List a)` built from `Tag a`, needs no lookup either: a dictionary is a lambda value, so the method applied to it is beta-reduced at the call.
   - A nullary constructor is an immediate at every use, including a partially applied one.
   - So `x < y` on `Int` compiles to one compare instruction, with no dictionary lookup.
3. **Maps foreign imports through `foreign/`.** `foreign::lookup` asks the runtime imports first, then each area's `foreign` function. Each foreign becomes either a primop (`intAdd` becomes `Add`) or a runtime function. A reachable foreign that no area knows is a compile error naming it, or with `--list-missing` it is listed and lowering goes on.
4. **Compiles functions.**
   - Saturated calls are direct calls, and self tail calls become loops.
   - `let`/`where` functions are lifted to top-level functions, with their free variables as extra parameters.
   - Partial application builds a closure over a generated stage function. A stage that still waits for two or more arguments is a `CLO2` cell (`crates/registry.rs`), which holds a second code address that takes the next two at once.
   - A top-level value whose resolved body is a lambda chain is a function, not a constant, so its calls are direct. This is what makes `unsafeNode = mkFn4 \k v l r -> ...` in the ordered-collections maps a real four-argument function instead of a CAF holding a closure that every call has to run through `rt_apply`.
   - Unknown functions are applied two arguments at a time through `rt_apply2`, and an odd last one through `rt_apply`. `rt_apply2` enters a `CLO2` closure's two-argument code directly; any other closure takes one argument at a time, with the partial application in between. A lambda of two or more arguments in a value (`\a b -> ...`) is lifted to a function of its captured values and its arguments, and the value is that function's first stage, so it is a `CLO2` too. `opt.rs` calls the two-argument code directly when the closure is a static one. The runtime's own callbacks (array folds, sorts and zips, `Foreign.Object` folds, `Effect` bind, and the IO completions in `pursrt-ext`) use `rt_apply2` as well.
5. **Compiles pattern matching** to a decision tree over the scrutinees, Maranget style. Each test on a path runs once: a constructor already ruled out on the path is not tested again, and the last constructor of a type is not tested at all. Every clause body is a join point that loads its own bindings from the scrutinees, so bodies are never duplicated. A guard that fails jumps to a tree over the remaining clauses. A join point that is jumped to once is inlined at that jump. If the tree would exceed 16 nodes per clause, `case` falls back to testing the clauses one by one.
6. **Runs `Effect`s inline where it can.** An `Effect` is a closure applied to `unit`. Where one is run directly, as in `main`'s `do` block, binds compile to straight-line code with no closures.
7. **Builds top-level constants once.** Constant data becomes static data in the binary. Every other top-level value that is not a function is evaluated once before `main`.

## Values

Every value is one 64-bit word:

- **Odd words are immediates.** `Int n` is `n<<1 | 1`. Booleans, nullary constructors and record labels are immediates too.
- **Even words point to a heap cell** laid out as `[rc:u32 | tag:u16 | nfields:u16][fields…]`.

| Cell | Layout |
|---|---|
| Constructor | tag = constructor index, fields = arguments. A type with one constructor and one field has no cell at all: the constructor is its field, and a pattern on it binds the scrutinee. |
| Closure `0xFFFF` | `[code address][captured values…]` |
| Closure `0xFFF6` (`CLO2`) | `[code address][two-argument code address][captured values…]`, for a closure still missing two or more arguments |
| Record `0xFFFE` | `[label, value]` pairs. An accessor first probes the slot where its label was last found, then scans inline. |
| String `0xFFFD` / `0xFFFB` | `[length][capacity][units…]` (`STR` = one-byte Latin-1, `WSTR` = UTF-16 code units) |
| Array `0xFFFC` | `[length][elements…]` |
| Number `0xFFD0` | `[f64 bits]`, raw, never counted |
| Error `0xFFD1` | `[message string]` |
| Aff nodes `0xFFE0`–`0xFFED`, fiber `0xFFD2` | see Aff below |

Int semantics follow PureScript: 32-bit wrapping, Euclidean `div`/`mod`, and division by zero gives 0.

### Representation analysis

`repr.rs` runs on the lowered IR before reference counting. It finds two sets of variables, with no type information from `purs`:

- **Scalars.** A variable is scalar when no pointer can reach it. Every value is an immediate, so it needs no reference counting.
- **Ints.** A variable is an Int when only Int sources reach it, so codegen keeps it untagged in a register.

Flow runs along edges: from arguments to parameters, from returns to call results, from constructor arguments to the field of that constructor, and from matched fields to the variables that read them. Constructor fields are keyed by (tag, arity, index) over the whole program, so a field is scalar only if every allocation stores a scalar there. Allocations, closures, records, statics, globals, unknown calls and foreign results are pointer sources. Int literals (`Rhs::Int`), `+ - * / mod` results are Int sources, and booleans, nullary constructors and unit are non-Int immediates. A value read from a constructor field stays tagged, so an Int that is stored and read back costs no conversion.

A comparison used only as a branch condition is never materialized: `if x < y` branches on the compare's own flags, so no tag, no shift and no second compare against `true`.

Untagged Ints are tagged where they escape: into a constructor, closure, record, a tagged parameter or return, and the runtime. `Int` comparisons compare the two operands directly, untagged only when both are untagged.

## Memory: Perceus reference counting

There is no garbage collector. `rc.rs` places every `dup` and `drop` at compile time:

- A value is dropped right after its last use.
- Fields read in a pattern match are borrowed, so trying alternatives costs nothing.
- When a unique cell dies, its fields move to the new owner without refcount traffic (drop specialization).
- The memory of that dying cell is reused for the next constructor of the same size, so `ins` in a tree rebuilds nodes in place. A clause body entered through a join point gets its matched cells from the `Cell` marker, which states the shape without a test, so reuse still applies there.
- A record update on a unique record writes in place, and `<>` on a unique string appends in place with doubling capacity.
- Static data and top-level constants get a reference count of 2^30. They never reach zero, so the inline fast path needs no special check for them.
- Scalar variables get no `dup` or `drop`, and a drop specialization skips the scalar fields of a matched cell, so `T color left key right` in a red-black tree only refcounts `left` and `right`.
- **Borrowed parameters.** A parameter is borrowed unless the body consumes it, matches it as a constructor (so its cell can be reused), or a tail call passes to it. Callers keep their reference and release it after the call; the callee neither dups nor drops a borrowed parameter. The inference is a fixpoint over the call graph.

`--checked` builds count every cell, and every test script requires 0 live cells at exit. This is how each milestone proved it leaks nothing. They also count each reuse that happens (`rt_count_reuse`, `reused=` under `PURSC_STATS`).

`--reuse-report` (`reuse.rs`) reads the IR after `rc.rs`, so it reports what the generated code does: per declaration, each `DropSpec` that yields a token and the `AllocAt` sites that take it, each `DropSpec` with no token (freed), and each plain `Alloc`. Tags count from 0 within a type, so lowering records names beside the IR (`Program::names`): the constructor each matched variable was tested against, and the constructors each declaration names.

## Aff

`Effect.Aff` from the `aff` package is compiled unmodified. pursc implements its foreign imports in `aff.rs`, and the
`aff` area of `foreign/` maps each one to a runtime function (its `EXT` table).

- **Representation.** Each constructor of Aff.js (`Pure`, `Throw`, `Catch`, `Sync`, `Async`, `Bind`, `Bracket`, `Fork`)
  is a cell with a reserved tag and the same fields. The machine's internal frames (`CONS`, `RESUME`, `RELEASE`,
  `FINALIZER`, `FINALIZED`, `JOIN`) are cells too. A bracket's record is flattened at creation into its three
  handlers, so the record's labels are read once.
- **Fibers.** A fiber is a `FIBER` cell with 12 fields: status, step, fail, bind stack head and tail, attempts,
  interrupt, bracket depth, join counter and joins, rethrow flag, and run tick. The state lives in the cell, so
  reentrant calls (a fiber killed from inside its own effect) see what Aff.js sees. The PureScript `Fiber` is a record
  of four closures over that cell: `run`, `kill`, `join` and `isSuspended`. The record's labels are registered in
  `crates/registry.rs`, so the runtime can build it without a label table. `onComplete` is not
  part of the record, because nothing reachable reads it.
- **Run loop.** `run` is Aff.js's state machine, ported state by state. It returns when a fiber suspends in an
  `Async`, and it completes when the attempts stack is empty. `Scheduler` is Aff.js's queue: a resumption, or a fiber
  started with `run`, goes through `enqueue`, and nothing nests while the queue drains.
- **Async and the event loop.** One tokio current-thread runtime and `LocalSet` per process (`event_loop`), created
  on first use. `serve` runs on it too, so the server and Aff tasks share one thread and one loop. `Async` gives the
  effect a callback cell; the callback checks the fiber's tick and enqueues the resumption. `delay` and `fetchText`
  spawn tasks that call the callback when they finish. Cancelling a timer sends on a oneshot the task also waits on.
  Aborting the task would leave it pending, and the program would never exit. After `main`, `drive` runs the loop
  until no spawned task is pending, as Node keeps a process alive for its timers.
- **Serving an `Aff`.** `serveAff` runs its handler with `runAffFx` (`rt_run_aff`) instead of `launchAff_` with
  `attempt`. The fiber is a bare `FIBER` cell with no `Fiber` record, and its join callback receives the `Either`, so
  an error becomes a 500 with no `try` cells. A handler that finishes without awaiting runs inside the hyper service
  call: its respond callback leaves the response in the responder table, and the connection takes it with no oneshot.
  A `/` request allocates 23 cells, against 48 before this and 8 for the synchronous `serve`. The join must be
  registered before the fiber runs. A fiber that fails during its first run with no join yet queues an uncaught-error
  check, and a worker that stops before the event loop runs that task leaks its cells.
- **Errors.** `error` is an `ERR` cell holding the message. An error that reaches the top of a fiber, with no join to
  take it, prints `[pursc] uncaught exception` and exits with status 1, as Node does. The exit happens after the
  current turn, so a later join can still take the error.
- **Reference counts.** Runtime code holds owned references in `Own`, which releases on drop. A closure's code receives
  its argument owned, so a code that ignores the argument must release it. That was the one leak found while
  building this, and `--checked` builds catch it.
- **Numbers.** A Number is a boxed f64 cell, not an immediate, so every Int stays a tagged word.
- **Streams & emitters.** `pursrt-ext` implements `Node.EventEmitter` and file streams with the `EMIT` tag (`0xFFB7`), registered in `crates/registry.rs`, and uses `pursrt`'s event loop via `rt_spawn` / `rt_block_on`.

## Files, sockets and the standard streams

`pursrt-ext`'s `fs.rs` implements all of `Node.FS`: `Sync`, `Async`, `Aff`, `Stats`, and the file streams. Both
faces share one `enum Job` — plain Rust data built from the arguments on the program's thread — and one
`fn run`, the only place a file system call happens.

- **`Sync`** runs its job where it is called.
- **`Async`** sends its job to a single file-system thread and gets the result back on the event loop, where it
  becomes a cell and calls the callback. So a slow file never holds the loop, no PureScript value ever crosses a
  thread, and the callbacks arrive in issue order. Node's threadpool interleaves them instead, which is the one
  place the two backends can disagree.
- **`Aff`** is `makeAff` over `Async`, unchanged from the package.

A failure is an `Error` cell: `rt_throw` builds one and throws it, so `catchException`, `try` and Aff's error
channel all see Node's errno text. A file stream is an emitter cell (tag `0xFFB7`) holding a listener array, a kind,
its path and an open descriptor; `Node.EventEmitter` and `Node.Stream` both address that cell, so `pipe` is a copy
of the file on the event loop followed by `finish` on the target and `end` on the source.

`Pursc.IO` and `Pursc.HTTP` are the PureScript halves of these libraries. They live in `lib/pursc-io` and
`lib/pursc-http`, and pursc embeds them (`pkg/builtin.rs`), so a project depends on them by name like any package.

`Pursc.IO` is the surface that is not Node-shaped: `readFile`, `writeFile`, `appendFile`, the directory calls, the
three standard streams and TCP sockets, each an `Aff`. Its foreigns take a result callback and an error callback,
and `Pursc.IO`'s PureScript half turns the pair into `makeAff`, so a failure arrives in Aff's error channel and
nothing unwinds.

## HTTP server

```purescript
type Request  = { method :: String, path :: String, body :: String }
type Response = { status :: Int, headers :: Array { name :: String, value :: String }, body :: String }
foreign import serve :: Int -> (Request -> Effect Response) -> Effect Unit
```

`serve` is a foreign op. Each worker runs hyper's HTTP/1.1 or HTTP/2 server on its own single-threaded event loop, chosen per connection by ALPN under TLS and, on plain TCP, by peeking for the HTTP/2 preface. HTTP/2 streams are tasks spawned by `LocalExec` with `spawn_local`, so they stay on that thread too, on the program's own thread. Reference counts and the allocator aren't thread-safe, so PureScript values only ever exist on that thread of one process. A value may be held across an `await`, because Aff tasks run on that same thread.

`serveReply` is the same server for a handler that may answer later. The runtime passes the handler the request's
`Reply`, an immediate id, and waits on a oneshot only when the answer comes after the handler has returned; an answer
given during the call is used directly. `serveAsync` and `serveAff` in `Pursc.HTTP` are PureScript over it: `serveAff`
runs an `Aff` handler with `runAffFx`, and an uncaught error becomes a 500.

A `Reply` takes one of three answers. `reply` gives a whole response. `stream` gives the status and headers and
returns a `BodyWriter`, an id for an outbox whose items the response body yields as chunks, so each `write` queues
a chunk without blocking the program, and `end` marks the body finished once the outbox empties. `eventStream` and
`sendEvent` are server-sent events on top of it. `acceptWebSocket` answers an `Upgrade: websocket` request with `101`;
hyper hands over the connection, and a task runs it with tungstenite, calling the handlers' `open`, `message` and
`close` on the program's thread. `sendText` and `closeWebSocket` queue on the socket's own outbox. An open WebSocket
counts as an open connection, so `PURSC_MAX_REQUESTS` waits for it to close.

Writes can't block, because the program's thread is also the loop that sends what it queued. Instead each outbox
holds at most `PURSC_SEND_BUFFER` bytes (4 MiB), plus one item of any size when it is otherwise empty. A write past
that empties it, fails, and wakes the connection's abort `Notify`, which drops the connection without waiting on the
client, so a client that stops reading costs bounded memory. A producer that sends more than the cap paces itself
with `onDrain` (`onSocketDrain` for a WebSocket), whose callback runs on a later loop turn once the outbox has emptied into the connection. Incoming
WebSocket messages and frames are capped at `PURSC_MAX_BODY`.

`fetch`, `fetchBytes` and `fetchText` share one client (`do_fetch`). An `http://` request runs on the same loop, over
keep-alive connections pooled per worker: at most 8 idle connections per address, TCP_NODELAY, and a retry on a new
connection only when hyper hands the request back unsent from a reused one (`try_send_request`), so a POST is never
sent twice. An `https://` request goes through ureq on a blocking thread, without a pool. Either way the body is capped
at 64 MiB and `PURSC_FETCH_TIMEOUT_MS` bounds the request. The pool is created on first use, after the fork. When the worker answers its last request
(`PURSC_MAX_REQUESTS`), the pool closes, so an idle connection to a peer cannot keep a worker that is waiting to exit alive.

For each request, the runtime:
1. reads the request in full;
2. builds the request record;
3. applies the handler and runs the effect it returns;
4. copies out the status, headers and body;
5. releases the response record before writing the reply.

The record labels the runtime needs (`method`, `path`, `query`, `body`, `status`, `headers`, `name`, `value`) are registered in `crates/registry.rs`, so the runtime keeps no label table and the op takes only its two arguments.

### Workers

With `PURSC_WORKERS` = N (default: one per core, at most 64), `serve` binds N listeners on 127.0.0.1 with SO_REUSEPORT and forks N-1 children before any tokio runtime exists. Each process then serves its own listener, so the kernel spreads new connections across the workers by hash and no user-space dispatcher is involved. Forking from the program's thread is safe because that thread is the only one that allocates or prints, and the main thread only waits in join, so no lock is held by a thread the child lacks. A child inherits the CAFs and static data copy-on-write, and it counts only its own cells for `--checked`.

- **Supervision.** A child sets `PR_SET_PDEATHSIG` to SIGTERM and exits at once if its parent is already gone. The parent reaps children on a watcher thread. A child that exits with status 0 is finished. Any other exit is logged to stderr and stops the server with status 1, which takes the other workers down with it. The server exits rather than restarting the worker, so a crash is not hidden behind a healthy-looking server.
- **Shutdown.** SIGINT and SIGTERM go to every child, the parent waits for them, and it exits with 128 plus the signal number.
- **Requests.** `PURSC_MAX_REQUESTS` counts per worker. The last answer of each worker closes its connection, and the parent exits once every worker has answered its share. Each process prints one `--checked` stats line tagged with its pid.
- **Messages.** `Pursc.HTTP.Workers` (workers.rs) needs no shared memory. Before the fork, `serve` makes one Unix socket pair between worker 0 and each other worker, and worker 0's event loop is the hub: it answers calls to its services in place and forwards a publish it receives to the other workers. A call is one round trip and a publish two hops; a relay thread between them would double a call's wakeups. Frames carry length-prefixed encoded strings, so no PureScript value leaves its process. `Pursc.HTTP.Wire`'s codecs write those strings positionally (wire.rs in pursrt appends each scalar onto the text in place and reads it back without a `Maybe` or a slice), at about half the CPU of the JSON codecs. Worker 0 also runs the `leader` effects; a crash already stops the server, so there is no failover. A writer task sends everything queued for its link in one write. With one worker no socket is made, and on Node the same API runs over `node:cluster`'s IPC, with the primary as the hub.
- **One worker.** `PURSC_WORKERS=1` forks nothing and sets no SO_REUSEPORT, so the server is the single process it was before. On other Unix systems, where SO_REUSEPORT does not balance connections, `serve` binds one listener and every worker accepts on its inherited copy; a worker there has no PDEATHSIG, so a thread checks every second that its parent is alive and sends the worker SIGTERM when it is not.

The same `Server.purs` also runs on Node through a small `HTTP.js`, so the load test compares one program on two backends. With `PURSC_WORKERS` set, `HTTP.js` runs the same number of workers through `node:cluster`. hyper and tokio sit in `pursrt-ext`, and a program that never calls `serve` or a Node foreign carries none of their code.

## Why it's fast and small

- **No VM and no GC heap.** Memory use is the live data plus the allocator's free lists. The server sits at 2–3 MB, where Node uses 70–100 MB.
- **Type class dictionaries vanish at compile time** when instances are known, so hot loops are plain machine code.
- **In-place reuse** turns persistent-data-structure updates into mutation whenever the value is unique.
- **The compiler goes straight to machine code**, so a build is milliseconds of compiler work plus about 0.2 s of linking. The Rust-source route took 1–3.5 minutes of cargo.

## Cycle collector

Reference counting frees a cell when its count reaches zero, so a cell in a reference cycle is never freed by the ordinary release path. A cycle needs a store of a pointer into an existing cell, and the runtime buffers the stored-into cell at the stores that can close one ([cycle.rs](../crates/pursrt/src/cycle.rs)):

- the box of a recursive value, once `Pursc.Rt.boxFilled` runs after the box is filled (`box_filled` in [lower/mod.rs](../crates/pursc/src/lower/mod.rs)),
- a Lazy after `rt_lazy_force` stores its value, when the Lazy's count is above one (`cycle::forced`),
- a Ref after `rt_ref_write` or `rt_ref_new_with_self` stores its value,
- an ST array's wrapper (`STW`) after a poke, push, unshift or splice stores a cell, and an ST object's wrapper (`STO`) after a poke stores one. The wrapper is buffered rather than its buffer or object, which growing or copying replaces.

A buffered cell holds one counted reference, and a Ref or ST wrapper is buffered once at a time. Storing an immediate evicts a buffered Ref, whose one slot then holds no cell; an ST wrapper stays buffered, since its other slots may still close a cycle. Before tracing and after each collection, a purge releases the candidates that only the buffer holds, in buffering order.

Collection is Bacon and Rajan trial deletion restricted to the candidates. Marking walks the candidates' subgraph from each one and subtracts internal edges from a trial count; scanning turns nodes with a positive count black and adds their children back. The white set left over is garbage. Each white cell gets one extra hold if it is not a candidate, the edges between white cells are unlinked (the slot is set to unit and the target's count drops), and each white cell is then released once, so the normal release path frees it and its non-white children. The traversal uses explicit stacks, and its side tables use an address hasher.

A collection runs after `max(1024, 4 × live cells the last one traced)` stores (garbage it traced was work it had to do, so only the live part counts against it), and a purge after `max(1024, buffered survivors)` stores. With `PURSC_STATS`, `finish()` at exit collects and then releases the remaining buffer references, so the statistics count what is live.

The ordinary increment, decrement and release paths, and the inline code the compiler emits for them, are unchanged. A Lazy that only the force's caller holds is not buffered, and need not be: its value cannot reach it, since any path back would add a count. `CycleTests` checks the knots that each buffered store closes (a recursive box, a forced self-referencing Lazy, a Ref, ST arrays and objects, cyclic lazy lists), including ones built, forced and dropped with purges between, under `--checked`, and `fuzz/run.sh` checks random programs that mix them.

## Known gaps

- **Most fields are tagged words.** Since 4.33 a monomorphic `Int` or `Number` field of a constructor with tag below 16 and fewer than 16 fields is stored raw. Every other field, including any field whose type is a type variable such as a `Map`'s keys and values, holds a tagged word that is untagged on each load. `RBTree` runs at `~0.57–0.61s` (`1.0M` descending inserts vs `5.05s` on Node); C `clang -O3` probes confirm the remaining cost is algorithmic (Okasaki's 4-arm `balance` forbids general early stop and re-checks sibling subtrees at ~27.8 avg depth).
- **Workers share by message only.** Each worker is single-threaded with its own heap. State that all workers need lives in a `Pursc.HTTP.Workers` service in worker 0 or travels by `publish` (see Workers above). Worker 0's event loop also forwards those messages, so a slow handler on worker 0 delays calls and publishes for every worker. A publish goes to every worker, including those with no subscriber on its channel. When SIGINT or SIGTERM stops the server, the timers still set are cleared once it drains, so a repeating timer that `leader` started does not keep the parent alive (on Node the signal ends the process); `scripts/workers-test.sh` checks this.
- **Aff gaps.** `onComplete` is not implemented (nothing reachable reads it), so reachable use is a compile error. Async work started before `serve` with more than one worker is refused, because the event loop would be shared across the fork.
- **Stack traces locate declarations, not expressions.** `rt_error` walks the stack with `_Unwind_Backtrace` when an `Error` is made and keeps up to 10 frames as a string in the error cell. Each frame is named from `pursc_frames`, a table both backends emit that maps each generated function's start to the PureScript declaration it was lowered from (a closure or local function gets its enclosing declaration's name). Since 4.78 each frame also gives the file, line and column where its top-level declaration starts (from CoreFn's `sourceSpan`), not the line inside it that was running. Inlined calls and tail calls leave no frame, and binaries carry no DWARF line table, so a debugger sees no source lines.
- **Caught exceptions release their frames' cells, with gaps.** `throwException` unwinds with a Rust panic. A call site in generated code that holds owned references is a `try_call` whose exceptional edge goes to a cleanup pad: the pad releases the owned set and calls `_Unwind_Resume`. The pads are described by a per-function LSDA in the `.eh_frame` that pursc writes (`crates/pursc/src/eh.rs`), and `pursc_personality` (`crates/pursrt/src/unwind.rs`) installs them (or LLVM's `landingpad` + `rust_eh_personality` under `--llvm`). Synchronous runtime callback paths in `pursrt` (`array`, `object`, `record`, `regex`, `json`, `Data.Lazy.force`, `catchException`) guard live cells with `Own` (and `Lazy.force` restores the thunk so a later force reruns it). Async I/O / `Aff` exception edges do not unwind across FFI boundaries (`Aff`'s error channel is explicit). The `--checked` build reports what is left as live at exit with the caught-throw count beside it.
- **Records by name.** `Record.Unsafe` looks names up in the table of the program's labels that the compiler writes at the end of lowering, then in `EXTRA` labels created at run time: setting a name the program never mentions makes a new label, and `unsafeGet` of a field the record lacks throws a catchable `Error` (JavaScript returns `undefined`).
- **Backends & runtime memory.** `pursc` uses Cranelift by default (fast builds) and an optional `--llvm` textual IR + `clang -O3` backend. The runtime defaults to `mimalloc`, bounds cached 1 MiB bump chunks via periodic `trim_heaps` reclamation (`PURSC_KEEP_CHUNKS`), and supports opt-in `dial9` flight recording (`--features dial9`, `PURSC_TRACE`).
