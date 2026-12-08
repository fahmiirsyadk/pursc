import cluster from "node:cluster";
import http from "node:http";
import { runAff_ } from "../../output/Effect.Aff/index.js";

const splitUrl = (url) => {
  const i = url.indexOf("?");
  return i < 0 ? [url, ""] : [url.slice(0, i), url.slice(i + 1)];
};
const workers = Number(process.env.PURSC_WORKERS || 1);
const maxBody = Number(process.env.PURSC_MAX_BODY || 10 * 1024 * 1024);

const listen = (port, handle) => {
  if (workers > 1 && cluster.isPrimary) {
    for (let i = 0; i < workers; i++) cluster.fork();
    return;
  }
  http.createServer((req, res) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size <= maxBody) chunks.push(c);
    });
    req.on("end", () => {
      if (size > maxBody) return res.writeHead(413, { connection: "close" }).end("Payload Too Large");
      const [path, query] = splitUrl(req.url);
      const headers = Object.entries(req.headers).map(([name, v]) => ({
        name,
        value: Array.isArray(v) ? v.join(", ") : String(v ?? ""),
      }));
      const request = { method: req.method, path, query, headers, body: Buffer.concat(chunks).toString() };
      handle(request, res);
    });
  }).listen(port, "127.0.0.1");
};

export const reply = (res) => (r) => () => {
  if (res.headersSent) return;
  res.statusCode = r.status;
  for (const h of r.headers) res.setHeader(h.name, h.value);
  res.end(r.body);
};

export const percentDecodeImpl = (just) => (nothing) => (s) => {
  try {
    return just(decodeURIComponent(s));
  } catch {
    return nothing;
  }
};

export const percentEncode = encodeURIComponent;

export const serve = (port) => (handler) => () => listen(port, (req, res) => reply(res)(handler(req)())());

export const serveReply = (port) => (handler) => () => listen(port, (req, res) => handler(req)(res)());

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

export const fetchTextFx = (url) => (ok) => (err) => () => {
  fetch(url).then((r) => r.text()).then((text) => ok(text)(), (e) => err(String(e.message))());
};

export const fetchFx = (method) => (url) => (headers) => (body) => (ok) => (err) => () => {
  const ac = new AbortController();
  const h = new Headers();
  for (const x of headers) h.append(x.name, x.value);
  const init = { method, headers: h, signal: ac.signal };
  if (method !== "GET" && method !== "HEAD" && (body.length > 0 || (method !== "DELETE" && method !== "OPTIONS"))) {
    init.body = body;
  }
  fetch(url, init).then(
    async (r) => {
      const hs = [];
      r.headers.forEach((value, name) => hs.push({ name, value }));
      const text = await r.text();
      ok({ status: r.status, headers: hs, body: text })();
    },
    (e) => {
      if (!ac.signal.aborted) err(String(e.message))();
    },
  );
  return () => ac.abort();
};
