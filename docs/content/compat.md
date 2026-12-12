Every `foreign import` in a registry package is either implemented natively, in the runtime, or reported missing when the program is built. Nothing runs Node.js. This page lists what is implemented, and where an implementation covers only part of a package.

To see what a program still lacks, build it and read the missing list:

```sh
pursc output/Main/corefn.json -o bin/main --list-missing
```

A missing foreign is a compile error when the program reaches it (`foreign import X is not implemented`), so a module can compile and still fail to build once its code is used.

## Node.* modules

| Module | Status | Notes |
| --- | --- | --- |
| `Node.Buffer`, `Node.Buffer.Immutable` | native | Buffers and views, with the encodings and the numeric reads and writes of Node's `lib/buffer.js`. |
| `Node.Encoding` | native | |
| `Node.EventEmitter` | native | `on`, `once`, `off`, `prependListener` and listener counts, on any emitter. |
| `Node.FS.Sync`, `Node.FS.Async`, `Node.FS.Stats`, `Node.FS.Constants`, `Node.FS.Stream` | partial | The functions in `crates/pursc/src/foreign/fs.rs`. Any other function is reported missing. |
| `Node.Path` | native | |
| `Node.Process` | partial | `argv`, `argv0`, `execArgv` (always empty), `execPath`, `cwd`, `chdir`, `exit`, `exitCode` (`setExitCode`, `getExitCode`), the environment, `pid`, `ppid`, `platform`, `uptime`, `memoryUsageRss`, `nextTick`, and `stdin`, `stdout` and `stderr` as streams. `stdinIsTTY`, `stdoutIsTTY` and `stderrIsTTY` say whether the stream is a terminal; on Node they read a property Node doesn't have and are always false. Missing: `kill`, `cpuUsage`, `memoryUsage`, `resourceUsage`, IPC (`send`, `channel`, `disconnect`), uid and gid, `title`, `version` and the uncaught-exception callback. |
| `Node.OS` | native | |
| `Node.ChildProcess`, `Node.UnsafeChildProcess` | partial | `exec`, `execFile`, `spawn` with piped stdio, their `Sync` forms, and the stdio, pid, exit-code, signal and kill accessors. `connected`, `disconnect`, `ref` and `unref` are in the table but no test covers them. |
| `Node.ReadLine` | partial | `createInterface` with an `input` stream (stdin, a file read stream, a pipe, child-process stdout or a socket) and an optional `output` and `prompt`, the `line` and `close` events, `close`, `question`, `prompt`, `setPrompt` and `getPrompt`. Lines split on `\n`, `\r\n` or a lone `\r`, and a last line with no newline is still emitted. Closing an Interface stops reading its input, so a program that closes one on a terminal exits. On a terminal, editing and echo are the terminal's own. Missing: history, completion, `pause`/`resume`, `write`, cursor movement and the rest of the interface. |
| `Node.Stream` | partial | Streams that are files, the process's stdin, stdout and stderr, pipes, child-process stdio or Node.Net sockets: `write` and `writeString` with or without a callback, `end` with or without one, `destroy`, `pipe` and `setEncoding`. A file stream (stdout and stderr among them) writes at once, so its output keeps its order with `log`'s. Generic object-mode streams, transforms, `pause`/`resume`, `cork` and the state accessors are not implemented. |
| `Node.Net.Server`, `Node.Net.Socket` | partial | TCP only: `createTcpServer`, `listenTcp`, `close`, `createConnectionTCP`, `destroy` on a socket, and the `connection`, `listening`, `connect`, `data`, `end`, `error` and `close` events. A socket's `close` passes no `hadError`, so listen with `Node.Stream.closeH`, not `Socket.closeH`. Missing: IPC, `connectTcp` on an existing socket, `addressTcp`, `getConnections`, `ref`/`unref`, `destroySoon`, `resetAndDestroy`, timeouts and keep-alive. |
| `Node.Net` (`isIP`, `isIPv4`, `isIPv6`), `Node.Net.BlockList`, `Node.Net.SocketAddress` | missing | Not implemented. |

## Registry packages

| Package | Status | Notes |
| --- | --- | --- |
| `node-buffer` | native | `Node.Buffer` as above. |
| `node-child-process` | partial | See `Node.ChildProcess`. |
| `node-event-emitter` | native | |
| `node-fs` | partial | See `Node.FS`. |
| `node-os` | native | |
| `node-path` | native | |
| `node-process` | native | |
| `node-streams` | partial | See `Node.Stream`. |
| `node-readline` | partial | See `Node.ReadLine`. |
| `node-net` | partial | See `Node.Net`. |
| `js-timers` (`Effect.Timer`) | native | `setTimeout`, `clearTimeout`, `setInterval` and `clearInterval` run on the event loop. A pending timer keeps the program alive, as in Node. |
| `js-bigints` (`JS.BigInt`) | native | Arbitrary precision, with arithmetic, comparison, shifts, bitwise operations, `asIntN`, `asUintN` and radix conversion. Gaps: `fromStringAs` accepts only exact digit strings, where JavaScript's `parseInt` accepts a prefix; a shift by a count too large for the host reports `Maximum BigInt size exceeded` instead of Node's `RangeError`; `degree` returns a BigInt, as the package's JavaScript does, though its PureScript type is `Int`. |
| `arraybuffer` (`Data.ArrayBuffer.*`) | partial | `ArrayBuffer` (`empty`, `byteLength`, `slice`), `DataView` (`whole`, `remainder`, `part`, `buffer`, `byteOffset`, `byteLength`, and every typed getter and setter), and `Typed` for the nine element types (`whole`, `empty`, `fromArray`, `at`, `set`, `length`, `buffer`, `byteOffset`, `byteLength`, `toArray`, `subArray`). Missing: the rest of `Typed`, such as `fill`, `map`, `filter`, `reduce`, `find`, `indexOf`, `includes`, `copyWithin`, `reverse`, `sort`, `slice` and `join`. |
| `arraybuffer-types` | types only | Type synonyms; nothing to implement. |
| `uint` (`Data.UInt`) | partial | `from`, `toInt` and `toString`. Arithmetic, comparison and bitwise operations are missing. |
| `js-date` (`Data.JSDate`), `Effect.Now` | partial | The functions in `crates/pursc/src/foreign/date.rs`. |
| `uuid` (`Data.UUID`) | native | |
| `effect`, `console`, `exceptions`, `refs`, `st` | native | |
| `aff`, `parallel` | native | `Effect.Aff` runs on the same event loop as `Effect.Timer`. |
| `integers` (`Data.Int`, `Data.Int.Bits`) | partial | The functions listed in `crates/pursc/src/foreign/number.rs`. |
| `pursc-http`, `pursc-io`, `pursc-sqlite`, `pursc-pg`, `pursc-crypto` | native | pursc's own packages (see [HTTP server](./http.md) and [Packages](./packages.md)). |

A package that is not in either table is either pure PureScript or has no foreign imports pursc reaches. Its foreign imports, if any, are listed by `--list-missing`.

## Where a gap shows

Missing foreigns are found in two places: `--list-missing` on the program's corefn, and the compile error for a reachable import. Both name the module and the function, so the table above is a guide, and the build is the authority.
