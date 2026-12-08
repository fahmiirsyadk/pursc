import crypto from "node:crypto";

const SCRYPT_DEFAULT_LN = 15;
const SCRYPT_DEFAULT_R = 8;
const SCRYPT_DEFAULT_P = 1;
const SCRYPT_DEFAULT_LEN = 32;
const SCRYPT_MIN_LN = 10;
const SCRYPT_MAX_LN = 17;
const SCRYPT_MAX_R = 16;
const SCRYPT_MAX_P = 4;
const SCRYPT_MAX_MEM = 128 * 1024 * 1024;
const SCRYPT_MIN_SALT = 8;
const SCRYPT_MAX_SALT = 64;
const SCRYPT_MIN_DK = 16;
const SCRYPT_MAX_DK = 64;

const utf8Decoder = new TextDecoder("utf-8", { fatal: true });

const decodeB64Url = (s) => {
  if (typeof s !== "string" || !/^[A-Za-z0-9_-]*$/.test(s) || s.length % 4 === 1) return null;
  const buf = Buffer.from(s, "base64url");
  return buf.toString("base64url") === s ? buf : null;
};

const decodePhcB64 = (s) => {
  if (typeof s !== "string" || s.length === 0 || !/^[A-Za-z0-9+/]+$/.test(s) || s.length % 4 === 1) return null;
  const buf = Buffer.from(s, "base64");
  return buf.toString("base64").replace(/=+$/, "") === s ? buf : null;
};

const toPhcB64 = (buf) => buf.toString("base64").replace(/=+$/, "");

const parseScryptPhc = (stored) => {
  if (typeof stored !== "string") return null;
  const parts = stored.split("$");
  if (parts.length !== 5 || parts[0] !== "" || parts[1] !== "scrypt") return null;
  const parsed = {};
  for (const seg of parts[2].split(",")) {
    const m = /^(ln|r|p)=(\d+)$/.exec(seg);
    if (!m || m[1] in parsed) return null;
    parsed[m[1]] = Number(m[2]);
  }
  const { ln, r, p } = parsed;
  if (!Number.isInteger(ln) || !Number.isInteger(r) || !Number.isInteger(p)) return null;
  if (ln < SCRYPT_MIN_LN || ln > SCRYPT_MAX_LN || r < 1 || r > SCRYPT_MAX_R || p < 1 || p > SCRYPT_MAX_P) return null;
  const n = 2 ** ln;
  const mem = 128 * n * r;
  if (!Number.isSafeInteger(mem) || mem > SCRYPT_MAX_MEM) return null;
  const salt = decodePhcB64(parts[3]);
  const expected = decodePhcB64(parts[4]);
  if (!salt || salt.length < SCRYPT_MIN_SALT || salt.length > SCRYPT_MAX_SALT) return null;
  if (!expected || expected.length < SCRYPT_MIN_DK || expected.length > SCRYPT_MAX_DK) return null;
  return { n, r, p, maxmem: mem + 1024 * 1024, salt, expected };
};

export const sha256 = (s) => crypto.createHash("sha256").update(s, "utf8").digest("hex");

export const sha512 = (s) => crypto.createHash("sha512").update(s, "utf8").digest("hex");

export const hmacSha256 = (key) => (msg) =>
  crypto.createHmac("sha256", Buffer.from(key, "utf8")).update(msg, "utf8").digest("hex");

export const timingSafeEqual = (a) => (b) => {
  const ba = Buffer.from(a, "utf8");
  const bb = Buffer.from(b, "utf8");
  return ba.length === bb.length && crypto.timingSafeEqual(ba, bb);
};

export const base64UrlEncode = (s) => Buffer.from(s, "utf8").toString("base64url");

export const base64UrlDecodeImpl = (just) => (nothing) => (s) => {
  const buf = decodeB64Url(s);
  if (!buf) return nothing;
  try {
    return just(utf8Decoder.decode(buf));
  } catch {
    return nothing;
  }
};

export const aesKeyFromHexImpl = (just) => (nothing) => (hex) => {
  if (typeof hex !== "string" || !/^[0-9a-fA-F]{64}$/.test(hex)) return nothing;
  return just(Buffer.from(hex, "hex"));
};

export const encryptAesGcm = (key) => (plaintext) => () => {
  if (!Buffer.isBuffer(key) || key.length !== 32) {
    throw new Error("Pursc.Crypto: invalid AES-256 key");
  }
  const iv = crypto.randomBytes(12);
  const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
  const ct = Buffer.concat([cipher.update(plaintext, "utf8"), cipher.final()]);
  return Buffer.concat([iv, ct, cipher.getAuthTag()]).toString("base64url");
};

export const decryptAesGcmImpl = (just) => (nothing) => (key) => (tok) => {
  if (!Buffer.isBuffer(key) || key.length !== 32) return nothing;
  const raw = decodeB64Url(tok);
  if (!raw || raw.length < 28) return nothing;
  try {
    const decipher = crypto.createDecipheriv("aes-256-gcm", key, raw.subarray(0, 12));
    decipher.setAuthTag(raw.subarray(raw.length - 16));
    const pt = Buffer.concat([decipher.update(raw.subarray(12, raw.length - 16)), decipher.final()]);
    return just(utf8Decoder.decode(pt));
  } catch {
    return nothing;
  }
};

export const hashPasswordFx = (pw) => (ok) => (err) => () => {
  let cancelled = false;
  const salt = crypto.randomBytes(16);
  const N = 2 ** SCRYPT_DEFAULT_LN;
  const maxmem = 128 * N * SCRYPT_DEFAULT_R + 1024 * 1024;
  crypto.scrypt(Buffer.from(pw, "utf8"), salt, SCRYPT_DEFAULT_LEN, { N, r: SCRYPT_DEFAULT_R, p: SCRYPT_DEFAULT_P, maxmem }, (e, dk) => {
    if (cancelled) return;
    if (e) err(e.message || String(e))();
    else ok(`$scrypt$ln=${SCRYPT_DEFAULT_LN},r=${SCRYPT_DEFAULT_R},p=${SCRYPT_DEFAULT_P}$${toPhcB64(salt)}$${toPhcB64(dk)}`)();
  });
  return () => { cancelled = true; };
};

export const verifyPasswordFx = (pw) => (stored) => (ok) => (err) => () => {
  let cancelled = false;
  const parsed = parseScryptPhc(stored);
  if (!parsed) {
    queueMicrotask(() => { if (!cancelled) ok(false)(); });
    return () => { cancelled = true; };
  }
  const { n, r, p, maxmem, salt, expected } = parsed;
  crypto.scrypt(Buffer.from(pw, "utf8"), salt, expected.length, { N: n, r, p, maxmem }, (e, actual) => {
    if (cancelled) return;
    if (e) err(e.message || String(e))();
    else ok(actual.length === expected.length && crypto.timingSafeEqual(actual, expected))();
  });
  return () => { cancelled = true; };
};

export const randomBytesHex = (n) => () => {
  if (n < 0) throw new Error("Pursc.Crypto.randomBytesHex: negative length");
  return crypto.randomBytes(n).toString("hex");
};

export const randomUUID = () => crypto.randomUUID();
