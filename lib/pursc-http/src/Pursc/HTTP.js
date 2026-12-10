import cluster from "node:cluster";
import http from "node:http";
import { runAff_ } from "../../output/Effect.Aff/index.js";
import { startWorker } from "../Pursc.HTTP.Workers/foreign.js";

const splitUrl = (url) => {
  const i = url.indexOf("?");
  return i < 0 ? [url, ""] : [url.slice(0, i), url.slice(i + 1)];
};
const request = (req, body) => {
  const [path, query] = splitUrl(req.url);
  const headers = Object.entries(req.headers).map(([name, v]) => ({
    name,
    value: Array.isArray(v) ? v.join(", ") : String(v ?? ""),
  }));
  return { method: req.method, path, query, headers, body };
};
const workers = Number(process.env.PURSC_WORKERS || 1);
const maxBody = Number(process.env.PURSC_MAX_BODY || 10 * 1024 * 1024);

const listen = (port, handle, unread) => {
  if (workers > 1 && cluster.isPrimary) {
    for (let i = 0; i < workers; i++) cluster.fork();
    return;
  }
  http.createServer((req, res) => {
    if (unread) return handle(request(req, ""), res, Object.assign(req, { purscRes: res }));
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size <= maxBody) chunks.push(c);
    });
    req.on("end", () => {
      if (size > maxBody) return res.writeHead(413, { connection: "close" }).end("Payload Too Large");
      handle(request(req, Buffer.concat(chunks).toString()), res);
    });
  }).listen(port, "127.0.0.1");
  startWorker();
};

export const reply = (res) => (r) => () => {
  if (res.headersSent) return;
  res.statusCode = r.status;
  for (const h of r.headers) res.setHeader(h.name, h.value);
  res.end(r.body);
};

export const serve = (port) => (handler) => () => listen(port, (req, res) => reply(res)(handler(req)())());

export const serveReply = (port) => (handler) => () => listen(port, (req, res) => handler(req)(res)());

export const serveBody = (port) => (handler) => () => listen(port, (req, res, body) => handler(req)(body)(res)(), true);

export const readChunkFx = (req) => (err) => (ok) => () => {
  if (req.readableEnded) return void setImmediate(() => ok(null)());
  if (req.purscReading) return void setImmediate(() => err("readChunk: a read of this body is already pending")());
  if (req.purscRes.headersSent) return void setImmediate(() => err("readChunk: the request has been answered, and its body is gone")());
  req.purscReading = true;
  const finish = (k, v) => {
    req.purscReading = false;
    req.off("readable", next).off("end", next).off("error", fail);
    k(v)();
  };
  const fail = (e) => finish(err, e.message);
  function next() {
    const chunk = req.read();
    if (chunk !== null) finish(ok, chunk);
    else if (req.readableEnded) finish(ok, null);
  }
  req.on("readable", next).on("end", next).on("error", fail);
  next();
};

export const stream = (res) => (status) => (headers) => () => {
  res.writeHead(status, headers.map((h) => [h.name, h.value]).flat());
  return res;
};

export const write = (res) => (chunk) => () => !res.writableEnded && !res.destroyed && (res.write(chunk), true);

export const end = (res) => () => res.end();

export const onDrain = (res) => (k) => () => {
  if (res.destroyed) return;
  if (res.writableNeedDrain) res.once("drain", () => k());
  else setImmediate(() => k());
};

export const acceptWebSocketFx = () => () => () => () => () => {
  throw new Error("Pursc.HTTP WebSockets run only in native builds");
};

export const sendText = () => () => () => false;

export const closeWebSocket = () => () => {};

export const onSocketDrain = () => () => () => {};

export const runAffFx = (k) => (aff) => () => runAff_(k)(aff)();
