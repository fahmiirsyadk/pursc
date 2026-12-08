import fs from "node:fs";
import path from "node:path";

const types = {
  html: "text/html; charset=utf-8", js: "text/javascript", mjs: "text/javascript", css: "text/css",
  json: "application/json", map: "application/json", svg: "image/svg+xml", png: "image/png",
  jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", ico: "image/x-icon",
  wasm: "application/wasm", woff2: "font/woff2", txt: "text/plain; charset=utf-8",
};

const hashed = (name) => {
  const stem = name.split("/").pop().replace(/\.[^.]*$/, "");
  const h = stem.split(/[-.]/).pop();
  return h.length >= 8 && h.length < stem.length && /^\w+$/.test(h) && /\d/.test(h);
};

const stat = (file) => {
  try {
    const s = fs.statSync(file);
    return s.isFile() ? s : null;
  } catch {
    return null;
  }
};

export const serveFileFx = (res) => (root) => (urlPath) => (ifNoneMatch) => (spa) => () => {
  let rel;
  try {
    rel = decodeURIComponent(urlPath.replace(/^\/+/, ""));
  } catch {
    return false;
  }
  if (rel.startsWith("/") || /[\\\0]/.test(rel) || rel.split("/").includes("..")) return false;
  const last = rel.split("/").pop();
  const names = [rel, rel === "" || rel.endsWith("/") ? rel + "index.html" : rel + "/index.html"];
  if (spa && !last.includes(".")) names.push("index.html");
  for (const name of names.filter((n) => n !== "")) {
    const file = path.join(root, name);
    const s = stat(file);
    if (!s) continue;
    const etag = `"${s.size.toString(16)}-${(BigInt(Math.trunc(s.mtimeMs * 1e6))).toString(16)}"`;
    res.setHeader("etag", etag);
    res.setHeader("cache-control", hashed(name) ? "public, max-age=31536000, immutable" : "no-cache");
    if (ifNoneMatch === etag) {
      res.statusCode = 304;
      res.end();
      return true;
    }
    res.statusCode = 200;
    res.setHeader("content-type", types[name.split(".").pop()] || "application/octet-stream");
    res.end(fs.readFileSync(file));
    return true;
  }
  return false;
};
