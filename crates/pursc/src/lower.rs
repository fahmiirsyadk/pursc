//! Whole program -> Native IR. Declarations are compiled when first referenced from `main`, so
//! unreachable code is never lowered. Known dictionaries are resolved at compile time: class methods of
//! known instances, specialization of dictionary parameters, inlining of small leaf functions, and
//! Prelude foreigns as primitive ops. ANF, saturated direct calls, closures and partial application,
//! records, pattern matching as tests + join points, top-level constants as static data or evaluated
//! once before `main`, and `Effect` run inline where it is applied.
use crate::corefn::*;
use crate::foreign::{self, Fx};
use crate::pkg::manifest::ResolvedFfiLib;
use anyhow::{anyhow, bail, ensure, Result};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

pub type V = u32;
pub type Jn = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Eq, Ne, Lt, Le, Gt, Ge, Max, Min, And, Or, Not, OrdInt, SAppend, SEq, OrdStr, ShowInt, ShowStr,
    NumAdd, NumSub, NumMul, NumDiv, NumEq, NumLt, NumLe, NumGt, NumGe, IntToNum,
    PureE, BindE, UntilE, WhileE, ForE, Log,
    ArrMap, ArrBind, ArrConcat, ShowArr, ArrEq, ArrOrd, ALen, Serve,
    /// An entry of `foreign::exts()`.
    Ext(usize),
    /// A user/project FFI import `(index in Program.user_exts, arity)`.
    UserExt(usize, usize),
    /// Stores the second operand (consumed) into field `i` of the first, a cell made with an immediate there.
    Fill(u16),
}

impl Op {
    /// The result is a new heap value; every other op yields an immediate.
    pub fn allocates(self) -> bool {
        matches!(self, Op::SAppend | Op::ShowInt | Op::ShowStr | Op::PureE | Op::BindE | Op::UntilE | Op::WhileE | Op::ForE | Op::Log | Op::ArrMap | Op::ArrBind | Op::ArrConcat | Op::ShowArr | Op::Serve | Op::Ext(_) | Op::UserExt(..))
    }
    /// A Number op, its operands are Numbers (boxed, or raw f64 bits when num-raw).
    pub fn num_op(self) -> bool {
        matches!(self, Op::NumAdd | Op::NumSub | Op::NumMul | Op::NumDiv | Op::NumEq | Op::NumLt | Op::NumLe | Op::NumGt | Op::NumGe)
    }
    /// A Number comparison: a Boolean result.
    pub fn num_cmp(self) -> bool {
        matches!(self, Op::NumEq | Op::NumLt | Op::NumLe | Op::NumGt | Op::NumGe)
    }
    /// Yields a Number: raw f64 bits when its dest is num-raw, else a new boxed cell.
    pub fn yields_num(self) -> bool {
        matches!(self, Op::NumAdd | Op::NumSub | Op::NumMul | Op::NumDiv | Op::IntToNum)
    }
    fn arity(self) -> usize {
        match self {
            Op::Not | Op::IntToNum | Op::ShowInt | Op::ShowStr | Op::PureE | Op::UntilE | Op::Log | Op::ALen => 1,
            Op::ForE | Op::ArrEq | Op::ArrOrd => 3,
            Op::OrdInt | Op::OrdStr => 5,
            Op::Ext(i) => foreign::ext(i).2,
            Op::UserExt(_, ar) => ar,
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
    /// Returns an unused reuse token's memory without releasing its fields, which were handed over. Yields unit.
    FreeToken(V),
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
    IsCtor(V, u16, u16, bool, Box<T>, Box<T>),
    /// Marks a variable as a constructor cell of the given shape without testing it: its shape is known
    /// from an enclosing test. Codegen emits nothing for it.
    Cell(V, u16, u16, Box<T>),
    Join(Jn, Box<T>, Box<T>),
    Jump(Jn),
    Fail,
}

pub struct Func { pub name: String, pub params: Vec<V>, pub body: T, pub closure: bool }
/// A word of static data: an immediate, the address of another static cell, or a function address.
#[derive(Clone, Copy, Debug)]
pub enum SVal { Imm(i64), Ref(usize), Code(usize) }
#[derive(Debug)]
pub enum Static { Cell(u16, Vec<SVal>), Str(Vec<u16>) }
pub struct UserExt {
    pub symbol: String,
    pub arity: usize,
}

#[derive(Clone, Debug)]
pub struct UserLib {
    pub path: PathBuf,
    pub link_flags: Vec<String>,
}

pub struct Program {
    pub funcs: Vec<Func>,
    pub statics: Vec<Static>,
    pub ncafs: usize,
    pub nvars: V,
    pub missing: BTreeSet<String>,
    pub user_exts: Vec<UserExt>,
    pub user_libs: Vec<UserLib>,
    pub box_label: Option<i64>,
}

pub const fn imm(n: i64) -> i64 { (n << 1) | 1 }
pub const TRUE: i64 = imm(1);
pub const FALSE: i64 = imm(0);
pub const UNIT: i64 = imm(0);
pub const CLO: u16 = crate::registry::CLO as u16;
pub const REC: u16 = crate::registry::REC as u16;
pub const STR: u16 = crate::registry::STR as u16;
pub const WSTR: u16 = crate::registry::WSTR as u16;
pub const ARR: u16 = crate::registry::ARR as u16;
pub const NUM: u16 = crate::registry::NUM as u16;

pub fn bx(t: T) -> Box<T> { Box::new(t) }

/// Equality of two boxed Numbers, the runtime's `eqNumberImpl`, for Number literal patterns.
fn num_eq() -> Op {
    Op::NumEq
}

/// The runtime's `Pursc.Rt.boxFilled`, which buffers a recursive value's box as a cycle candidate once it is filled.
fn box_filled() -> Op {
    match foreign::lookup("Pursc.Rt.boxFilled") { Some(Fx::Op(op)) => op, _ => unreachable!("boxFilled is a runtime import") }
}

#[derive(Clone)]
enum G { Fn(usize, usize), Ctor(u16, u16), Fx(Fx), Alias(Ex), Const(Ex), Caf(Ex), Busy }

/// Clauses a `case` may take per clause as decision-tree nodes before it falls back to testing clause by clause.
const TREE_NODES: usize = 48;

/// Nodes a small function may have, counted by `leaf`, to be inlined at its saturated calls.
const INLINE_NODES: i32 = 120;

/// Label of the one-field record that holds a recursive value (see `binds`).
const BOX: &str = "$rec";

/// The shape of a declaration, read without compiling it.
enum Kind { Fn(usize), Ctor(u16), Fx(Option<Fx>), Val }

/// A top-level function, constructor, or foreign op that can be called saturated, or partially applied.
/// `Wrap` is the constructor of a one-constructor, one-field type, which is its field and allocates nothing.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Callee { Fn(usize, usize), Ctor(u16, usize), Wrap, Op(Op) }

impl Callee {
    fn arity(self) -> usize { match self { Callee::Fn(_, ar) | Callee::Ctor(_, ar) => ar, Callee::Wrap => 1, Callee::Op(op) => op.arity() } }
}

/// A lifted local function: a declaration taking its captured values first, then its arguments.
#[derive(Clone)]
struct Lfn { idx: usize, caps: Vec<V>, ar: usize }

#[derive(Clone)]
enum Local { Val(V), Fn(Lfn), Cell(V) }

impl Local {
    /// The word a captured local passes on: a cell is captured as itself, so its reader loads it later.
    fn cell(&self) -> V { match self { Local::Val(v) | Local::Cell(v) => *v, Local::Fn(_) => unreachable!() } }
}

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

/// A clause that still has to match: its index and one pattern per live column.
#[derive(Clone)]
struct MRow { idx: usize, pats: Vec<Binder> }

/// Values of one column that a row accepts when the column is tested: any, only these sub-patterns, or none.
enum Spec { Any, Only(Vec<Binder>), No }

/// Constructor tags (or Bool values) that a column's variable is known not to have, on the path to a node.
type Excl = Vec<(V, i64)>;

/// What a join body does before its guards: load a field, or record that a value is a cell of a shape.
enum Item { Load(V, Rhs), Cell(V, u16, u16) }

/// State of one `case` while its decision tree is built.
struct Mx<'a> { alts: &'a [Alt], roots: Vec<V>, env: Env, run: bool, budget: usize, nodes: usize, over: bool, clause: HashMap<usize, Jn>, clauses: HashSet<Jn>, suffix: HashMap<usize, Jn>, parts: Vec<(usize, Jn, T)> }

/// A pattern without the binders that only name a value: those are bound where the clause body is.
fn strip(p: &Binder) -> Binder {
    match p { Binder::Var(_) => Binder::Null, Binder::Named(_, q) => strip(q), q => q.clone() }
}

fn splice<X: Clone>(xs: &[X], c: usize, mid: Vec<X>) -> Vec<X> {
    xs[..c].iter().cloned().chain(mid).chain(xs[c + 1..].iter().cloned()).collect()
}

/// Splits the rows by how they fare at column `c`: `yes` rows get the sub-patterns of that column in its place
/// (`k` of them), `no` rows keep their pattern. A wildcard goes to both.
fn split(rows: &[MRow], c: usize, k: usize, spec: impl Fn(&Binder) -> Spec) -> (Vec<MRow>, Vec<MRow>) {
    let (mut yes, mut no) = (vec![], vec![]);
    for r in rows {
        match spec(&r.pats[c]) {
            Spec::Any => { yes.push(MRow { idx: r.idx, pats: splice(&r.pats, c, vec![Binder::Null; k]) }); no.push(r.clone()) }
            Spec::Only(subs) => yes.push(MRow { idx: r.idx, pats: splice(&r.pats, c, subs) }),
            Spec::No => no.push(r.clone()),
        }
    }
    (yes, no)
}

/// Loads of the sub-values that some row of `rows` tests; the others are wildcards in every row.
fn loads(rows: &[MRow], c: usize, x: V, vs: &[V], rhs: impl Fn(usize, V) -> Rhs) -> Vec<Item> {
    (0..vs.len()).filter(|&i| rows.iter().any(|r| !matches!(r.pats[c + i], Binder::Null))).map(|i| Item::Load(vs[i], rhs(i, x))).collect()
}

fn wrap_items(items: Vec<Item>, t: T) -> T {
    items.into_iter().rev().fold(t, |k, it| match it {
        Item::Load(v, r) => T::Let(v, r, bx(k)),
        Item::Cell(x, tag, nf) => T::Cell(x, tag, nf, bx(k)),
    })
}

/// Applies `f` to each sub-tree of `t`, including blocks that are values.
pub fn each_child(t: &mut T, f: &mut dyn FnMut(&mut T)) {
    match t {
        T::Let(_, r, b) => { if let Rhs::Block(bt) = r { f(&mut **bt) } f(&mut **b) }
        T::Tail(Rhs::Block(bt)) => f(&mut **bt),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => f(&mut **b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { f(&mut **a); f(&mut **b) }
        T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
    }
}

fn count_jumps(t: &mut T, out: &mut HashMap<Jn, usize>) {
    if let T::Jump(j) = *t { *out.entry(j).or_default() += 1 }
    each_child(t, &mut |c| count_jumps(c, out));
}

fn replace_jump(t: &mut T, j: Jn, body: &mut Option<T>) {
    if let T::Jump(x) = *t {
        if x == j { *t = body.take().expect("a join point is jumped to once") }
        return;
    }
    each_child(t, &mut |c| replace_jump(c, j, body));
}

/// A clause body that is jumped to once becomes its body at that jump, so the jump and the block go away.
fn inline_once(t: &mut T, counts: &HashMap<Jn, usize>, clauses: &HashSet<Jn>) {
    each_child(t, &mut |c| inline_once(c, counts, clauses));
    if let T::Join(j, _, _) = *t {
        if clauses.contains(&j) && counts.get(&j) == Some(&1) {
            let T::Join(_, jb, mut m) = std::mem::replace(t, T::Fail) else { unreachable!() };
            let mut body = Some(*jb);
            replace_jump(&mut m, j, &mut body);
            *t = *m;
        }
    }
}

/// Appends the constant `i` after the constants it reads, so each is set before it is read.
/// The constants each function reads, and the functions it calls or makes closures of. A constant's initializer must
/// run after every constant that the code it can run reads, including a closure it stores that a later initializer
/// applies; its position in the source does not always give that order.
fn call_reads(funcs: &[Func]) -> Vec<(Vec<usize>, Vec<usize>)> {
    funcs.iter().map(|f| {
        let (mut gs, mut calls) = (vec![], vec![]);
        t_reads(&f.body, &mut gs, &mut calls);
        (gs, calls)
    }).collect()
}

fn t_reads(t: &T, gs: &mut Vec<usize>, calls: &mut Vec<usize>) {
    match t {
        T::Let(_, r, b) => { rhs_reads(r, gs, calls); t_reads(b, gs, calls) }
        T::Tail(r) => rhs_reads(r, gs, calls),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => t_reads(b, gs, calls),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { t_reads(a, gs, calls); t_reads(b, gs, calls) }
        T::Ret(_) | T::Jump(_) | T::Fail => {}
    }
}

fn rhs_reads(r: &Rhs, gs: &mut Vec<usize>, calls: &mut Vec<usize>) {
    match r {
        Rhs::Global(g) => gs.push(*g),
        Rhs::Call(f, _) | Rhs::Clo(f, _) => calls.push(*f),
        Rhs::Block(b) => t_reads(b, gs, calls),
        _ => {}
    }
}

fn caf_order(i: usize, deps: &[Vec<usize>], done: &mut [bool], out: &mut Vec<usize>) {
    if std::mem::replace(&mut done[i], true) { return }
    for &d in &deps[i] { caf_order(d, deps, done, out) }
    out.push(i);
}

fn wanted(b: &Binder, names: &BTreeSet<String>) -> bool {
    let mut v = vec![];
    binder_names(b, &mut v);
    v.iter().any(|n| names.contains(n))
}

fn seen(excl: &Excl, x: V) -> usize { excl.iter().filter(|e| e.0 == x).map(|e| e.1).collect::<BTreeSet<_>>().len() }

/// Whether substituting `a` under the binders `names` captures none of its free variables.
fn closed_in(a: &Ex, names: &[String]) -> bool {
    let mut fv = BTreeSet::new();
    free(a, &mut vec![], &mut fv);
    fv.iter().all(|v| !names.contains(v))
}

/// `e` with every local it binds renamed apart (keeping each name as a prefix), so substituting an
/// expression into it can capture none of that expression's free variables.
fn freshen(e: &Ex, env: &HashMap<String, String>, n: &mut usize) -> Ex {
    let fresh = |x: &str, n: &mut usize| { *n += 1; format!("{x}'{n}") };
    match e {
        Ex::Var(x) => env.get(x).map_or_else(|| e.clone(), |y| Ex::Var(y.clone())),
        Ex::App(f, a) => Ex::App(Box::new(freshen(f, env, n)), Box::new(freshen(a, env, n))),
        Ex::Abs(x, b) => {
            let y = fresh(x, n);
            let mut env = env.clone();
            env.insert(x.clone(), y.clone());
            Ex::Abs(y, Box::new(freshen(b, &env, n)))
        }
        Ex::Let(bs, b) => {
            let mut env = env.clone();
            let mut out = Vec::with_capacity(bs.len());
            for (i, (x, rhs, rec)) in bs.iter().enumerate() {
                if *rec && (i == 0 || !bs[i - 1].2) {
                    for (y, _, _) in bs[i..].iter().take_while(|b| b.2) { let z = fresh(y, n); env.insert(y.clone(), z); }
                }
                let r = freshen(rhs, &env, n);
                let y = if *rec { env[x].clone() } else { let z = fresh(x, n); env.insert(x.clone(), z.clone()); z };
                out.push((y, r, *rec));
            }
            Ex::Let(out, Box::new(freshen(b, &env, n)))
        }
        Ex::Case(ss, alts) => Ex::Case(ss.iter().map(|x| freshen(x, env, n)).collect(), alts.iter().map(|a| {
            let mut env = env.clone();
            let binders = a.binders.iter().map(|b| freshen_binder(b, &mut env, n)).collect();
            let body = match &a.body {
                Body::Plain(x) => Body::Plain(freshen(x, &env, n)),
                Body::Guarded(gs) => Body::Guarded(gs.iter().map(|(g, x)| (freshen(g, &env, n), freshen(x, &env, n))).collect()),
            };
            Alt { binders, body }
        }).collect()),
        Ex::Rec(fs) => Ex::Rec(fs.iter().map(|(l, x)| (l.clone(), freshen(x, env, n))).collect()),
        Ex::Arr(es) => Ex::Arr(es.iter().map(|x| freshen(x, env, n)).collect()),
        Ex::Accessor(l, x) => Ex::Accessor(l.clone(), Box::new(freshen(x, env, n))),
        Ex::Update(x, fs) => Ex::Update(Box::new(freshen(x, env, n)), fs.iter().map(|(l, y)| (l.clone(), freshen(y, env, n))).collect()),
        _ => e.clone(),
    }
}

fn freshen_binder(b: &Binder, env: &mut HashMap<String, String>, n: &mut usize) -> Binder {
    match b {
        Binder::Var(x) => { *n += 1; let y = format!("{x}'{n}"); env.insert(x.clone(), y.clone()); Binder::Var(y) }
        Binder::Named(x, p) => {
            *n += 1;
            let y = format!("{x}'{n}");
            env.insert(x.clone(), y.clone());
            Binder::Named(y, Box::new(freshen_binder(p, env, n)))
        }
        Binder::Ctor(c, ps) => Binder::Ctor(c.clone(), ps.iter().map(|p| freshen_binder(p, env, n)).collect()),
        Binder::Rec(fs) => Binder::Rec(fs.iter().map(|(l, p)| (l.clone(), freshen_binder(p, env, n))).collect()),
        Binder::Arr(ps) => Binder::Arr(ps.iter().map(|p| freshen_binder(p, env, n)).collect()),
        Binder::Null | Binder::Lit(_) => b.clone(),
    }
}

/// Whether `e` mentions an effect token (`$u`, made for `pureE`/`bindE`) or an extra parameter of an
/// over-applied copy (`$o`), so it may run an effect.
fn mentions_token(e: &Ex) -> bool {
    let mut fv = BTreeSet::new();
    free(e, &mut vec![], &mut fv);
    fv.iter().any(|v| v.starts_with("$u") || v.starts_with("$o"))
}

/// Whether copying `a` to every use of `p` in `body` keeps the code small: it is used at most once, or
/// it is itself small.
fn copyable(a: &Ex, body: &Ex, p: &str) -> bool {
    if ast_nodes(a) <= COPY_NODES { return true }
    let mut fv = 0;
    count_uses(body, p, &mut fv);
    fv <= 1
}

const COPY_NODES: usize = 60;

fn count_uses(e: &Ex, p: &str, n: &mut usize) {
    match e {
        Ex::Var(x) => if x == p { *n += 1 },
        Ex::App(f, a) => { count_uses(f, p, n); count_uses(a, p, n) }
        Ex::Abs(x, b) => if x != p { count_uses(b, p, n) },
        Ex::Let(bs, b) => {
            for (x, rhs, _) in bs { count_uses(rhs, p, n); if x == p { return } }
            count_uses(b, p, n)
        }
        Ex::Case(ss, alts) => {
            for x in ss { count_uses(x, p, n) }
            for a in alts {
                match &a.body {
                    Body::Plain(x) => count_uses(x, p, n),
                    Body::Guarded(gs) => for (g, x) in gs { count_uses(g, p, n); count_uses(x, p, n) },
                }
            }
        }
        Ex::Rec(fs) => for (_, x) in fs { count_uses(x, p, n) },
        Ex::Arr(es) => for x in es { count_uses(x, p, n) },
        Ex::Accessor(_, x) => count_uses(x, p, n),
        Ex::Update(x, fs) => { count_uses(x, p, n); for (_, y) in fs { count_uses(y, p, n) } }
        _ => {}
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

/// A closed expression built from globals, applications and field accesses: a known dictionary or one of its
/// superclasses, which resolution reduces at compile time.
fn dict_expr(e: &Ex) -> bool {
    match e {
        Ex::Global(_) | Ex::Raw(_) => true,
        Ex::App(f, a) => dict_expr(f) && dict_expr(a),
        Ex::Accessor(_, x) => dict_expr(x),
        _ => false,
    }
}

/// Every global named in `e`.
fn globals(e: &Ex, out: &mut Vec<String>) {
    match e {
        Ex::Global(k) => out.push(k.clone()),
        Ex::App(f, a) => { globals(f, out); globals(a, out) }
        Ex::Abs(_, x) | Ex::Accessor(_, x) => globals(x, out),
        Ex::Let(bs, body) => { for (_, x, _) in bs { globals(x, out) } globals(body, out) }
        Ex::Case(ss, alts) => {
            for s in ss { globals(s, out) }
            for a in alts {
                match &a.body {
                    Body::Plain(x) => globals(x, out),
                    Body::Guarded(gs) => for (g, x) in gs { globals(g, out); globals(x, out) },
                }
            }
        }
        Ex::Rec(fs) => for (_, x) in fs { globals(x, out) },
        Ex::Arr(es) => for x in es { globals(x, out) },
        Ex::Update(x, fs) => { globals(x, out); for (_, y) in fs { globals(y, out) } }
        _ => {}
    }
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

fn ast_nodes(e: &Ex) -> usize {
    match e {
        Ex::App(f, a) => 1 + ast_nodes(f) + ast_nodes(a),
        Ex::Abs(_, b) | Ex::Accessor(_, b) => 1 + ast_nodes(b),
        Ex::Let(bs, b) => 1 + bs.iter().map(|(_, x, _)| ast_nodes(x)).sum::<usize>() + ast_nodes(b),
        Ex::Case(ss, alts) => 1 + ss.iter().map(ast_nodes).sum::<usize>() + alts.iter().map(|a| match &a.body {
            Body::Plain(x) => ast_nodes(x),
            Body::Guarded(gs) => gs.iter().map(|(g, x)| ast_nodes(g) + ast_nodes(x)).sum(),
        }).sum::<usize>(),
        Ex::Rec(fs) => 1 + fs.iter().map(|(_, x)| ast_nodes(x)).sum::<usize>(),
        Ex::Arr(es) => 1 + es.iter().map(ast_nodes).sum::<usize>(),
        Ex::Update(x, fs) => 1 + ast_nodes(x) + fs.iter().map(|(_, y)| ast_nodes(y)).sum::<usize>(),
        _ => 1,
    }
}

fn param_called(e: &Ex, name: &str) -> bool {
    match e {
        Ex::App(f, a) => matches!(&**f, Ex::Var(v) if v == name) || param_called(f, name) || param_called(a, name),
        Ex::Abs(p, b) => p != name && param_called(b, name),
        Ex::Accessor(_, x) => param_called(x, name),
        Ex::Let(bs, b) => {
            let rec_shadow = bs.iter().any(|(n, _, r)| *r && n == name);
            if rec_shadow { return false }
            let mut shadowed = false;
            for (n, x, _) in bs {
                if param_called(x, name) { return true }
                if n == name { shadowed = true; break }
            }
            !shadowed && param_called(b, name)
        }
        Ex::Case(ss, alts) => ss.iter().any(|s| param_called(s, name)) || alts.iter().any(|a| {
            let mut names = vec![];
            for b in &a.binders { binder_names(b, &mut names); }
            if names.iter().any(|n| n == name) { return false }
            match &a.body {
                Body::Plain(x) => param_called(x, name),
                Body::Guarded(gs) => gs.iter().any(|(g, x)| param_called(g, name) || param_called(x, name)),
            }
        }),
        Ex::Rec(fs) => fs.iter().any(|(_, x)| param_called(x, name)),
        Ex::Arr(es) => es.iter().any(|x| param_called(x, name)),
        Ex::Update(x, fs) => param_called(x, name) || fs.iter().any(|(_, y)| param_called(y, name)),
        _ => false,
    }
}

fn has_rec_let(e: &Ex) -> bool {
    match e {
        Ex::App(f, a) => has_rec_let(f) || has_rec_let(a),
        Ex::Abs(_, x) | Ex::Accessor(_, x) => has_rec_let(x),
        Ex::Let(bs, body) => bs.iter().any(|(_, x, rec)| *rec || has_rec_let(x)) || has_rec_let(body),
        Ex::Case(ss, alts) => ss.iter().any(has_rec_let) || alts.iter().any(|a| match &a.body {
            Body::Plain(x) => has_rec_let(x),
            Body::Guarded(gs) => gs.iter().any(|(g, x)| has_rec_let(g) || has_rec_let(x)),
        }),
        Ex::Rec(fs) => fs.iter().any(|(_, x)| has_rec_let(x)),
        Ex::Arr(es) => es.iter().any(has_rec_let),
        Ex::Update(x, fs) => has_rec_let(x) || fs.iter().any(|(_, y)| has_rec_let(y)),
        _ => false,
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
    family: HashMap<String, u16>,
    sole: HashSet<String>,
    foreigns: HashSet<String>,
    sels: HashMap<String, String>,
    specs: HashSet<String>,
    ho_cache: HashMap<(String, Vec<(usize, String)>), String>,
    ho_count: HashMap<String, usize>,
    inlining: Vec<String>,
    inline_depth: usize,
    caller_inlined: usize,
    acyclic: HashMap<String, Option<bool>>,
    g: HashMap<String, G>,
    small: HashMap<String, Option<bool>>,
    labels: HashMap<String, i64>,
    nv: V,
    nj: Jn,
    ninl: usize,
    nfloat: usize,
    funcs: Vec<Func>,
    work: Vec<(String, usize)>,
    stages: HashMap<(Callee, usize), usize>,
    statics: Vec<Static>,
    strs: HashMap<Vec<u16>, usize>,
    fstatics: HashMap<Callee, usize>,
    const_slots: HashMap<String, usize>,
    cafs: Vec<String>,
    caf_slots: HashMap<String, usize>,
    /// The constants each constant reads while it is evaluated before `main`, by slot.
    caf_deps: Vec<Vec<usize>>,
    cur_caf: Option<usize>,
    running: Vec<String>,
    collect: bool,
    /// Static table of the program's labels, `[name, label]` pairs, filled at the end (see `foreign::record`).
    table: Option<usize>,
    missing: BTreeSet<String>,
    user_ffi: HashMap<String, (usize, usize, usize)>,
    used_user_libs: BTreeSet<usize>,
    /// The Effect op (`bindE`, `pureE`) each global checked so far resolves to.
    binds: HashMap<String, Option<Op>>,
}

/// Lowers the program whose entry is `main` of the last module (modules come dependencies first).
#[cfg(test)]
pub fn lower(mods: &[Module], collect: bool) -> Result<Program> {
    lower_with_ffi(mods, collect, &[])
}

pub fn lower_with_ffi(mods: &[Module], collect: bool, ffi: &[ResolvedFfiLib]) -> Result<Program> {
    let mut user_exts = vec![];
    let mut user_libs_all = vec![];
    let mut user_ffi = HashMap::new();
    for lib in ffi {
        let li = user_libs_all.len();
        user_libs_all.push(UserLib { path: lib.lib.clone(), link_flags: lib.link_flags.clone() });
        for (k, spec) in &lib.foreigns {
            if user_ffi.contains_key(k) { bail!("duplicate FFI declaration for {k}"); }
            let idx = user_exts.len();
            user_exts.push(UserExt { symbol: spec.symbol.clone(), arity: spec.arity });
            user_ffi.insert(k.clone(), (idx, spec.arity, li));
        }
    }
    let mut lw = Lw {
        decls: HashMap::new(), pos: HashMap::new(), tags: HashMap::new(), family: HashMap::new(), sole: HashSet::new(), foreigns: HashSet::new(), sels: HashMap::new(),
        specs: HashSet::new(), ho_cache: HashMap::new(), ho_count: HashMap::new(), inlining: vec![], inline_depth: 0, caller_inlined: 0, acyclic: HashMap::new(), g: HashMap::new(), small: HashMap::new(), labels: crate::registry::label::ALL.iter().map(|&(s, l)| (s.to_string(), l as i64)).collect(), nv: 0, nj: 0, ninl: 0, nfloat: 0,
        funcs: vec![], work: vec![], stages: HashMap::new(), statics: vec![], strs: HashMap::new(), fstatics: HashMap::new(),
        const_slots: HashMap::new(), cafs: vec![], caf_slots: HashMap::new(), caf_deps: vec![], cur_caf: None, running: vec![], collect, table: None, missing: BTreeSet::new(),
        user_ffi, used_user_libs: BTreeSet::new(), binds: HashMap::new(),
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
        let mut ctors = vec![];
        for (di, (key, e)) in decls.into_iter().enumerate() {
            let e = foreign::rebind(&key).unwrap_or(e);
            if let Ex::Ctor(ty, _, nf) = &e {
                let t = tags.entry(ty.clone()).or_insert(0);
                lw.tags.insert(key.clone(), (*t, *nf as u16));
                ctors.push((key.clone(), ty.clone()));
                *t += 1;
            }
            if let Some(l) = selector(&e) { lw.sels.insert(key.clone(), l); }
            lw.pos.insert(key.clone(), (mi, di));
            lw.decls.insert(key, e);
        }
        let mut heap: HashMap<&String, u16> = HashMap::new();
        for (key, ty) in &ctors { if lw.tags[key].1 > 0 { *heap.entry(ty).or_insert(0) += 1 } }
        for (key, ty) in &ctors { if lw.tags[key].1 > 0 && heap[ty] == 1 { lw.sole.insert(key.clone()); } }
        for (key, ty) in ctors { lw.family.insert(key, tags[&ty]); }
        for f in &m.foreign {
            let key = format!("{}.{f}", m.name);
            if let Some(e) = foreign::shim(&key) { lw.decls.insert(key.clone(), e); }
            lw.foreigns.insert(key);
        }
    }
    if let (Some(&(l, _)), Some(&(r, _))) = (lw.tags.get("Data.Either.Left"), lw.tags.get("Data.Either.Right")) {
        ensure!(l == 0 && r == 1, "Data.Either constructors are not in declaration order");
    }
    let main = format!("{}.main", mods.last().ok_or_else(|| anyhow!("no modules"))?.name);
    if !lw.decls.contains_key(&main) { bail!("{main} is not defined") }
    for _ in 0..2 {
        let keys: Vec<String> = lw.decls.keys().cloned().collect();
        for k in keys {
            if k == main { continue }
            let e = lw.decls[&k].clone();
            let e2 = lw.expand_arity(&e);
            lw.decls.insert(k, e2);
        }
    }
    let mut b = vec![];
    lw.caller_inlined = 0;
    lw.run(&Ex::Global(main), &Env::new(), &mut b).map_err(|err| anyhow!("in main: {err}"))?;
    let mut inits = vec![];
    loop {
        lw.drain()?;
        let Some(k) = lw.cafs.get(inits.len()).cloned() else { break };
        let Some(G::Caf(e)) = lw.g.get(&k).cloned() else { bail!("{k} is not a top-level constant") };
        let mut cb = vec![];
        lw.cur_caf = Some(inits.len());
        lw.caller_inlined = 0;
        let v = lw.val(&e, &Env::new(), &mut cb).map_err(|err| anyhow!("in {k}: {err}"))?;
        lw.cur_caf = None;
        lw.bind(&mut cb, Rhs::SetGlobal(inits.len(), v));
        inits.push((lw.pos.get(&k).copied().unwrap_or_default(), cb));
    }
    let ncafs = inits.len();
    let reads = call_reads(&lw.funcs);
    for (i, (_, cb)) in inits.iter().enumerate() {
        let (mut gs, mut calls) = (vec![], vec![]);
        for (_, r) in cb { rhs_reads(r, &mut gs, &mut calls) }
        let mut seen = vec![false; lw.funcs.len()];
        while let Some(f) = calls.pop() {
            if std::mem::replace(&mut seen[f], true) { continue }
            gs.extend(&reads[f].0);
            calls.extend(&reads[f].1);
        }
        lw.caf_deps[i].extend(gs.into_iter().filter(|&g| g != i && g < ncafs));
    }
    let mut order: Vec<usize> = (0..ncafs).collect();
    order.sort_by_key(|&i| inits[i].0);
    let (mut seq, mut done) = (vec![], vec![false; ncafs]);
    for i in order { caf_order(i, &lw.caf_deps, &mut done, &mut seq) }
    let mut all: B = vec![];
    for i in seq {
        let mut cb = std::mem::take(&mut inits[i].1);
        let u = lw.fresh();
        cb.push((u, Rhs::Imm(UNIT)));
        let g = lw.funcs.len();
        lw.funcs.push(Func { name: format!("pursc_init{i}"), params: vec![], body: wrap(cb, T::Ret(u)), closure: false });
        let r = lw.fresh();
        all.push((r, Rhs::Call(g, vec![])));
    }
    all.extend(b);
    let u = lw.fresh();
    all.push((u, Rhs::Imm(UNIT)));
    lw.funcs.push(Func { name: "pursc_main".into(), params: vec![], body: wrap(all, T::Ret(u)), closure: false });
    if let Some(t) = lw.table {
        let mut labels: Vec<(String, i64)> = lw.labels.iter().map(|(s, &l)| (s.clone(), l)).collect();
        labels.sort();
        let ws = labels.iter().flat_map(|(s, l)| [SVal::Ref(lw.str_static(&s.encode_utf16().collect::<Vec<u16>>())), SVal::Imm(*l)]).collect();
        lw.statics[t] = Static::Cell(REC, ws);
    }
    let user_libs = lw.used_user_libs.iter().map(|&li| user_libs_all[li].clone()).collect();
    let box_label = lw.labels.get(BOX).copied();
    Ok(Program { funcs: lw.funcs, statics: lw.statics, ncafs, nvars: lw.nv, missing: lw.missing, user_exts, user_libs, box_label })
}

impl Lw {
    fn fresh(&mut self) -> V { self.nv += 1; self.nv }

    fn bind(&mut self, b: &mut B, r: Rhs) -> V { let v = self.fresh(); b.push((v, r)); v }

    fn label(&mut self, s: &str) -> i64 {
        let n = imm((crate::registry::DYNAMIC_LABELS as usize + self.labels.len() - crate::registry::label::ALL.len()) as i64);
        *self.labels.entry(s.to_string()).or_insert(n)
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
            self.caller_inlined = 0;
            let e = self.decls[&k].clone();
            let (mut env, mut params, mut b) = (Env::new(), vec![], &e);
            while let Ex::Abs(a, x) = b { let v = self.fresh(); env.insert(a.clone(), Local::Val(v)); params.push(v); b = x; }
            let body = self.tail(b, &env, false).map_err(|err| anyhow!("in {k}: {err}"))?;
            let name = format!("ps{i}_{}", k.chars().take(48).map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
            self.funcs[i] = Func { name, params, body, closure: false };
        }
        Ok(())
    }

    /// The position of a synthetic declaration for `e` owned by `owner`: after everything it mentions, so
    /// a constant initialized at startup never reads a declaration that is not yet initialized.
    fn synth_pos(&self, owner: &str, e: &Ex) -> Option<(usize, usize)> {
        let mut gs = vec![owner.to_string()];
        globals(e, &mut gs);
        gs.iter().filter_map(|g| self.pos.get(g).copied()).max()
    }

    fn is_pure_dict(&self, e: &Ex) -> bool {
        match e {
            Ex::Global(k) => !matches!(self.kind(k), Kind::Fx(_)),
            Ex::App(f, a) => self.is_pure_dict(f) && self.is_pure_dict(a),
            Ex::Accessor(_, x) => self.is_pure_dict(x),
            _ => false,
        }
    }

    /// Substitutes a leading chain of closed, non-recursive `let`s into their body. In a specialized
    /// declaration these bind methods of known dictionaries (`compare3 = compare ordInt`), so the body
    /// becomes a lambda again. Other closed bindings become declarations of their own, so they are evaluated once.
    fn float(&mut self, e: Ex, owner: &str) -> Ex {
        let Ex::Let(bs, body) = e else { return e };
        let (mut keep, mut m) = (vec![], HashMap::new());
        for (i, (n, x, rec)) in bs.iter().enumerate() {
            let x = subst(x, &m);
            if *rec || !closed(&x) { keep.push((n.clone(), x, *rec)); continue }
            if matches!(x, Ex::Abs(..) | Ex::Lit(_) | Ex::Ctor(..) | Ex::Raw(_)) {
                m.insert(n.clone(), x);
                continue;
            }
            let mut fv = BTreeSet::new();
            for (_, rx, _) in &bs[i + 1..] { free(rx, &mut vec![], &mut fv); }
            free(&body, &mut vec![], &mut fv);
            if !fv.contains(n) {
                keep.push((n.clone(), x, false));
                continue;
            }
            if dict_expr(&x) && self.is_pure_dict(&x) {
                m.insert(n.clone(), x);
            } else {
                self.nfloat += 1;
                let key = format!("$float{}", self.nfloat);
                if let Some(p) = self.synth_pos(owner, &x) { self.pos.insert(key.clone(), p); }
                self.decls.insert(key.clone(), x);
                m.insert(n.clone(), Ex::Global(key));
            }
        }
        let body = self.float(subst(&body, &m), owner);
        if keep.is_empty() { body } else { Ex::Let(keep, Box::new(body)) }
    }

    fn kind(&self, k: &str) -> Kind {
        if let Some(&(_, nf)) = self.tags.get(k) { return Kind::Ctor(nf) }
        match self.decls.get(k) {
            Some(e @ Ex::Abs(..)) => Kind::Fn(arity(e)),
            Some(_) => Kind::Val,
            None => Kind::Fx(foreign::lookup(k).or_else(|| self.user_ffi.get(k).map(|&(i, ar, _)| Fx::Op(Op::UserExt(i, ar))))),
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
            Kind::Fx(None) if self.foreigns.contains(k) && self.collect => { self.missing.insert(k.to_string()); G::Fx(Fx::Imm(UNIT)) }
            Kind::Fx(None) if self.foreigns.contains(k) => bail!("foreign import {k} is not implemented"),
            Kind::Fx(None) => bail!("unknown {k}"),
            Kind::Val => {
                self.g.insert(k.to_string(), G::Busy);
                let mut r = self.resolve(&self.decls[k].clone())?;
                for _ in 0..3 {
                    if !matches!(r, Ex::Let(..) | Ex::App(..)) { break }
                    let f = self.float(r, k);
                    r = self.resolve(&f)?;
                }
                if self.specs.contains(k) { r = self.resolve_deep(&r)? }
                let ar = arity(&r);
                if self.inline(&r) && !self.mentions_busy(&r) { G::Alias(r) }
                else if self.is_const(&r)? { G::Const(r) }
                else if self.specs.contains(k) && !self.mentions_busy(&r) { G::Alias(r) }
                else if ar > 0 && matches!(r, Ex::Abs(..)) {
                    self.decls.insert(k.to_string(), r);
                    let i = self.reserve();
                    self.work.push((k.to_string(), i));
                    G::Fn(i, ar)
                }
                else { G::Caf(r) }
            }
        };
        self.g.insert(k.to_string(), g.clone());
        Ok(g)
    }

    fn busy(&self, k: &str) -> bool { matches!(self.g.get(k), Some(G::Busy)) }

    fn mentions_busy(&self, e: &Ex) -> bool {
        match e {
            Ex::Global(k) => self.busy(k),
            Ex::App(f, a) => self.mentions_busy(f) || self.mentions_busy(a),
            Ex::Abs(_, b) | Ex::Accessor(_, b) => self.mentions_busy(b),
            Ex::Let(bs, b) => bs.iter().any(|(_, x, _)| self.mentions_busy(x)) || self.mentions_busy(b),
            Ex::Case(ss, alts) => ss.iter().any(|s| self.mentions_busy(s)) || alts.iter().any(|a| match &a.body {
                Body::Plain(x) => self.mentions_busy(x),
                Body::Guarded(gs) => gs.iter().any(|(g, x)| self.mentions_busy(g) || self.mentions_busy(x)),
            }),
            Ex::Rec(fs) => fs.iter().any(|(_, x)| self.mentions_busy(x)),
            Ex::Arr(es) => es.iter().any(|x| self.mentions_busy(x)),
            Ex::Update(x, fs) => self.mentions_busy(x) || fs.iter().any(|(_, y)| self.mentions_busy(y)),
            Ex::Lit(_) | Ex::Var(_) | Ex::Raw(_) | Ex::Ctor(..) => false,
        }
    }

    /// Resolves every global reference in `e`, including those under lambdas and in arguments, so that a
    /// reference back to a declaration being lowered shows up as busy.
    fn resolve_deep(&mut self, e: &Ex) -> Result<Ex> {
        let e = match e {
            Ex::Global(_) | Ex::App(..) | Ex::Accessor(..) => self.resolve(e)?,
            _ => e.clone(),
        };
        Ok(match e {
            Ex::App(f, a) => Ex::App(Box::new(self.resolve_deep(&f)?), Box::new(self.resolve_deep(&a)?)),
            Ex::Abs(x, b) => Ex::Abs(x, Box::new(self.resolve_deep(&b)?)),
            Ex::Accessor(l, x) => Ex::Accessor(l, Box::new(self.resolve_deep(&x)?)),
            Ex::Let(bs, b) => {
                let bs = bs.iter().map(|(n, x, rec)| Ok((n.clone(), self.resolve_deep(x)?, *rec))).collect::<Result<Vec<_>>>()?;
                Ex::Let(bs, Box::new(self.resolve_deep(&b)?))
            }
            Ex::Case(ss, alts) => {
                let ss = ss.iter().map(|s| self.resolve_deep(s)).collect::<Result<Vec<_>>>()?;
                let alts = alts.into_iter().map(|a| {
                    let body = match a.body {
                        Body::Plain(x) => Body::Plain(self.resolve_deep(&x)?),
                        Body::Guarded(gs) => Body::Guarded(gs.iter().map(|(g, x)| Ok((self.resolve_deep(g)?, self.resolve_deep(x)?))).collect::<Result<Vec<_>>>()?),
                    };
                    Ok(Alt { binders: a.binders, body })
                }).collect::<Result<Vec<_>>>()?;
                Ex::Case(ss, alts)
            }
            Ex::Rec(fs) => Ex::Rec(fs.iter().map(|(l, x)| Ok((l.clone(), self.resolve_deep(x)?))).collect::<Result<Vec<_>>>()?),
            Ex::Arr(es) => Ex::Arr(es.iter().map(|x| self.resolve_deep(x)).collect::<Result<Vec<_>>>()?),
            Ex::Update(x, fs) => {
                let x = self.resolve_deep(&x)?;
                Ex::Update(Box::new(x), fs.iter().map(|(l, y)| Ok((l.clone(), self.resolve_deep(y)?))).collect::<Result<Vec<_>>>()?)
            }
            e => e,
        })
    }

    /// A constructor of a type with one constructor and one field: the value is the field, with no cell.
    fn wrap(&self, k: &str) -> bool { matches!((self.tags.get(k), self.family.get(k)), (Some(&(_, 1)), Some(&1))) }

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
            Ex::Let(bs, b) if !args.is_empty() && {
                let names: Vec<String> = bs.iter().map(|(n, _, _)| n.clone()).collect();
                args.iter().all(|a| closed_in(a, &names))
            } => {
                let b = self.resolve(&rebuild((**b).clone(), args))?;
                Ok(Ex::Let(bs.clone(), Box::new(b)))
            }
            Ex::Case(ss, alts) if !args.is_empty() && args.iter().all(|a| matches!(a, Ex::Var(_) | Ex::Global(_) | Ex::Lit(_) | Ex::Raw(_))) && {
                let mut names = vec![];
                all_binders(&h, &mut names);
                args.iter().all(|a| closed_in(a, &names))
            } => {
                let mut out = vec![];
                for a in alts {
                    let body = match &a.body {
                        Body::Plain(x) => Body::Plain(self.resolve(&rebuild(x.clone(), args.clone()))?),
                        Body::Guarded(gs) => Body::Guarded(gs.iter().map(|(g, x)| Ok((g.clone(), self.resolve(&rebuild(x.clone(), args.clone()))?))).collect::<Result<_>>()?),
                    };
                    out.push(Alt { binders: a.binders.clone(), body });
                }
                Ok(Ex::Case(ss.clone(), out))
            }
            Ex::Abs(..) if !args.is_empty() => {
                let (e, rest) = self.beta(h.clone(), &args);
                if rest.len() < args.len() {
                    let e = rebuild(e, rest.to_vec());
                    self.resolve(&e)
                } else {
                    Ok(rebuild(h, args))
                }
            }
            _ => Ok(rebuild(h, args)),
        }
    }

    fn resolve_global(&mut self, k: &str, args: Vec<Ex>) -> Result<Ex> {
        if let (true, [Ex::Lit(Lit::Num(x))]) = (k == "Data.Ring.negate<Data.Ring.ringNumber>", args.as_slice()) { return Ok(Ex::Lit(Lit::Num(-x))) }
        match self.kind(k) {
            Kind::Fx(Some(Fx::Op(Op::PureE))) if !args.is_empty() => {
                self.ninl += 1;
                let u = format!("$u{}", self.ninl);
                let mut args = args;
                let a = args.remove(0);
                return self.resolve(&rebuild(Ex::Abs(u, Box::new(a)), args));
            }
            Kind::Fx(Some(Fx::Op(Op::BindE))) if args.len() >= 2 => {
                self.ninl += 1;
                let u = format!("$u{}", self.ninl);
                let mut args = args;
                let rest = args.split_off(2);
                let k2 = args.pop().unwrap();
                let m = args.pop().unwrap();
                let run = Ex::App(Box::new(m), Box::new(Ex::Var(u.clone())));
                let body = Ex::App(Box::new(Ex::App(Box::new(k2), Box::new(run))), Box::new(Ex::Var(u.clone())));
                return self.resolve(&rebuild(Ex::Abs(u, Box::new(body)), rest));
            }
            _ => {}
        }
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
                if args.len() >= ar {
                    if let Some((k2, new_args)) = self.ho_spec(k, ar, &args)? {
                        return self.resolve(&rebuild(Ex::Global(k2), new_args));
                    }
                    if self.small(k)? {
                        let body = self.instantiate(k, &args[..ar]);
                        return self.resolve(&rebuild(body, args[ar..].to_vec()));
                    }
                    if self.small_wrapper(k) {
                        self.caller_inlined += ast_nodes(&self.decls[k]);
                        let body = self.instantiate(k, &args[..ar]);
                        self.inline_depth += 1;
                        self.inlining.push(k.to_string());
                        let res = self.resolve(&rebuild(body, args[ar..].to_vec()));
                        self.inlining.pop();
                        self.inline_depth -= 1;
                        return res;
                    }
                    if args.len() > ar {
                        if let Some(k2) = self.ov_spec(k, ar, args.len() - ar) {
                            return self.resolve(&rebuild(Ex::Global(k2), args));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(rebuild(Ex::Global(k.to_string()), args))
    }

    /// A copy of `k` that also takes the `extra` arguments its result is applied to, so a call with more
    /// arguments than `k` declares (an Effect run with its token, a function returned and applied at once)
    /// is one direct call and the returned closure is never built.
    fn ov_spec(&mut self, k: &str, ar: usize, extra: usize) -> Option<String> {
        let key = format!("{k}$ov{extra}");
        if self.decls.contains_key(&key) { return Some(key) }
        let decl = self.decls[k].clone();
        if ast_nodes(&decl) > 600 { return None }
        let mut params = vec![];
        let mut inner = decl;
        for _ in 0..ar {
            let Ex::Abs(p, b) = inner else { return None };
            params.push(p);
            inner = *b;
        }
        let mut os = vec![];
        for _ in 0..extra {
            self.ninl += 1;
            os.push(format!("$o{}", self.ninl));
        }
        let body = rebuild(inner, os.iter().map(|o| Ex::Var(o.clone())).collect());
        let mut e = params.into_iter().chain(os).rev().fold(body, |b, p| Ex::Abs(p, Box::new(b)));
        if let Some(p) = self.synth_pos(k, &e) { self.pos.insert(key.clone(), p); }
        let mut lifted = vec![];
        lift_fields(&key, &mut e, &mut lifted);
        self.decls.extend(lifted);
        self.decls.insert(key.clone(), e);
        Some(key)
    }

    /// A copy of `k` with its leading dictionary parameters fixed to known dictionaries.
    fn spec(&mut self, k: &str, ds: &[Ex]) -> Option<String> {
        let keys = ds.iter().map(ekey).collect::<Option<Vec<_>>>()?;
        let key = format!("{k}<{}>", keys.join(","));
        if key.len() > 400 { return None }
        if foreign::lookup(&key).is_some() { return Some(key) }
        if self.decls.contains_key(&key) { return Some(key) }
        let mut e = self.decls[k].clone();
        let mut m = HashMap::new();
        for d in ds {
            let Ex::Abs(p, body) = e else { return None };
            m.insert(p, d.clone());
            e = *body;
        }
        let e = subst(&e, &m);
        if let Some(p) = self.synth_pos(k, &e) { self.pos.insert(key.clone(), p); }
        let e = self.float(e, &key);
        let mut e = self.expand_arity(&e);
        let mut lifted = vec![];
        lift_fields(&key, &mut e, &mut lifted);
        self.decls.extend(lifted);
        self.decls.insert(key.clone(), e);
        self.specs.insert(key.clone());
        Some(key)
    }

    fn is_pure_eta_arg(&self, e: &Ex) -> bool {
        match e {
            Ex::Lit(_) | Ex::Raw(_) | Ex::Var(_) | Ex::Abs(..) | Ex::Ctor(..) => true,
            Ex::Global(k) => !matches!(self.kind(k), Kind::Val),
            Ex::App(..) => dict_expr(e),
            _ => false,
        }
    }

    fn expand_arity(&mut self, e: &Ex) -> Ex {
        let mut outer = vec![];
        let mut cur = e;
        while let Ex::Abs(p, b) = cur {
            outer.push(p.clone());
            cur = b;
        }
        let expanded = match cur {
            Ex::Let(bs, body) if bs.iter().all(|(_, x, _)| matches!(x, Ex::Abs(..))) => {
                let (h, args) = spine(body);
                let Ex::Var(g) = &h else { return e.clone() };
                let Some((_, g_expr, _)) = bs.iter().find(|(n, _, _)| n == g) else { return e.clone() };
                let g_ar = arity(g_expr);
                if g_ar <= args.len() || !args.iter().all(|a| self.is_pure_eta_arg(a)) {
                    return e.clone();
                }
                let missing = g_ar - args.len();
                let mut eta = vec![];
                let mut app_body = (**body).clone();
                for _ in 0..missing {
                    self.ninl += 1;
                    let name = format!("$eta{}", self.ninl);
                    app_body = Ex::App(Box::new(app_body), Box::new(Ex::Var(name.clone())));
                    eta.push(name);
                }
                outer.extend(eta);
                Ex::Let(bs.clone(), Box::new(app_body))
            }
            _ => {
                let (h, args) = spine(cur);
                let Ex::Global(g) = &h else { return e.clone() };
                if outer.is_empty() {
                    return e.clone();
                }
                let Kind::Fn(ar) = self.kind(g) else { return e.clone() };
                if ar <= args.len() || !args.iter().all(|a| self.is_pure_eta_arg(a)) {
                    return e.clone();
                }
                let missing = ar - args.len();
                let mut eta = vec![];
                let mut app_body = cur.clone();
                for _ in 0..missing {
                    self.ninl += 1;
                    let name = format!("$eta{}", self.ninl);
                    app_body = Ex::App(Box::new(app_body), Box::new(Ex::Var(name.clone())));
                    eta.push(name);
                }
                outer.extend(eta);
                app_body
            }
        };
        outer.into_iter().rev().fold(expanded, |b, p| Ex::Abs(p, Box::new(b)))
    }

    fn is_ho_fn(&self, e: &Ex) -> bool {
        if matches!(e, Ex::Abs(..)) {
            return true;
        }
        let (h, pargs) = spine(e);
        let Ex::Global(g) = &h else { return false };
        let ok_head = match self.kind(g) {
            Kind::Fn(ar) => pargs.len() < ar,
            Kind::Ctor(nf) => nf > 0 && pargs.len() < nf as usize,
            Kind::Fx(Some(Fx::Op(op))) => pargs.len() < op.arity(),
            _ => false,
        };
        ok_head && pargs.iter().all(|a| self.is_pure_eta_arg(a))
    }

    fn ho_spec(&mut self, k: &str, ar: usize, args: &[Ex]) -> Result<Option<(String, Vec<Ex>)>> {
        if k.contains("$ho") || k.ends_with(".main") || self.sels.contains_key(k) {
            return Ok(None);
        }
        if self.ho_count.get(k).copied().unwrap_or(0) >= 16 {
            return Ok(None);
        }
        let decl = self.decls[k].clone();
        if ast_nodes(&decl) > 600 {
            return Ok(None);
        }
        let mut params = Vec::with_capacity(ar);
        let mut inner = &decl;
        for _ in 0..ar {
            let Ex::Abs(p, b) = inner else { return Ok(None) };
            params.push(p.clone());
            inner = b;
        }
        let mut spec_idx = vec![];
        let mut spec_exprs = vec![];
        let mut spec_keys = vec![];
        for i in 0..ar {
            if !param_called(inner, &params[i]) {
                continue;
            }
            let a = match &args[i] {
                Ex::Global(_) | Ex::App(..) | Ex::Accessor(..) => self.resolve(&args[i])?,
                other => other.clone(),
            };
            if !closed(&a) || !self.is_ho_fn(&a) {
                continue;
            }
            let key_str = format!("{a:?}");
            if key_str.len() > 2000 {
                continue;
            }
            spec_idx.push(i);
            spec_exprs.push(a);
            spec_keys.push((i, key_str));
        }
        if spec_idx.is_empty() {
            return Ok(None);
        }
        let cache_key = (k.to_string(), spec_keys);
        let k2 = if let Some(existing) = self.ho_cache.get(&cache_key) {
            existing.clone()
        } else {
            let mut m = HashMap::new();
            for (&i, a) in spec_idx.iter().zip(spec_exprs) {
                m.insert(params[i].clone(), a);
            }
            let mut body = subst(inner, &m);
            for j in (0..ar).rev() {
                if !spec_idx.contains(&j) {
                    body = Ex::Abs(params[j].clone(), Box::new(body));
                }
            }
            let n = self.ho_count.get(k).copied().unwrap_or(0) + 1;
            let key = format!("{k}$ho{n}");
            if let Some(p) = self.synth_pos(k, &body) { self.pos.insert(key.clone(), p); }
            let body = self.float(body, &key);
            let mut body = self.expand_arity(&body);
            // A specialization that takes no arguments would be a constant or an alias, and resolving an alias
            // substitutes its body, which here can mention the specialization again and so never ends.
            if !matches!(body, Ex::Abs(..)) {
                self.pos.remove(&key);
                return Ok(None);
            }
            self.ho_count.insert(k.to_string(), n);
            let mut lifted = vec![];
            lift_fields(&key, &mut body, &mut lifted);
            self.decls.extend(lifted);
            self.decls.insert(key.clone(), body);
            self.ho_cache.insert(cache_key, key.clone());
            key
        };
        let mut new_args = vec![];
        for (i, a) in args[..ar].iter().enumerate() {
            if !spec_idx.contains(&i) {
                new_args.push(a.clone());
            }
        }
        new_args.extend(args[ar..].iter().cloned());
        Ok(Some((k2, new_args)))
    }

    fn is_acyclic(&mut self, k: &str) -> bool {
        if let Some(res) = self.acyclic.get(k) {
            return res.unwrap_or(false);
        }
        let Some(e) = self.decls.get(k).cloned() else { return true };
        self.acyclic.insert(k.to_string(), None);
        let mut gs = vec![];
        globals(&e, &mut gs);
        let mut ok = true;
        for g in gs {
            if matches!(self.kind(&g), Kind::Fn(_) | Kind::Val) && !self.is_acyclic(&g) {
                ok = false;
                break;
            }
        }
        self.acyclic.insert(k.to_string(), Some(ok));
        ok
    }

    fn small_wrapper(&mut self, k: &str) -> bool {
        if k.starts_with("Effect.") || k.starts_with("Control.Monad.ST.") || self.sels.contains_key(k) || self.inlining.iter().any(|s| s == k) {
            return false;
        }
        if self.caller_inlined >= 1000 { return false }
        let limit = if self.inline_depth == 0 && self.running.is_empty() { 180 } else if self.inline_depth < 3 { 45 } else { return false };
        let Some(e) = self.decls.get(k) else { return false };
        if ast_nodes(e) > limit || has_rec_let(e) { return false }
        self.is_acyclic(k)
    }

    /// Small functions that call no other top-level function are inlined at saturated calls.
    fn small(&mut self, k: &str) -> Result<bool> {
        if let Some(s) = self.small.get(k) { return Ok(s.unwrap_or(false)) }
        if self.sels.contains_key(k) { return Ok(false) }
        self.small.insert(k.to_string(), None);
        let mut e = self.decls[k].clone();
        while let Ex::Abs(_, b) = e { e = *b; }
        let mut budget = INLINE_NODES;
        let r = self.leaf(&e, &mut budget)?;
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
        let mut ps = vec![];
        for _ in args {
            let Ex::Abs(p, body) = e else { unreachable!() };
            ps.push(p);
            e = *body;
        }
        let (e, names) = self.apart(e, args);
        self.bind_args(ps, args, e, &names, "$i", false)
    }

    /// Reduces a lambda applied to arguments that need no evaluation, binding colliding locals to fresh
    /// names so capture cannot occur, returning the body and the arguments the lambda did not take.
    fn beta<'a>(&mut self, e: Ex, args: &'a [Ex]) -> (Ex, &'a [Ex]) {
        let (mut ps, mut body) = (vec![], e);
        while let Ex::Abs(p, b) = body {
            if ps.len() == args.len() { body = Ex::Abs(p, b); break }
            ps.push(p);
            body = *b;
        }
        let k = ps.len();
        let (body, names) = self.apart(body, &args[..k]);
        (self.bind_args(ps, &args[..k], body, &names, "$b", true), &args[k..])
    }

    /// `body` and the names it binds, renamed apart first when one of them is free in an argument.
    fn apart(&mut self, body: Ex, args: &[Ex]) -> (Ex, Vec<String>) {
        let mut names = vec![];
        all_binders(&body, &mut names);
        if names.is_empty() || args.iter().all(|a| closed_in(a, &names)) { return (body, names) }
        let body = freshen(&body, &HashMap::new(), &mut self.ninl);
        names.clear();
        all_binders(&body, &mut names);
        (body, names)
    }

    /// Substitutes each argument for its parameter in `body` when that costs no work and captures nothing,
    /// and binds the others to fresh names so each is evaluated once.
    fn bind_args(&mut self, ps: Vec<String>, args: &[Ex], body: Ex, names: &[String], prefix: &str, any_lit: bool) -> Ex {
        let (mut binds, mut m) = (vec![], HashMap::new());
        for (p, a) in ps.into_iter().zip(args) {
            let (pure_run, runs);
            let a = if matches!(a, Ex::App(..)) && mentions_token(a) {
                runs = true;
                let h = spine(a).0;
                match &h {
                    Ex::Global(g) if self.sels.contains_key(g) || self.effect_op(g) == Some(Op::PureE) => { pure_run = self.resolve(a).unwrap_or_else(|_| a.clone()); &pure_run }
                    _ => a,
                }
            } else { runs = false; a };
            let v = match a {
                Ex::Global(_) | Ex::Raw(_) | Ex::Lit(Lit::Int(_) | Lit::Bool(_)) => a.clone(),
                Ex::Lit(_) if any_lit => a.clone(),
                Ex::Var(n) if !names.contains(n) => a.clone(),
                Ex::Abs(..) if !runs && closed_in(a, names) && copyable(a, &body, &p) => a.clone(),
                Ex::App(..) if ((self.partial(a) && copyable(a, &body, &p) && !(runs && spine(a).1.iter().any(|x| matches!(x, Ex::Abs(..))))) || (!runs && self.simple_app(a) && self.used_once_by_token(&body, &p))) && closed_in(a, names) => a.clone(),
                _ => {
                    self.ninl += 1;
                    let f = format!("{prefix}{}", self.ninl);
                    binds.push((f.clone(), a.clone(), false));
                    Ex::Var(f)
                }
            };
            m.insert(p, v);
        }
        let out = if m.is_empty() { body } else { subst(&body, &m) };
        if binds.is_empty() { out } else { Ex::Let(binds, Box::new(out)) }
    }

    /// A known function applied to fewer arguments than it takes, each a variable, global, literal or
    /// lambda: copying it to each use costs no work, and a use that supplies the rest becomes a direct call.
    fn partial(&self, e: &Ex) -> bool { matches!(spine(e).0, Ex::Global(_)) && self.inline(e) && self.cheap_args(e) }

    /// A global applied to arguments that are each a variable, global, literal, lambda or `partial`, and
    /// to no effect token: an application to a token runs an effect, which must stay where it is.
    fn simple_app(&self, e: &Ex) -> bool { matches!(spine(e).0, Ex::Global(_)) && self.cheap_args(e) && !mentions_token(e) }

    fn cheap_args(&self, e: &Ex) -> bool {
        spine(e).1.iter().all(|a| matches!(a, Ex::Var(_) | Ex::Global(_) | Ex::Lit(_) | Ex::Raw(_) | Ex::Abs(..)) || self.partial(a))
    }

    /// Whether `p` occurs free in `e` exactly once, outside case alternatives and outside every lambda
    /// except those an effect runs at most once per run: the token lambdas made for `pureE`/`bindE` (`$u`),
    /// the extra parameters of an over-applied copy (`$o`), and the continuation passed to `bindE`.
    /// Substituting an effect-building argument there moves its evaluation into the run that consumes it,
    /// the state hack; pure code keeps its sharing.
    fn used_once_by_token(&mut self, e: &Ex, p: &str) -> bool {
        let (mut n, mut bad) = (0, false);
        self.uses(e, p, &mut n, &mut bad, false);
        n == 1 && !bad
    }

    fn effect_op(&mut self, g: &str) -> Option<Op> {
        if let Some(&b) = self.binds.get(g) { return b }
        let b = match self.resolve(&Ex::Global(g.to_string())) {
            Ok(Ex::Global(k)) => match self.kind(&k) { Kind::Fx(Some(Fx::Op(op @ (Op::BindE | Op::PureE)))) => Some(op), _ => None },
            _ => None,
        };
        self.binds.insert(g.to_string(), b);
        b
    }

    fn uses(&mut self, e: &Ex, p: &str, n: &mut usize, bad: &mut bool, deep: bool) {
        if *bad { return }
        match e {
            Ex::Var(x) if x == p => { *n += 1; if deep { *bad = true } }
            Ex::App(..) => {
                let (h, args) = spine(e);
                let bind = args.len() >= 2 && matches!(&h, Ex::Global(g) if self.effect_op(g) == Some(Op::BindE));
                self.uses(&h, p, n, bad, deep);
                for (i, a) in args.iter().enumerate() {
                    match a {
                        Ex::Abs(x, b) if bind && i == 1 => { if x != p { self.uses(b, p, n, bad, deep) } }
                        _ => self.uses(a, p, n, bad, deep),
                    }
                }
            }
            Ex::Abs(x, b) => if x != p { self.uses(b, p, n, bad, deep || !(x.starts_with("$u") || x.starts_with("$o"))) },
            Ex::Let(bs, b) => {
                if bs.iter().any(|(x, _, _)| x == p) { *bad = true; return }
                for (_, x, rec) in bs { self.uses(x, p, n, bad, deep || *rec) }
                self.uses(b, p, n, bad, deep)
            }
            Ex::Case(ss, alts) => {
                for x in ss { self.uses(x, p, n, bad, deep) }
                for a in alts {
                    match &a.body {
                        Body::Plain(x) => self.uses(x, p, n, bad, true),
                        Body::Guarded(gs) => for (g, x) in gs { self.uses(g, p, n, bad, true); self.uses(x, p, n, bad, true) },
                    }
                }
            }
            Ex::Rec(fs) => for (_, x) in fs { self.uses(x, p, n, bad, deep) },
            Ex::Arr(es) => for x in es { self.uses(x, p, n, bad, deep) },
            Ex::Accessor(_, x) => self.uses(x, p, n, bad, deep),
            Ex::Update(x, fs) => { self.uses(x, p, n, bad, deep); for (_, y) in fs { self.uses(y, p, n, bad, deep) } }
            _ => {}
        }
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
                let mut pairs: Vec<(i64, SVal)> = Vec::with_capacity(fs.len());
                for (l, x) in fs {
                    pairs.push((self.label(l), self.constant(x)?));
                }
                pairs.sort_by_key(|&(k, _)| k);
                let ws = pairs.into_iter().flat_map(|(k, v)| [SVal::Imm(k), v]).collect();
                self.statics.push(Static::Cell(REC, ws));
                return Ok(SVal::Ref(self.statics.len() - 1));
            }
            Ex::Global(k) => match self.global(k)? {
                G::Const(_) => return Ok(SVal::Ref(self.static_of(k)?)),
                G::Ctor(t, 0) => return Ok(SVal::Imm(imm(t as i64))),
                G::Ctor(_, 1) if self.wrap(k) && !args.is_empty() => return self.constant(&args[0]),
                G::Ctor(_, 1) if self.wrap(k) => Callee::Wrap,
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
        let i = match self.caf_slots.get(k) {
            Some(&i) => i,
            None => {
                self.cafs.push(k.to_string());
                self.caf_deps.push(vec![]);
                self.caf_slots.insert(k.to_string(), self.cafs.len() - 1);
                self.cafs.len() - 1
            }
        };
        if let Some(c) = self.cur_caf { self.caf_deps[c].push(i) }
        i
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
                let mut pairs: Vec<(i64, V)> = Vec::with_capacity(fs.len());
                for (l, x) in fs {
                    pairs.push((self.label(l), self.val(x, env, b)?));
                }
                pairs.sort_by_key(|&(k, _)| k);
                let mut vs = Vec::with_capacity(pairs.len() * 2);
                for (k, v) in pairs {
                    vs.push(self.bind(b, Rhs::Imm(k)));
                    vs.push(v);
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
        if !args.is_empty() && self.wrap(k) {
            let v = self.val(&args[0], env, b)?;
            return self.apply(v, &args[1..], env, b);
        }
        let c = match self.global(k)? {
            G::Fn(i, ar) => Callee::Fn(i, ar),
            G::Ctor(t, 0) if args.is_empty() => return Ok(Ok(Rhs::Imm(imm(t as i64)))),
            G::Ctor(_, 1) if self.wrap(k) => Callee::Wrap,
            G::Ctor(t, nf) => Callee::Ctor(t, nf as usize),
            G::Fx(Fx::Op(op)) => Callee::Op(op),
            G::Fx(Fx::Imm(n)) => { let f = self.bind(b, Rhs::Imm(n)); return self.apply(f, &args, env, b) }
            G::Const(_) => { let i = self.static_of(k)?; let f = self.bind(b, Rhs::Static(i)); return self.apply(f, &args, env, b) }
            G::Caf(_) => { let s = self.caf_slot(k); let f = self.bind(b, Rhs::Global(s)); return self.apply(f, &args, env, b) }
            G::Alias(_) | G::Busy => bail!("{k} could not be resolved"),
        };
        self.call(c, &args, env, b)
    }

    /// A lifted local function's value: a closure over its captured values. A recursive value is read from
    /// its cell, so a reader sees what the binding writes after this point.
    fn local(&mut self, l: &Local, b: &mut B) -> V {
        match l {
            Local::Val(v) => *v,
            Local::Cell(v) => { let k = self.label(BOX); self.bind(b, Rhs::Select(*v, k)) }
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
        if args.is_empty() {
            if let Callee::Ctor(t, 0) = c { return Ok(Ok(Rhs::Imm(imm(t as i64)))) }
            if ar > 0 { return Ok(Ok(Rhs::Static(self.fn_static(c)))) }
        }
        if c == Callee::Wrap {
            let v = self.val(&args[0], env, b)?;
            return self.apply(v, &args[1..], env, b);
        }
        if args.len() < ar {
            let caps = self.vals(args, env, b)?;
            return Ok(Ok(Rhs::Clo(self.stage(c, args.len()), caps)));
        }
        let (now, rest) = args.split_at(ar);
        let vs = self.vals(now, env, b)?;
        let r = match c { Callee::Fn(i, _) => Rhs::Call(i, vs), Callee::Ctor(t, _) => Rhs::Alloc(t, vs), Callee::Wrap => Rhs::Imm(UNIT), Callee::Op(op) => self.prim(op, vs, b) };
        if rest.is_empty() { return Ok(Ok(r)) }
        let f = self.bind(b, r);
        self.apply(f, rest, env, b)
    }

    /// A foreign op on `vs`. `serve` gets the labels of its records after its arguments.
    fn prim(&mut self, op: Op, mut vs: Vec<V>, b: &mut B) -> Rhs {
        if let Op::UserExt(idx, _) = op {
            if let Some(&(_, _, li)) = self.user_ffi.values().find(|&&(i, _, _)| i == idx) {
                self.used_user_libs.insert(li);
            }
        }
        let labels: &[&str] = match op {
            Op::Serve => &foreign::http::SERVE_LABELS,
            Op::Ext(i) => foreign::labels(i),
            _ => &[],
        };
        for l in labels {
            let k = self.label(l);
            vs.push(self.bind(b, Rhs::Imm(k)));
        }
        if matches!(op, Op::Ext(i) if foreign::record::LABELED.contains(&foreign::ext(i).0)) {
            let t = *self.table.get_or_insert_with(|| { self.statics.push(Static::Str(vec![])); self.statics.len() - 1 });
            vs.push(self.bind(b, Rhs::Static(t)));
        }
        Rhs::Prim(op, vs)
    }

    fn num_static(&mut self, x: f64) -> usize {
        self.statics.push(Static::Cell(NUM, vec![SVal::Imm(x.to_bits() as i64)]));
        self.statics.len() - 1
    }

    fn str_static(&mut self, s: &[u16]) -> usize {
        if let Some(&i) = self.strs.get(s) { return i }
        self.statics.push(Static::Str(s.to_vec()));
        self.strs.insert(s.to_vec(), self.statics.len() - 1);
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
        for (i, (n, c)) in caps.iter().enumerate() {
            let f = self.fresh();
            loads.push((f, Rhs::Field(ev, i as u16 + 1, None)));
            inner.insert(n.clone(), match c { Local::Cell(_) => Local::Cell(f), _ => Local::Val(f) });
        }
        inner.insert(x.to_string(), Local::Val(xv));
        let t = self.tail(body, &inner, false)?;
        self.funcs[idx] = Func { name: format!("pursc_lam{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        Ok(self.bind(b, Rhs::Clo(idx, caps.into_iter().map(|(_, l)| l.cell()).collect())))
    }

    /// The free locals of a closure that are in scope, as values (a lifted function is made a closure here).
    fn captures(&mut self, fv: BTreeSet<String>, env: &Env, b: &mut B) -> Vec<(String, Local)> {
        let mut caps = vec![];
        for n in fv {
            if let Some(l) = env.get(&n).cloned() {
                let c = match l { Local::Cell(v) => Local::Cell(v), l => Local::Val(self.local(&l, b)) };
                caps.push((n, c));
            }
        }
        caps
    }

    /// Lifts local functions to declarations of their own. A group of `rec` functions shares its free locals, which
    /// come first as parameters of every member, so saturated calls are direct and self tail calls become loops.
    fn lift(&mut self, fs: &[(String, Ex)], rec: bool, env: &Env, b: &mut B) -> Result<Vec<Lfn>> {
        let names: Vec<String> = if rec { fs.iter().map(|f| f.0.clone()).collect() } else { vec![] };
        let mut fv = BTreeSet::new();
        for (_, e) in fs { free(e, &mut names.clone(), &mut fv) }
        let caps = self.captures(fv, env, b);
        let capv: Vec<V> = caps.iter().map(|c| c.1.cell()).collect();
        let idxs: Vec<usize> = fs.iter().map(|_| self.reserve()).collect();
        let lfns: Vec<Lfn> = fs.iter().zip(&idxs).map(|((_, e), &idx)| {
            let mut ar = capv.len();
            let mut x = e;
            while let Ex::Abs(_, body) = x { ar += 1; x = body; }
            Lfn { idx, caps: capv.clone(), ar }
        }).collect();
        for ((_, e), lfn) in fs.iter().zip(&lfns) {
            let params: Vec<V> = (0..lfn.ar).map(|_| self.fresh()).collect();
            let mut scope = Env::new();
            for ((n, c), &p) in caps.iter().zip(&params) { scope.insert(n.clone(), match c { Local::Cell(_) => Local::Cell(p), _ => Local::Val(p) }); }
            if rec {
                for ((n, _), g) in fs.iter().zip(&lfns) { scope.insert(n.clone(), Local::Fn(Lfn { caps: params[..capv.len()].to_vec(), ..g.clone() })); }
            }
            let (mut body, mut k) = (e, capv.len());
            while let Ex::Abs(x, inner) = body { scope.insert(x.clone(), Local::Val(params[k])); k += 1; body = inner; }
            let t = self.tail(body, &scope, false)?;
            self.funcs[lfn.idx] = Func { name: format!("pursc_local{}", lfn.idx), params, body: t, closure: false };
        }
        Ok(lfns)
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
            Callee::Wrap => T::Ret(xv),
            Callee::Ctor(t, 0) => { loads.push((r, Rhs::Imm(imm(t as i64)))); T::Ret(r) }
            Callee::Ctor(t, _) => T::Tail(Rhs::Alloc(t, args)),
            Callee::Op(op) => { let p = self.prim(op, args, &mut loads); loads.push((r, p)); T::Ret(r) }
        };
        self.funcs[idx] = Func { name: format!("pursc_stage{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true };
        idx
    }

    /// `let` bindings in order. A recursive group of functions is lifted together, so its members may refer to each other.
    /// A recursive value is bound to a mutable cell that its right side reads and that is filled once the right side is
    /// lowered, which is what `go = pure unit >>= \_ -> f go` needs.
    fn binds(&mut self, bs: &[(String, Ex, bool)], env: &Env, b: &mut B) -> Result<Env> {
        let mut env = env.clone();
        let mut i = 0;
        while i < bs.len() {
            let end = if bs[i].2 { bs[i..].iter().position(|x| !x.2).map_or(bs.len(), |p| i + p) } else { i + 1 };
            let group = &bs[i..end];
            i = end;
            let mut funs = vec![];
            for (_, e, rec) in group {
                funs.push(match e {
                    Ex::Abs(..) => Some(e.clone()),
                    _ if *rec => self.recursive_fn(e)?,
                    _ => None,
                });
            }
            if funs.iter().all(Option::is_some) {
                let fs: Vec<(String, Ex)> = group.iter().zip(funs).filter_map(|((n, _, _), f)| Some((n.clone(), f?))).collect();
                let lfns = self.lift(&fs, group[0].2, &env, b)?;
                for ((n, _), l) in fs.iter().zip(lfns) { env.insert(n.clone(), Local::Fn(l)); }
                continue;
            }
            let mut cells = HashMap::new();
            if group[0].2 {
                let names: Vec<String> = group.iter().map(|g| g.0.clone()).collect();
                let mut used = BTreeSet::new();
                for (_, e, _) in group {
                    let mut fv = BTreeSet::new();
                    free(e, &mut vec![], &mut fv);
                    used.extend(fv.into_iter().filter(|n| names.contains(n)));
                }
                let k = self.label(BOX);
                for ((n, _, _), f) in group.iter().zip(&funs) {
                    if f.is_none() && used.contains(n) {
                        let l = self.bind(b, Rhs::Imm(k));
                        let u = self.bind(b, Rhs::Imm(UNIT));
                        let v = self.bind(b, Rhs::Alloc(REC, vec![l, u]));
                        cells.insert(n.clone(), v);
                        env.insert(n.clone(), Local::Cell(v));
                    }
                }
            }
            let fn_group: Vec<(String, Ex)> = group.iter().zip(&funs).filter_map(|((n, _, _), f)| f.as_ref().map(|x| (n.clone(), x.clone()))).collect();
            if !fn_group.is_empty() {
                let lfns = self.lift(&fn_group, group[0].2, &env, b)?;
                for ((n, _), l) in fn_group.iter().zip(lfns) { env.insert(n.clone(), Local::Fn(l)); }
            }
            for ((n, e, _), f) in group.iter().zip(funs) {
                if f.is_some() { continue }
                if let Some(&v) = cells.get(n) {
                    let k = self.label(BOX);
                    let x = self.val(e, &env, b)?;
                    let _ = self.bind(b, Rhs::Set(v, k, x));
                    let _ = self.bind(b, Rhs::Prim(box_filled(), vec![v]));
                    continue;
                }
                let v = self.val(e, &env, b)?;
                env.insert(n.clone(), Local::Val(v));
            }
        }
        Ok(env)
    }

    /// A recursive binding that is a function once its known calls are resolved, such as `go = defer \_ -> f go`
    /// with the Lazy instance for functions: the function is lifted with its own name in scope.
    fn recursive_fn(&mut self, e: &Ex) -> Result<Option<Ex>> {
        let mut r = self.resolve(e)?;
        loop {
            let (h, mut args) = spine(&r);
            r = match h {
                Ex::Let(bs, body) if bs.iter().all(|b| !b.2 && matches!(b.1, Ex::Abs(..))) => {
                    let mut m = HashMap::new();
                    for (n, x, _) in bs { let x = subst(&x, &m); m.insert(n, x); }
                    rebuild(subst(&body, &m), args)
                }
                Ex::Abs(x, body) if !args.is_empty() => {
                    let a = args.remove(0);
                    rebuild(Ex::Let(vec![(x, a, false)], body), args)
                }
                _ => break,
            };
        }
        let (h, args) = spine(&r);
        let missing = match &h { Ex::Global(k) => match self.kind(k) { Kind::Fn(ar) => ar.saturating_sub(args.len()), _ => 0 }, _ => 0 };
        if missing > 0 {
            let names: Vec<String> = (0..missing).map(|i| format!("eta\x24{i}")).collect();
            let call = names.iter().fold(r, |f, x| Ex::App(Box::new(f), Box::new(Ex::Var(x.clone()))));
            return Ok(Some(names.iter().rev().fold(call, |b, x| Ex::Abs(x.clone(), Box::new(b)))));
        }
        Ok(match &r {
            Ex::Abs(..) => Some(r),
            Ex::Let(_, body) if matches!(**body, Ex::Abs(..)) => Some(Ex::Abs("eta\x24".into(), Box::new(Ex::App(Box::new(r), Box::new(Ex::Var("eta\x24".into())))))),
            _ => None,
        })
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

    /// A `case` as a decision tree over the scrutinees: each test on a path is made once, and every clause body is
    /// a shared join point. If the tree grows past `TREE_NODES` per clause, the clauses are tested one by one.
    fn chain(&mut self, alts: &[Alt], vs: &[V], env: &Env, run: bool) -> Result<T> {
        let mut cx = Mx { alts, roots: vs.to_vec(), env: env.clone(), run, budget: TREE_NODES * (alts.len() + 1), nodes: 0, over: false, clause: HashMap::new(), clauses: HashSet::new(), suffix: HashMap::new(), parts: vec![] };
        let entry = self.suffix_jn(0, &mut cx)?;
        if cx.over { return self.chain_seq(alts, vs, env, run) }
        cx.parts.sort_by_key(|p| p.0);
        let mut t = cx.parts.into_iter().fold(T::Jump(entry), |m, (_, j, jb)| T::Join(j, bx(jb), bx(m)));
        let mut counts = HashMap::new();
        count_jumps(&mut t, &mut counts);
        inline_once(&mut t, &counts, &cx.clauses);
        Ok(t)
    }

    /// The tree for clauses `i..` (entered after a guard of clause `i - 1` fails), as a join point.
    fn suffix_jn(&mut self, i: usize, cx: &mut Mx) -> Result<Jn> {
        if let Some(&j) = cx.suffix.get(&i) { return Ok(j) }
        self.nj += 1;
        let j = self.nj;
        cx.suffix.insert(i, j);
        let rows = (i..cx.alts.len()).map(|k| MRow { idx: k, pats: cx.alts[k].binders.clone() }).collect();
        let t = self.tree(rows, cx.roots.clone(), &Excl::new(), cx)?;
        cx.parts.push((2 * i, j, t));
        Ok(j)
    }

    /// Clause `k`'s body as a join point: it loads its bindings from the scrutinees, then runs its guards.
    /// Guards that all fail continue with the clauses after `k`.
    fn clause_jn(&mut self, k: usize, cx: &mut Mx) -> Result<Jn> {
        if let Some(&j) = cx.clause.get(&k) { return Ok(j) }
        self.nj += 1;
        let j = self.nj;
        cx.clause.insert(k, j);
        cx.clauses.insert(j);
        let alt = cx.alts[k].clone();
        let mut names = BTreeSet::new();
        match &alt.body {
            Body::Plain(e) => free(e, &mut vec![], &mut names),
            Body::Guarded(gs) => for (g, e) in gs { free(g, &mut vec![], &mut names); free(e, &mut vec![], &mut names) },
        }
        let (mut env, mut items) = (cx.env.clone(), vec![]);
        for (p, &r) in alt.binders.iter().zip(&cx.roots) { self.bind_pat(p, r, &names, &mut env, &mut items)? }
        let t = match &alt.body {
            Body::Plain(e) => self.tail(e, &env, cx.run)?,
            Body::Guarded(gs) => { let f = self.suffix_jn(k + 1, cx)?; self.guards(gs, &env, f, cx.run)? }
        };
        cx.parts.push((2 * k + 1, j, wrap_items(items, t)));
        Ok(j)
    }

    /// Binds the names of `p`, matched against `x`, that the body uses. The shape of `p` was tested on the path
    /// to the clause, so the fields are loaded without tests.
    fn bind_pat(&mut self, p: &Binder, x: V, names: &BTreeSet<String>, env: &mut Env, items: &mut Vec<Item>) -> Result<()> {
        match p {
            Binder::Null | Binder::Lit(_) => {}
            Binder::Var(n) => { if names.contains(n) { env.insert(n.clone(), Local::Val(x)); } }
            Binder::Named(n, q) => {
                if names.contains(n) { env.insert(n.clone(), Local::Val(x)); }
                self.bind_pat(q, x, names, env, items)?;
            }
            Binder::Ctor(c, args) if self.wrap(c) => {
                if let Some(a) = args.first() { self.bind_pat(a, x, names, env, items)? }
            }
            Binder::Ctor(c, args) => {
                let (tag, nf, _) = self.ctor(c)?;
                if nf > 0 { items.push(Item::Cell(x, tag, nf)) }
                for (i, a) in args.iter().enumerate() {
                    if !wanted(a, names) { continue }
                    let f = self.fresh();
                    items.push(Item::Load(f, Rhs::Field(x, i as u16, Some((tag, nf)))));
                    self.bind_pat(a, f, names, env, items)?;
                }
            }
            Binder::Rec(fs) => for (l, a) in fs {
                if !wanted(a, names) { continue }
                let (f, k) = (self.fresh(), self.label(l));
                items.push(Item::Load(f, Rhs::Select(x, k)));
                self.bind_pat(a, f, names, env, items)?;
            },
            Binder::Arr(bs) => for (i, a) in bs.iter().enumerate() {
                if !wanted(a, names) { continue }
                let f = self.fresh();
                items.push(Item::Load(f, Rhs::Field(x, i as u16 + 1, None)));
                self.bind_pat(a, f, names, env, items)?;
            },
        }
        Ok(())
    }

    fn ctor(&mut self, c: &str) -> Result<(u16, u16, u16)> {
        let G::Ctor(tag, nf) = self.global(c)? else { bail!("{c} is not a constructor") };
        Ok((tag, nf, self.family[c]))
    }

    /// One node of the decision tree for `rows` over `cols`. The first row's first refutable column is tested, or
    /// the column that the most rows test. A row with no refutable column left is a leaf: its clause runs.
    fn tree(&mut self, rows: Vec<MRow>, cols: Vec<V>, excl: &Excl, cx: &mut Mx) -> Result<T> {
        cx.nodes += 1;
        if cx.nodes > cx.budget { cx.over = true; return Ok(T::Fail) }
        if rows.is_empty() { return Ok(T::Fail) }
        let rows: Vec<MRow> = rows.into_iter().map(|r| MRow { idx: r.idx, pats: r.pats.iter().map(strip).collect() }).collect();
        let keep: Vec<usize> = (0..cols.len()).filter(|&c| rows.iter().any(|r| !matches!(r.pats[c], Binder::Null))).collect();
        let cols: Vec<V> = keep.iter().map(|&c| cols[c]).collect();
        let rows: Vec<MRow> = rows.into_iter().map(|r| MRow { idx: r.idx, pats: keep.iter().map(|&c| r.pats[c].clone()).collect() }).collect();
        let refutable = |p: &Binder| !matches!(p, Binder::Null);
        let Some(c) = (0..cols.len()).filter(|&c| refutable(&rows[0].pats[c])).max_by_key(|&c| (rows.iter().filter(|r| refutable(&r.pats[c])).count(), Reverse(c))) else {
            return Ok(T::Jump(self.clause_jn(rows[0].idx, cx)?));
        };
        match rows[0].pats[c].clone() {
            Binder::Ctor(name, _) => self.ctor_node(&rows, &cols, c, excl, cx, &name),
            Binder::Lit(Lit::Bool(b)) => self.bool_node(&rows, &cols, c, excl, cx, b),
            Binder::Lit(Lit::Int(n)) => self.int_node(&rows, &cols, c, excl, cx, n),
            Binder::Lit(Lit::Str(s)) => self.str_node(&rows, &cols, c, excl, cx, &s),
            Binder::Lit(Lit::Num(n)) => self.num_node(&rows, &cols, c, excl, cx, n),
            Binder::Arr(bs) => self.arr_node(&rows, &cols, c, excl, cx, bs.len()),
            Binder::Rec(_) => self.rec_node(&rows, &cols, c, excl, cx),
            Binder::Lit(Lit::Other(t)) => bail!("{t} patterns are not supported yet"),
            _ => unreachable!("refutable patterns only"),
        }
    }

    /// A constructor column. A constructor the path already ruled out is not tested again, and neither is the
    /// last one left: a two-constructor type that is not the first constructor is the second.
    fn ctor_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, name: &str) -> Result<T> {
        let (tag, nf, fam) = self.ctor(name)?;
        let x = cols[c];
        if (nf, fam) == (1, 1) {
            let tags = &self.tags;
            let (yes, _) = split(rows, c, 1, |p| match p {
                Binder::Null => Spec::Any,
                Binder::Ctor(n, args) if tags[n].0 == tag => Spec::Only(args.iter().map(strip).collect()),
                _ => Spec::No,
            });
            return self.tree(yes, splice(cols, c, vec![x]), excl, cx);
        }
        let vs: Vec<V> = (0..nf).map(|_| self.fresh()).collect();
        let tags = &self.tags;
        let (yes, no) = split(rows, c, nf as usize, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Ctor(n, args) if tags[n].0 == tag => Spec::Only(args.iter().map(strip).collect()),
            _ => Spec::No,
        });
        if excl.contains(&(x, tag as i64)) { return self.tree(no, cols.to_vec(), excl, cx) }
        let sole = self.sole.contains(name);
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Field(p, i as u16, Some((tag, nf))));
        let cols2 = splice(cols, c, vs);
        if (fam as usize).saturating_sub(seen(excl, x)) <= 1 {
            let mut items = items;
            if nf > 0 { items.insert(0, Item::Cell(x, tag, nf)) }
            let t = self.tree(yes, cols2, excl, cx)?;
            return Ok(wrap_items(items, t));
        }
        let then_t = wrap_items(items, self.tree(yes, cols2, excl, cx)?);
        let mut excl2 = excl.clone();
        excl2.push((x, tag as i64));
        let else_t = self.tree(no, cols.to_vec(), &excl2, cx)?;
        Ok(T::IsCtor(x, tag, nf, sole, bx(then_t), bx(else_t)))
    }

    fn bool_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, b: bool) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Bool(v)) if *v == b => Spec::Only(vec![]),
            _ => Spec::No,
        });
        if excl.contains(&(x, b as i64)) { return self.tree(no, cols.to_vec(), excl, cx) }
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        if excl.contains(&(x, !b as i64)) { return Ok(then_t) }
        let mut excl2 = excl.clone();
        excl2.push((x, b as i64));
        let else_t = self.tree(no, cols.to_vec(), &excl2, cx)?;
        Ok(if b { T::If(x, bx(then_t), bx(else_t)) } else { T::If(x, bx(else_t), bx(then_t)) })
    }

    fn int_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, n: i64) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Int(m)) if *m == n => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (i, t) = (self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Int(n as i32 as i64)), (t, Rhs::Prim(Op::Eq, vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    fn str_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, s: &[u16]) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Str(m)) if m == s => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (lit, i, t) = (self.str_static(s), self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Static(lit)), (t, Rhs::Prim(Op::SEq, vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    fn num_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, n: f64) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, 0, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Lit(Lit::Num(m)) if *m == n => Spec::Only(vec![]),
            _ => Spec::No,
        });
        let then_t = self.tree(yes, splice(cols, c, vec![]), excl, cx)?;
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (lit, i, t) = (self.num_static(n), self.fresh(), self.fresh());
        Ok(wrap(vec![(i, Rhs::Static(lit)), (t, Rhs::Prim(num_eq(), vec![x, i]))], T::If(t, bx(then_t), bx(else_t))))
    }

    fn arr_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx, len: usize) -> Result<T> {
        let x = cols[c];
        let (yes, no) = split(rows, c, len, |p| match p {
            Binder::Null => Spec::Any,
            Binder::Arr(ps) if ps.len() == len => Spec::Only(ps.iter().map(strip).collect()),
            _ => Spec::No,
        });
        let vs: Vec<V> = (0..len).map(|_| self.fresh()).collect();
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Field(p, i as u16 + 1, None));
        let then_t = wrap_items(items, self.tree(yes, splice(cols, c, vs), excl, cx)?);
        let else_t = self.tree(no, cols.to_vec(), excl, cx)?;
        let (n, want, ok) = (self.fresh(), self.fresh(), self.fresh());
        Ok(wrap(vec![(n, Rhs::Prim(Op::ALen, vec![x])), (want, Rhs::Imm(imm(len as i64))), (ok, Rhs::Prim(Op::Eq, vec![n, want]))], T::If(ok, bx(then_t), bx(else_t))))
    }

    /// A record column has one shape, so it is only split into its labels.
    fn rec_node(&mut self, rows: &[MRow], cols: &[V], c: usize, excl: &Excl, cx: &mut Mx) -> Result<T> {
        let x = cols[c];
        let mut labels = BTreeSet::new();
        for r in rows { if let Binder::Rec(fs) = &r.pats[c] { labels.extend(fs.iter().map(|f| f.0.clone())) } }
        let labels: Vec<String> = labels.into_iter().collect();
        let ids: Vec<i64> = labels.iter().map(|l| self.label(l)).collect();
        let (yes, _) = split(rows, c, labels.len(), |p| match p {
            Binder::Null => Spec::Any,
            Binder::Rec(fs) => Spec::Only(labels.iter().map(|l| fs.iter().find(|f| f.0 == *l).map_or(Binder::Null, |f| strip(&f.1))).collect()),
            _ => Spec::No,
        });
        let vs: Vec<V> = labels.iter().map(|_| self.fresh()).collect();
        let items = loads(&yes, c, x, &vs, |i, p| Rhs::Select(p, ids[i]));
        let t = self.tree(yes, splice(cols, c, vs), excl, cx)?;
        Ok(wrap_items(items, t))
    }

    fn chain_seq(&mut self, alts: &[Alt], vs: &[V], env: &Env, run: bool) -> Result<T> {
        let Some((a, rest)) = alts.split_first() else { return Ok(T::Fail) };
        let next = self.chain_seq(rest, vs, env, run)?;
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
            Binder::Lit(Lit::Str(s)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                let lit = self.str_static(&s);
                wrap(vec![(i, Rhs::Static(lit)), (c, Rhs::Prim(Op::SEq, vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
            }
            Binder::Lit(Lit::Num(n)) => {
                let k = self.matches(pats, env, body, j, run)?;
                let (i, c) = (self.fresh(), self.fresh());
                let lit = self.num_static(n);
                wrap(vec![(i, Rhs::Static(lit)), (c, Rhs::Prim(num_eq(), vec![x, i]))], T::If(c, bx(k), bx(T::Jump(j))))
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
            Binder::Ctor(c, args) if self.wrap(&c) => {
                if let Some(a) = args.first() { pats.insert(0, (a.clone(), x)) }
                self.matches(pats, env, body, j, run)?
            }
            Binder::Ctor(c, args) => {
                let G::Ctor(tag, nf) = self.global(&c)? else { bail!("{c} is not a constructor") };
                let sole = self.sole.contains(&c);
                let (mut loads, mut sub) = (vec![], vec![]);
                for (i, a) in args.into_iter().enumerate() {
                    if matches!(a, Binder::Null) { continue }
                    let f = self.fresh();
                    loads.push((f, Rhs::Field(x, i as u16, Some((tag, nf)))));
                    sub.push((a, f));
                }
                sub.extend(pats);
                let k = self.matches(sub, env, body, j, run)?;
                T::IsCtor(x, tag, nf, sole, bx(wrap(loads, k)), bx(T::Jump(j)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_st_fn_5_to_10_lower() {
        for n in 5..=10 {
            let mut app = Ex::Global(format!("Control.Monad.ST.Uncurried.runSTFn{n}"));
            let mut fn_body = Ex::Lit(Lit::Int(42));
            for i in (0..n).rev() {
                fn_body = Ex::Abs(format!("p{i}"), Box::new(fn_body));
            }
            app = Ex::App(Box::new(app), Box::new(fn_body));
            for i in 0..n {
                app = Ex::App(Box::new(app), Box::new(Ex::Lit(Lit::Int(i as i64))));
            }
            let mods = vec![
                Module { name: "Control.Monad.ST.Uncurried".into(), decls: vec![], foreign: vec![format!("runSTFn{n}")] },
                Module { name: "Main".into(), decls: vec![("main".into(), app)], foreign: vec![] },
            ];
            let prog = lower(&mods, false).expect("runSTFn5..10 should lower");
            assert!(!prog.funcs.is_empty());
        }
    }

    #[test]
    fn cyclic_top_level_alias_lowers_to_cafs_without_overflow() {
        let mods = vec![Module {
            name: "Main".into(),
            decls: vec![
                ("a".into(), Ex::Global("Main.b".into())),
                ("b".into(), Ex::Global("Main.a".into())),
                ("main".into(), Ex::Global("Main.a".into())),
            ],
            foreign: vec![],
        }];
        let prog = lower(&mods, false).expect("cyclic alias should fall through to CAFs");
        assert!(prog.ncafs >= 1);
    }

    #[test]
    fn user_ffi_lowers_and_tracks_reached_lib() {
        use crate::pkg::manifest::FfiSpec;
        let ffi = vec![
            ResolvedFfiLib {
                lib: PathBuf::from("used.c"),
                link_flags: vec!["-lm".into()],
                foreigns: [("Demo.cAdd".into(), FfiSpec { symbol: "c_add".into(), arity: 2 })].into_iter().collect(),
            },
            ResolvedFfiLib {
                lib: PathBuf::from("unused.c"),
                link_flags: vec![],
                foreigns: [("Demo.unused".into(), FfiSpec { symbol: "c_unused".into(), arity: 1 })].into_iter().collect(),
            },
        ];
        let call = Ex::App(
            Box::new(Ex::App(Box::new(Ex::Global("Demo.cAdd".into())), Box::new(Ex::Lit(Lit::Int(2))))),
            Box::new(Ex::Lit(Lit::Int(3))),
        );
        let mods = vec![
            Module { name: "Demo".into(), decls: vec![], foreign: vec!["cAdd".into(), "unused".into()] },
            Module { name: "Main".into(), decls: vec![("main".into(), call)], foreign: vec![] },
        ];
        let prog = lower_with_ffi(&mods, false, &ffi).expect("user FFI should lower");
        assert_eq!(prog.user_libs.len(), 1);
        assert_eq!(prog.user_libs[0].path, PathBuf::from("used.c"));
    }
}
