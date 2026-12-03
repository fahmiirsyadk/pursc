import cluster from "node:cluster";
import http from "node:http";

const pathOf = (url) => url.split("?")[0];
const workers = Number(process.env.PURSC_WORKERS || 1);

export const serve = (port) => (handler) => () => {
  if (workers > 1 && cluster.isPrimary) {
    for (let i = 0; i < workers; i++) cluster.fork();
    return;
  }
  http.createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const r = handler({ method: req.method, path: pathOf(req.url), body: Buffer.concat(chunks).toString() })();
      res.statusCode = r.status;
      for (const h of r.headers) res.setHeader(h.name, h.value);
      res.end(r.body);
    });
  }).listen(port, "127.0.0.1");
};
