//! AST -> Native IR: ANF, uncurried saturated calls, dictionary methods resolved to
//! primitive ops, pattern matching compiled to tests + join points.
use crate::corefn::*;
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;

pub type V = u32;
pub type Jn = u32;

#[derive(Clone, Copy, Debug)]
pub enum Op { Add, Sub, Mul, Div, Mod, Neg, Eq, Ne, Lt, Le, Gt, Ge, Max, Min, And, Or, Not }

#[derive(Clone, Debug)]
pub enum Rhs {
    Imm(i64),
    Prim(Op, Vec<V>),
    Call(usize, Vec<V>),
    Alloc(u16, Vec<V>),
    AllocAt(V, u16, Vec<V>),
    Field(V, u16),
    Block(Box<T>),
    /// Release a matched cell. Unique: hand `kept` fields over, dec the rest, then reuse or free the
    /// cell. Shared: inc `kept`, dec the cell. Yields the cell as a reuse token (or 0).
    DropSpec { x: V, nf: u16, kept: Vec<(V, u16)>, reuse: bool },
    PrintInt(V),
    PrintStr(usize),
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

pub struct Func { pub name: String, pub params: Vec<V>, pub body: T }
pub struct Program { pub funcs: Vec<Func>, pub strings: Vec<String>, pub nvars: V }

pub const fn imm(n: i64) -> i64 { (n << 1) | 1 }
pub const TRUE: i64 = imm(1);
pub const FALSE: i64 = imm(0);
pub const UNIT: i64 = imm(0);

pub fn bx(t: T) -> Box<T> { Box::new(t) }

enum G { Fn(usize, usize), Alias(Ex), Ctor(u16, u16) }
type Env = HashMap<String, V>;
type B = Vec<(V, Rhs)>;

fn wrap(b: B, t: T) -> T { b.into_iter().rev().fold(t, |k, (v, r)| T::Let(v, r, bx(k))) }

fn spine(e: &Ex) -> (Ex, Vec<Ex>) {
    let (mut e, mut args) = (e, vec![]);
    while let Ex::App(f, a) = e { args.push((**a).clone()); e = f; }
    args.reverse();
    (e.clone(), args)
}

fn rebuild(h: Ex, args: Vec<Ex>) -> Ex { args.into_iter().fold(h, |f, a| Ex::App(Box::new(f), Box::new(a))) }

fn is_dict(e: &Ex, names: &[&str]) -> bool { matches!(e, Ex::Var(Some(_), d) if names.contains(&d.as_str())) }

/// Type-class methods we compile to primitives, with the dictionaries they accept.
fn method(m: &str, n: &str) -> Option<(&'static [&'static str], Op)> {
    const INT: &[&str] = &["semiringInt", "ringInt", "euclideanRingInt", "ordInt"];
    const EQ: &[&str] = &["eqInt", "eqBoolean"];
    const BOOL: &[&str] = &["heytingAlgebraBoolean"];
    Some(match (m, n) {
        ("Data.Semiring", "add") => (INT, Op::Add),
        ("Data.Semiring", "mul") => (INT, Op::Mul),
        ("Data.Ring", "sub") => (INT, Op::Sub),
        ("Data.Ring", "negate") => (INT, Op::Neg),
        ("Data.EuclideanRing", "div") => (INT, Op::Div),
        ("Data.EuclideanRing", "mod") => (INT, Op::Mod),
        ("Data.Eq", "eq") => (EQ, Op::Eq),
        ("Data.Eq", "notEq") => (EQ, Op::Ne),
        ("Data.Ord", "lessThan") => (INT, Op::Lt),
        ("Data.Ord", "lessThanOrEq") => (INT, Op::Le),
        ("Data.Ord", "greaterThan") => (INT, Op::Gt),
        ("Data.Ord", "greaterThanOrEq") => (INT, Op::Ge),
        ("Data.Ord", "max") => (INT, Op::Max),
        ("Data.Ord", "min") => (INT, Op::Min),
        ("Data.HeytingAlgebra", "conj") => (BOOL, Op::And),
        ("Data.HeytingAlgebra", "disj") => (BOOL, Op::Or),
        ("Data.HeytingAlgebra", "not") => (BOOL, Op::Not),
        _ => return None,
    })
}

struct Lw { m: String, g: HashMap<String, G>, nv: V, nj: Jn, strings: Vec<String> }

pub fn lower(m: &Module) -> Result<Program> {
    let mut lw = Lw { m: m.name.clone(), g: HashMap::new(), nv: 0, nj: 0, strings: vec![] };
    let mut tags: HashMap<&str, u16> = HashMap::new();
    let mut fns = vec![];
    for (name, e) in &m.decls {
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
                lw.g.insert(name.clone(), G::Fn(fns.len(), ar));
                fns.push((name, e));
            }
            _ if name == "main" => {}
            _ => { lw.g.insert(name.clone(), G::Alias(e.clone())); }
        }
    }
    let mut funcs = vec![];
    for (name, e) in fns {
        let (mut env, mut params, mut b) = (Env::new(), vec![], e);
        while let Ex::Abs(a, x) = b { let v = lw.fresh(); env.insert(a.clone(), v); params.push(v); b = x; }
        let body = lw.tail(b, &env).map_err(|err| anyhow!("in {name}: {err}"))?;
        funcs.push(Func { name: format!("ps_{}", name.replace(|c: char| !c.is_ascii_alphanumeric(), "_")), params, body });
    }
    let main = &m.decls.iter().find(|(n, _)| n == "main").ok_or_else(|| anyhow!("no main"))?.1;
    let mut b = vec![];
    lw.eff(main, &Env::new(), &mut b).map_err(|err| anyhow!("in main: {err}"))?;
    let u = lw.fresh();
    b.push((u, Rhs::Imm(UNIT)));
    funcs.push(Func { name: "pursc_main".into(), params: vec![], body: wrap(b, T::Ret(u)) });
    Ok(Program { funcs, strings: lw.strings, nvars: lw.nv })
}

impl Lw {
    fn fresh(&mut self) -> V { self.nv += 1; self.nv }

    fn bind(&mut self, b: &mut B, r: Rhs) -> V { let v = self.fresh(); b.push((v, r)); v }

    fn vals(&mut self, es: &[Ex], env: &Env, b: &mut B) -> Result<Vec<V>> {
        es.iter().map(|e| self.val(e, env, b)).collect()
    }

    /// Expands module-level aliases (hoisted dictionary applications like `add = add semiringInt`).
    fn resolve(&self, e: &Ex) -> Ex {
        let (h, args) = spine(e);
        match &h {
            Ex::Var(Some(m), n) if *m == self.m => match self.g.get(n) {
                Some(G::Alias(a)) => self.resolve(&rebuild(a.clone(), args)),
                _ => rebuild(h, args),
            },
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
            Ex::Lit(Lit::Str(_)) => bail!("strings are only supported as log arguments"),
            Ex::Var(None, n) => env.get(n).copied().ok_or_else(|| anyhow!("unbound {n}")),
            Ex::Case(..) | Ex::Let(..) => {
                let t = self.tail(e, env)?;
                Ok(self.bind(b, Rhs::Block(bx(t))))
            }
            Ex::Abs(..) => bail!("lambdas / closures are not supported yet"),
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
            if args.is_empty() { return Ok(Err(self.val(&h, env, b)?)) }
            bail!("higher-order application is not supported yet");
        };
        if m == "Data.Boolean" && n == "otherwise" { return Ok(Ok(Rhs::Imm(TRUE))) }
        if *m == self.m {
            return match self.g.get(n) {
                Some(&G::Fn(i, ar)) if args.len() == ar => Ok(Ok(Rhs::Call(i, self.vals(&args, env, b)?))),
                Some(&G::Ctor(t, 0)) if args.is_empty() => Ok(Ok(Rhs::Imm(imm(t as i64)))),
                Some(&G::Ctor(t, nf)) if args.len() == nf as usize => Ok(Ok(Rhs::Alloc(t, self.vals(&args, env, b)?))),
                Some(_) => bail!("partial application of {n} is not supported yet"),
                None => bail!("unknown {n}"),
            };
        }
        if let Some((dicts, op)) = method(m, n) {
            let arity = if matches!(op, Op::Neg | Op::Not) { 1 } else { 2 };
            if args.len() != arity + 1 || !is_dict(&args[0], dicts) { bail!("{m}.{n} is only supported saturated at Int/Boolean") }
            return Ok(Ok(Rhs::Prim(op, self.vals(&args[1..], env, b)?)));
        }
        bail!("unsupported reference {m}.{n}")
    }

    fn tail(&mut self, e: &Ex, env: &Env) -> Result<T> {
        let mut b = vec![];
        let t = match e {
            Ex::Case(ss, alts) => {
                let vs = self.vals(ss, env, &mut b)?;
                self.chain(alts, &vs, env)?
            }
            Ex::Let(bs, body) => {
                let mut env = env.clone();
                for (n, e) in bs {
                    let v = self.val(e, &env, &mut b)?;
                    env.insert(n.clone(), v);
                }
                self.tail(body, &env)?
            }
            Ex::Lit(_) | Ex::Var(None, _) | Ex::Abs(..) => T::Ret(self.val(e, env, &mut b)?),
            _ => match self.app(e, env, &mut b)? {
                Ok(r @ (Rhs::Call(..) | Rhs::Alloc(..))) => T::Tail(r),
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
            Binder::Lit(Lit::Str(_)) => bail!("string patterns are not supported yet"),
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

    /// `main`: a sequence of `log` / `logShow` effects joined by `discard`.
    fn eff(&mut self, e: &Ex, env: &Env, b: &mut B) -> Result<()> {
        let (h, args) = spine(&self.resolve(e));
        let Ex::Var(Some(m), n) = &h else { bail!("unsupported effect") };
        match (m.as_str(), n.as_str(), args.as_slice()) {
            ("Control.Bind", "discard", [_, _, m1, Ex::Abs(_, m2)]) => { self.eff(m1, env, b)?; self.eff(m2, env, b) }
            ("Effect.Console", "log", [Ex::Lit(Lit::Str(s))]) => {
                self.strings.push(s.clone());
                self.bind(b, Rhs::PrintStr(self.strings.len() - 1));
                Ok(())
            }
            ("Effect.Console", "log", [a]) => match spine(&self.resolve(a)) {
                (Ex::Var(Some(m), n), xs) if m == "Data.Show" && n == "show" && xs.len() == 2 && is_dict(&xs[0], &["showInt"]) => {
                    let v = self.val(&xs[1], env, b)?;
                    self.bind(b, Rhs::PrintInt(v));
                    Ok(())
                }
                _ => bail!("log supports a string literal or show <Int>"),
            },
            ("Effect.Console", "logShow", [d, x]) if is_dict(d, &["showInt"]) => {
                let v = self.val(x, env, b)?;
                self.bind(b, Rhs::PrintInt(v));
                Ok(())
            }
            _ => bail!("unsupported effect {m}.{n}"),
        }
    }
}
