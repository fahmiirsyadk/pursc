import { DatabaseSync } from "node:sqlite";

export const nullParam = null;

export const openImpl = (path) => () => new DatabaseSync(path);

export const closeImpl = (db) => () => {
  db.close();
};

export const execImpl = (db) => (sql) => (params) => () => {
  const res = db.prepare(sql).run(...params);
  return Number(res.changes);
};

export const execBatchImpl = (db) => (sql) => () => {
  db.exec(sql);
};

export const lastInsertRowIdImpl = (db) => () =>
  Number(db.prepare("SELECT last_insert_rowid() AS id").get().id) | 0;

export const queryImpl = (mkNull) => (mkInt) => (mkNum) => (mkText) => (db) => (sql) => (params) => () => {
  const stmt = db.prepare(sql);
  stmt.setReturnArrays(true);
  stmt.setReadBigInts(true);
  const rows = stmt.all(...params);
  return rows.map((row) =>
    row.map((v) => {
      if (v === null || v === undefined) return mkNull;
      if (typeof v === "bigint") {
        const n = Number(v);
        return n >= -2147483648 && n <= 2147483647 ? mkInt(n) : mkNum(n);
      }
      if (typeof v === "number") return mkNum(v);
      if (v instanceof Uint8Array) return mkText(Buffer.from(v).toString("utf8"));
      return mkText(String(v));
    })
  );
};
