//! `Pursc.PG`: asynchronous PostgreSQL client and connection pool over `tokio-postgres`.
use super::*;
use crate::buffer::int_of;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::spawn_local;
use tokio_postgres::types::{private::BytesMut, FromSql, IsNull, ToSql, Type};
use tokio_postgres::{Client, NoTls, Row};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
enum PgVal {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Text(String),
}

struct RawUuid([u8; 16]);

impl<'a> FromSql<'a> for RawUuid {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        let bytes: [u8; 16] = raw.try_into().map_err(|_| "invalid uuid byte length")?;
        Ok(RawUuid(bytes))
    }

    fn accepts(ty: &Type) -> bool { *ty == Type::UUID }
}

struct RawJsonb(String);

impl<'a> FromSql<'a> for RawJsonb {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        let s = raw.strip_prefix(&[1]).unwrap_or(raw);
        Ok(RawJsonb(std::str::from_utf8(s)?.to_string()))
    }

    fn accepts(ty: &Type) -> bool { *ty == Type::JSONB }
}

impl ToSql for PgVal {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        match self {
            PgVal::Null => Ok(IsNull::Yes),
            PgVal::Bool(b) => b.to_sql(ty, out),
            PgVal::Int(n) => match *ty {
                Type::INT2 => i16::try_from(*n)?.to_sql(ty, out),
                Type::INT4 => i32::try_from(*n)?.to_sql(ty, out),
                Type::FLOAT4 => (*n as f32).to_sql(ty, out),
                Type::FLOAT8 => (*n as f64).to_sql(ty, out),
                _ => n.to_sql(&Type::INT8, out),
            },
            PgVal::Num(x) => match *ty {
                Type::FLOAT4 => (*x as f32).to_sql(ty, out),
                _ => x.to_sql(&Type::FLOAT8, out),
            },
            PgVal::Text(s) => match *ty {
                Type::UUID => {
                    let u = Uuid::try_parse(s)?;
                    out.extend_from_slice(u.as_bytes());
                    Ok(IsNull::No)
                }
                Type::JSONB => {
                    out.extend_from_slice(&[1]);
                    out.extend_from_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                _ => s.as_str().to_sql(ty, out),
            },
        }
    }

    fn accepts(_ty: &Type) -> bool { true }

    fn to_sql_checked(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        self.to_sql(ty, out)
    }
}

fn decode_col(row: &Row, idx: usize) -> Result<PgVal, String> {
    let map_opt = |r: Result<Option<PgVal>, tokio_postgres::Error>| r.map(|o| o.unwrap_or(PgVal::Null)).map_err(|e| e.to_string());
    match *row.columns()[idx].type_() {
        Type::BOOL => map_opt(row.try_get::<_, Option<bool>>(idx).map(|o| o.map(PgVal::Bool))),
        Type::INT2 => map_opt(row.try_get::<_, Option<i16>>(idx).map(|o| o.map(|v| PgVal::Int(v as i64)))),
        Type::INT4 => map_opt(row.try_get::<_, Option<i32>>(idx).map(|o| o.map(|v| PgVal::Int(v as i64)))),
        Type::INT8 => map_opt(row.try_get::<_, Option<i64>>(idx).map(|o| o.map(PgVal::Int))),
        Type::FLOAT4 => map_opt(row.try_get::<_, Option<f32>>(idx).map(|o| o.map(|v| PgVal::Num(v as f64)))),
        Type::FLOAT8 => map_opt(row.try_get::<_, Option<f64>>(idx).map(|o| o.map(PgVal::Num))),
        Type::UUID => map_opt(row.try_get::<_, Option<RawUuid>>(idx).map(|o| o.map(|u| PgVal::Text(Uuid::from_bytes(u.0).to_string())))),
        Type::JSONB => map_opt(row.try_get::<_, Option<RawJsonb>>(idx).map(|o| o.map(|j| PgVal::Text(j.0)))),
        Type::BYTEA => map_opt(row.try_get::<_, Option<Vec<u8>>>(idx).map(|o| o.map(|b| PgVal::Text(String::from_utf8_lossy(&b).into_owned())))),
        _ => map_opt(row.try_get::<_, Option<String>>(idx).map(|o| o.map(PgVal::Text))),
    }
}

struct PgPool {
    connstr: String,
    sem: Arc<Semaphore>,
    idle: RefCell<VecDeque<Client>>,
    closed: Cell<bool>,
}

struct CheckedOut {
    pool: Rc<PgPool>,
    client: Option<Client>,
    _permit: OwnedSemaphorePermit,
}

impl CheckedOut {
    fn client(&self) -> &Client { self.client.as_ref().expect("checked out pg client") }
}

impl Drop for CheckedOut {
    fn drop(&mut self) {
        if let Some(c) = self.client.take() {
            if !self.pool.closed.get() && !c.is_closed() {
                self.pool.idle.borrow_mut().push_back(c);
            }
        }
    }
}

impl PgPool {
    fn new(connstr: String, max_size: usize) -> Rc<Self> {
        Rc::new(PgPool {
            connstr,
            sem: Arc::new(Semaphore::new(max_size.max(1))),
            idle: RefCell::new(VecDeque::new()),
            closed: Cell::new(false),
        })
    }

    async fn open_client(connstr: &str) -> Result<Client, String> {
        let (client, conn) = tokio_postgres::connect(connstr, NoTls).await.map_err(|e| e.to_string())?;
        spawn_local(async move { let _ = conn.await; });
        Ok(client)
    }

    async fn checkout(pool: &Rc<Self>) -> Result<CheckedOut, String> {
        if pool.closed.get() {
            return Err("PG: pool is closed".to_string());
        }
        let permit = pool.sem.clone().acquire_owned().await.map_err(|e| e.to_string())?;
        if pool.closed.get() {
            return Err("PG: pool is closed".to_string());
        }
        let cached = {
            let mut idle = pool.idle.borrow_mut();
            let mut found = None;
            while let Some(c) = idle.pop_back() {
                if !c.is_closed() {
                    found = Some(c);
                    break;
                }
            }
            found
        };
        let client = match cached {
            Some(c) => c,
            None => Self::open_client(&pool.connstr).await?,
        };
        Ok(CheckedOut { pool: pool.clone(), client: Some(client), _permit: permit })
    }
}

static mut POOLS: BTreeMap<i64, Rc<PgPool>> = BTreeMap::new();
static mut CONNS: BTreeMap<i64, CheckedOut> = BTreeMap::new();
static mut CANCELERS: BTreeMap<i64, oneshot::Sender<()>> = BTreeMap::new();
static mut NEXT_ID: i64 = 0;

unsafe fn next_id() -> i64 {
    NEXT_ID += 1;
    NEXT_ID
}

unsafe fn get_pool(id: i64) -> Result<Rc<PgPool>, String> {
    POOLS.get(&id).cloned().ok_or_else(|| "PG: pool is closed".to_string())
}

unsafe fn get_conn(id: i64) -> Result<&'static CheckedOut, String> {
    CONNS.get(&id).ok_or_else(|| "PG: connection handle is closed".to_string())
}

extern "C-unwind" fn cancel_pg_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Some(tx) = CANCELERS.remove(&int_of(cap(f, 0))) {
            let _ = tx.send(());
        }
        UNIT
    }
}

unsafe fn spawn_pg<T>(ok: Own, err: Own, fut: impl Future<Output = Result<T, String>> + 'static, encode: impl FnOnce(T) -> u64 + 'static) -> u64 {
    let cid = next_id();
    let (tx, rx) = oneshot::channel::<()>();
    CANCELERS.insert(cid, tx);
    spawn(async move {
        tokio::select! {
            r = fut => {
                CANCELERS.remove(&cid);
                match r {
                    Ok(v) => {
                        let cell = Own(encode(v));
                        dec(rt_apply(rt_apply(ok.into_raw(), cell.into_raw()), UNIT));
                    }
                    Err(msg) => {
                        let s = Own(new_str(&[msg.as_bytes()]));
                        dec(rt_apply(rt_apply(err.into_raw(), s.into_raw()), UNIT));
                    }
                }
            }
            _ = rx => {}
        }
    });
    effect(cancel_pg_code, &[imm(cid)])
}

unsafe fn decode_params(arr: u64) -> Vec<PgVal> {
    elems(arr)
        .iter()
        .map(|&entry| {
            let pair = elems(entry);
            let kind = int_of(pair[0]);
            let val = pair[1];
            match kind {
                0 => PgVal::Null,
                1 => PgVal::Bool(val == TRUE),
                2 => PgVal::Int(int_of(val)),
                3 => PgVal::Num(f64::from_bits(*(val as *const u64).add(1))),
                4 => PgVal::Text(text(val)),
                _ => throw("PG: unsupported parameter kind"),
            }
        })
        .collect()
}

unsafe fn own_arr(mut items: Vec<Own>) -> Own {
    let p = rt_alloc(ARR, 1 + items.len() as u64);
    *p.add(1) = items.len() as u64;
    for (i, item) in items.drain(..).enumerate() {
        *p.add(2 + i) = item.into_raw();
    }
    Own(p as u64)
}

unsafe fn apply_ctor(ctor: u64, arg: Own) -> Own {
    inc(ctor);
    Own(rt_apply(ctor, arg.into_raw()))
}

unsafe fn encode_val(ctors: &[Own; 5], v: PgVal) -> Own {
    let [mk_null, mk_bool, mk_int, mk_num, mk_text] = ctors;
    match v {
        PgVal::Null => Own::share(mk_null.raw()),
        PgVal::Bool(b) => {
            inc(mk_bool.raw());
            Own(rt_apply(mk_bool.raw(), if b { TRUE } else { FALSE }))
        }
        PgVal::Int(n) => match i32::try_from(n) {
            Ok(i) => {
                inc(mk_int.raw());
                Own(rt_apply(mk_int.raw(), imm(i as i64)))
            }
            Err(_) => apply_ctor(mk_num.raw(), Own(boxed_num(n as f64))),
        },
        PgVal::Num(x) => apply_ctor(mk_num.raw(), Own(boxed_num(x))),
        PgVal::Text(s) => apply_ctor(mk_text.raw(), Own(new_str(&[s.as_bytes()]))),
    }
}

unsafe fn encode_rows(ctors: &[Own; 5], rows: Vec<Vec<PgVal>>) -> u64 {
    let out = rows
        .into_iter()
        .map(|row| own_arr(row.into_iter().map(|c| encode_val(ctors, c)).collect()))
        .collect();
    own_arr(out).into_raw()
}

async fn run_exec(client: &Client, sql: &str, params: &[PgVal]) -> Result<i64, String> {
    let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
    let n = client.execute(sql, &refs).await.map_err(|e| e.to_string())?;
    Ok(n as i64)
}

async fn run_query(client: &Client, sql: &str, params: &[PgVal]) -> Result<Vec<Vec<PgVal>>, String> {
    let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
    let rows = client.query(sql, &refs).await.map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let mut cols = Vec::with_capacity(r.len());
        for i in 0..r.len() {
            cols.push(decode_col(&r, i)?);
        }
        out.push(cols);
    }
    Ok(out)
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_param(kind: u64, val: u64) -> u64 {
    let p = rt_alloc(ARR, 3);
    *p.add(1) = 2;
    *p.add(2) = kind;
    inc(val);
    *p.add(3) = val;
    p as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_connect(max_size: u64, connstr: u64, ok: u64, err: u64) -> u64 {
    effect(pg_connect_code, &[max_size, connstr, ok, err])
}

extern "C-unwind" fn pg_connect_code(f: u64, _: u64) -> u64 {
    unsafe {
        let max_size = int_of(cap(f, 0)).max(1) as usize;
        let connstr = text(cap(f, 1));
        let (ok, err) = (Own::share(cap(f, 2)), Own::share(cap(f, 3)));
        spawn_pg(
            ok,
            err,
            async move {
                let pool = PgPool::new(connstr, max_size);
                // Verify connectivity eagerly on connect cleanly before returning handle.
                let client = PgPool::open_client(&pool.connstr).await?;
                pool.idle.borrow_mut().push_back(client);
                Ok(pool)
            },
            |pool| {
                let id = next_id();
                POOLS.insert(id, pool);
                imm(id)
            },
        )
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_close(pool: u64, ok: u64, err: u64) -> u64 {
    effect(pg_close_code, &[pool, ok, err])
}

extern "C-unwind" fn pg_close_code(f: u64, _: u64) -> u64 {
    unsafe {
        let id = int_of(cap(f, 0));
        let (ok, err) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        spawn_pg(
            ok,
            err,
            async move {
                if let Some(pool) = POOLS.remove(&id) {
                    pool.closed.set(true);
                    pool.idle.borrow_mut().clear();
                    Ok(())
                } else {
                    Err("PG: pool is closed".to_string())
                }
            },
            |_| UNIT,
        )
    }
}

unsafe fn spawn_exec(f: u64, is_conn: bool) -> u64 {
    let id = int_of(cap(f, 0));
    let sql = text(cap(f, 1));
    let params = decode_params(cap(f, 2));
    let (ok, err) = (Own::share(cap(f, 3)), Own::share(cap(f, 4)));
    spawn_pg(
        ok,
        err,
        async move {
            if is_conn {
                run_exec(get_conn(id)?.client(), &sql, &params).await
            } else {
                let pool = get_pool(id)?;
                let conn = PgPool::checkout(&pool).await?;
                run_exec(conn.client(), &sql, &params).await
            }
        },
        |n| imm(n as i32 as i64),
    )
}

unsafe fn spawn_query(f: u64, is_conn: bool) -> u64 {
    let ctors = [Own::share(cap(f, 0)), Own::share(cap(f, 1)), Own::share(cap(f, 2)), Own::share(cap(f, 3)), Own::share(cap(f, 4))];
    let id = int_of(cap(f, 5));
    let sql = text(cap(f, 6));
    let params = decode_params(cap(f, 7));
    let (ok, err) = (Own::share(cap(f, 8)), Own::share(cap(f, 9)));
    spawn_pg(
        ok,
        err,
        async move {
            if is_conn {
                run_query(get_conn(id)?.client(), &sql, &params).await
            } else {
                let pool = get_pool(id)?;
                let conn = PgPool::checkout(&pool).await?;
                run_query(conn.client(), &sql, &params).await
            }
        },
        move |rows| encode_rows(&ctors, rows),
    )
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_exec(pool: u64, sql: u64, params: u64, ok: u64, err: u64) -> u64 {
    effect(pg_exec_code, &[pool, sql, params, ok, err])
}

extern "C-unwind" fn pg_exec_code(f: u64, _: u64) -> u64 { unsafe { spawn_exec(f, false) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_exec_batch(pool: u64, sql: u64, ok: u64, err: u64) -> u64 {
    effect(pg_exec_batch_code, &[pool, sql, ok, err])
}

extern "C-unwind" fn pg_exec_batch_code(f: u64, _: u64) -> u64 {
    unsafe {
        let id = int_of(cap(f, 0));
        let sql = text(cap(f, 1));
        let (ok, err) = (Own::share(cap(f, 2)), Own::share(cap(f, 3)));
        spawn_pg(
            ok,
            err,
            async move {
                let pool = get_pool(id)?;
                let conn = PgPool::checkout(&pool).await?;
                conn.client().batch_execute(&sql).await.map_err(|e| e.to_string())
            },
            |_| UNIT,
        )
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_query(
    mk_null: u64,
    mk_bool: u64,
    mk_int: u64,
    mk_num: u64,
    mk_text: u64,
    pool: u64,
    sql: u64,
    params: u64,
    ok: u64,
    err: u64,
) -> u64 {
    effect(pg_query_code, &[mk_null, mk_bool, mk_int, mk_num, mk_text, pool, sql, params, ok, err])
}

extern "C-unwind" fn pg_query_code(f: u64, _: u64) -> u64 { unsafe { spawn_query(f, false) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_checkout(pool: u64, ok: u64, err: u64) -> u64 {
    effect(pg_checkout_code, &[pool, ok, err])
}

extern "C-unwind" fn pg_checkout_code(f: u64, _: u64) -> u64 {
    unsafe {
        let id = int_of(cap(f, 0));
        let (ok, err) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        spawn_pg(
            ok,
            err,
            async move {
                let pool = get_pool(id)?;
                PgPool::checkout(&pool).await
            },
            |conn| {
                let cid = next_id();
                CONNS.insert(cid, conn);
                imm(cid)
            },
        )
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_release(conn: u64, ok: u64, err: u64) -> u64 {
    effect(pg_release_code, &[conn, ok, err])
}

extern "C-unwind" fn pg_release_code(f: u64, _: u64) -> u64 {
    unsafe {
        let cid = int_of(cap(f, 0));
        let (ok, err) = (Own::share(cap(f, 1)), Own::share(cap(f, 2)));
        spawn_pg(
            ok,
            err,
            async move {
                if CONNS.remove(&cid).is_some() {
                    Ok(())
                } else {
                    Err("PG: connection handle is closed".to_string())
                }
            },
            |_| UNIT,
        )
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_conn_exec(conn: u64, sql: u64, params: u64, ok: u64, err: u64) -> u64 {
    effect(pg_conn_exec_code, &[conn, sql, params, ok, err])
}

extern "C-unwind" fn pg_conn_exec_code(f: u64, _: u64) -> u64 { unsafe { spawn_exec(f, true) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_pg_conn_query(
    mk_null: u64,
    mk_bool: u64,
    mk_int: u64,
    mk_num: u64,
    mk_text: u64,
    conn: u64,
    sql: u64,
    params: u64,
    ok: u64,
    err: u64,
) -> u64 {
    effect(pg_conn_query_code, &[mk_null, mk_bool, mk_int, mk_num, mk_text, conn, sql, params, ok, err])
}

extern "C-unwind" fn pg_conn_query_code(f: u64, _: u64) -> u64 { unsafe { spawn_query(f, true) } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_val_tosql_encodes_types() {
        let mut out = BytesMut::new();
        assert!(matches!(PgVal::Null.to_sql(&Type::TEXT, &mut out).unwrap(), IsNull::Yes));

        out.clear();
        PgVal::Bool(true).to_sql(&Type::BOOL, &mut out).unwrap();
        assert_eq!(&out[..], &[1]);

        out.clear();
        PgVal::Int(42).to_sql(&Type::INT4, &mut out).unwrap();
        assert_eq!(&out[..], &42i32.to_be_bytes());

        out.clear();
        PgVal::Int(42).to_sql(&Type::INT2, &mut out).unwrap();
        assert_eq!(&out[..], &42i16.to_be_bytes());

        out.clear();
        PgVal::Num(1.5).to_sql(&Type::FLOAT8, &mut out).unwrap();
        assert_eq!(&out[..], &1.5f64.to_be_bytes());

        out.clear();
        PgVal::Text("hello".into()).to_sql(&Type::TEXT, &mut out).unwrap();
        assert_eq!(&out[..], b"hello");

        out.clear();
        PgVal::Text("6ba7b810-9dad-11d1-80b4-00c04fd430c8".into()).to_sql(&Type::UUID, &mut out).unwrap();
        assert_eq!(out.len(), 16);
    }
}
