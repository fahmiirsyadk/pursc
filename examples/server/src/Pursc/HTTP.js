import cluster from "node:cluster";
import http from "node:http";
import { runAff_ } from "../../output/Effect.Aff/index.js";

const splitUrl = (url) => {
  const i = url.indexOf("?");
  return i < 0 ? [url, ""] : [url.slice(0, i), url.slice(i + 1)];
};
const workers = Number(process.env.PURSC_WORKERS || 1);

const listen = (port, handle) => {
  if (workers > 1 && cluster.isPrimary) {
    for (let i = 0; i < workers; i++) cluster.fork();
    return;
  }
  http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const [path, query] = splitUrl(req.url);
      const headers = Object.entries(req.headers).map(([name, v]) => ({
        name,
        value: Array.isArray(v) ? v.join(", ") : String(v ?? ""),
      }));
      const request = { method: req.method, path, query, headers, body: Buffer.concat(chunks).toString() };
      handle(request, (r) => () => {
        res.statusCode = r.status;
        for (const h of r.headers) res.setHeader(h.name, h.value);
        res.end(r.body);
      });
    });
  }).listen(port, "127.0.0.1");
};

export const serve = (port) => (handler) => () => listen(port, (req, respond) => respond(handler(req)())());

export const serveAsync = (port) => (handler) => () => listen(port, (req, respond) => handler(req)(respond)());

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
