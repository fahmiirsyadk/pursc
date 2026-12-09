import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

const types = {
  html: "text/html; charset=utf-8", js: "text/javascript", mjs: "text/javascript", css: "text/css",
  json: "application/json", map: "application/json", webmanifest: "application/manifest+json",
  svg: "image/svg+xml", png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif",
  webp: "image/webp", avif: "image/avif", ico: "image/x-icon", wasm: "application/wasm",
  woff: "font/woff", woff2: "font/woff2", ttf: "font/ttf", otf: "font/otf",
  xml: "application/xml; charset=utf-8", txt: "text/plain; charset=utf-8",
};

const compressible = new Set(["html", "css", "js", "mjs", "json", "map", "webmanifest", "svg", "xml", "txt", "wasm"]);

const hashed = (name) => {
  const stem = name.split("/").pop().replace(/\.[^.]*$/, "");
  const h = stem.split(/[-.]/).pop();
  return h.length >= 8 && h.length < stem.length && /^\w+$/.test(h) && /\d/.test(h);
};

const acceptsGzip = (value) =>
  value.split(",").some((coding) => {
    const [token, ...params] = coding.split(";").map((p) => p.trim());
    const q = params.map((p) => p.replace(/^q=/, "")).filter((q) => q !== "").map(Number)[0];
    return token.toLowerCase() === "gzip" && (q === undefined || q > 0);
  });

const stat = (file) => {
  try {
    const s = fs.statSync(file);
    return s.isFile() ? s : null;
  } catch {
    return null;
  }
};

// The gzip copy beside the file, or one made now: only for a file worth compressing, and only when it is smaller.
const gzipped = (file, raw) => {
  const beside = stat(`${file}.gz`);
  if (beside) return fs.readFileSync(`${file}.gz`);
  if (raw.length < 256 || raw.length > 10 << 20) return null;
  const gz = zlib.gzipSync(raw);
  return gz.length < raw.length ? gz : null;
};

export const serveFileFx = (res) => (root) => (urlPath) => (ifNoneMatch) => (acceptEncoding) => (spa) => (isHead) => (extraHeaders) => () => {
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
    const raw = fs.readFileSync(file);
    const ext = name.split(".").pop();
    const canZip = compressible.has(ext);
    const gz = canZip && acceptsGzip(acceptEncoding) ? gzipped(file, raw) : null;
    const tag = `"${s.size.toString(16)}-${(BigInt(Math.trunc(s.mtimeMs * 1e6))).toString(16)}${gz ? "-gz" : ""}"`;
    const set = (header, value) => res.setHeader(header, value);
    set("etag", tag);
    set("cache-control", hashed(name) ? "public, max-age=31536000, immutable" : "no-cache");
    if (canZip) set("vary", "accept-encoding");
    for (let i = 0; i + 1 < extraHeaders.length; i += 2) set(extraHeaders[i], extraHeaders[i + 1]);
    const body = gz || raw;
    if (ifNoneMatch.split(",").some((t) => t.trim() === tag)) {
      res.statusCode = 304;
      res.end();
      return true;
    }
    res.statusCode = 200;
    set("content-type", types[ext] || "application/octet-stream");
    if (gz) set("content-encoding", "gzip");
    if (isHead) {
      set("content-length", body.length);
      res.end();
      return true;
    }
    res.end(body);
    return true;
  }
  return false;
};
