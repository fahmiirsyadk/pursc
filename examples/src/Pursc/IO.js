import * as fs from "node:fs";
import * as net from "node:net";

const cb = (ok, err) => (e, v) => (e ? err(String(e.message)) : ok(v))();

export const readFileFx = (p) => (ok) => (err) => () =>
  fs.readFile(p, "utf8", (e, v) => cb(ok, err)(e, v));

export const writeFileFx = (p) => (text) => (ok) => (err) => () =>
  fs.writeFile(p, text, (e) => cb(ok, err)(e, undefined));

export const appendFileFx = (p) => (text) => (ok) => (err) => () =>
  fs.appendFile(p, text, (e) => cb(ok, err)(e, undefined));

export const listDirectoryFx = (p) => (ok) => (err) => () =>
  fs.readdir(p, (e, v) => cb(ok, err)(e, v && v.sort()));

export const createDirectoryFx = (p) => (ok) => (err) => () =>
  fs.mkdir(p, (e) => cb(ok, err)(e, undefined));

export const createDirectoryRecursiveFx = (p) => (ok) => (err) => () =>
  fs.mkdir(p, { recursive: true }, (e) => cb(ok, err)(e, undefined));

export const removeFileFx = (p) => (ok) => (err) => () =>
  fs.unlink(p, (e) => cb(ok, err)(e, undefined));

export const removeDirectoryFx = (p) => (ok) => (err) => () =>
  fs.rmdir(p, (e) => cb(ok, err)(e, undefined));

export const renameFx = (from) => (to) => (ok) => (err) => () =>
  fs.rename(from, to, (e) => cb(ok, err)(e, undefined));

export const existsFx = (p) => (ok) => () => () =>
  fs.access(p, fs.constants.F_OK, (e) => ok(!e)());

export const writeStdoutFx = (text) => (ok) => (err) => () =>
  fs.write(1, text, (e) => cb(ok, err)(e, undefined));

export const writeStderrFx = (text) => (ok) => (err) => () =>
  fs.write(2, text, (e) => cb(ok, err)(e, undefined));

export const readStdinFx = (ok) => (err) => () => {
  const chunks = [];
  process.stdin.on("data", (c) => chunks.push(c));
  process.stdin.on("end", () => ok(Buffer.concat(chunks).toString())());
  process.stdin.resume();
};

const sockets = new Map();
const listeners = new Map();
let nextId = 0;

const handle = (m, v) => {
  const id = ++nextId;
  m.set(id, v);
  return { id };
};

const fail = (err, e) => err(String(e.message))();

export const connectFx = (host) => (port) => (ok) => (err) => () => {
  const s = net.connect({ host, port }, () => ok(handle(sockets, s))());
  s.on("error", (e) => fail(err, e));
};

export const sendFx = (sock) => (text) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  if (!s) return err("socket is closed")();
  s.write(text, (e) => (e ? fail(err, e) : ok(undefined)()));
};

export const receiveFx = (sock) => (size) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  if (!s) return err("socket is closed")();
  const onData = (chunk) => {
    s.pause();
    s.off("data", onData);
    s.unshift(chunk.length > size ? chunk.subarray(size) : Buffer.alloc(0));
    ok(chunk.subarray(0, size).toString())();
  };
  s.on("data", onData);
  s.resume();
};

export const closeSocketFx = (sock) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  sockets.delete(sock.id);
  if (!s) return err("socket is closed")();
  s.destroy();
  ok(undefined)();
};

export const listenFx = (port) => (ok) => (err) => () => {
  const s = net.createServer();
  const pending = [];
  let waiting = null;
  s.on("error", (e) => fail(err, e));
  s.on("connection", (c) => (waiting ? (waiting(c), (waiting = null)) : pending.push(c)));
  s.pending = pending;
  s.waiting = (f) => (waiting = f);
  s.listen(port, "127.0.0.1", () => ok(handle(listeners, s))());
};

export const listenerPortFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  if (!s) return err("listener is closed")();
  ok(s.address().port)();
};

export const acceptFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  if (!s) return err("listener is closed")();
  const take = (c) => ok(handle(sockets, c))();
  if (s.pending.length) take(s.pending.shift());
  else s.waiting(take);
};

export const closeListenerFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  listeners.delete(listener.id);
  if (!s) return err("listener is closed")();
  s.close(() => ok(undefined)());
};
