import cluster from "node:cluster";
import http from "node:http";
import { runAff_ } from "../../output/Effect.Aff/index.js";

const pathOf = (url) => url.split("?")[0];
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
      const request = { method: req.method, path: pathOf(req.url), body: Buffer.concat(chunks).toString() };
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
