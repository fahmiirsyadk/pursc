// Pursc.URL: the parts of a WHATWG URL, or null when it does not parse.
const parts = (u) => ({
  href: u.href,
  protocol: u.protocol,
  username: u.username,
  password: u.password,
  host: u.host,
  hostname: u.hostname,
  port: u.port,
  pathname: u.pathname,
  search: u.search,
  hash: u.hash,
  origin: u.origin,
});

export const parseFx = (input) => (base) => {
  try {
    return parts(new URL(input, base || undefined));
  } catch {
    return null;
  }
};
