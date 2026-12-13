//! Whole program -> Native IR. Declarations are compiled when first referenced from `main`, so
//! unreachable code is never lowered. Known dictionaries are resolved at compile time: class methods of
//! known instances, specialization of dictionary parameters, inlining of small leaf functions, and
//! Prelude foreigns as primitive ops. ANF, saturated direct calls, closures and partial application,
//! records, pattern matching as tests + join points, top-level constants as static data or evaluated
//! once before `main`, and `Effect` run inline where it is applied.
use crate::corefn::*;
use crate::ir::*;
use crate::foreign::{self, Fx};
use crate::pkg::manifest::ResolvedFfiLib;
use anyhow::{anyhow, bail, ensure, Result};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

mod expr;
mod pattern;
mod specialize;
use expr::*;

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
        T::Let2(_, _, f, _, b) => { calls.push(*f); t_reads(b, gs, calls) }
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { t_reads(a, gs, calls); t_reads(b, gs, calls) }
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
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
    /// A stage still waiting for two or more arguments, to its code that takes two at once (`Program::entry2`).
    entry2: HashMap<usize, usize>,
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
    origins: HashMap<usize, String>,
    /// `path:line:col` of each top-level declaration, by key.
    sources: HashMap<String, String>,
    names: Names,
    /// The constructors named by the declaration being lowered, for `names.decls`.
    used: BTreeSet<String>,
}

/// A constructor's name without its module.
fn short(k: &str) -> &str { &k[k.rfind('.').map_or(0, |i| i + 1)..] }

fn declaration(k: &str) -> &str { &k[..k.find(['$', '<']).unwrap_or(k.len())] }

fn missing_foreign_hint(k: &str) -> &'static str {
    if k.starts_with("Node.HTTP") || k.starts_with("Fetch") || k.starts_with("Affjax") {
        " (hint: use `Pursc.HTTP` / `pursc-http` for HTTP server/client)"
    } else if k.starts_with("Node.FS") || k.starts_with("Node.Stream") || k.starts_with("Node.Net") {
        " (hint: use `Pursc.IO` / `pursc-io` for native async file/socket/stream IO)"
    } else if k.starts_with("Node.Crypto") || k.starts_with("Web.Crypto") {
        " (hint: use `Pursc.Crypto` / `pursc-crypto` for hashes, HMAC, AEAD, scrypt, and CSPRNG)"
    } else if k.contains("PostgreSQL") || k.contains(".PG.") || k.starts_with("Database.PostgreSQL") {
        " (hint: use `Pursc.PG` / `pursc-pg` for native PostgreSQL)"
    } else if k.contains("SQLite") {
        " (hint: use `Pursc.SQLite` / `pursc-sqlite` for bundled SQLite)"
    } else if k.starts_with("Web.") || k.starts_with("DOM.") || k.starts_with("Halogen") {
        " (hint: browser DOM FFI is not available in native CLI/server binaries)"
    } else {
        " (hint: provide a C implementation via `ffi` in purs.json or `--ffi`, or run `pursc --list-missing`)"
    }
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
        funcs: vec![], work: vec![], stages: HashMap::new(), entry2: HashMap::new(), statics: vec![], strs: HashMap::new(), fstatics: HashMap::new(),
        const_slots: HashMap::new(), cafs: vec![], caf_slots: HashMap::new(), caf_deps: vec![], cur_caf: None, running: vec![], collect, table: None, missing: BTreeSet::new(),
        user_ffi, used_user_libs: BTreeSet::new(), binds: HashMap::new(), origins: HashMap::new(), sources: HashMap::new(), names: Names::default(), used: BTreeSet::new(),
    };
    for (mi, m) in mods.iter().enumerate() {
        let mut tags: HashMap<String, u16> = HashMap::new();
        let mut decls = vec![];
        for (name, e) in &m.decls {
            let mut e = e.clone();
            let key = format!("{}.{name}", m.name);
            if let Some((line, col)) = m.starts.get(name) { lw.sources.insert(key.clone(), format!("{}:{line}:{col}", m.path)); }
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
    lw.used.clear();
    let start = lw.funcs.len();
    lw.run(&Ex::Global(main.clone()), &Env::new(), &mut b).map_err(|err| anyhow!("in main: {err}"))?;
    lw.attribute(start, &main);
    let mut inits = vec![];
    loop {
        lw.drain()?;
        let Some(k) = lw.cafs.get(inits.len()).cloned() else { break };
        let Some(G::Caf(e)) = lw.g.get(&k).cloned() else { bail!("{k} is not a top-level constant") };
        let mut cb = vec![];
        lw.cur_caf = Some(inits.len());
        lw.caller_inlined = 0;
        lw.used.clear();
        let start = lw.funcs.len();
        let v = lw.val(&e, &Env::new(), &mut cb).map_err(|err| anyhow!("in {k}: {err}"))?;
        lw.attribute(start, &k);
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
        lw.origins.insert(g, lw.origin(&lw.cafs[i]));
        lw.funcs.push(Func { name: format!("pursc_init{i}"), params: vec![], body: wrap(cb, T::Ret(u)), closure: false, ret2: false });
        let r = lw.fresh();
        all.push((r, Rhs::Call(g, vec![])));
    }
    all.extend(b);
    let u = lw.fresh();
    all.push((u, Rhs::Imm(UNIT)));
    lw.origins.insert(lw.funcs.len(), main);
    lw.funcs.push(Func { name: "pursc_main".into(), params: vec![], body: wrap(all, T::Ret(u)), closure: false, ret2: false });
    if let Some(t) = lw.table {
        let mut labels: Vec<(String, i64)> = lw.labels.iter().map(|(s, &l)| (s.clone(), l)).collect();
        labels.sort();
        let ws = labels.iter().flat_map(|(s, l)| [SVal::Ref(lw.str_static(&s.encode_utf16().collect::<Vec<u16>>())), SVal::Imm(*l)]).collect();
        lw.statics[t] = Static::Cell(REC, ws);
    }
    let user_libs = lw.used_user_libs.iter().map(|&li| user_libs_all[li].clone()).collect();
    let box_label = lw.labels.get(BOX).copied();
    let origins = lw.origins.iter().map(|(&i, k)| (lw.funcs[i].name.clone(), k.clone())).collect();
    Ok(Program { funcs: lw.funcs, statics: lw.statics, ncafs, nvars: lw.nv, missing: lw.missing, user_exts, user_libs, box_label, origins, names: lw.names, entry2: lw.entry2 })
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

    /// The stack-trace name of a declaration: its bare name, then its source position when it has one.
    fn origin(&self, k: &str) -> String {
        let d = declaration(k);
        match self.sources.get(d) {
            Some(src) => format!("{d} ({src})"),
            None => d.to_string(),
        }
    }

    fn attribute(&mut self, start: usize, k: &str) {
        let used = std::mem::take(&mut self.used);
        if declaration(k).is_empty() { return }
        let k = self.origin(k);
        self.names.decls.entry(k.clone()).or_default().extend(used);
        for i in start..self.funcs.len() { self.origins.entry(i).or_insert_with(|| k.clone()); }
    }

    fn reserve(&mut self) -> usize {
        self.funcs.push(Func { name: String::new(), params: vec![], body: T::Fail, closure: false, ret2: false });
        self.funcs.len() - 1
    }

    /// Lowers the bodies of top-level functions referenced so far.
    fn drain(&mut self) -> Result<()> {
        while let Some((k, i)) = self.work.pop() {
            self.caller_inlined = 0;
            self.used.clear();
            let e = self.decls[&k].clone();
            let (mut env, mut params, mut b) = (Env::new(), vec![], &e);
            while let Ex::Abs(a, x) = b { let v = self.fresh(); env.insert(a.clone(), Local::Val(v)); params.push(v); b = x; }
            let start = self.funcs.len();
            let body = self.tail(b, &env, false).map_err(|err| anyhow!("in {k}: {err}"))?;
            if !declaration(&k).is_empty() { self.origins.insert(i, self.origin(&k)); }
            self.attribute(start, &k);
            let name = format!("ps{i}_{}", k.chars().take(48).map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
            self.funcs[i] = Func { name, params, body, closure: false, ret2: false };
        }
        Ok(())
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
        if self.tags.get(k).is_some_and(|t| t.1 > 0) { self.used.insert(short(k).to_string()); }
        if let Some(g) = self.g.get(k) {
            if matches!(g, G::Busy) { bail!("the value of {k} depends on itself") }
            return Ok(g.clone());
        }
        let g = match self.kind(k) {
            Kind::Ctor(_) => {
                let (t, nf) = self.tags[k];
                if nf > 0 { self.names.shapes.entry((t, nf)).or_default().insert(short(k).to_string()); }
                G::Ctor(t, nf)
            }
            Kind::Fn(ar) => { let i = self.reserve(); self.work.push((k.to_string(), i)); G::Fn(i, ar) }
            Kind::Fx(Some(fx)) => G::Fx(fx),
            Kind::Fx(None) if self.foreigns.contains(k) && self.collect => { self.missing.insert(k.to_string()); G::Fx(Fx::Imm(UNIT)) }
            Kind::Fx(None) if self.foreigns.contains(k) => bail!("foreign import {k} is not implemented{}", missing_foreign_hint(k)),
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
            Ex::Lit(Lit::Int(n)) => return Ok(SVal::Int(imm(*n as i32 as i64))),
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
        let ws = args.iter().map(|a| self.constant(a)).collect::<Result<Vec<_>>>()?;
        let st = match c {
            Callee::Ctor(t, ar) if args.len() == ar => Static::Cell(t, ws),
            _ => { let code = self.stage(c, args.len()); self.clo_static(code, ws) }
        };
        self.statics.push(st);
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

    /// A foreign op on `vs`. An import that looks labels up by name gets the program's label table after its arguments.
    fn prim(&mut self, op: Op, mut vs: Vec<V>, b: &mut B) -> Rhs {
        if let Op::UserExt(idx, _) = op {
            if let Some(&(_, _, li)) = self.user_ffi.values().find(|&&(i, _, _)| i == idx) {
                self.used_user_libs.insert(li);
            }
        }
        if matches!(op, Op::Ext(i) if foreign::ext(i).table) {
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
        let st = self.clo_static(code, vec![]);
        self.statics.push(st);
        self.fstatics.insert(c, self.statics.len() - 1);
        self.statics.len() - 1
    }

    /// A static closure over the constant captures `ws` that runs `code`.
    fn clo_static(&self, code: usize, mut ws: Vec<SVal>) -> Static {
        match self.entry2.get(&code) {
            Some(&g) => { ws.splice(0..0, [SVal::Code(code), SVal::Code(g)]); Static::Cell(CLO2, ws) }
            None => { ws.insert(0, SVal::Code(code)); Static::Cell(CLO, ws) }
        }
    }

    /// Applies a closure to the arguments, two at a time where it can; the last application is left as the result.
    fn apply(&mut self, mut f: V, args: &[Ex], env: &Env, b: &mut B) -> Result<Res> {
        let mut rest = args;
        loop {
            match rest {
                [] => return Ok(Err(f)),
                [x] => { let x = self.val(x, env, b)?; return Ok(Ok(Rhs::Apply(f, x))) }
                [x, y] => {
                    let x = self.val(x, env, b)?;
                    let y = self.val(y, env, b)?;
                    return Ok(Ok(Rhs::Apply2(f, x, y)));
                }
                [x, y, more @ ..] => {
                    let x = self.val(x, env, b)?;
                    let y = self.val(y, env, b)?;
                    f = self.bind(b, Rhs::Apply2(f, x, y));
                    rest = more;
                }
            }
        }
    }

    /// A closure over `x -> body`. Captures the free locals of the body; `me` names the closure itself
    /// inside its own body (recursive local functions), which refers to the environment instead of a capture.
    fn closure(&mut self, x: &str, body: &Ex, env: &Env, b: &mut B) -> Result<V> {
        if let Ex::Abs(..) = body { return self.lambda(x, body, env, b) }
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
        self.funcs[idx] = Func { name: format!("pursc_lam{idx}"), params: vec![ev, xv], body: wrap(loads, t), closure: true, ret2: false };
        Ok(self.bind(b, Rhs::Clo(idx, caps.into_iter().map(|(_, l)| l.cell()).collect())))
    }

    /// A closure over `x -> y -> ... -> body`: the body is lifted to a function that takes the captured values and then
    /// every argument, and the closure is its first stage, so a call with two arguments at once runs the body directly.
    fn lambda(&mut self, x: &str, body: &Ex, env: &Env, b: &mut B) -> Result<V> {
        let mut xs = vec![x.to_string()];
        let mut inner = body;
        while let Ex::Abs(y, rest) = inner { xs.push(y.clone()); inner = rest; }
        let mut fv = BTreeSet::new();
        free(inner, &mut xs.clone(), &mut fv);
        let caps = self.captures(fv, env, b);
        let idx = self.reserve();
        let params: Vec<V> = (0..caps.len() + xs.len()).map(|_| self.fresh()).collect();
        let mut scope = Env::new();
        for ((n, c), &p) in caps.iter().zip(&params) {
            scope.insert(n.clone(), match c { Local::Cell(_) => Local::Cell(p), _ => Local::Val(p) });
        }
        for (n, &p) in xs.iter().zip(&params[caps.len()..]) { scope.insert(n.clone(), Local::Val(p)); }
        let t = self.tail(inner, &scope, false)?;
        self.funcs[idx] = Func { name: format!("pursc_lam{idx}"), params, body: t, closure: false, ret2: false };
        let code = self.stage(Callee::Fn(idx, caps.len() + xs.len()), caps.len());
        Ok(self.bind(b, Rhs::Clo(code, caps.into_iter().map(|(_, l)| l.cell()).collect())))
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
            self.funcs[lfn.idx] = Func { name: format!("pursc_local{}", lfn.idx), params, body: t, closure: false, ret2: false };
        }
        Ok(lfns)
    }

    /// The code of a partially applied `c` that has `k` arguments: a closure taking the next argument. While two or
    /// more arguments are missing, the closure is a `CLO2` cell with a second code that takes two at once.
    fn stage(&mut self, c: Callee, k: usize) -> usize {
        if let Some(&i) = self.stages.get(&(c, k)) { return i }
        let idx = self.reserve();
        self.stages.insert((c, k), idx);
        let two = c.arity() >= k + 2;
        let skip = 1 + two as u16;
        let (params, body) = self.stage_code(c, k, 1, skip);
        self.funcs[idx] = Func { name: format!("pursc_stage{idx}"), params, body, closure: true, ret2: false };
        if two {
            let i2 = self.reserve();
            self.entry2.insert(idx, i2);
            let (params, body) = self.stage_code(c, k, 2, skip);
            self.funcs[i2] = Func { name: format!("pursc_stage{idx}_2"), params, body, closure: true, ret2: false };
        }
        idx
    }

    /// Stage code over `k` captured arguments of `c` (after `skip` raw words of the closure) that takes `n` more:
    /// it calls `c` when that completes it, or else builds the closure that waits for the rest.
    fn stage_code(&mut self, c: Callee, k: usize, n: usize, skip: u16) -> (Vec<V>, T) {
        let ev = self.fresh();
        let xs: Vec<V> = (0..n).map(|_| self.fresh()).collect();
        let caps: Vec<V> = (0..k).map(|_| self.fresh()).collect();
        let mut loads: B = caps.iter().enumerate().map(|(i, &v)| (v, Rhs::Field(ev, i as u16 + skip, None))).collect();
        let mut args = caps;
        args.extend(&xs);
        let r = self.fresh();
        let t = match c {
            _ if k + n < c.arity() => { loads.push((r, Rhs::Clo(self.stage(c, k + n), args))); T::Ret(r) }
            Callee::Fn(i, _) => T::Tail(Rhs::Call(i, args)),
            Callee::Wrap => T::Ret(xs[0]),
            Callee::Ctor(t, 0) => { loads.push((r, Rhs::Imm(imm(t as i64)))); T::Ret(r) }
            Callee::Ctor(t, _) => T::Tail(Rhs::Alloc(t, args)),
            Callee::Op(op) => { let p = self.prim(op, args, &mut loads); loads.push((r, p)); T::Ret(r) }
        };
        let mut params = vec![ev];
        params.extend(xs);
        (params, wrap(loads, t))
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
                    Ok(r @ (Rhs::Call(..) | Rhs::Alloc(..) | Rhs::Apply(..) | Rhs::Apply2(..))) => T::Tail(r),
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
                    let u = self.bind(b, Rhs::Imm(UNIT));
                    return Ok(self.bind(b, Rhs::Apply2(fv, a, u)));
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

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_call_through_a_case_alias_calls_the_parameter() {
        let call = Ex::App(Box::new(Ex::Var("f".into())), Box::new(Ex::Lit(Lit::Int(1))));
        let case = |b: Binder| Ex::Case(vec![Ex::Var("v".into())], vec![Alt { binders: vec![b], body: Body::Plain(call.clone()) }]);
        assert!(param_called(&case(Binder::Var("f".into())), "v"));
        assert!(!param_called(&case(Binder::Null), "v"));
    }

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
                Module { name: "Control.Monad.ST.Uncurried".into(), path: String::new(), starts: HashMap::new(), decls: vec![], foreign: vec![format!("runSTFn{n}")] },
                Module { name: "Main".into(), path: String::new(), starts: HashMap::new(), decls: vec![("main".into(), app)], foreign: vec![] },
            ];
            let prog = lower(&mods, false).expect("runSTFn5..10 should lower");
            assert!(!prog.funcs.is_empty());
        }
    }

    #[test]
    fn cyclic_top_level_alias_lowers_to_cafs_without_overflow() {
        let mods = vec![Module {
            name: "Main".into(),
            path: String::new(),
            starts: HashMap::new(),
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
            Module { name: "Demo".into(), path: String::new(), starts: HashMap::new(), decls: vec![], foreign: vec!["cAdd".into(), "unused".into()] },
            Module { name: "Main".into(), path: String::new(), starts: HashMap::new(), decls: vec![("main".into(), call)], foreign: vec![] },
        ];
        let prog = lower_with_ffi(&mods, false, &ffi).expect("user FFI should lower");
        assert_eq!(prog.user_libs.len(), 1);
        assert_eq!(prog.user_libs[0].path, PathBuf::from("used.c"));
    }

    #[test]
    fn missing_foreign_error_includes_actionable_hint() {
        let mods = vec![
            Module { name: "Node.Crypto".into(), path: String::new(), starts: HashMap::new(), decls: vec![], foreign: vec!["randomBytes".into()] },
            Module { name: "Main".into(), path: String::new(), starts: HashMap::new(), decls: vec![("main".into(), Ex::Global("Node.Crypto.randomBytes".into()))], foreign: vec![] },
        ];
        let Err(e) = lower(&mods, false) else { panic!("expected missing-foreign error") };
        let err = e.to_string();
        assert!(err.contains("pursc-crypto"), "expected pursc-crypto hint in: {err}");
    }
}
