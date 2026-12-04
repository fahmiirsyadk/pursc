import * as fs from "node:fs";
import * as net from "node:net";

const noop = () => {};
const cb = (ok, err) => (e, v) => (e ? err(String(e.message)) : ok(v))();

export const readFileFx = (p) => (ok) => (err) => () => {
  fs.readFile(p, "utf8", (e, v) => cb(ok, err)(e, v));
  return noop;
};

export const writeFileFx = (p) => (text) => (ok) => (err) => () => {
  fs.writeFile(p, text, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const appendFileFx = (p) => (text) => (ok) => (err) => () => {
  fs.appendFile(p, text, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const listDirectoryFx = (p) => (ok) => (err) => () => {
  fs.readdir(p, (e, v) => cb(ok, err)(e, v && v.sort()));
  return noop;
};

export const createDirectoryFx = (p) => (ok) => (err) => () => {
  fs.mkdir(p, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const createDirectoryRecursiveFx = (p) => (ok) => (err) => () => {
  fs.mkdir(p, { recursive: true }, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const removeFileFx = (p) => (ok) => (err) => () => {
  fs.unlink(p, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const removeDirectoryFx = (p) => (ok) => (err) => () => {
  fs.rmdir(p, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const renameFx = (from) => (to) => (ok) => (err) => () => {
  fs.rename(from, to, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const existsFx = (p) => (ok) => () => () => {
  fs.access(p, fs.constants.F_OK, (e) => ok(!e)());
  return noop;
};

export const writeStdoutFx = (text) => (ok) => (err) => () => {
  fs.write(1, text, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const writeStderrFx = (text) => (ok) => (err) => () => {
  fs.write(2, text, (e) => cb(ok, err)(e, undefined));
  return noop;
};

export const readStdinFx = (ok) => (err) => () => {
  const chunks = [];
  const onData = (c) => chunks.push(c);
  const onEnd = () => ok(Buffer.concat(chunks).toString())();
  process.stdin.on("data", onData);
  process.stdin.on("end", onEnd);
  process.stdin.resume();
  return () => {
    process.stdin.off("data", onData);
    process.stdin.off("end", onEnd);
  };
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
  let active = true;
  const s = net.connect({ host, port }, () => { if (active) { active = false; ok(handle(sockets, s))(); } });
  s.on("error", (e) => { if (active) { active = false; fail(err, e); } });
  return () => { if (active) { active = false; s.destroy(); } };
};

export const sendFx = (sock) => (text) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  if (!s) { err("socket is closed")(); return noop; }
  let active = true;
  s.write(text, (e) => { if (active) { active = false; e ? fail(err, e) : ok(undefined)(); } });
  return () => { active = false; };
};

export const receiveFx = (sock) => (size) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  if (!s) { err("socket is closed")(); return noop; }
  const onData = (chunk) => {
    s.pause();
    s.off("data", onData);
    s.unshift(chunk.length > size ? chunk.subarray(size) : Buffer.alloc(0));
    ok(chunk.subarray(0, size).toString())();
  };
  s.on("data", onData);
  s.resume();
  return () => {
    s.pause();
    s.off("data", onData);
  };
};

export const closeSocketFx = (sock) => (ok) => (err) => () => {
  const s = sockets.get(sock.id);
  sockets.delete(sock.id);
  if (!s) { err("socket is closed")(); return noop; }
  s.destroy();
  ok(undefined)();
  return noop;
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
  return noop;
};

export const listenerPortFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  if (!s) { err("listener is closed")(); return noop; }
  ok(s.address().port)();
  return noop;
};

export const acceptFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  if (!s) { err("listener is closed")(); return noop; }
  let active = true;
  const take = (c) => { if (active) { active = false; ok(handle(sockets, c))(); } };
  if (s.pending.length) take(s.pending.shift());
  else s.waiting(take);
  return () => {
    if (active) {
      active = false;
      s.waiting(null);
    }
  };
};

export const closeListenerFx = (listener) => (ok) => (err) => () => {
  const s = listeners.get(listener.id);
  listeners.delete(listener.id);
  if (!s) { err("listener is closed")(); return noop; }
  s.close(() => ok(undefined)());
  return noop;
};
