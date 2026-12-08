import crypto from "node:crypto";

export const sha256 = (s) => crypto.createHash("sha256").update(s, "utf8").digest("hex");

export const sha512 = (s) => crypto.createHash("sha512").update(s, "utf8").digest("hex");

export const hmacSha256 = (key) => (msg) =>
  crypto.createHmac("sha256", Buffer.from(key, "utf8")).update(msg, "utf8").digest("hex");

export const timingSafeEqual = (a) => (b) => {
  const ba = Buffer.from(a, "utf8");
  const bb = Buffer.from(b, "utf8");
  return ba.length === bb.length && crypto.timingSafeEqual(ba, bb);
};

export const randomBytesHex = (n) => () => {
  if (n < 0) throw new Error("Pursc.Crypto.randomBytesHex: negative length");
  return crypto.randomBytes(n).toString("hex");
};

export const randomUUID = () => crypto.randomUUID();
