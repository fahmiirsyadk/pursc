//! `Pursc.SQLite`: synchronous bundled SQLite bindings on the program's thread.
//! Connection handles live in `DBS` keyed by integer ID, mirroring `io.rs`.
use super::*;
use crate::buffer::int_of;
use rusqlite::{params_from_iter, types::Value as SqlValue, Connection};
use std::collections::BTreeMap;

static mut DBS: BTreeMap<i64, Connection> = BTreeMap::new();
static mut NEXT_ID: i64 = 0;

unsafe fn db_mut(h: u64) -> &'static mut Connection {
    let id = int_of(h);
    DBS.get_mut(&id).unwrap_or_else(|| throw("SQLite: database handle is closed"))
}

unsafe fn to_sql_value(v: u64) -> SqlValue {
    if v == NULLISH {
        return SqlValue::Null;
    }
    if v & 1 == 1 {
        return SqlValue::Integer(v as i64 >> 1);
    }
    let p = v as *mut u64;
    match tag(p) {
        NUM => SqlValue::Real(f64::from_bits(*p.add(1))),
        STR | WSTR => SqlValue::Text(text(v)),
        _ => throw("SQLite: unsupported parameter value"),
    }
}

unsafe fn params_vec(arr: u64) -> Vec<SqlValue> {
    elems(arr).iter().map(|&v| to_sql_value(v)).collect()
}

unsafe fn own_arr(mut items: Vec<Own>) -> Own {
    let p = rt_alloc(ARR, 1 + items.len() as u64);
    *p.add(1) = items.len() as u64;
    for (i, item) in items.drain(..).enumerate() {
        *p.add(2 + i) = item.into_raw();
    }
    Own(p as u64)
}

unsafe fn num_cell(mk_num: u64, x: f64) -> Own {
    let c = Own(boxed_num(x));
    inc(mk_num);
    Own(rt_apply(mk_num, c.into_raw()))
}

unsafe fn value_cell(mk_null: u64, mk_int: u64, mk_num: u64, mk_text: u64, v: SqlValue) -> Own {
    match v {
        SqlValue::Null => Own::share(mk_null),
        SqlValue::Integer(n) => match i32::try_from(n) {
            Ok(i) => {
                inc(mk_int);
                Own(rt_apply(mk_int, imm(i as i64)))
            }
            Err(_) => num_cell(mk_num, n as f64),
        },
        SqlValue::Real(x) => num_cell(mk_num, x),
        SqlValue::Text(s) => {
            let c = Own(new_str(&[s.as_bytes()]));
            inc(mk_text);
            Own(rt_apply(mk_text, c.into_raw()))
        }
        SqlValue::Blob(b) => {
            let s = String::from_utf8_lossy(&b);
            let c = Own(new_str(&[s.as_bytes()]));
            inc(mk_text);
            Own(rt_apply(mk_text, c.into_raw()))
        }
    }
}

fn run_query(conn: &Connection, sql: &str, params: &[SqlValue]) -> Result<Vec<Vec<SqlValue>>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let ncols = stmt.column_count();
    let mut rows_out = Vec::new();
    let mut rows = stmt.query(params_from_iter(params.iter())).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let mut cols = Vec::with_capacity(ncols);
        for i in 0..ncols {
            cols.push(row.get::<_, SqlValue>(i).map_err(|e| e.to_string())?);
        }
        rows_out.push(cols);
    }
    Ok(rows_out)
}

crate::effect_fn!(rt_sqlite_open, sqlite_open_code(path) {
    let p = text(path);
    let conn = match Connection::open(&p) {
        Ok(c) => c,
        Err(e) => throw(&e.to_string()),
    };
    NEXT_ID += 1;
    let id = NEXT_ID;
    DBS.insert(id, conn);
    imm(id)
});

crate::effect_fn!(rt_sqlite_close, sqlite_close_code(db) {
    let id = int_of(db);
    if DBS.remove(&id).is_none() { throw("SQLite: database handle is closed") }
    UNIT
});

crate::effect_fn!(rt_sqlite_exec, sqlite_exec_code(db, sql, params) {
    let conn = db_mut(db);
    let sql_s = text(sql);
    let ps = params_vec(params);
    let n = match conn.execute(&sql_s, params_from_iter(ps.iter())) {
        Ok(n) => n,
        Err(e) => throw(&e.to_string()),
    };
    imm(n as i64)
});

crate::effect_fn!(rt_sqlite_exec_batch, sqlite_exec_batch_code(db, sql) {
    let conn = db_mut(db);
    let sql_s = text(sql);
    if let Err(e) = conn.execute_batch(&sql_s) {
        throw(&e.to_string());
    }
    UNIT
});

crate::effect_fn!(rt_sqlite_last_insert_rowid, sqlite_last_insert_rowid_code(db) {
    let conn = db_mut(db);
    imm(conn.last_insert_rowid() as i32 as i64)
});

crate::effect_fn!(rt_sqlite_query, sqlite_query_code(mk_null, mk_int, mk_num, mk_text, db, sql, params) {
    let conn = db_mut(db);
    let sql_s = text(sql);
    let ps = params_vec(params);
    let rows = match run_query(conn, &sql_s, &ps) {
        Ok(r) => r,
        Err(e) => throw(&e),
    };
    let mut out_rows = Vec::with_capacity(rows.len());
    for row in rows {
        let mut cells = Vec::with_capacity(row.len());
        for col in row {
            cells.push(value_cell(mk_null, mk_int, mk_num, mk_text, col));
        }
        out_rows.push(own_arr(cells));
    }
    own_arr(out_rows).into_raw()
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_memory_roundtrip() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE items (id INTEGER, score REAL, name TEXT, note TEXT)", []).unwrap();
        let params = [
            SqlValue::Integer(42),
            SqlValue::Real(3.5),
            SqlValue::Text("alpha".into()),
            SqlValue::Null,
        ];
        let changed = conn.execute("INSERT INTO items VALUES (?1, ?2, ?3, ?4)", params_from_iter(params.iter())).unwrap();
        assert_eq!(changed, 1);
        let rows = run_query(&conn, "SELECT id, score, name, note FROM items", &[]).unwrap();
        assert_eq!(rows, vec![params.to_vec()]);
    }
}
