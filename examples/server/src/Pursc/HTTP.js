import http from "node:http";

const pathOf = (url) => url.split("?")[0];

export const serve = (port) => (handler) => () => {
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
