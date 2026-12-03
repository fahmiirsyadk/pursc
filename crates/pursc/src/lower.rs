//! AST -> Native IR: ANF, saturated direct calls, closures and partial application, records,
//! type classes resolved at compile time where the dictionary is a known instance, dictionary
//! methods resolved to primitive ops, pattern matching compiled to tests + join points, top-level
//! constants as static data or evaluated once before `main`.
use crate::corefn::*;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeSet, HashMap};

pub type V = u32;
pub type Jn = u32;

#[derive(Clone, Copy, Debug)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Neg, Eq, Ne, Lt, Le, Gt, Ge, Max, Min, And, Or, Not, Cmp,
    SAppend, SEq, SNe, SLt, SLe, SGt, SGe, SCmp, ShowInt, ShowStr,
}

impl Op {
    /// The result is a new heap value (a string); every other op yields an immediate.
    pub fn allocates(self) -> bool { matches!(self, Op::SAppend | Op::ShowInt | Op::ShowStr) }
    fn arity(self) -> usize { if matches!(self, Op::Neg | Op::Not | Op::ShowInt | Op::ShowStr) { 1 } else { 2 } }
}

#[derive(Clone, Debug)]
pub enum Rhs {
    Imm(i64),
    Prim(Op, Vec<V>),
    Call(usize, Vec<V>),
    Clo(usize, Vec<V>),
    Apply(V, V),
    Alloc(u16, Vec<V>),
    AllocAt(V, u16, Vec<V>),
    Field(V, u16),
    /// Field of a record by label (an immediate). Owned result.
    Select(V, i64),
    /// Shallow copy of a record. Owned result.
    Copy(V),
    /// Replaces a field of an owned record in place; yields the record.
    Set(V, i64, V),
    Block(Box<T>),
    /// Address of static data, borrowed.
    Static(usize),
    /// Value of a top-level constant, borrowed.
    Global(usize),
    /// Stores the value of a top-level constant (consumed) and makes it immortal.
    SetGlobal(usize, V),
    /// Release a matched cell. Unique: hand `kept` fields over, dec the rest, then reuse or free the
    /// cell. Shared: inc `kept`, dec the cell. Yields the cell as a reuse token (or 0).
    DropSpec { x: V, nf: u16, kept: Vec<(V, u16)>, reuse: bool },
    PrintInt(V),
    Print(V),
}

#[derive(Clone, Debug)]
pub enum T {
    Let(V, Rhs, Box<T>),
    Dup(V, Box<T>),
    Drop(V, Box<T>),
    Ret(V),
    Tail(Rhs),
    If(V, Box<T>, Box<T>),
    IsCtor(V, u16, u16, Box<T>, Box<T>),
    Join(Jn, Box<T>, Box<T>),
    Jump(Jn),
    Fail,
}

pub struct Func { pub name: String, pub params: Vec<V>, pub body: T, pub closure: bool }
/// A word of static data: an immediate, the address of another static cell, or a function address.
#[derive(Clone, Copy, Debug)]
pub enum SVal { Imm(i64), Ref(usize), Code(usize) }
#[derive(Debug)]
pub enum Static { Cell(u16, Vec<SVal>), Str(String) }
pub struct Program { pub funcs: Vec<Func>, pub statics: Vec<Static>, pub ncafs: usize, pub nvars: V }

pub const fn imm(n: i64) -> i64 { (n << 1) | 1 }
pub const TRUE: i64 = imm(1);
pub const FALSE: i64 = imm(0);
pub const UNIT: i64 = imm(0);
/// Tag of closure cells `[rc | CLO | 1 + ncaptured][code address, raw][captured...]`.
pub const CLO: u16 = 0xFFFF;
/// Tag of record cells `[rc | REC | 2n][label0, value0, label1, value1, ...]`; labels are immediates.
pub const REC: u16 = 0xFFFE;
/// Tag of string cells `[rc | STR | words][byte length, raw][UTF-8 bytes...]`.
pub const STR: u16 = 0xFFFD;
/// `Data.Ordering` constructors, in declaration order: `LT | GT | EQ`.
const ORDERING: [&str; 3] = ["LT", "GT", "EQ"];

pub fn bx(t: T) -> Box<T> { Box::new(t) }

enum G { Fn(usize, usize), Alias(Ex), Ctor(u16, u16), Static(usize), Caf(usize) }
/// A top-level function or constructor that can be called saturated, or partially applied.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Callee { Fn(usize, usize), Ctor(u16, usize) }
type Env = HashMap<String, V>;
type B = Vec<(V, Rhs)>;

impl Callee {
    fn arity(self) -> usize { match self { Callee::Fn(_, ar) | Callee::Ctor(_, ar) => ar } }
}

struct Lw {
    m: String,
    g: HashMap<String, G>,
    /// Class method selectors: `name = \dict -> case dict of { v -> v.label }`.
    sels: HashMap<String, String>,
    /// Functions that only forward to a global: `name _ = target`.
    thin: HashMap<String, (usize, Ex)>,
    labels: HashMap<String, i64>,
    nv: V,
    nj: Jn,
    top: usize,
    extra: Vec<Func>,
    stages: HashMap<(Callee, usize), usize>,
    statics: Vec<Static>,
    /// Static cells of string literals and of top-level functions used as values.
    strs: HashMap<String, usize>,
    fstatics: HashMap<Callee, usize>,
    /// Fields of static top-level records, so accessors on them resolve at compile time.
    recs: HashMap<String, Vec<(String, Ex)>>,
    cafs: Vec<Ex>,
}

fn wrap(b: B, t: T) -> T { b.into_iter().rev().fold(t, |k, (v, r)| T::Let(v, r, bx(k))) }

fn spine(e: &Ex) -> (Ex, Vec<Ex>) {
    let (mut e, mut args) = (e, vec![]);
    while let Ex::App(f, a) = e { args.push((**a).clone()); e = f; }
    args.reverse();
    (e.clone(), args)
}

fn rebuild(h: Ex, args: Vec<Ex>) -> Ex { args.into_iter().fold(h, |f, a| Ex::App(Box::new(f), Box::new(a))) }

fn is_dict(e: &Ex, names: &[&str]) -> bool { dict(e).is_some_and(|d| names.contains(&d)) }

fn dict(e: &Ex) -> Option<&str> { if let Ex::Var(Some(_), d) = e { Some(d) } else { None } }

fn binder_names(b: &Binder, out: &mut Vec<String>) {
    match b {
        Binder::Null | Binder::Lit(_) => {}
        Binder::Var(n) => out.push(n.clone()),
        Binder::Named(n, p) => { out.push(n.clone()); binder_names(p, out) }
        Binder::Ctor(_, bs) => for x in bs { binder_names(x, out) },
        Binder::Rec(fs) => for (_, x) in fs { binder_names(x, out) },
    }
}

/// Collects the local variables of `e` that are not bound inside it.
fn free(e: &Ex, bound: &mut Vec<String>, out: &mut BTreeSet<String>) {
    match e {
        Ex::Lit(_) | Ex::Ctor(..) | Ex::Var(Some(_), _) => {}
        Ex::Var(None, n) => { if !bound.contains(n) { out.insert(n.clone()); } }
        Ex::App(f, a) => { free(f, bound, out); free(a, bound, out) }
        Ex::Abs(x, b) => { bound.push(x.clone()); free(b, bound, out); bound.pop(); }
        Ex::Let(bs, body) => {
            let n = bound.len();
            for (x, e, rec) in bs {
                if *rec { bound.push(x.clone()); free(e, bound, out); } else { free(e, bound, out); bound.push(x.clone()); }
            }
            free(body, bound, out);
            bound.truncate(n);
        }
        Ex::Rec(fs) => for (_, x) in fs { free(x, bound, out) },
        Ex::Accessor(_, x) => free(x, bound, out),
        Ex::Update(x, fs) => {
            free(x, bound, out);
            for (_, y) in fs { free(y, bound, out) }
        }
        Ex::Case(ss, alts) => {
            for s in ss { free(s, bound, out) }
            for a in alts {
                let n = bound.len();
                for b in &a.binders { binder_names(b, bound) }
                match &a.body {
                    Body::Plain(x) => free(x, bound, out),
                    Body::Guarded(gs) => for (g, x) in gs { free(g, bound, out); free(x, bound, out) },
                }
                bound.truncate(n);
            }
        }
    }
}

/// The label of a class method selector `\d -> case d of v -> v.label`.
fn selector(e: &Ex) -> Option<String> {
    let Ex::Abs(d, body) = e else { return None };
    let Ex::Case(ss, alts) = &**body else { return None };
    let ([Ex::Var(None, s)], [Alt { binders, body: Body::Plain(Ex::Accessor(l, inner)) }]) = (ss.as_slice(), alts.as_slice()) else { return None };
    let ([Binder::Var(v)], Ex::Var(None, w)) = (binders.as_slice(), &**inner) else { return None };
    (s == d && v == w).then(|| l.clone())
}

/// `\_ .. -> g` for a global `g`: the arguments are dropped.
fn thin_target(e: &Ex) -> Option<Ex> {
    let mut b = e;
    while let Ex::Abs(_, x) = b { b = x; }
    matches!(b, Ex::Var(Some(_), _)).then(|| b.clone())
}

/// Record-valued top-level declarations (instance dictionaries, records) get their function fields
/// lifted to top-level functions, so a known dictionary's method is a direct call target.
fn lift(m: &str, decls: &[(String, Ex)]) -> Vec<(String, Ex)> {
    let mut out = vec![];
    for (name, e) in decls {
        let mut e = e.clone();
        if let Ex::Rec(fs) = &mut e {
            for (l, x) in fs.iter_mut() {
                if matches!(x, Ex::Abs(..)) {
                    let n = format!("{name}${l}");
                    out.push((n.clone(), std::mem::replace(x, Ex::Var(Some(m.to_string()), n))));
                }
            }
        }
        out.push((name.clone(), e));
    }
    out
}

/// A Prelude class method at a dictionary we compile to a primitive op.
fn method(m: &str, n: &str, d: &str) -> Option<Op> {
    let int = matches!(d, "semiringInt" | "ringInt" | "euclideanRingInt" | "ordInt");
    let (eq, ord_s) = (matches!(d, "eqInt" | "eqBoolean"), d == "ordString");
    Some(match (m, n) {
        ("Data.Semiring", "add") if int => Op::Add,
        ("Data.Semiring", "mul") if int => Op::Mul,
        ("Data.Ring", "sub") if int => Op::Sub,
        ("Data.Ring", "negate") if int => Op::Neg,
        ("Data.EuclideanRing", "div") if int => Op::Div,
        ("Data.EuclideanRing", "mod") if int => Op::Mod,
        ("Data.Eq", "eq") if eq => Op::Eq,
        ("Data.Eq", "notEq") if eq => Op::Ne,
        ("Data.Eq", "eq") if d == "eqString" => Op::SEq,
        ("Data.Eq", "notEq") if d == "eqString" => Op::SNe,
        ("Data.Ord", "compare") if int => Op::Cmp,
        ("Data.Ord", "lessThan") if int => Op::Lt,
        ("Data.Ord", "lessThanOrEq") if int => Op::Le,
        ("Data.Ord", "greaterThan") if int => Op::Gt,
        ("Data.Ord", "greaterThanOrEq") if int => Op::Ge,
        ("Data.Ord", "max") if int => Op::Max,
        ("Data.Ord", "min") if int => Op::Min,
        ("Data.Ord", "compare") if ord_s => Op::SCmp,
        ("Data.Ord", "lessThan") if ord_s => Op::SLt,
        ("Data.Ord", "lessThanOrEq") if ord_s => Op::SLe,
        ("Data.Ord", "greaterThan") if ord_s => Op::SGt,
        ("Data.Ord", "greaterThanOrEq") if ord_s => Op::SGe,
        ("Data.HeytingAlgebra", "conj") if d == "heytingAlgebraBoolean" => Op::And,
        ("Data.HeytingAlgebra", "disj") if d == "heytingAlgebraBoolean" => Op::Or,
        ("Data.HeytingAlgebra", "not") if d == "heytingAlgebraBoolean" => Op::Not,
        ("Data.Semigroup", "append") if d == "semigroupString" => Op::SAppend,
        ("Data.Show", "show") if d == "showInt" => Op::ShowInt,
        ("Data.Show", "show") if d == "showString" => Op::ShowStr,
        _ => return None,
    })
}

pub fn lower(m: &Module) -> Result<Program> {
    let mut lw = Lw {
        m: m.name.clone(), g: HashMap::new(), sels: HashMap::new(), thin: HashMap::new(), labels: HashMap::new(),
        nv: 0, nj: 0, top: 0, extra: vec![], stages: HashMap::new(),
        statics: vec![], strs: HashMap::new(), fstatics: HashMap::new(), recs: HashMap::new(), cafs: vec![],
    };
    for (t, c) in ORDERING.iter().enumerate() { lw.g.insert(c.to_string(), G::Ctor(t as u16, 0)); }
    let decls = lift(&m.name, &m.decls);
    let mut tags: HashMap<&str, u16> = HashMap::new();
    let mut fns = vec![];
    for (name, e) in &decls {
        match e {
            Ex::Ctor(ty, c, nf) => {
                let t = tags.entry(ty).or_insert(0);
                lw.g.insert(c.clone(), G::Ctor(*t, *nf as u16));
                *t += 1;
            }
            Ex::Abs(..) => {
                let mut ar = 0;
                let mut b = e;
                while let Ex::Abs(_, x) = b { ar += 1; b = x; }
                if let Some(l) = selector(e) { lw.sels.insert(name.clone(), l); }
                if let Some(t) = thin_target(e) { lw.thin.insert(name.clone(), (ar, t)); }
                lw.g.insert(name.clone(), G::Fn(fns.len(), ar));
                fns.push((name, e));
            }
            _ if name == "main" => {}
            _ => { lw.g.insert(name.clone(), G::Alias(e.clone())); }
        }
    }
    lw.top = fns.len();
    for (name, _) in &decls {
        let Some(G::Alias(e)) = lw.g.get(name) else { continue };
        let r = lw.resolve(e);
        if name == "main" || lw.inline(&r) { continue }
        match lw.constant(&r) {
            Some(SVal::Ref(i)) => {
                if let Ex::Rec(fs) = &r { lw.recs.insert(name.clone(), fs.clone()); }
                lw.g.insert(name.clone(), G::Static(i));
            }
            Some(_) => {}
            None => { lw.g.insert(name.clone(), G::Caf(lw.cafs.len())); lw.cafs.push(r); }
        }
    }
    let mut funcs = vec![];
    for (name, e) in fns {
        let (mut env, mut params, mut b) = (Env::new(), vec![], e);
        while let Ex::Abs(a, x) = b { let v = lw.fresh(); env.insert(a.clone(), v); params.push(v); b = x; }
        let body = lw.tail(b, &env).map_err(|err| anyhow!("in {name}: {err}"))?;
        funcs.push(Func { name: format!("ps_{}", name.replace(|c: char| !c.is_ascii_alphanumeric(), "_")), params, body, closure: false });
    }
    let main = &decls.iter().find(|(n, _)| n == "main").ok_or_else(|| anyhow!("no main"))?.1;
    let mut b = vec![];
    let cafs = std::mem::take(&mut lw.cafs);
    for (k, e) in cafs.iter().enumerate() {
        let v = lw.val(e, &Env::new(), &mut b).map_err(|err| anyhow!("in a top-level constant: {err}"))?;
        lw.bind(&mut b, Rhs::SetGlobal(k, v));
    }
    lw.eff(main, &Env::new(), &mut b).map_err(|err| anyhow!("in main: {err}"))?;
    let u = lw.fresh();
    b.push((u, Rhs::Imm(UNIT)));
    funcs.extend(lw.extra);
    funcs.push(Func { name: "pursc_main".into(), params: vec![], body: wrap(b, T::Ret(u)), closure: false });
    Ok(Program { funcs, statics: lw.statics, ncafs: cafs.len(), nvars: lw.nv })
}

impl Lw {
    fn fresh(&mut self) -> V { self.nv += 1; self.nv }

    fn bind(&mut self, b: &mut B, r: Rhs) -> V { let v = self.fresh(); b.push((v, r)); v }

    fn label(&mut self, s: &str) -> i64 {
        let n = self.labels.len() as i64 + 1;
        imm(*self.labels.entry(s.to_string()).or_insert(n))
    }

    fn vals(&mut self, es: &[Ex], env: &Env, b: &mut B) -> Result<Vec<V>> {
        es.iter().map(|e| self.val(e, env, b)).collect()
    }

    /// Expands module-level aliases (hoisted dictionary applications like `add = add semiringInt`),
    /// selects known record fields and class methods of known dictionaries, and inlines forwarders.
    fn resolve(&self, e: &Ex) -> Ex {
        let (h, args) = spine(e);
        match &h {
            Ex::Accessor(l, inner) => {
                let r = self.resolve(inner);
                let fs = match &r {
                    Ex::Rec(fs) => Some(fs),
                    Ex::Var(Some(m), n) if *m == self.m => self.recs.get(n),
                    _ => None,
                };
                match fs.and_then(|fs| fs.iter().find(|(k, _)| k == l)) {
                    Some((_, x)) => self.resolve(&rebuild(x.clone(), args)),
                    None => rebuild(Ex::Accessor(l.clone(), Box::new(r)), args),
                }
            }
            Ex::Var(Some(m), n) if *m == self.m => {
                if let Some(G::Alias(a)) = self.g.get(n) { return self.resolve(&rebuild(a.clone(), args)) }
                if let (Some(l), Some((d, rest))) = (self.sels.get(n), args.split_first()) {
                    return self.resolve(&rebuild(Ex::Accessor(l.clone(), Box::new(d.clone())), rest.to_vec()));
                }
                if let Some((k, target)) = self.thin.get(n) {
                    if args.len() >= *k { return self.resolve(&rebuild(target.clone(), args[*k..].to_vec())) }
                }
                rebuild(h, args)
            }
            Ex::Var(Some(m), n) if m == "Data.Function" && n == "apply" && args.len() >= 2 => {
                let mut it = args.into_iter();
                let (f, x) = (it.next().unwrap(), it.next().unwrap());
                self.resolve(&rebuild(Ex::App(Box::new(f), Box::new(x)), it.collect()))
            }
            _ => rebuild(h, args),
        }
    }

    fn val(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<V> {
        match e {
            Ex::Lit(Lit::Int(n)) => Ok(self.bind(b, Rhs::Imm(imm(*n as i32 as i64)))),
            Ex::Lit(Lit::Bool(x)) => Ok(self.bind(b, Rhs::Imm(if *x { TRUE } else { FALSE }))),
            Ex::Lit(Lit::Str(s)) => { let i = self.str_static(s); Ok(self.bind(b, Rhs::Static(i))) }
            Ex::Var(None, n) => env.get(n).copied().ok_or_else(|| anyhow!("unbound {n}")),
            Ex::Case(..) | Ex::Let(..) => {
                let t = self.tail(e, env)?;
                Ok(self.bind(b, Rhs::Block(bx(t))))
            }
            Ex::Abs(x, body) => self.closure(None, x, body, env, b),
            Ex::Rec(fs) => {
                let mut vs = vec![];
                for (l, x) in fs {
                    let k = self.label(l);
                    vs.push(self.bind(b, Rhs::Imm(k)));
                    vs.push(self.val(x, env, b)?);
                }
                Ok(self.bind(b, Rhs::Alloc(REC, vs)))
            }
            Ex::Accessor(..) => match self.resolve(e) {
                Ex::Accessor(l, inner) => {
                    let v = self.val(&inner, env, b)?;
                    let k = self.label(&l);
                    Ok(self.bind(b, Rhs::Select(v, k)))
                }
                r => self.val(&r, env, b),
            },
            Ex::Update(r, fs) => {
                let v = self.val(r, env, b)?;
                let mut c = self.bind(b, Rhs::Copy(v));
                for (l, x) in fs {
                    let xv = self.val(x, env, b)?;
                    let k = self.label(l);
                    c = self.bind(b, Rhs::Set(c, k, xv));
                }
                Ok(c)
            }
            _ => match self.app(e, env, b)? {
                Ok(r) => Ok(self.bind(b, r)),
                Err(v) => Ok(v),
            },
        }
    }

    /// Lowers a global reference or application. `Err(v)` means "already a value".
    fn app(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<std::result::Result<Rhs, V>> {
        let (h, args) = spine(&self.resolve(e));
        let Ex::Var(Some(m), n) = &h else {
            let f = self.val(&h, env, b)?;
            return self.apply(f, &args, env, b);
        };
        if m == "Data.Boolean" && n == "otherwise" { return Ok(Ok(Rhs::Imm(TRUE))) }
        if m == "Prim" && n == "undefined" { return Ok(Ok(Rhs::Imm(UNIT))) }
        if let Some(t) = ORDERING.iter().position(|c| c == n).filter(|_| m == "Data.Ordering") { return Ok(Ok(Rhs::Imm(imm(t as i64)))) }
        if *m == self.m {
            let callee = match self.g.get(n) {
                Some(&G::Fn(i, ar)) => Callee::Fn(i, ar),
                Some(&G::Ctor(t, 0)) if args.is_empty() => return Ok(Ok(Rhs::Imm(imm(t as i64)))),
                Some(&G::Ctor(t, nf)) => Callee::Ctor(t, nf as usize),
                Some(&G::Static(i)) => { let f = self.bind(b, Rhs::Static(i)); return self.apply(f, &args, env, b) }
                Some(&G::Caf(k)) => { let f = self.bind(b, Rhs::Global(k)); return self.apply(f, &args, env, b) }
                _ => bail!("unknown {n}"),
            };
            return self.global(callee, &args, env, b);
        }
        let d = args.first().and_then(dict);
        if let Some(op) = d.and_then(|d| method(m, n, d)) {
            if args.len() != op.arity() + 1 { bail!("{m}.{n} is only supported saturated") }
            return Ok(Ok(Rhs::Prim(op, self.vals(&args[1..], env, b)?)));
        }
        bail!("unsupported reference {m}.{n}{}", d.map(|d| format!(" at {d}")).unwrap_or_default())
    }

    /// Saturated calls are direct; fewer arguments build a closure over the stage that waits for the rest;
    /// extra arguments apply the call's result.
    fn global(&mut self, c: Callee, args: &[Ex], env: &Env, b: &mut B) -> Result<std::result::Result<Rhs, V>> {
        let ar = c.arity();
        if args.is_empty() { return Ok(Ok(Rhs::Static(self.fn_static(c)))) }
        if args.len() < ar {
            let caps = self.vals(args, env, b)?;
            return Ok(Ok(Rhs::Clo(self.stage(c, args.len()), caps)));
        }
        let (now, rest) = args.split_at(ar);
        let vs = self.vals(now, env, b)?;
        let r = match c { Callee::Fn(i, _) => Rhs::Call(i, vs), Callee::Ctor(t, _) => Rhs::Alloc(t, vs) };
        if rest.is_empty() { return Ok(Ok(r)) }
        let f = self.bind(b, r);
        self.apply(f, rest, env, b)
    }

    fn str_static(&mut self, s: &str) -> usize {
        if let Some(&i) = self.strs.get(s) { return i }
        self.statics.push(Static::Str(s.to_string()));
        self.strs.insert(s.to_string(), self.statics.len() - 1);
        self.statics.len() - 1
    }

    /// A top-level function or constructor used as a value: a static closure with no captures.
    fn fn_static(&mut self, c: Callee) -> usize {
        if let Some(&i) = self.fstatics.get(&c) { return i }
        let code = self.stage(c, 0);
        self.statics.push(Static::Cell(CLO, vec![SVal::Code(code)]));
        self.fstatics.insert(c, self.statics.len() - 1);
        self.statics.len() - 1
    }

    /// Top-level values that stay inlined at each use: immediates, references to other globals,
    /// partial applications (so saturated uses stay direct calls), and unsaturated Prelude methods.
    fn inline(&self, r: &Ex) -> bool {
        let (h, args) = spine(r);
        match &h {
            Ex::Lit(Lit::Int(_) | Lit::Bool(_)) => true,
            Ex::Var(Some(m), n) if *m == self.m => match self.g.get(n) {
                Some(&G::Fn(_, ar)) => args.len() < ar,
                Some(&G::Ctor(_, nf)) => nf == 0 || args.len() < nf as usize,
                Some(G::Static(_) | G::Caf(_)) => args.is_empty(),
                _ => false,
            },
            Ex::Var(Some(m), n) => match args.first().and_then(dict).and_then(|d| method(m, n, d)) {
                Some(op) => args.len() < op.arity() + 1,
                None => true,
            },
            _ => false,
        }
    }

    /// Emits `e` as static data when it is built only from literals, constructors, records, strings,
    /// and top-level functions; `None` when it needs evaluation.
    fn constant(&mut self, e: &Ex) -> Option<SVal> {
        let e = self.resolve(e);
        let (h, args) = spine(&e);
        let (c, args) = match &h {
            Ex::Lit(Lit::Int(n)) => return Some(SVal::Imm(imm(*n as i32 as i64))),
            Ex::Lit(Lit::Bool(x)) => return Some(SVal::Imm(if *x { TRUE } else { FALSE })),
            Ex::Lit(Lit::Str(s)) => return Some(SVal::Ref(self.str_static(s))),
            Ex::Rec(fs) => {
                let mut ws = vec![];
                for (l, x) in fs {
                    ws.push(SVal::Imm(self.label(l)));
                    ws.push(self.constant(x)?);
                }
                self.statics.push(Static::Cell(REC, ws));
                return Some(SVal::Ref(self.statics.len() - 1));
            }
            Ex::Var(Some(m), n) if m == "Prim" && n == "undefined" => return Some(SVal::Imm(UNIT)),
            Ex::Var(Some(m), n) if m == "Data.Ordering" => return ORDERING.iter().position(|c| c == n).map(|t| SVal::Imm(imm(t as i64))),
            Ex::Var(Some(m), n) if *m == self.m => match self.g.get(n)? {
                &G::Static(i) if args.is_empty() => return Some(SVal::Ref(i)),
                &G::Ctor(t, 0) => return Some(SVal::Imm(imm(t as i64))),
                &G::Ctor(t, nf) => (Callee::Ctor(t, nf as usize), args),
                &G::Fn(i, ar) => (Callee::Fn(i, ar), args),
                _ => return None,
            },
            _ => return None,
        };
        if args.is_empty() { return Some(SVal::Ref(self.fn_static(c))) }
        if args.len() > c.arity() || matches!(c, Callee::Fn(..)) && args.len() == c.arity() { return None }
        let mut ws = args.iter().map(|a| self.constant(a)).collect::<Option<Vec<_>>>()?;
        let tag = match c {
            Callee::Ctor(t, ar) if args.len() == ar => t,
            _ => { ws.insert(0, SVal::Code(self.stage(c, args.len()))); CLO }
        };
        self.statics.push(Static::Cell(tag, ws));
        Some(SVal::Ref(self.statics.len() - 1))
    }

    /// Applies a closure to each argument in turn; the last application is left as the result.
    fn apply(&mut self, mut f: V, args: &[Ex], env: &Env, b: &mut B) -> Result<std::result::Result<Rhs, V>> {
        let Some((last, init)) = args.split_last() else { return Ok(Err(f)) };
        for a in init {
            let x = self.val(a, env, b)?;
            f = self.bind(b, Rhs::Apply(f, x));
        }
        let x = self.val(last, env, b)?;
        Ok(Ok(Rhs::Apply(f, x)))
    }

    /// A closure over `x -> body`. Captures the free locals of the body; `me` names the closure itself
    /// inside its own body (recursive local functions), which refers to the environment instead of a capture.
    fn closure(&mut self, me: Option<&str>, x: &str, body: &Ex, env: &Env, b: &mut B) -> Result<V> {
        let mut bound = vec![x.to_string()];
        bound.extend(me.map(String::from));
        let mut fv = BTreeSet::new();
        free(body, &mut bound, &mut fv);
        let caps: Vec<(String, V)> = fv.into_iter().filter_map(|n| env.get(&n).map(|&v| (n, v))).collect();
        let idx = self.top + self.extra.len();
        self.extra.push(Func { name: String::new(), params: vec![], body: T::Fail, closure: true });
        let (ev, xv) = (self.fresh(), self.fresh());
        let mut inner = Env::new();
        let mut loads = vec![];
        for (i, (n, _)) in caps.iter().enumerate() {
            let f = self.fresh();
            loads.push((f, Rhs::Field(ev, i as u16 + 1)));
            inner.insert(n.clone(), f);
        }
        if let Some(s) = me { inner.insert(s.to_string(), ev); }
        inner.insert(x.to_string(), xv);
        let t = self.tail(body, &inner)?;
        self.extra[idx - self.top] = Func { name: format!("pursc_lam{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        Ok(self.bind(b, Rhs::Clo(idx, caps.into_iter().map(|(_, v)| v).collect())))
    }

    /// The code of a partially applied `c` that has `k` arguments: a closure taking the next argument.
    fn stage(&mut self, c: Callee, k: usize) -> usize {
        if let Some(&i) = self.stages.get(&(c, k)) { return i }
        let idx = self.top + self.extra.len();
        self.stages.insert((c, k), idx);
        self.extra.push(Func { name: String::new(), params: vec![], body: T::Fail, closure: true });
        let (ev, xv) = (self.fresh(), self.fresh());
        let caps: Vec<V> = (0..k).map(|_| self.fresh()).collect();
        let mut loads: B = caps.iter().enumerate().map(|(i, &v)| (v, Rhs::Field(ev, i as u16 + 1))).collect();
        let mut args = caps;
        args.push(xv);
        let t = if k + 1 == c.arity() {
            T::Tail(match c { Callee::Fn(i, _) => Rhs::Call(i, args), Callee::Ctor(t, _) => Rhs::Alloc(t, args) })
        } else {
            let f = self.fresh();
            loads.push((f, Rhs::Clo(self.stage(c, k + 1), args)));
            T::Ret(f)
        };
        self.extra[idx - self.top] = Func { name: format!("pursc_stage{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        idx
    }

    /// `let` bindings in order. A recursive function binding may refer to itself.
    fn binds(&mut self, bs: &[(String, Ex, bool)], env: &Env, b: &mut B) -> Result<Env> {
        let mut env = env.clone();
        for (n, e, rec) in bs {
            let v = match e {
                Ex::Abs(x, body) => self.closure(rec.then_some(n.as_str()), x, body, &env, b)?,
                _ => self.val(e, &env, b)?,
            };
            env.insert(n.clone(), v);
        }
        Ok(env)
    }

    fn tail(&mut self, e: &Ex, env: &Env) -> Result<T> {
        let mut b = vec![];
        let t = match e {
            Ex::Case(ss, alts) => {
                let vs = self.vals(ss, env, &mut b)?;
                self.chain(alts, &vs, env)?
            }
            Ex::Let(bs, body) => {
                let env = self.binds(bs, env, &mut b)?;
                self.tail(body, &env)?
            }
            Ex::Lit(_) | Ex::Var(None, _) | Ex::Abs(..) => T::Ret(self.val(e, env, &mut b)?),
            _ => match self.app(e, env, &mut b)? {
                Ok(r @ (Rhs::Call(..) | Rhs::Alloc(..) | Rhs::Apply(..))) => T::Tail(r),
                Ok(r) => { let v = self.bind(&mut b, r); T::Ret(v) }
                Err(v) => T::Ret(v),
            },
        };
        Ok(wrap(b, t))
    }

    fn chain(&mut self, alts: &[Alt], vs: &[V], env: &Env) -> Result<T> {
        let Some((a, rest)) = alts.split_first() else { return Ok(T::Fail) };
        let next = self.chain(rest, vs, env)?;
        self.nj += 1;
        let j = self.nj;
        let pats = a.binders.iter().cloned().zip(vs.iter().copied()).collect();
        let m = self.matches(pats, env.clone(), &a.body, j)?;
        Ok(T::Join(j, bx(next), bx(m)))
    }

    fn matches(&mut self, mut pats: Vec<(Binder, V)>, mut env: Env, body: &Body, j: Jn) -> Result<T> {
        if pats.is_empty() {
            return match body { Body::Plain(e) => self.tail(e, &env), Body::Guarded(gs) => self.guards(gs, &env, j) };
        }
        let (p, x) = pats.remove(0);
        Ok(match p {
            Binder::Null => self.matches(pats, env, body, j)?,
            Binder::Var(n) => { env.insert(n, x); self.matches(pats, env, body, j)? }
            Binder::Named(n, p) => { env.insert(n, x); pats.insert(0, (*p, x)); self.matches(pats, env, body, j)? }
            Binder::Lit(Lit::Bool(t)) => {
                let (k, f) = (self.matches(pats, env, body, j)?, T::Jump(j));
                if t { T::If(x, bx(k), bx(f)) } else { T::If(x, bx(f), bx(k)) }
            }
            Binder::Lit(Lit::Int(n)) => {
                let k = self.matches(pats, env, body, j)?;
                let (i, c) = (self.fresh(), self.fresh());
                wrap(vec![(i, Rhs::Imm(imm(n))), (c, Rhs::Prim(Op::Eq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Lit(Lit::Str(s)) => {
                let k = self.matches(pats, env, body, j)?;
                let (i, c) = (self.fresh(), self.fresh());
                let lit = self.str_static(&s);
                wrap(vec![(i, Rhs::Static(lit)), (c, Rhs::Prim(Op::SEq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Rec(fs) => {
                let (mut loads, mut sub) = (vec![], vec![]);
                for (l, a) in fs {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    let k = self.label(&l);
                    loads.push((f, Rhs::Select(x, k)));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j)?;
                wrap(loads, k)
            }
            Binder::Ctor(c, args) => {
                let Some(&G::Ctor(tag, nf)) = self.g.get(&c) else { bail!("unknown constructor {c}") };
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in args.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16)));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j)?;
                T::IsCtor(x, tag, nf, bx(wrap(loads, k)), bx(T::Jump(j)))
            }
        })
    }

    fn guards(&mut self, gs: &[(Ex, Ex)], env: &Env, j: Jn) -> Result<T> {
        let Some(((g, e), rest)) = gs.split_first() else { return Ok(T::Jump(j)) };
        let mut b = vec![];
        let c = self.val(g, env, &mut b)?;
        let (then, els) = (self.tail(e, env)?, self.guards(rest, env, j)?);
        Ok(wrap(b, T::If(c, bx(then), bx(els))))
    }

    /// `main`: a sequence of `log` / `logShow` effects joined by `discard`, with `let` bindings.
    fn eff(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<()> {
        if let Ex::Let(bs, body) = e {
            let env = self.binds(bs, env, b)?;
            return self.eff(body, &env, b);
        }
        let (h, args) = spine(&self.resolve(e));
        let Ex::Var(Some(m), n) = &h else { bail!("unsupported effect") };
        match (m.as_str(), n.as_str(), args.as_slice()) {
            ("Control.Bind", "discard", [_, _, m1, Ex::Abs(_, m2)]) => { self.eff(m1, env, b)?; self.eff(m2, env, b) }
            ("Effect.Console", "log", [a]) => {
                let print = match spine(&self.resolve(a)) {
                    (Ex::Var(Some(m), n), xs) if m == "Data.Show" && n == "show" && xs.len() == 2 && is_dict(&xs[0], &["showInt"]) => {
                        Rhs::PrintInt(self.val(&xs[1], env, b)?)
                    }
                    _ => Rhs::Print(self.val(a, env, b)?),
                };
                self.bind(b, print);
                Ok(())
            }
            ("Effect.Console", "logShow", [d, x]) if is_dict(d, &["showInt"]) => {
                let v = self.val(x, env, b)?;
                self.bind(b, Rhs::PrintInt(v));
                Ok(())
            }
            ("Effect.Console", "logShow", [d, x]) if is_dict(d, &["showString"]) => {
                let v = self.val(x, env, b)?;
                let s = self.bind(b, Rhs::Prim(Op::ShowStr, vec![v]));
                self.bind(b, Rhs::Print(s));
                Ok(())
            }
            _ => bail!("unsupported effect {m}.{n}"),
        }
    }
}
