export const fetchTextFx = (url) => (ok) => (err) => () => {
  fetch(url).then((r) => r.text()).then((text) => ok(text)(), (e) => err(String(e.message))());
};

const request = (bytes) => (method) => (url) => (headers) => (body) => (ok) => (err) => () => {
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
      const out = bytes ? await r.arrayBuffer() : await r.text();
      ok({ status: r.status, headers: hs, body: out })();
    },
    (e) => {
      if (!ac.signal.aborted) err(String(e.message))();
    },
  );
  return () => ac.abort();
};

export const fetchFx = request(false);

export const fetchBytesFx = request(true);

export const percentDecodeImpl = (just) => (nothing) => (s) => {
  try {
    return just(decodeURIComponent(s));
  } catch {
    return nothing;
  }
};

export const percentEncode = encodeURIComponent;
