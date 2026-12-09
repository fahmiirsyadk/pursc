//! Compile-time resolution and specialization: known dictionaries and their methods, functions specialized to
//! dictionary and higher-order arguments, eta expansion, and inlining of small functions.
use super::*;

fn bind_atom(outer: &mut Vec<(String, Ex, bool)>, name: String, e: Ex, allow_abs: bool) -> Ex {
    if matches!(e, Ex::Lit(_) | Ex::Raw(_) | Ex::Var(_) | Ex::Global(_) | Ex::Ctor(..))
        || (allow_abs && matches!(e, Ex::Abs(..)))
    {
        e
    } else {
        outer.push((name.clone(), e, false));
        Ex::Var(name)
    }
}

/// A multi-clause function's `case p, ... of f, ...`: `f` becomes the closed argument specialized for `p`, so calls
/// and the recursion through `f` see it, as they see `p`. A column of `p` that no clause matches on is dropped, so the
/// argument isn't built just to be discarded.
fn bind_aliases(inner: &Ex, m: &HashMap<String, Ex>) -> Ex {
    let Ex::Case(ss, alts) = inner else { return inner.clone() };
    let mut alts: Vec<Alt> = alts.iter().map(|a| {
        let mut m2 = HashMap::new();
        let binders = ss.iter().zip(&a.binders).map(|(s, b)| match (s, b) {
            (Ex::Var(p), Binder::Var(n)) if m.contains_key(p) => { m2.insert(n.clone(), m[p].clone()); Binder::Null }
            _ => b.clone(),
        }).collect();
        let body = match &a.body {
            Body::Plain(x) => Body::Plain(subst(x, &m2)),
            Body::Guarded(gs) => Body::Guarded(gs.iter().map(|(g, x)| (subst(g, &m2), subst(x, &m2))).collect()),
        };
        Alt { binders, body }
    }).collect();
    let mut keep: Vec<bool> = ss.iter().enumerate().map(|(i, s)| {
        !matches!(s, Ex::Var(p) if m.contains_key(p)) || alts.iter().any(|a| !matches!(a.binders[i], Binder::Null))
    }).collect();
    if !keep.contains(&true) { keep[0] = true }
    for a in &mut alts {
        let mut k = keep.iter();
        a.binders.retain(|_| *k.next().unwrap());
    }
    Ex::Case(ss.iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s.clone()).collect(), alts)
}

fn wrap_let(outer: Vec<(String, Ex, bool)>, body: Ex) -> Ex {
    if outer.is_empty() { body } else { Ex::Let(outer, Box::new(body)) }
}

impl Lw {
    /// The position of a synthetic declaration for `e` owned by `owner`: after everything it mentions, so
    /// a constant initialized at startup never reads a declaration that is not yet initialized.
    pub(super) fn synth_pos(&self, owner: &str, e: &Ex) -> Option<(usize, usize)> {
        let mut gs = vec![owner.to_string()];
        globals(e, &mut gs);
        gs.iter().filter_map(|g| self.pos.get(g).copied()).max()
    }

    pub(super) fn is_pure_dict(&self, e: &Ex) -> bool {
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
    pub(super) fn float(&mut self, e: Ex, owner: &str) -> Ex {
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

    pub(super) fn mentions_busy(&self, e: &Ex) -> bool {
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
    pub(super) fn resolve_deep(&mut self, e: &Ex) -> Result<Ex> {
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
    pub(super) fn wrap(&self, k: &str) -> bool { matches!((self.tags.get(k), self.family.get(k)), (Some(&(_, 1)), Some(&1))) }

    /// Rewrites the head of an application as far as compile-time knowledge allows: aliases, fields of
    /// static records (so methods of known instances), selectors, specialization, small functions.
    pub(super) fn resolve(&mut self, e: &Ex) -> Result<Ex> {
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

    pub(super) fn resolve_global(&mut self, k: &str, args: Vec<Ex>) -> Result<Ex> {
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
        if matches!(
            k,
            "Control.Monad.Rec.Class.monadRecEffect$tailRecM" | "Control.Monad.Rec.Class.tailRec"
        ) && args.len() >= 2
            && self.tags.contains_key("Control.Monad.Rec.Class.Loop")
            && self.tags.contains_key("Control.Monad.Rec.Class.Done")
        {
            let is_effect = k == "Control.Monad.Rec.Class.monadRecEffect$tailRecM";
            let mut args = args;
            let rest = args.split_off(2);
            let a_raw = args.pop().unwrap();
            let f_raw = args.pop().unwrap();
            let f = self.resolve(&f_raw)?;
            self.ninl += 1;
            let n = self.ninl;
            let go = format!("$tr_go{n}");
            let mut outer = vec![];
            let f_use = bind_atom(&mut outer, format!("$tr_f{n}"), f, true);
            let a_use = if is_effect { bind_atom(&mut outer, format!("$tr_a{n}"), a_raw, false) } else { a_raw };
            let go_fn = foreign::effect::tail_rec_body(f_use, is_effect, n);
            let body = if is_effect {
                let u = format!("$tr_u{n}");
                let inner = Ex::Let(
                    vec![(go.clone(), go_fn, true)],
                    Box::new(Ex::App(
                        Box::new(Ex::App(Box::new(Ex::Var(go)), Box::new(a_use))),
                        Box::new(Ex::Var(u.clone())),
                    )),
                );
                Ex::Abs(u, Box::new(inner))
            } else {
                Ex::Let(
                    vec![(go.clone(), go_fn, true)],
                    Box::new(Ex::App(Box::new(Ex::Var(go)), Box::new(a_use))),
                )
            };
            return self.resolve(&rebuild(wrap_let(outer, body), rest));
        }
        if matches!(k, "Data.Foldable.foldlArray" | "Data.Foldable.foldrArray") && args.len() >= 3 {
            let left = k == "Data.Foldable.foldlArray";
            let mut args = args;
            let rest = args.split_off(3);
            let xs_raw = args.pop().unwrap();
            let init_raw = args.pop().unwrap();
            let f_raw = args.pop().unwrap();
            let f = self.resolve(&f_raw)?;
            self.ninl += 1;
            let n = self.ninl;
            let mut outer = vec![];
            let f_use = bind_atom(&mut outer, format!("$fa_f{n}"), f, true);
            let xs_use = bind_atom(&mut outer, format!("$fa_xs{n}"), xs_raw, false);
            let body = foreign::array::fold_array_body(f_use, init_raw, xs_use, left, n);
            return self.resolve(&rebuild(wrap_let(outer, body), rest));
        }
        if k == "Data.Array.indexImpl" && args.len() >= 4 {
            let mut args = args;
            let rest = args.split_off(4);
            let i_raw = args.pop().unwrap();
            let xs_raw = args.pop().unwrap();
            let nothing_raw = args.pop().unwrap();
            let just_raw = args.pop().unwrap();
            let just = self.resolve(&just_raw)?;
            let nothing = self.resolve(&nothing_raw)?;
            self.ninl += 1;
            let n = self.ninl;
            let mut outer = vec![];
            let just_u = bind_atom(&mut outer, format!("$ai_j{n}"), just, true);
            let nothing_u = bind_atom(&mut outer, format!("$ai_n{n}"), nothing, false);
            let xs_u = bind_atom(&mut outer, format!("$ai_xs{n}"), xs_raw, false);
            let i_u = bind_atom(&mut outer, format!("$ai_i{n}"), i_raw, false);
            let body = foreign::array::index_array_body(just_u, nothing_u, xs_u, i_u);
            return self.resolve(&rebuild(wrap_let(outer, body), rest));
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
    pub(super) fn ov_spec(&mut self, k: &str, ar: usize, extra: usize) -> Option<String> {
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
    pub(super) fn spec(&mut self, k: &str, ds: &[Ex]) -> Option<String> {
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

    pub(super) fn is_pure_eta_arg(&self, e: &Ex) -> bool {
        match e {
            Ex::Lit(_) | Ex::Raw(_) | Ex::Var(_) | Ex::Abs(..) | Ex::Ctor(..) => true,
            Ex::Global(k) => !matches!(self.kind(k), Kind::Val),
            Ex::App(..) => dict_expr(e),
            _ => false,
        }
    }

    pub(super) fn expand_arity(&mut self, e: &Ex) -> Ex {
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

    pub(super) fn is_ho_fn(&self, e: &Ex) -> bool {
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

    pub(super) fn ho_spec(&mut self, k: &str, ar: usize, args: &[Ex]) -> Result<Option<(String, Vec<Ex>)>> {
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
            let mut body = subst(&bind_aliases(inner, &m), &m);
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

    pub(super) fn is_acyclic(&mut self, k: &str) -> bool {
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

    pub(super) fn small_wrapper(&mut self, k: &str) -> bool {
        if k.starts_with("Effect.") || k.starts_with("Control.Monad.ST.") || self.sels.contains_key(k) || self.inlining.iter().any(|s| s == k) {
            return false;
        }
        if self.caller_inlined >= 1000 { return false }
        let limit = if self.inline_depth == 0 {
            if self.running.is_empty() { 180 } else { 120 }
        } else if self.inline_depth < 3 {
            45
        } else {
            return false;
        };
        let Some(e) = self.decls.get(k) else { return false };
        if ast_nodes(e) > limit || has_rec_let(e) { return false }
        self.is_acyclic(k)
    }

    /// Small functions that call no other top-level function are inlined at saturated calls.
    pub(super) fn small(&mut self, k: &str) -> Result<bool> {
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

    pub(super) fn leaf(&mut self, e: &Ex, budget: &mut i32) -> Result<bool> {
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

    pub(super) fn leaves(&mut self, es: &[Ex], budget: &mut i32) -> Result<bool> {
        for e in es { if !self.leaf(e, budget)? { return Ok(false) } }
        Ok(true)
    }

    /// The body of `k` applied to `args`. Arguments that are not trivially safe to substitute are
    /// bound to fresh names first, so each is evaluated once.
    pub(super) fn instantiate(&mut self, k: &str, args: &[Ex]) -> Ex {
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
    pub(super) fn beta<'a>(&mut self, e: Ex, args: &'a [Ex]) -> (Ex, &'a [Ex]) {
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
    pub(super) fn apart(&mut self, body: Ex, args: &[Ex]) -> (Ex, Vec<String>) {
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
    pub(super) fn bind_args(&mut self, ps: Vec<String>, args: &[Ex], body: Ex, names: &[String], prefix: &str, any_lit: bool) -> Ex {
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
    pub(super) fn partial(&self, e: &Ex) -> bool { matches!(spine(e).0, Ex::Global(_)) && self.inline(e) && self.cheap_args(e) }

    /// A global applied to arguments that are each a variable, global, literal, lambda or `partial`, and
    /// to no effect token: an application to a token runs an effect, which must stay where it is.
    pub(super) fn simple_app(&self, e: &Ex) -> bool { matches!(spine(e).0, Ex::Global(_)) && self.cheap_args(e) && !mentions_token(e) }

    pub(super) fn cheap_args(&self, e: &Ex) -> bool {
        spine(e).1.iter().all(|a| matches!(a, Ex::Var(_) | Ex::Global(_) | Ex::Lit(_) | Ex::Raw(_) | Ex::Abs(..)) || self.partial(a))
    }

    /// Whether `p` occurs free in `e` exactly once, outside case alternatives and outside every lambda
    /// except those an effect runs at most once per run: the token lambdas made for `pureE`/`bindE` (`$u`),
    /// the extra parameters of an over-applied copy (`$o`), and the continuation passed to `bindE`.
    /// Substituting an effect-building argument there moves its evaluation into the run that consumes it,
    /// the state hack; pure code keeps its sharing.
    pub(super) fn used_once_by_token(&mut self, e: &Ex, p: &str) -> bool {
        let (mut n, mut bad) = (0, false);
        self.uses(e, p, &mut n, &mut bad, false);
        n == 1 && !bad
    }

    pub(super) fn effect_op(&mut self, g: &str) -> Option<Op> {
        if let Some(&b) = self.binds.get(g) { return b }
        let b = match self.resolve(&Ex::Global(g.to_string())) {
            Ok(Ex::Global(k)) => match self.kind(&k) { Kind::Fx(Some(Fx::Op(op @ (Op::BindE | Op::PureE)))) => Some(op), _ => None },
            _ => None,
        };
        self.binds.insert(g.to_string(), b);
        b
    }

    pub(super) fn uses(&mut self, e: &Ex, p: &str, n: &mut usize, bad: &mut bool, deep: bool) {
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
    pub(super) fn inline(&self, r: &Ex) -> bool {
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
}
