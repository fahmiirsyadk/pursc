//! `Pursc.PG`: asynchronous PostgreSQL pool and query bindings implemented in pursrt-ext's `pg.rs`.
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Pursc.PG.mkParamImpl", "rt_pg_param", 2),
    rt("Pursc.PG.connectFx", "rt_pg_connect", 7),
    rt("Pursc.PG.closeFx", "rt_pg_close", 3),
    rt("Pursc.PG.execFx", "rt_pg_exec", 5),
    rt("Pursc.PG.execBatchFx", "rt_pg_exec_batch", 4),
    rt("Pursc.PG.queryFx", "rt_pg_query", 10),
    rt("Pursc.PG.checkoutFx", "rt_pg_checkout", 3),
    rt("Pursc.PG.releaseFx", "rt_pg_release", 3),
    rt("Pursc.PG.connExecFx", "rt_pg_conn_exec", 5),
    rt("Pursc.PG.connQueryFx", "rt_pg_conn_query", 10),
];
