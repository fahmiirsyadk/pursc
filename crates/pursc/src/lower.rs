//! Whole program -> Native IR. Declarations are compiled when first referenced from `main`, so
//! unreachable code is never lowered. Known dictionaries are resolved at compile time: class methods of
//! known instances, specialization of dictionary parameters, inlining of small leaf functions, and
//! Prelude foreigns as primitive ops. ANF, saturated direct calls, closures and partial application,
//! records, pattern matching as tests + join points, top-level constants as static data or evaluated
//! once before `main`, and `Effect` run inline where it is applied.
use crate::corefn::*;
use anyhow::{anyhow, bail, ensure, Result};
use std::collections::{BTreeSet, HashMap, HashSet};

pub type V = u32;
pub type Jn = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Eq, Ne, Lt, Le, Gt, Ge, Max, Min, And, Or, Not, OrdInt, SAppend, SEq, OrdStr, ShowInt, ShowStr,
    PureE, BindE, UntilE, WhileE, ForE, Log,
    ArrMap, ArrBind, ArrConcat, ShowArr, ArrEq, ArrOrd, ALen, Serve,
    /// An entry of `EXT`.
    Ext(usize),
}

/// Foreign imports that runtime functions implement (aff.rs, http.rs): foreign, symbol, arity, and whether the
/// runtime also takes the labels of the request and response records after its arguments.
pub const EXT: &[(&str, &str, usize, bool)] = &[
    ("Effect.Aff._pure", "rt_aff_pure", 1, false),
    ("Effect.Aff._throwError", "rt_aff_throw", 1, false),
    ("Effect.Aff._catchError", "rt_aff_catch", 2, false),
    ("Effect.Aff._bind", "rt_aff_bind", 2, false),
    ("Effect.Aff._map", "rt_aff_map", 2, false),
    ("Effect.Aff._fork", "rt_aff_fork", 2, false),
    ("Effect.Aff._liftEffect", "rt_aff_sync", 1, false),
    ("Effect.Aff.makeAff", "rt_aff_async", 1, false),
    ("Effect.Aff.generalBracket", "rt_aff_bracket", 3, false),
    ("Effect.Aff._makeFiber", "rt_make_fiber", 2, false),
    ("Effect.Aff._delay", "rt_aff_delay", 2, false),
    ("Partial.Unsafe._unsafePartial", "rt_unsafe_partial", 1, false),
    ("Partial._crashWith", "rt_crash_with", 1, false),
    ("Effect.Exception.error", "rt_error", 1, false),
    ("Effect.Exception.message", "rt_message", 1, false),
    ("Pursc.HTTP.serveAsync", "rt_serve_async", 2, true),
    ("Pursc.HTTP.fetchTextFx", "rt_fetch_text", 3, false),
];

/// Labels that the runtime reads, registered first so that they have fixed numbers: the Fiber record's fields
/// `run`, `kill`, `join`, `isSuspended`, then BracketConditions' `killed`, `failed`, `completed`.
const RUNTIME_LABELS: [&str; 7] = ["run", "kill", "join", "isSuspended", "killed", "failed", "completed"];

/// Labels of the request and response records that `serve` reads and writes, passed to the runtime after
/// its two arguments in this order.
pub const SERVE_LABELS: [&str; 7] = ["method", "path", "body", "status", "headers", "name", "value"];

impl Op {
    /// The result is a new heap value; every other op yields an immediate.
    pub fn allocates(self) -> bool {
        matches!(self, Op::SAppend | Op::ShowInt | Op::ShowStr | Op::PureE | Op::BindE | Op::UntilE | Op::WhileE | Op::ForE | Op::Log | Op::ArrMap | Op::ArrBind | Op::ArrConcat | Op::ShowArr | Op::Serve | Op::Ext(_))
    }
    fn arity(self) -> usize {
        match self {
            Op::Not | Op::ShowInt | Op::ShowStr | Op::PureE | Op::UntilE | Op::Log | Op::ALen => 1,
            Op::ForE | Op::ArrEq | Op::ArrOrd => 3,
            Op::OrdInt | Op::OrdStr => 5,
            Op::Ext(i) => EXT[i].2,
            _ => 2,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Rhs {
    Imm(i64),
    /// An Int, sign-extended from 32 bits and not tagged. Codegen tags it where it escapes.
    Int(i64),
    /// Arguments borrowed; the result is owned when the op allocates.
    Prim(Op, Vec<V>),
    Call(usize, Vec<V>),
    Clo(usize, Vec<V>),
    Apply(V, V),
    Alloc(u16, Vec<V>),
    AllocAt(V, u16, Vec<V>),
    /// Field of a cell. The shape (tag, arity) is known when the cell is a matched constructor.
    Field(V, u16, Option<(u16, u16)>),
    /// Field of a record by label (an immediate). Owned result.
    Select(V, i64),
    /// A record to update (consumed): itself when unique, else a shallow copy. Owned result.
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
    /// `mask` marks the scalar fields, which are not released.
    DropSpec { x: V, nf: u16, kept: Vec<(V, u16)>, reuse: bool, mask: u64 },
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
/// Tag of array cells `[rc | ARR | 1 + len][len raw][elements...]`.
pub const ARR: u16 = 0xFFFC;
/// Tag of boxed Numbers `[rc | NUM | 1][f64 bits, raw]`.
pub const NUM: u16 = 0xFFD0;

pub fn bx(t: T) -> Box<T> { Box::new(t) }

/// What a foreign import compiles to.
#[derive(Clone, Copy, Debug)]
enum Fx { Imm(i64), Op(Op) }

/// The foreign imports pursc implements. Any other foreign is a compile error when reachable.
/// The specializations of Int comparisons are listed too: the generic ones compute an `Ordering`
/// and branch on it, and these sit in every hot loop.
fn foreign(k: &str) -> Option<Fx> {
    if let Some(i) = EXT.iter().position(|e| e.0 == k) { return Some(Fx::Op(Op::Ext(i))) }
    Some(Fx::Op(match k {
        "Data.Ord.lessThan<Data.Ord.ordInt>" => Op::Lt,
        "Data.Ord.lessThanOrEq<Data.Ord.ordInt>" => Op::Le,
        "Data.Ord.greaterThan<Data.Ord.ordInt>" => Op::Gt,
        "Data.Ord.greaterThanOrEq<Data.Ord.ordInt>" => Op::Ge,
        "Data.Ord.max<Data.Ord.ordInt>" => Op::Max,
        "Data.Ord.min<Data.Ord.ordInt>" => Op::Min,
        "Data.Eq.notEq<Data.Eq.eqInt>" => Op::Ne,
        "Prim.undefined" | "Data.Unit.unit" => return Some(Fx::Imm(UNIT)),
        "Data.Bounded.topInt" => return Some(Fx::Imm(imm(i32::MAX as i64))),
        "Data.Bounded.bottomInt" => return Some(Fx::Imm(imm(i32::MIN as i64))),
        "Data.Semiring.intAdd" => Op::Add,
        "Data.Semiring.intMul" => Op::Mul,
        "Data.Ring.intSub" => Op::Sub,
        "Data.EuclideanRing.intDiv" => Op::Div,
        "Data.EuclideanRing.intMod" => Op::Mod,
        "Data.Eq.eqIntImpl" | "Data.Eq.eqBooleanImpl" => Op::Eq,
        "Data.Eq.eqStringImpl" => Op::SEq,
        "Data.Ord.ordIntImpl" | "Data.Ord.ordBooleanImpl" => Op::OrdInt,
        "Data.Ord.ordStringImpl" => Op::OrdStr,
        "Data.HeytingAlgebra.boolConj" => Op::And,
        "Data.HeytingAlgebra.boolDisj" => Op::Or,
        "Data.HeytingAlgebra.boolNot" => Op::Not,
        "Data.Semigroup.concatString" => Op::SAppend,
        "Data.Semigroup.concatArray" => Op::ArrConcat,
        "Data.Functor.arrayMap" => Op::ArrMap,
        "Control.Bind.arrayBind" => Op::ArrBind,
        "Data.Show.showArrayImpl" => Op::ShowArr,
        "Data.Eq.eqArrayImpl" => Op::ArrEq,
        "Data.Ord.ordArrayImpl" => Op::ArrOrd,
        "Data.Show.showIntImpl" => Op::ShowInt,
        "Data.Show.showStringImpl" => Op::ShowStr,
        "Effect.pureE" => Op::PureE,
        "Effect.bindE" => Op::BindE,
        "Effect.untilE" => Op::UntilE,
        "Effect.whileE" => Op::WhileE,
        "Effect.forE" => Op::ForE,
        "Effect.Console.log" => Op::Log,
        "Pursc.HTTP.serve" => Op::Serve,
        _ => return None,
    }))
}

/// Foreign imports that are plain functions in a curried world: uncurried functions are curried ones, and
/// coercions are the identity. They become declarations, so they are inlined like any small function.
fn shim(k: &str) -> Option<Ex> {
    let lam = |x: &str, b: Ex| Ex::Abs(x.into(), Box::new(b));
    let id = || lam("x", Ex::Var("x".into()));
    let (m, f) = k.rsplit_once('.')?;
    match (m, f) {
        ("Data.Function.Uncurried", "runFn0") => Some(lam("f", Ex::App(Box::new(Ex::Var("f".into())), Box::new(Ex::Raw(UNIT))))),
        ("Data.Function.Uncurried", f) if f.starts_with("mkFn") || f.starts_with("runFn") => Some(id()),
        (_, "unsafeCoerce") => Some(id()),
        _ => None,
    }
}

#[derive(Clone)]
enum G { Fn(usize, usize), Ctor(u16, u16), Fx(Fx), Alias(Ex), Const(Ex), Caf(Ex), Busy }

/// The shape of a declaration, read without compiling it.
enum Kind { Fn(usize), Ctor(u16), Fx(Option<Fx>), Val }

/// A top-level function, constructor, or foreign op that can be called saturated, or partially applied.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Callee { Fn(usize, usize), Ctor(u16, usize), Op(Op) }

impl Callee {
    fn arity(self) -> usize { match self { Callee::Fn(_, ar) | Callee::Ctor(_, ar) => ar, Callee::Op(op) => op.arity() } }
}

/// A lifted local function: a declaration taking its captured values first, then its arguments.
#[derive(Clone)]
struct Lfn { idx: usize, caps: Vec<V>, ar: usize }

#[derive(Clone)]
enum Local { Val(V), Fn(Lfn) }

type Env = HashMap<String, Local>;
type B = Vec<(V, Rhs)>;
type Res = std::result::Result<Rhs, V>;

fn wrap(b: B, t: T) -> T { b.into_iter().rev().fold(t, |k, (v, r)| T::Let(v, r, bx(k))) }

fn spine(e: &Ex) -> (Ex, Vec<Ex>) {
    let (mut e, mut args) = (e, vec![]);
    while let Ex::App(f, a) = e { args.push((**a).clone()); e = f; }
    args.reverse();
    (e.clone(), args)
}

fn rebuild(h: Ex, args: Vec<Ex>) -> Ex { args.into_iter().fold(h, |f, a| Ex::App(Box::new(f), Box::new(a))) }

fn arity(e: &Ex) -> usize { if let Ex::Abs(_, b) = e { 1 + arity(b) } else { 0 } }

/// Leading parameters named `dict…`: purs passes type class dictionaries first.
fn dict_params(e: &Ex) -> usize { if let Ex::Abs(p, b) = e { if p.starts_with("dict") { 1 + dict_params(b) } else { 0 } } else { 0 } }

fn binder_names(b: &Binder, out: &mut Vec<String>) {
    match b {
        Binder::Null | Binder::Lit(_) => {}
        Binder::Var(n) => out.push(n.clone()),
        Binder::Named(n, p) => { out.push(n.clone()); binder_names(p, out) }
        Binder::Ctor(_, bs) => for x in bs { binder_names(x, out) },
        Binder::Rec(fs) => for (_, x) in fs { binder_names(x, out) },
        Binder::Arr(bs) => for x in bs { binder_names(x, out) },
    }
}

/// Every name bound anywhere inside `e`.
fn all_binders(e: &Ex, out: &mut Vec<String>) {
    match e {
        Ex::Abs(x, b) => { out.push(x.clone()); all_binders(b, out) }
        Ex::App(f, a) => { all_binders(f, out); all_binders(a, out) }
        Ex::Let(bs, b) => { for (n, x, _) in bs { out.push(n.clone()); all_binders(x, out) } all_binders(b, out) }
        Ex::Case(ss, alts) => {
            for s in ss { all_binders(s, out) }
            for a in alts {
                for b in &a.binders { binder_names(b, out) }
                match &a.body { Body::Plain(x) => all_binders(x, out), Body::Guarded(gs) => for (g, x) in gs { all_binders(g, out); all_binders(x, out) } }
            }
        }
        Ex::Rec(fs) => for (_, x) in fs { all_binders(x, out) },
        Ex::Arr(es) => for x in es { all_binders(x, out) },
        Ex::Accessor(_, x) => all_binders(x, out),
        Ex::Update(x, fs) => { all_binders(x, out); for (_, y) in fs { all_binders(y, out) } }
        _ => {}
    }
}

/// Collects the local variables of `e` that are not bound inside it.
fn free(e: &Ex, bound: &mut Vec<String>, out: &mut BTreeSet<String>) {
    match e {
        Ex::Lit(_) | Ex::Ctor(..) | Ex::Global(_) | Ex::Raw(_) => {}
        Ex::Var(n) => { if !bound.contains(n) { out.insert(n.clone()); } }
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
        Ex::Arr(es) => for x in es { free(x, bound, out) },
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

fn closed(e: &Ex) -> bool { let mut s = BTreeSet::new(); free(e, &mut vec![], &mut s); s.is_empty() }

/// Replaces free locals by expressions. Callers only substitute expressions that cannot be captured:
/// closed ones, globals, or locals bound nowhere inside `e`.
fn subst(e: &Ex, m: &HashMap<String, Ex>) -> Ex {
    if m.is_empty() { return e.clone() }
    let without = |names: &[String]| { let mut m2 = m.clone(); for n in names { m2.remove(n); } m2 };
    match e {
        Ex::Var(n) => m.get(n).cloned().unwrap_or_else(|| e.clone()),
        Ex::App(f, a) => Ex::App(Box::new(subst(f, m)), Box::new(subst(a, m))),
        Ex::Abs(x, b) => Ex::Abs(x.clone(), Box::new(subst(b, &without(std::slice::from_ref(x))))),
        Ex::Let(bs, body) => {
            let mut m2 = without(&bs.iter().filter(|b| b.2).map(|b| b.0.clone()).collect::<Vec<_>>());
            let bs = bs.iter().map(|(n, x, rec)| { let x = subst(x, &m2); m2.remove(n); (n.clone(), x, *rec) }).collect();
            Ex::Let(bs, Box::new(subst(body, &m2)))
        }
        Ex::Case(ss, alts) => Ex::Case(ss.iter().map(|s| subst(s, m)).collect(), alts.iter().map(|a| {
            let mut names = vec![];
            for b in &a.binders { binder_names(b, &mut names) }
            let m2 = without(&names);
            let body = match &a.body {
                Body::Plain(x) => Body::Plain(subst(x, &m2)),
                Body::Guarded(gs) => Body::Guarded(gs.iter().map(|(g, x)| (subst(g, &m2), subst(x, &m2))).collect()),
            };
            Alt { binders: a.binders.clone(), body }
        }).collect()),
        Ex::Rec(fs) => Ex::Rec(fs.iter().map(|(l, x)| (l.clone(), subst(x, m))).collect()),
        Ex::Arr(es) => Ex::Arr(es.iter().map(|x| subst(x, m)).collect()),
        Ex::Accessor(l, x) => Ex::Accessor(l.clone(), Box::new(subst(x, m))),
        Ex::Update(x, fs) => Ex::Update(Box::new(subst(x, m)), fs.iter().map(|(l, y)| (l.clone(), subst(y, m))).collect()),
        _ => e.clone(),
    }
}

/// Substitutes a leading chain of closed, non-recursive `let`s into their body. In a specialized
/// declaration these bind methods of known dictionaries (`compare3 = compare ordInt`), so the body
/// becomes a lambda again.
fn float(e: Ex) -> Ex {
    let Ex::Let(bs, body) = e else { return e };
    let (mut keep, mut m) = (vec![], HashMap::new());
    for (n, x, rec) in bs {
        let x = subst(&x, &m);
        if rec || !closed(&x) { keep.push((n, x, rec)) } else { m.insert(n, x); }
    }
    let body = float(subst(&body, &m));
    if keep.is_empty() { body } else { Ex::Let(keep, Box::new(body)) }
}

/// A key naming a closed expression built from globals and applications (a known dictionary).
fn ekey(e: &Ex) -> Option<String> {
    match e {
        Ex::Global(k) => Some(k.clone()),
        Ex::Raw(n) => Some(n.to_string()),
        Ex::App(f, a) => Some(format!("{}({})", ekey(f)?, ekey(a)?)),
        _ => None,
    }
}

/// The label of a class method selector `\d -> case d of v -> v.label`.
fn selector(e: &Ex) -> Option<String> {
    let Ex::Abs(d, body) = e else { return None };
    let Ex::Case(ss, alts) = &**body else { return None };
    let ([Ex::Var(s)], [Alt { binders, body: Body::Plain(Ex::Accessor(l, inner)) }]) = (ss.as_slice(), alts.as_slice()) else { return None };
    let ([Binder::Var(v)], Ex::Var(w)) = (binders.as_slice(), &**inner) else { return None };
    (s == d && v == w).then(|| l.clone())
}

/// Function fields of a record declaration become declarations of their own (`name$label`), so a known
/// dictionary's method is a direct call target.
fn lift_fields(key: &str, e: &mut Ex, out: &mut Vec<(String, Ex)>) {
    let Ex::Rec(fs) = e else { return };
    for (l, x) in fs.iter_mut() {
        if matches!(x, Ex::Abs(..)) && closed(x) {
            let n = format!("{key}\x24{l}");
            out.push((n.clone(), std::mem::replace(x, Ex::Global(n))));
        }
    }
}

struct Lw {
    decls: HashMap<String, Ex>,
    pos: HashMap<String, (usize, usize)>,
    tags: HashMap<String, (u16, u16)>,
    foreigns: HashSet<String>,
    sels: HashMap<String, String>,
    specs: HashSet<String>,
    g: HashMap<String, G>,
    small: HashMap<String, Option<bool>>,
    labels: HashMap<String, i64>,
    nv: V,
    nj: Jn,
    ninl: usize,
    funcs: Vec<Func>,
    work: Vec<(String, usize)>,
    stages: HashMap<(Callee, usize), usize>,
    statics: Vec<Static>,
    strs: HashMap<String, usize>,
    fstatics: HashMap<Callee, usize>,
    const_slots: HashMap<String, usize>,
    cafs: Vec<String>,
    caf_slots: HashMap<String, usize>,
    running: Vec<String>,
}

/// Lowers the program whose entry is `main` of the last module (modules come dependencies first).
pub fn lower(mods: &[Module]) -> Result<Program> {
    let mut lw = Lw {
        decls: HashMap::new(), pos: HashMap::new(), tags: HashMap::new(), foreigns: HashSet::new(), sels: HashMap::new(),
        specs: HashSet::new(), g: HashMap::new(), small: HashMap::new(), labels: RUNTIME_LABELS.iter().enumerate().map(|(i, s)| (s.to_string(), i as i64 + 1)).collect(), nv: 0, nj: 0, ninl: 0,
        funcs: vec![], work: vec![], stages: HashMap::new(), statics: vec![], strs: HashMap::new(), fstatics: HashMap::new(),
        const_slots: HashMap::new(), cafs: vec![], caf_slots: HashMap::new(), running: vec![],
    };
    for (mi, m) in mods.iter().enumerate() {
        let mut tags: HashMap<String, u16> = HashMap::new();
        let mut decls = vec![];
        for (name, e) in &m.decls {
            let mut e = e.clone();
            let key = format!("{}.{name}", m.name);
            lift_fields(&key, &mut e, &mut decls);
            decls.push((key, e));
        }
        for (di, (key, e)) in decls.into_iter().enumerate() {
            if let Ex::Ctor(ty, _, nf) = &e {
                let t = tags.entry(ty.clone()).or_insert(0);
                lw.tags.insert(key.clone(), (*t, *nf as u16));
                *t += 1;
            }
            if let Some(l) = selector(&e) { lw.sels.insert(key.clone(), l); }
            lw.pos.insert(key.clone(), (mi, di));
            lw.decls.insert(key, e);
        }
        for f in &m.foreign {
            let key = format!("{}.{f}", m.name);
            if let Some(e) = shim(&key) { lw.decls.insert(key.clone(), e); }
            lw.foreigns.insert(key);
        }
    }
    if let (Some(&(l, _)), Some(&(r, _))) = (lw.tags.get("Data.Either.Left"), lw.tags.get("Data.Either.Right")) {
        ensure!(l == 0 && r == 1, "Data.Either constructors are not in declaration order");
    }
    let main = format!("{}.main", mods.last().ok_or_else(|| anyhow!("no modules"))?.name);
    if !lw.decls.contains_key(&main) { bail!("{main} is not defined") }
    let mut b = vec![];
    lw.run(&Ex::Global(main), &Env::new(), &mut b).map_err(|err| anyhow!("in main: {err}"))?;
    let mut inits = vec![];
    loop {
        lw.drain()?;
        let Some(k) = lw.cafs.get(inits.len()).cloned() else { break };
        let Some(G::Caf(e)) = lw.g.get(&k).cloned() else { bail!("{k} is not a top-level constant") };
        let mut cb = vec![];
        let v = lw.val(&e, &Env::new(), &mut cb).map_err(|err| anyhow!("in {k}: {err}"))?;
        lw.bind(&mut cb, Rhs::SetGlobal(inits.len(), v));
        inits.push((lw.pos.get(&k).copied().unwrap_or_default(), cb));
    }
    let ncafs = inits.len();
    inits.sort_by_key(|(p, _)| *p);
    let mut all: B = inits.into_iter().flat_map(|(_, cb)| cb).collect();
    all.extend(b);
    let u = lw.fresh();
    all.push((u, Rhs::Imm(UNIT)));
    lw.funcs.push(Func { name: "pursc_main".into(), params: vec![], body: wrap(all, T::Ret(u)), closure: false });
    Ok(Program { funcs: lw.funcs, statics: lw.statics, ncafs, nvars: lw.nv })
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

    fn reserve(&mut self) -> usize {
        self.funcs.push(Func { name: String::new(), params: vec![], body: T::Fail, closure: false });
        self.funcs.len() - 1
    }

    /// Lowers the bodies of top-level functions referenced so far.
    fn drain(&mut self) -> Result<()> {
        while let Some((k, i)) = self.work.pop() {
            let e = self.decls[&k].clone();
            let (mut env, mut params, mut b) = (Env::new(), vec![], &e);
            while let Ex::Abs(a, x) = b { let v = self.fresh(); env.insert(a.clone(), Local::Val(v)); params.push(v); b = x; }
            let body = self.tail(b, &env, false).map_err(|err| anyhow!("in {k}: {err}"))?;
            let name = format!("ps{i}_{}", k.chars().take(48).map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
            self.funcs[i] = Func { name, params, body, closure: false };
        }
        Ok(())
    }

    fn kind(&self, k: &str) -> Kind {
        if let Some(&(_, nf)) = self.tags.get(k) { return Kind::Ctor(nf) }
        match self.decls.get(k) {
            Some(e @ Ex::Abs(..)) => Kind::Fn(arity(e)),
            Some(_) => Kind::Val,
            None => Kind::Fx(foreign(k)),
        }
    }

    /// Classifies a global on first use. A function is queued for lowering; a value becomes an alias
    /// (inlined at each use), static data, or a constant evaluated once before `main`.
    fn global(&mut self, k: &str) -> Result<G> {
        if let Some(g) = self.g.get(k) {
            if matches!(g, G::Busy) { bail!("the value of {k} depends on itself") }
            return Ok(g.clone());
        }
        let g = match self.kind(k) {
            Kind::Ctor(_) => { let (t, nf) = self.tags[k]; G::Ctor(t, nf) }
            Kind::Fn(ar) => { let i = self.reserve(); self.work.push((k.to_string(), i)); G::Fn(i, ar) }
            Kind::Fx(Some(fx)) => G::Fx(fx),
            Kind::Fx(None) if self.foreigns.contains(k) => bail!("foreign import {k} is not implemented"),
            Kind::Fx(None) => bail!("unknown {k}"),
            Kind::Val => {
                self.g.insert(k.to_string(), G::Busy);
                let r = self.resolve(&self.decls[k].clone())?;
                if self.inline(&r) { G::Alias(r) }
                else if self.is_const(&r)? { G::Const(r) }
                else if self.specs.contains(k) { G::Alias(r) }
                else { G::Caf(r) }
            }
        };
        self.g.insert(k.to_string(), g.clone());
        Ok(g)
    }

    fn busy(&self, k: &str) -> bool { matches!(self.g.get(k), Some(G::Busy)) }

    /// Rewrites the head of an application as far as compile-time knowledge allows: aliases, fields of
    /// static records (so methods of known instances), selectors, specialization, small functions.
    fn resolve(&mut self, e: &Ex) -> Result<Ex> {
        let (h, args) = spine(e);
        match &h {
            Ex::Accessor(l, inner) => {
                let r = self.resolve(inner)?;
                let fs = match &r {
                    Ex::Rec(fs) => Some(fs.clone()),
                    Ex::Global(k) if matches!(self.kind(k), Kind::Val) && !self.busy(k) => match self.global(k)? {
                        G::Const(Ex::Rec(fs)) => Some(fs),
                        _ => None,
                    },
                    _ => None,
                };
                match fs.and_then(|fs| fs.into_iter().find(|(x, _)| x == l)) {
                    Some((_, x)) => self.resolve(&rebuild(x, args)),
                    None => Ok(rebuild(Ex::Accessor(l.clone(), Box::new(r)), args)),
                }
            }
            Ex::Global(k) => self.resolve_global(k, args),
            _ => Ok(rebuild(h, args)),
        }
    }

    fn resolve_global(&mut self, k: &str, args: Vec<Ex>) -> Result<Ex> {
        match self.kind(k) {
            Kind::Val if !self.busy(k) => {
                if let G::Alias(a) = self.global(k)? { return self.resolve(&rebuild(a, args)) }
            }
            Kind::Fx(Some(Fx::Imm(n))) => return Ok(rebuild(Ex::Raw(n), args)),
            Kind::Fn(ar) => {
                if let (Some(l), Some((d, rest))) = (self.sels.get(k).cloned(), args.split_first()) {
                    return self.resolve(&rebuild(Ex::Accessor(l, Box::new(d.clone())), rest.to_vec()));
                }
                let nd = dict_params(&self.decls[k]);
                if nd > 0 && args.len() >= nd {
                    let ds = args[..nd].iter().map(|a| self.resolve(a)).collect::<Result<Vec<_>>>()?;
                    if let Some(k2) = self.spec(k, &ds) { return self.resolve(&rebuild(Ex::Global(k2), args[nd..].to_vec())) }
                }
                if args.len() >= ar && self.small(k)? {
                    let body = self.instantiate(k, &args[..ar]);
                    return self.resolve(&rebuild(body, args[ar..].to_vec()));
                }
            }
            _ => {}
        }
        Ok(rebuild(Ex::Global(k.to_string()), args))
    }

    /// A copy of `k` with its leading dictionary parameters fixed to known dictionaries.
    fn spec(&mut self, k: &str, ds: &[Ex]) -> Option<String> {
        let keys = ds.iter().map(ekey).collect::<Option<Vec<_>>>()?;
        let key = format!("{k}<{}>", keys.join(","));
        if key.len() > 400 { return None }
        if foreign(&key).is_some() { return Some(key) }
        if self.decls.contains_key(&key) { return Some(key) }
        let mut e = self.decls[k].clone();
        let mut m = HashMap::new();
        for d in ds {
            let Ex::Abs(p, body) = e else { return None };
            m.insert(p, d.clone());
            e = *body;
        }
        let mut e = float(subst(&e, &m));
        let mut lifted = vec![];
        lift_fields(&key, &mut e, &mut lifted);
        self.decls.extend(lifted);
        self.decls.insert(key.clone(), e);
        self.specs.insert(key.clone());
        Some(key)
    }

    /// Small functions that call no other top-level function are inlined at saturated calls.
    fn small(&mut self, k: &str) -> Result<bool> {
        if let Some(s) = self.small.get(k) { return Ok(s.unwrap_or(false)) }
        if self.sels.contains_key(k) { return Ok(false) }
        self.small.insert(k.to_string(), None);
        let mut e = self.decls[k].clone();
        while let Ex::Abs(_, b) = e { e = *b; }
        let r = self.leaf(&e, &mut 40)?;
        self.small.insert(k.to_string(), Some(r));
        Ok(r)
    }

    fn leaf(&mut self, e: &Ex, budget: &mut i32) -> Result<bool> {
        *budget -= 1;
        if *budget < 0 { return Ok(false) }
        Ok(match e {
            Ex::Lit(_) | Ex::Var(_) | Ex::Raw(_) | Ex::Ctor(..) => true,
            Ex::Abs(_, b) => self.leaf(b, budget)?,
            Ex::Global(_) | Ex::App(..) | Ex::Accessor(..) => {
                let (h, args) = spine(&self.resolve(e)?);
                let head = match &h {
                    Ex::Global(k) => !matches!(self.kind(k), Kind::Fn(_)),
                    Ex::Accessor(_, x) => self.leaf(x, budget)?,
                    x => self.leaf(x, budget)?,
                };
                head && self.leaves(&args, budget)?
            }
            Ex::Let(bs, b) => self.leaves(&bs.iter().map(|x| x.1.clone()).collect::<Vec<_>>(), budget)? && self.leaf(b, budget)?,
            Ex::Case(ss, alts) => {
                let mut es = ss.clone();
                for a in alts {
                    match &a.body { Body::Plain(x) => es.push(x.clone()), Body::Guarded(gs) => for (g, x) in gs { es.push(g.clone()); es.push(x.clone()) } }
                }
                self.leaves(&es, budget)?
            }
            Ex::Rec(fs) => self.leaves(&fs.iter().map(|x| x.1.clone()).collect::<Vec<_>>(), budget)?,
            Ex::Arr(es) => self.leaves(es, budget)?,
            Ex::Update(x, fs) => self.leaf(x, budget)? && self.leaves(&fs.iter().map(|x| x.1.clone()).collect::<Vec<_>>(), budget)?,
        })
    }

    fn leaves(&mut self, es: &[Ex], budget: &mut i32) -> Result<bool> {
        for e in es { if !self.leaf(e, budget)? { return Ok(false) } }
        Ok(true)
    }

    /// The body of `k` applied to `args`. Arguments that are not trivially safe to substitute are
    /// bound to fresh names first, so each is evaluated once.
    fn instantiate(&mut self, k: &str, args: &[Ex]) -> Ex {
        let mut e = self.decls[k].clone();
        let mut names = vec![];
        all_binders(&e, &mut names);
        let (mut binds, mut m) = (vec![], HashMap::new());
        for a in args {
            let Ex::Abs(p, body) = e else { unreachable!() };
            let v = match a {
                Ex::Global(_) | Ex::Raw(_) | Ex::Lit(Lit::Int(_) | Lit::Bool(_)) => a.clone(),
                Ex::Var(n) if !names.contains(n) => a.clone(),
                _ => {
                    self.ninl += 1;
                    let f = format!("$i{}", self.ninl);
                    binds.push((f.clone(), a.clone(), false));
                    Ex::Var(f)
                }
            };
            m.insert(p, v);
            e = *body;
        }
        let body = subst(&e, &m);
        if binds.is_empty() { body } else { Ex::Let(binds, Box::new(body)) }
    }

    /// Values that stay inlined at each use: immediates, references to other globals, partial
    /// applications (so saturated uses stay direct calls).
    fn inline(&self, r: &Ex) -> bool {
        let (h, args) = spine(r);
        match &h {
            Ex::Lit(Lit::Int(_) | Lit::Bool(_)) | Ex::Raw(_) => true,
            Ex::Global(k) => match self.kind(k) {
                Kind::Fn(ar) => args.len() < ar,
                Kind::Ctor(nf) => nf == 0 || args.len() < nf as usize,
                Kind::Fx(Some(Fx::Op(op))) => args.len() < op.arity(),
                Kind::Fx(_) => true,
                Kind::Val => args.is_empty(),
            },
            _ => false,
        }
    }

    /// Built only from literals, constructors, records, strings, and top-level functions.
    fn is_const(&mut self, e: &Ex) -> Result<bool> {
        let r = self.resolve(e)?;
        let (h, args) = spine(&r);
        let ok = match &h {
            Ex::Lit(Lit::Other(_)) => false,
            Ex::Lit(_) | Ex::Raw(_) => args.is_empty(),
            Ex::Rec(fs) => {
                if !args.is_empty() { return Ok(false) }
                for (_, x) in fs { if !self.is_const(x)? { return Ok(false) } }
                true
            }
            Ex::Global(k) => match self.kind(k) {
                Kind::Fn(ar) => args.len() < ar,
                Kind::Ctor(nf) => args.len() <= nf as usize,
                Kind::Fx(Some(Fx::Op(op))) => args.len() < op.arity(),
                Kind::Fx(_) => args.is_empty(),
                Kind::Val => args.is_empty() && !self.busy(k) && matches!(self.global(k)?, G::Const(_)),
            },
            _ => false,
        };
        if !ok { return Ok(false) }
        for a in &args { if !self.is_const(a)? { return Ok(false) } }
        Ok(true)
    }

    /// Emits a constant (see `is_const`) as static data.
    fn constant(&mut self, e: &Ex) -> Result<SVal> {
        let r = self.resolve(e)?;
        let (h, args) = spine(&r);
        let c = match &h {
            Ex::Lit(Lit::Int(n)) => return Ok(SVal::Imm(imm(*n as i32 as i64))),
            Ex::Lit(Lit::Bool(x)) => return Ok(SVal::Imm(if *x { TRUE } else { FALSE })),
            Ex::Lit(Lit::Str(s)) => return Ok(SVal::Ref(self.str_static(s))),
            Ex::Lit(Lit::Num(x)) => return Ok(SVal::Ref(self.num_static(*x))),
            Ex::Lit(Lit::Other(t)) => bail!("{t} values are not supported yet"),
            Ex::Raw(n) => return Ok(SVal::Imm(*n)),
            Ex::Rec(fs) => {
                let mut ws = vec![];
                for (l, x) in fs {
                    ws.push(SVal::Imm(self.label(l)));
                    ws.push(self.constant(x)?);
                }
                self.statics.push(Static::Cell(REC, ws));
                return Ok(SVal::Ref(self.statics.len() - 1));
            }
            Ex::Global(k) => match self.global(k)? {
                G::Const(_) => return Ok(SVal::Ref(self.static_of(k)?)),
                G::Ctor(t, 0) => return Ok(SVal::Imm(imm(t as i64))),
                G::Ctor(t, nf) => Callee::Ctor(t, nf as usize),
                G::Fn(i, ar) => Callee::Fn(i, ar),
                G::Fx(Fx::Imm(n)) => return Ok(SVal::Imm(n)),
                G::Fx(Fx::Op(op)) => Callee::Op(op),
                _ => bail!("{k} is not a constant"),
            },
            _ => bail!("not a constant"),
        };
        if args.is_empty() { return Ok(SVal::Ref(self.fn_static(c))) }
        let mut ws = args.iter().map(|a| self.constant(a)).collect::<Result<Vec<_>>>()?;
        let tag = match c {
            Callee::Ctor(t, ar) if args.len() == ar => t,
            _ => { ws.insert(0, SVal::Code(self.stage(c, args.len()))); CLO }
        };
        self.statics.push(Static::Cell(tag, ws));
        Ok(SVal::Ref(self.statics.len() - 1))
    }

    fn static_of(&mut self, k: &str) -> Result<usize> {
        if let Some(&i) = self.const_slots.get(k) { return Ok(i) }
        let Some(G::Const(r)) = self.g.get(k).cloned() else { bail!("{k} is not a constant") };
        let SVal::Ref(i) = self.constant(&r)? else { bail!("{k} is not a static cell") };
        self.const_slots.insert(k.to_string(), i);
        Ok(i)
    }

    fn caf_slot(&mut self, k: &str) -> usize {
        if let Some(&i) = self.caf_slots.get(k) { return i }
        self.cafs.push(k.to_string());
        self.caf_slots.insert(k.to_string(), self.cafs.len() - 1);
        self.cafs.len() - 1
    }

    fn val(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<V> {
        match e {
            Ex::Lit(Lit::Int(n)) => Ok(self.bind(b, Rhs::Int(*n as i32 as i64))),
            Ex::Lit(Lit::Bool(x)) => Ok(self.bind(b, Rhs::Imm(if *x { TRUE } else { FALSE }))),
            Ex::Lit(Lit::Str(s)) => { let i = self.str_static(s); Ok(self.bind(b, Rhs::Static(i))) }
            Ex::Lit(Lit::Num(x)) => { let i = self.num_static(*x); Ok(self.bind(b, Rhs::Static(i))) }
            Ex::Raw(n) => Ok(self.bind(b, Rhs::Imm(*n))),
            Ex::Lit(Lit::Other(t)) => bail!("{t} values are not supported yet"),
            Ex::Var(n) => { let l = env.get(n).cloned().ok_or_else(|| anyhow!("unbound {n}"))?; Ok(self.local(&l, b)) }
            Ex::Case(..) | Ex::Let(..) => {
                let t = self.tail(e, env, false)?;
                Ok(self.bind(b, Rhs::Block(bx(t))))
            }
            Ex::Abs(x, body) => self.closure(x, body, env, b),
            Ex::Rec(fs) => {
                let mut vs = vec![];
                for (l, x) in fs {
                    let k = self.label(l);
                    vs.push(self.bind(b, Rhs::Imm(k)));
                    vs.push(self.val(x, env, b)?);
                }
                Ok(self.bind(b, Rhs::Alloc(REC, vs)))
            }
            Ex::Arr(es) => {
                let mut vs = vec![self.bind(b, Rhs::Imm(es.len() as i64))];
                for x in es { vs.push(self.val(x, env, b)?) }
                Ok(self.bind(b, Rhs::Alloc(ARR, vs)))
            }
            Ex::Accessor(..) => match self.resolve(e)? {
                Ex::Accessor(l, inner) => {
                    let v = self.val(&inner, env, b)?;
                    let k = self.label(&l);
                    Ok(self.bind(b, Rhs::Select(v, k)))
                }
                r => self.val(&r, env, b),
            },
            Ex::Update(r, fs) => {
                let v = self.val(r, env, b)?;
                let xs = fs.iter().map(|(l, x)| Ok((self.label(l), self.val(x, env, b)?))).collect::<Result<Vec<_>>>()?;
                let mut c = self.bind(b, Rhs::Copy(v));
                for (k, xv) in xs { c = self.bind(b, Rhs::Set(c, k, xv)); }
                Ok(c)
            }
            Ex::Ctor(_, c, _) => bail!("constructor {c} used outside its declaration"),
            Ex::Global(_) | Ex::App(..) => match self.app(e, env, b)? {
                Ok(r) => Ok(self.bind(b, r)),
                Err(v) => Ok(v),
            },
        }
    }

    /// Lowers a global reference or application. `Err(v)` means "already a value".
    fn app(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<Res> {
        let (h, args) = spine(&self.resolve(e)?);
        let k = match &h {
            Ex::Global(k) => k,
            Ex::Var(n) => {
                if let Some(Local::Fn(f)) = env.get(n).cloned() { return self.call_fn(&f, &args, env, b) }
                let f = self.val(&h, env, b)?;
                return self.apply(f, &args, env, b);
            }
            _ => {
                let f = self.val(&h, env, b)?;
                return self.apply(f, &args, env, b);
            }
        };
        let c = match self.global(k)? {
            G::Fn(i, ar) => Callee::Fn(i, ar),
            G::Ctor(t, 0) if args.is_empty() => return Ok(Ok(Rhs::Imm(imm(t as i64)))),
            G::Ctor(t, nf) => Callee::Ctor(t, nf as usize),
            G::Fx(Fx::Op(op)) => Callee::Op(op),
            G::Fx(Fx::Imm(n)) => { let f = self.bind(b, Rhs::Imm(n)); return self.apply(f, &args, env, b) }
            G::Const(_) => { let i = self.static_of(k)?; let f = self.bind(b, Rhs::Static(i)); return self.apply(f, &args, env, b) }
            G::Caf(_) => { let s = self.caf_slot(k); let f = self.bind(b, Rhs::Global(s)); return self.apply(f, &args, env, b) }
            G::Alias(_) | G::Busy => bail!("{k} could not be resolved"),
        };
        self.call(c, &args, env, b)
    }

    /// A lifted local function's value: a closure over its captured values.
    fn local(&mut self, l: &Local, b: &mut B) -> V {
        match l {
            Local::Val(v) => *v,
            Local::Fn(f) => { let r = Rhs::Clo(self.stage(Callee::Fn(f.idx, f.ar), f.caps.len()), f.caps.clone()); self.bind(b, r) }
        }
    }

    /// Calls a lifted local function with its captured values first. Fewer arguments build a closure.
    fn call_fn(&mut self, f: &Lfn, args: &[Ex], env: &Env, b: &mut B) -> Result<Res> {
        let k = f.ar - f.caps.len();
        if args.len() < k {
            let mut caps = f.caps.clone();
            caps.extend(self.vals(args, env, b)?);
            return Ok(Ok(Rhs::Clo(self.stage(Callee::Fn(f.idx, f.ar), caps.len()), caps)));
        }
        let (now, rest) = args.split_at(k);
        let mut vs = f.caps.clone();
        vs.extend(self.vals(now, env, b)?);
        let r = Rhs::Call(f.idx, vs);
        if rest.is_empty() { return Ok(Ok(r)) }
        let g = self.bind(b, r);
        self.apply(g, rest, env, b)
    }

    /// Saturated calls are direct; fewer arguments build a closure over the stage that waits for the rest;
    /// extra arguments apply the call's result.
    fn call(&mut self, c: Callee, args: &[Ex], env: &Env, b: &mut B) -> Result<Res> {
        let ar = c.arity();
        if args.is_empty() { return Ok(Ok(Rhs::Static(self.fn_static(c)))) }
        if args.len() < ar {
            let caps = self.vals(args, env, b)?;
            return Ok(Ok(Rhs::Clo(self.stage(c, args.len()), caps)));
        }
        let (now, rest) = args.split_at(ar);
        let vs = self.vals(now, env, b)?;
        let r = match c { Callee::Fn(i, _) => Rhs::Call(i, vs), Callee::Ctor(t, _) => Rhs::Alloc(t, vs), Callee::Op(op) => self.prim(op, vs, b) };
        if rest.is_empty() { return Ok(Ok(r)) }
        let f = self.bind(b, r);
        self.apply(f, rest, env, b)
    }

    /// A foreign op on `vs`. `serve` gets the labels of its records after its arguments.
    fn prim(&mut self, op: Op, mut vs: Vec<V>, b: &mut B) -> Rhs {
        if op == Op::Serve || matches!(op, Op::Ext(i) if EXT[i].3) {
            for l in SERVE_LABELS {
                let k = self.label(l);
                vs.push(self.bind(b, Rhs::Imm(k)));
            }
        }
        Rhs::Prim(op, vs)
    }

    fn num_static(&mut self, x: f64) -> usize {
        self.statics.push(Static::Cell(NUM, vec![SVal::Imm(x.to_bits() as i64)]));
        self.statics.len() - 1
    }

    fn str_static(&mut self, s: &str) -> usize {
        if let Some(&i) = self.strs.get(s) { return i }
        self.statics.push(Static::Str(s.to_string()));
        self.strs.insert(s.to_string(), self.statics.len() - 1);
        self.statics.len() - 1
    }

    /// A top-level function, constructor, or foreign op used as a value: a static closure with no captures.
    fn fn_static(&mut self, c: Callee) -> usize {
        if let Some(&i) = self.fstatics.get(&c) { return i }
        let code = self.stage(c, 0);
        self.statics.push(Static::Cell(CLO, vec![SVal::Code(code)]));
        self.fstatics.insert(c, self.statics.len() - 1);
        self.statics.len() - 1
    }

    /// Applies a closure to each argument in turn; the last application is left as the result.
    fn apply(&mut self, mut f: V, args: &[Ex], env: &Env, b: &mut B) -> Result<Res> {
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
    fn closure(&mut self, x: &str, body: &Ex, env: &Env, b: &mut B) -> Result<V> {
        let mut bound = vec![x.to_string()];
        let mut fv = BTreeSet::new();
        free(body, &mut bound, &mut fv);
        let caps = self.captures(fv, env, b);
        let idx = self.reserve();
        let (ev, xv) = (self.fresh(), self.fresh());
        let mut inner = Env::new();
        let mut loads = vec![];
        for (i, (n, _)) in caps.iter().enumerate() {
            let f = self.fresh();
            loads.push((f, Rhs::Field(ev, i as u16 + 1, None)));
            inner.insert(n.clone(), Local::Val(f));
        }
        inner.insert(x.to_string(), Local::Val(xv));
        let t = self.tail(body, &inner, false)?;
        self.funcs[idx] = Func { name: format!("pursc_lam{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        Ok(self.bind(b, Rhs::Clo(idx, caps.into_iter().map(|(_, v)| v).collect())))
    }

    /// The free locals of a closure that are in scope, as values (a lifted function is made a closure here).
    fn captures(&mut self, fv: BTreeSet<String>, env: &Env, b: &mut B) -> Vec<(String, V)> {
        let mut caps = vec![];
        for n in fv {
            if let Some(l) = env.get(&n).cloned() { let v = self.local(&l, b); caps.push((n, v)) }
        }
        caps
    }

    /// Lifts a local function to a declaration of its own. Its free locals come first as parameters, so
    /// saturated calls are direct and self tail calls become loops; `me` names the function inside its body.
    fn lift(&mut self, me: Option<&str>, e: &Ex, env: &Env, b: &mut B) -> Result<Lfn> {
        let (mut names, mut body) = (vec![], e);
        while let Ex::Abs(x, inner) = body { names.push(x.clone()); body = inner; }
        let mut bound: Vec<String> = me.map(String::from).into_iter().collect();
        let mut fv = BTreeSet::new();
        free(e, &mut bound, &mut fv);
        let caps = self.captures(fv, env, b);
        let idx = self.reserve();
        let ar = caps.len() + names.len();
        let params: Vec<V> = (0..ar).map(|_| self.fresh()).collect();
        let mut inner = Env::new();
        for ((n, _), &p) in caps.iter().zip(&params) { inner.insert(n.clone(), Local::Val(p)); }
        if let Some(s) = me { inner.insert(s.to_string(), Local::Fn(Lfn { idx, caps: params[..caps.len()].to_vec(), ar })); }
        for (x, &p) in names.iter().zip(&params[caps.len()..]) { inner.insert(x.clone(), Local::Val(p)); }
        let t = self.tail(body, &inner, false)?;
        self.funcs[idx] = Func { name: format!("pursc_local{idx}"), params, body: t, closure: false };
        Ok(Lfn { idx, caps: caps.into_iter().map(|(_, v)| v).collect(), ar })
    }

    /// The code of a partially applied `c` that has `k` arguments: a closure taking the next argument.
    fn stage(&mut self, c: Callee, k: usize) -> usize {
        if let Some(&i) = self.stages.get(&(c, k)) { return i }
        let idx = self.reserve();
        self.stages.insert((c, k), idx);
        let (ev, xv) = (self.fresh(), self.fresh());
        let caps: Vec<V> = (0..k).map(|_| self.fresh()).collect();
        let mut loads: B = caps.iter().enumerate().map(|(i, &v)| (v, Rhs::Field(ev, i as u16 + 1, None))).collect();
        let mut args = caps;
        args.push(xv);
        let r = self.fresh();
        let t = match c {
            _ if k + 1 < c.arity() => { loads.push((r, Rhs::Clo(self.stage(c, k + 1), args))); T::Ret(r) }
            Callee::Fn(i, _) => T::Tail(Rhs::Call(i, args)),
            Callee::Ctor(t, _) => T::Tail(Rhs::Alloc(t, args)),
            Callee::Op(op) => { let p = self.prim(op, args, &mut loads); loads.push((r, p)); T::Ret(r) }
        };
        self.funcs[idx] = Func { name: format!("pursc_stage{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        idx
    }

    /// `let` bindings in order. A recursive function binding may refer to itself.
    fn binds(&mut self, bs: &[(String, Ex, bool)], env: &Env, b: &mut B) -> Result<Env> {
        let mut env = env.clone();
        for (n, e, rec) in bs {
            let l = match e {
                Ex::Abs(..) => Local::Fn(self.lift(rec.then_some(n.as_str()), e, &env, b)?),
                _ => Local::Val(self.val(e, &env, b)?),
            };
            env.insert(n.clone(), l);
        }
        Ok(env)
    }

    /// `e` in tail position. With `run`, `e` is an `Effect` and the result is what running it returns.
    fn tail(&mut self, e: &Ex, env: &Env, run: bool) -> Result<T> {
        let mut b = vec![];
        let t = match e {
            Ex::Case(ss, alts) => {
                let vs = self.vals(ss, env, &mut b)?;
                self.chain(alts, &vs, env, run)?
            }
            Ex::Let(bs, body) => {
                let env = self.binds(bs, env, &mut b)?;
                self.tail(body, &env, run)?
            }
            _ if run => T::Ret(self.run(e, env, &mut b)?),
            Ex::Global(_) | Ex::App(..) => match self.resolve(e)? {
                r @ (Ex::Case(..) | Ex::Let(..)) => self.tail(&r, env, false)?,
                r => match self.app(&r, env, &mut b)? {
                    Ok(r @ (Rhs::Call(..) | Rhs::Alloc(..) | Rhs::Apply(..))) => T::Tail(r),
                    Ok(r) => { let v = self.bind(&mut b, r); T::Ret(v) }
                    Err(v) => T::Ret(v),
                },
            },
            _ => T::Ret(self.val(e, env, &mut b)?),
        };
        Ok(wrap(b, t))
    }

    /// Runs the effect `e` now. Binds, `pure` and `log` of effects known at compile time become
    /// straight-line code; any other effect value is built and applied to `unit`.
    fn run(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<V> {
        if let Ex::Global(k) = e {
            if matches!(self.kind(k), Kind::Val) && !self.running.contains(k) {
                let d = self.decls[k].clone();
                self.running.push(k.clone());
                let v = self.run(&d, &Env::new(), b);
                self.running.pop();
                return v;
            }
        }
        let r = self.resolve(e)?;
        if let Ex::Case(..) | Ex::Let(..) = r {
            let t = self.tail(&r, env, true)?;
            return Ok(self.bind(b, Rhs::Block(bx(t))));
        }
        let (h, args) = spine(&r);
        if let Ex::Global(k) = &h {
            match (k.as_str(), args.as_slice()) {
                ("Effect.bindE", [m, f]) => {
                    let a = self.run(m, env, b)?;
                    if let Ex::Abs(x, body) = f {
                        let mut env = env.clone();
                        env.insert(x.clone(), Local::Val(a));
                        return self.run(body, &env, b);
                    }
                    let fv = self.val(f, env, b)?;
                    let k = self.bind(b, Rhs::Apply(fv, a));
                    let u = self.bind(b, Rhs::Imm(UNIT));
                    return Ok(self.bind(b, Rhs::Apply(k, u)));
                }
                ("Effect.pureE", [a]) => return self.val(a, env, b),
                ("Effect.Console.log", [s]) => {
                    let v = self.val(s, env, b)?;
                    self.bind(b, Rhs::Print(v));
                    return Ok(self.bind(b, Rhs::Imm(UNIT)));
                }
                _ => {}
            }
        }
        let v = self.val(&r, env, b)?;
        let u = self.bind(b, Rhs::Imm(UNIT));
        Ok(self.bind(b, Rhs::Apply(v, u)))
    }

    fn chain(&mut self, alts: &[Alt], vs: &[V], env: &Env, run: bool) -> Result<T> {
        let Some((a, rest)) = alts.split_first() else { return Ok(T::Fail) };
        let next = self.chain(rest, vs, env, run)?;
        self.nj += 1;
        let j = self.nj;
        let pats = a.binders.iter().cloned().zip(vs.iter().copied()).collect();
        let m = self.matches(pats, env.clone(), &a.body, j, run)?;
        Ok(T::Join(j, bx(next), bx(m)))
    }

    fn matches(&mut self, mut pats: Vec<(Binder, V)>, mut env: Env, body: &Body, j: Jn, run: bool) -> Result<T> {
        if pats.is_empty() {
            return match body { Body::Plain(e) => self.tail(e, &env, run), Body::Guarded(gs) => self.guards(gs, &env, j, run) };
        }
        let (p, x) = pats.remove(0);
        Ok(match p {
            Binder::Null => self.matches(pats, env, body, j, run)?,
            Binder::Var(n) => { env.insert(n, Local::Val(x)); self.matches(pats, env, body, j, run)? }
            Binder::Named(n, p) => { env.insert(n, Local::Val(x)); pats.insert(0, (*p, x)); self.matches(pats, env, body, j, run)? }
            Binder::Lit(Lit::Bool(t)) => {
                let (k, f) = (self.matches(pats, env, body, j, run)?, T::Jump(j));
                if t { T::If(x, bx(k), bx(f)) } else { T::If(x, bx(f), bx(k)) }
            }
            Binder::Lit(Lit::Int(n)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                wrap(vec![(i, Rhs::Int(n as i32 as i64)), (c, Rhs::Prim(Op::Eq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Lit(Lit::Other(t)) => bail!("{t} patterns are not supported yet"),
            Binder::Lit(Lit::Num(_)) => bail!("Number patterns are not supported yet"),
            Binder::Lit(Lit::Str(s)) => {
                let k = self.matches(pats, env, body, j, run)?;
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
                let k = self.matches(sub, env, body, j, run)?;
                wrap(loads, k)
            }
            Binder::Arr(bs) => {
                let n = bs.len() as i64;
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in bs.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16 + 1, None)));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                let (len, want, ok) = (self.fresh(), self.fresh(), self.fresh());
                wrap(vec![(len, Rhs::Prim(Op::ALen, vec![x])), (want, Rhs::Imm(imm(n))), (ok, Rhs::Prim(Op::Eq, vec![len, want]))], T::If(ok, bx(wrap(loads, k)), bx(T::Jump(j))))
            }
            Binder::Ctor(c, args) => {
                let G::Ctor(tag, nf) = self.global(&c)? else { bail!("{c} is not a constructor") };
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in args.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16, Some((tag, nf)))));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                T::IsCtor(x, tag, nf, bx(wrap(loads, k)), bx(T::Jump(j)))
            }
        })
    }

    fn guards(&mut self, gs: &[(Ex, Ex)], env: &Env, j: Jn, run: bool) -> Result<T> {
        let Some(((g, e), rest)) = gs.split_first() else { return Ok(T::Jump(j)) };
        let mut b = vec![];
        let c = self.val(g, env, &mut b)?;
        let (then, els) = (self.tail(e, env, run)?, self.guards(rest, env, j, run)?);
        Ok(wrap(b, T::If(c, bx(then), bx(els))))
    }
}
