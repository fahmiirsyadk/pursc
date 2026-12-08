const loadPg = () => import("pg");

const runAsync = (promise, ok, err) => {
  let cancelled = false;
  promise.then(
    (v) => { if (!cancelled) ok(v)(); },
    (e) => { if (!cancelled) err(e && e.message ? e.message : String(e))(); }
  );
  return () => { cancelled = true; };
};

const toVal = (mkNull, mkBool, mkInt, mkNum, mkText, v) => {
  if (v === null || v === undefined) return mkNull;
  if (typeof v === "boolean") return mkBool(v);
  if (typeof v === "number") return Number.isInteger(v) && v >= -2147483648 && v <= 2147483647 ? mkInt(v) : mkNum(v);
  if (typeof v === "bigint") return v >= -2147483648n && v <= 2147483647n ? mkInt(Number(v)) : mkNum(Number(v));
  return mkText(typeof v === "string" ? v : JSON.stringify(v));
};

export const mkParamImpl = (kind) => (val) => (kind === 0 ? null : val);

export const connectFx = (max) => (idle) => (maxLifetimeSeconds) => (_statementCache) => (connectionString) => (ok) => (err) => () =>
  runAsync(loadPg().then((m) => new (m.default?.Pool ?? m.Pool)({ connectionString, max, idleTimeoutMillis: idle * 1000, maxLifetimeSeconds })), ok, err);

export const closeFx = (pool) => (ok) => (err) => () =>
  runAsync(pool.end(), ok, err);

export const execFx = (pool) => (sql) => (params) => (ok) => (err) => () =>
  runAsync(pool.query(sql, params).then((r) => r.rowCount ?? 0), ok, err);

export const execBatchFx = (pool) => (sql) => (ok) => (err) => () =>
  runAsync(pool.query(sql).then(() => undefined), ok, err);

export const queryFx = (mkNull) => (mkBool) => (mkInt) => (mkNum) => (mkText) => (pool) => (sql) => (params) => (ok) => (err) => () =>
  runAsync(
    pool.query({ text: sql, values: params, rowMode: "array" }).then((r) =>
      r.rows.map((row) => row.map((c) => toVal(mkNull, mkBool, mkInt, mkNum, mkText, c)))
    ),
    ok,
    err
  );

export const checkoutFx = (pool) => (ok) => (err) => () =>
  runAsync(pool.connect(), ok, err);

export const releaseFx = (conn) => (ok) => (err) => () => {
  conn.release();
  ok()();
  return () => {};
};

export const connExecFx = execFx;
export const connQueryFx = queryFx;
