//! `Pursc.PG`: asynchronous PostgreSQL client and connection pool over `tokio-postgres`.
use super::*;
use crate::buffer::int_of;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::error::Error;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, InvalidDnsNameError, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::spawn_local;
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tokio_postgres::types::{private::BytesMut, FromSql, IsNull, ToSql, Type};
use tokio_postgres::{Client, Config, Row, Statement};
use tokio_rustls::TlsConnector;
use uuid::Uuid;

/// libpq's `sslmode` over rustls: `prefer` and `require` encrypt without authenticating the server, `verify-ca`
/// checks its chain against `sslrootcert` (a PEM file, or `system` for the bundled web roots, the default) and
/// `verify-full` also checks its host name. `sslrootcert` with `require` means `verify-ca`, as in libpq.
#[derive(Debug)]
struct PgVerifier {
    chain: Option<Arc<WebPkiServerVerifier>>,
    check_name: bool,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PgVerifier {
    fn verify_server_cert(
        &self,
        end: &CertificateDer,
        inter: &[CertificateDer],
        name: &ServerName,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.chain.as_ref().map(|v| v.verify_server_cert(end, inter, name, ocsp, now)) {
            Some(Err(rustls::Error::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. })))
                if !self.check_name => Ok(ServerCertVerified::assertion()),
            Some(r) => r,
            None => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, d, &self.algs)
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.algs.supported_schemes() }
}

#[derive(Clone)]
struct PgTls(Arc<ClientConfig>);

struct PgTlsConnect(Arc<ClientConfig>, ServerName<'static>);

struct PgTlsStream<S>(tokio_rustls::client::TlsStream<S>);

impl<S: AsyncRead + AsyncWrite + Unpin + 'static> MakeTlsConnect<S> for PgTls {
    type Stream = PgTlsStream<S>;
    type TlsConnect = PgTlsConnect;
    type Error = InvalidDnsNameError;

    fn make_tls_connect(&mut self, domain: &str) -> Result<PgTlsConnect, InvalidDnsNameError> {
        Ok(PgTlsConnect(self.0.clone(), ServerName::try_from(domain)?.to_owned()))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + 'static> TlsConnect<S> for PgTlsConnect {
    type Stream = PgTlsStream<S>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<PgTlsStream<S>>>>>;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move { TlsConnector::from(self.0).connect(self.1, stream).await.map(PgTlsStream) })
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> TlsStream for PgTlsStream<S> {
    fn channel_binding(&self) -> ChannelBinding {
        self.0.get_ref().1.peer_certificates().and_then(|c| c.first())
            .map_or_else(ChannelBinding::none, |c| ChannelBinding::tls_server_end_point(end_point_hash(c)))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for PgTlsStream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for PgTlsStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.0).poll_flush(cx) }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.0).poll_shutdown(cx) }
}

/// RFC 5929 `tls-server-end-point`: the certificate hashed with its signature's hash, SHA-256 below SHA-384.
fn end_point_hash(cert: &[u8]) -> Vec<u8> {
    fn tlv(d: &[u8]) -> Option<(&[u8], &[u8])> {
        let (&len, d) = d.get(1..)?.split_first()?;
        let (len, d) = match len {
            0..0x80 => (len as usize, d),
            _ => d.split_at_checked((len & 0x7f) as usize).map(|(n, d)| (n.iter().fold(0, |a, &b| a << 8 | b as usize), d))?,
        };
        d.split_at_checked(len)
    }
    const RSA: [u8; 8] = [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1];
    const ECDSA: [u8; 7] = [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3];
    let oid = tlv(cert).and_then(|(c, _)| tlv(c)).and_then(|(_, rest)| tlv(rest)).and_then(|(alg, _)| tlv(alg)).map(|(oid, _)| oid);
    let alg = match oid.and_then(|o| o.split_last()) {
        Some((12, p)) if p == RSA => &ring::digest::SHA384,
        Some((3, p)) if p == ECDSA => &ring::digest::SHA384,
        Some((13, p)) if p == RSA => &ring::digest::SHA512,
        Some((4, p)) if p == ECDSA => &ring::digest::SHA512,
        _ => &ring::digest::SHA256,
    };
    ring::digest::digest(alg, cert).as_ref().to_vec()
}

/// Parses `connstr`, taking out the `verify-*` modes and `sslrootcert` that tokio-postgres does not know.
fn pg_config(connstr: &str) -> Result<(Config, PgTls), String> {
    let url = connstr.starts_with("postgres://") || connstr.starts_with("postgresql://");
    let delims: &[char] = if url { &['?', '&'] } else { &[' ', '\t', '\n'] };
    let (mut verify, mut root, mut rest) = (None, None, String::new());
    for piece in connstr.split_inclusive(delims) {
        let kv = piece.trim_end_matches(delims);
        match kv.split_once('=') {
            Some(("sslmode", m @ ("verify-ca" | "verify-full"))) => {
                verify = Some(m == "verify-full");
                rest += "sslmode=require";
                rest += &piece[kv.len()..];
            }
            Some(("sslrootcert", path)) => root = Some(path),
            _ => rest += piece,
        }
    }
    let cfg: Config = rest.parse().map_err(|e| format!("PG: {e}"))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let chain = match (verify, root) {
        (None, None) => None,
        _ => {
            let mut roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            if let Some(path) = root.filter(|p| *p != "system") {
                roots = RootCertStore::empty();
                roots.add_parsable_certificates(crate::http::read_certs(path).map_err(|e| format!("PG: sslrootcert: {e}"))?);
            }
            Some(WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().map_err(|e| format!("PG: {e}"))?)
        }
    };
    let verifier = PgVerifier { chain, check_name: verify.unwrap_or(false), algs: provider.signature_verification_algorithms };
    let tls = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("PG: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok((cfg, PgTls(Arc::new(tls))))
}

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

/// The error with its cause: tokio-postgres's own message is only its kind, such as `db error`.
fn pg_err(e: tokio_postgres::Error) -> String {
    match e.source() {
        Some(cause) => format!("{e}: {cause}"),
        None => e.to_string(),
    }
}

fn decode_col(row: &Row, idx: usize) -> Result<PgVal, String> {
    let map_opt = |r: Result<Option<PgVal>, tokio_postgres::Error>| r.map(|o| o.unwrap_or(PgVal::Null)).map_err(pg_err);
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

/// When idle connections leave the pool, and how many prepared statements each keeps. A zero duration never expires.
struct Limits {
    idle_timeout: Duration,
    max_lifetime: Duration,
    statements: usize,
}

/// A connection idle for this long is pinged before reuse, so one a server or proxy dropped is replaced.
const PING_AFTER: Duration = Duration::from_secs(1);

struct PgConn {
    client: Client,
    born: Instant,
    used: Cell<Instant>,
    statements: RefCell<HashMap<String, Statement>>,
}

impl PgConn {
    fn expired(&self, l: &Limits) -> bool {
        let over = |since: Instant, d: Duration| !d.is_zero() && since.elapsed() >= d;
        self.client.is_closed() || over(self.born, l.max_lifetime) || over(self.used.get(), l.idle_timeout)
    }
}

struct PgPool {
    cfg: Config,
    tls: PgTls,
    limits: Limits,
    sem: Arc<Semaphore>,
    idle: RefCell<VecDeque<PgConn>>,
    closed: Cell<bool>,
}

struct CheckedOut {
    pool: Rc<PgPool>,
    conn: Option<PgConn>,
    _permit: OwnedSemaphorePermit,
}

impl CheckedOut {
    fn conn(&self) -> &PgConn { self.conn.as_ref().expect("checked out pg connection") }

    fn client(&self) -> &Client { &self.conn().client }

    /// The prepared statement for `sql`, from this connection's cache when it was prepared before.
    async fn statement(&self, sql: &str) -> Result<Statement, String> {
        let cache = &self.conn().statements;
        if let Some(st) = cache.borrow().get(sql) {
            return Ok(st.clone());
        }
        let st = self.client().prepare(sql).await.map_err(pg_err)?;
        let max = self.pool.limits.statements;
        if max > 0 {
            let mut cache = cache.borrow_mut();
            if cache.len() >= max {
                cache.clear();
            }
            cache.insert(sql.to_string(), st.clone());
        }
        Ok(st)
    }

    /// Runs `sql` as a cached prepared statement; a failure evicts it, so a plan a schema change invalidated is
    /// prepared again on the next call.
    async fn run<T>(&self, sql: &str, params: &[PgVal], f: impl AsyncFnOnce(&Client, &Statement, &[&(dyn ToSql + Sync)]) -> Result<T, tokio_postgres::Error>) -> Result<T, String> {
        let st = self.statement(sql).await?;
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        f(self.client(), &st, &refs).await.map_err(|e| {
            self.conn().statements.borrow_mut().remove(sql);
            pg_err(e)
        })
    }
}

impl Drop for CheckedOut {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            c.used.set(Instant::now());
            if !self.pool.closed.get() && !c.expired(&self.pool.limits) {
                self.pool.idle.borrow_mut().push_back(c);
            }
        }
    }
}

impl PgPool {
    fn new(connstr: &str, max_size: usize, limits: Limits) -> Result<Rc<Self>, String> {
        let (cfg, tls) = pg_config(connstr)?;
        let pool = Rc::new(PgPool {
            cfg,
            tls,
            limits,
            sem: Arc::new(Semaphore::new(max_size.max(1))),
            idle: RefCell::new(VecDeque::new()),
            closed: Cell::new(false),
        });
        let every = [pool.limits.idle_timeout, pool.limits.max_lifetime].into_iter().filter(|d| !d.is_zero()).min();
        if let Some(every) = every {
            let weak = Rc::downgrade(&pool);
            spawn_local(async move {
                loop {
                    tokio::time::sleep(every / 2).await;
                    match weak.upgrade() {
                        Some(p) if !p.closed.get() => p.idle.borrow_mut().retain(|c| !c.expired(&p.limits)),
                        _ => break,
                    }
                }
            });
        }
        Ok(pool)
    }

    async fn open(&self) -> Result<PgConn, String> {
        let (client, conn) = self.cfg.connect(self.tls.clone()).await.map_err(pg_err)?;
        spawn_local(async move { let _ = conn.await; });
        let now = Instant::now();
        Ok(PgConn { client, born: now, used: Cell::new(now), statements: RefCell::new(HashMap::new()) })
    }

    /// An idle connection that is still alive, else a new one.
    async fn checkout(pool: &Rc<Self>) -> Result<CheckedOut, String> {
        let closed = || if pool.closed.get() { Err("PG: pool is closed".to_string()) } else { Ok(()) };
        closed()?;
        let permit = pool.sem.clone().acquire_owned().await.map_err(|e| e.to_string())?;
        closed()?;
        let conn = loop {
            let Some(c) = pool.idle.borrow_mut().pop_back() else { break pool.open().await? };
            if c.expired(&pool.limits) || c.used.get().elapsed() >= PING_AFTER && c.client.simple_query("").await.is_err() {
                continue;
            }
            break c;
        };
        Ok(CheckedOut { pool: pool.clone(), conn: Some(conn), _permit: permit })
    }
}

/// A connection for one call: a `Conn` handle's own, or one checked out of a pool until the call ends.
enum Lease {
    Held(&'static CheckedOut),
    Taken(CheckedOut),
}

impl std::ops::Deref for Lease {
    type Target = CheckedOut;
    fn deref(&self) -> &CheckedOut {
        match self {
            Lease::Held(c) => c,
            Lease::Taken(c) => c,
        }
    }
}

async unsafe fn lease(id: i64, is_conn: bool) -> Result<Lease, String> {
    Ok(if is_conn { Lease::Held(get_conn(id)?) } else { Lease::Taken(PgPool::checkout(&get_pool(id)?).await?) })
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

async fn run_exec(c: &CheckedOut, sql: &str, params: &[PgVal]) -> Result<i64, String> {
    c.run(sql, params, async |client, st, ps| client.execute(st, ps).await).await.map(|n| n as i64)
}

async fn run_query(c: &CheckedOut, sql: &str, params: &[PgVal]) -> Result<Vec<Vec<PgVal>>, String> {
    let rows = c.run(sql, params, async |client, st, ps| client.query(st, ps).await).await?;
    rows.iter().map(|r| (0..r.len()).map(|i| decode_col(r, i)).collect()).collect()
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
pub unsafe extern "C-unwind" fn rt_pg_connect(max_size: u64, idle_timeout: u64, max_lifetime: u64, statements: u64, connstr: u64, ok: u64, err: u64) -> u64 {
    effect(pg_connect_code, &[max_size, idle_timeout, max_lifetime, statements, connstr, ok, err])
}

extern "C-unwind" fn pg_connect_code(f: u64, _: u64) -> u64 {
    unsafe {
        let n = |i| int_of(cap(f, i)).max(0) as u64;
        let limits = Limits { idle_timeout: Duration::from_secs(n(1)), max_lifetime: Duration::from_secs(n(2)), statements: n(3) as usize };
        let max_size = n(0) as usize;
        let connstr = text(cap(f, 4));
        let (ok, err) = (Own::share(cap(f, 5)), Own::share(cap(f, 6)));
        spawn_pg(
            ok,
            err,
            async move {
                let pool = PgPool::new(&connstr, max_size, limits)?;
                let conn = pool.open().await?;
                pool.idle.borrow_mut().push_back(conn);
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
            run_exec(&*lease(id, is_conn).await?, &sql, &params).await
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
            run_query(&*lease(id, is_conn).await?, &sql, &params).await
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
                conn.client().batch_execute(&sql).await.map_err(pg_err)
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
    use tokio_postgres::config::SslMode;

    #[test]
    fn pg_config_maps_libpq_ssl_modes() {
        let mode = |s: &str| pg_config(s).map(|(c, _)| (c.get_ssl_mode(), c.get_dbname().map(str::to_string)));
        let db = Some("db".to_string());
        assert_eq!(mode("postgres://u@h/db?sslmode=verify-full&sslrootcert=system"), Ok((SslMode::Require, db.clone())));
        assert_eq!(mode("postgres://u@h/db?sslrootcert=system&sslmode=verify-ca"), Ok((SslMode::Require, db.clone())));
        assert_eq!(mode("host=h dbname=db sslmode=verify-full"), Ok((SslMode::Require, db.clone())));
        assert_eq!(mode("postgresql://u@h/db"), Ok((SslMode::Prefer, db)));
        assert!(mode("postgres://u@h/db?sslrootcert=/missing.pem").is_err());
        assert!(mode("postgres://u@h/db?sslmode=bogus").is_err());
    }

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
