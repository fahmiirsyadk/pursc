import cluster from "node:cluster";

const subs = new Map();
const services = new Map();
const pending = new Map();
const leaders = [];
let next = 0;
let started = false;
const owner = () => !cluster.isWorker || cluster.worker.id === 1;

const deliver = (ch, data) => {
  for (const k of [...(subs.get(ch)?.values() ?? [])]) k(data)();
};

const answer = (name, req) => {
  const h = services.get(name);
  if (!h) return [false, `call: no service '${name}'`];
  try {
    return [true, h(req)()];
  } catch {
    return [false, `call: service '${name}' threw`];
  }
};

if (cluster.isPrimary) {
  cluster.on("message", (from, m) => {
    if (m.kind === "pub") for (const w of Object.values(cluster.workers)) w !== from && w.send(m);
    else if (m.kind === "call") {
      const w = cluster.workers[1];
      if (w) w.send({ ...m, from: from.id });
      else from.send({ kind: "reply", id: m.id, ok: false, data: "call: worker 0, which runs the services, has stopped" });
    } else if (m.kind === "reply") cluster.workers[m.to]?.send(m);
  });
} else {
  process.on("message", (m) => {
    if (m.kind === "pub") deliver(m.ch, m.data);
    else if (m.kind === "call") {
      const [ok, data] = answer(m.name, m.data);
      process.send({ kind: "reply", to: m.from, id: m.id, ok, data });
    } else if (m.kind === "reply") {
      const k = pending.get(m.id);
      pending.delete(m.id);
      if (k) (m.ok ? k.ok : k.err)(m.data)();
    }
  });
}

export const startWorker = () => {
  started = true;
  if (owner()) for (const k of leaders.splice(0)) k();
};

export const publishFx = (ch) => (data) => () => {
  if (cluster.isWorker) process.send({ kind: "pub", ch, data });
  deliver(ch, data);
};

export const subscribeFx = (ch) => (k) => () => {
  const id = ++next;
  if (!subs.has(ch)) subs.set(ch, new Map());
  subs.get(ch).set(id, k);
  return () => {
    subs.get(ch)?.delete(id);
    if (subs.get(ch)?.size === 0) subs.delete(ch);
  };
};

export const provideFx = (name) => (h) => () => {
  services.set(name, h);
};

export const callFx = (name) => (req) => (err) => (ok) => () => {
  if (owner()) {
    const [good, data] = answer(name, req);
    return (good ? ok : err)(data)();
  }
  const id = ++next;
  pending.set(id, { err, ok });
  process.send({ kind: "call", name, id, data: req });
};

export const leader = (k) => () => {
  if (!started) leaders.push(k);
  else if (owner()) k();
};
