//! CoreFn expression utilities for lowering: spines, free variables, substitution and renaming, use counts, and
//! the shape checks that dictionary resolution and inlining rely on.
use super::*;

pub(super) fn spine(e: &Ex) -> (Ex, Vec<Ex>) {
    let (mut e, mut args) = (e, vec![]);
    while let Ex::App(f, a) = e { args.push((**a).clone()); e = f; }
    args.reverse();
    (e.clone(), args)
}

pub(super) fn rebuild(h: Ex, args: Vec<Ex>) -> Ex { args.into_iter().fold(h, |f, a| Ex::App(Box::new(f), Box::new(a))) }

pub(super) fn arity(e: &Ex) -> usize { if let Ex::Abs(_, b) = e { 1 + arity(b) } else { 0 } }

/// Leading parameters named `dict…`: purs passes type class dictionaries first.
pub(super) fn dict_params(e: &Ex) -> usize { if let Ex::Abs(p, b) = e { if p.starts_with("dict") { 1 + dict_params(b) } else { 0 } } else { 0 } }

pub(super) fn binder_names(b: &Binder, out: &mut Vec<String>) {
    match b {
        Binder::Null | Binder::Lit(_) => {}
        Binder::Var(n) => out.push(n.clone()),
        Binder::Named(n, p) => { out.push(n.clone()); binder_names(p, out) }
        Binder::Ctor(_, bs) => for x in bs { binder_names(x, out) },
        Binder::Rec(fs) => for (_, x) in fs { binder_names(x, out) },
        Binder::Arr(bs) => for x in bs { binder_names(x, out) },
    }
}

/// Whether substituting `a` under the binders `names` captures none of its free variables.
pub(super) fn closed_in(a: &Ex, names: &[String]) -> bool {
    let mut fv = BTreeSet::new();
    free(a, &mut vec![], &mut fv);
    fv.iter().all(|v| !names.contains(v))
}

/// `e` with every local it binds renamed apart (keeping each name as a prefix), so substituting an
/// expression into it can capture none of that expression's free variables.
pub(super) fn freshen(e: &Ex, env: &HashMap<String, String>, n: &mut usize) -> Ex {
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

pub(super) fn freshen_binder(b: &Binder, env: &mut HashMap<String, String>, n: &mut usize) -> Binder {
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
pub(super) fn mentions_token(e: &Ex) -> bool {
    let mut fv = BTreeSet::new();
    free(e, &mut vec![], &mut fv);
    fv.iter().any(|v| v.starts_with("$u") || v.starts_with("$o"))
}

/// Whether copying `a` to every use of `p` in `body` keeps the code small: it is used at most once, or
/// it is itself small.
pub(super) fn copyable(a: &Ex, body: &Ex, p: &str) -> bool {
    if ast_nodes(a) <= COPY_NODES { return true }
    let mut fv = 0;
    count_uses(body, p, &mut fv);
    fv <= 1
}

pub(super) const COPY_NODES: usize = 60;

pub(super) fn count_uses(e: &Ex, p: &str, n: &mut usize) {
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
pub(super) fn all_binders(e: &Ex, out: &mut Vec<String>) {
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
pub(super) fn free(e: &Ex, bound: &mut Vec<String>, out: &mut BTreeSet<String>) {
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

pub(super) fn closed(e: &Ex) -> bool { let mut s = BTreeSet::new(); free(e, &mut vec![], &mut s); s.is_empty() }

/// Replaces free locals by expressions. Callers only substitute expressions that cannot be captured:
/// closed ones, globals, or locals bound nowhere inside `e`.
pub(super) fn subst(e: &Ex, m: &HashMap<String, Ex>) -> Ex {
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
pub(super) fn dict_expr(e: &Ex) -> bool {
    match e {
        Ex::Global(_) | Ex::Raw(_) => true,
        Ex::App(f, a) => dict_expr(f) && dict_expr(a),
        Ex::Accessor(_, x) => dict_expr(x),
        _ => false,
    }
}

/// Every global named in `e`.
pub(super) fn globals(e: &Ex, out: &mut Vec<String>) {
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
pub(super) fn ekey(e: &Ex) -> Option<String> {
    match e {
        Ex::Global(k) => Some(k.clone()),
        Ex::Raw(n) => Some(n.to_string()),
        Ex::App(f, a) => Some(format!("{}({})", ekey(f)?, ekey(a)?)),
        _ => None,
    }
}

pub(super) fn ast_nodes(e: &Ex) -> usize {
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

pub(super) fn param_called(e: &Ex, name: &str) -> bool {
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
            let alias = ss.iter().zip(&a.binders).find_map(|(s, b)| match (s, b) {
                (Ex::Var(v), Binder::Var(n)) if v == name => Some(n.as_str()),
                _ => None,
            });
            let visible = (!names.iter().any(|n| n == name)).then_some(name);
            alias.into_iter().chain(visible).any(|name| match &a.body {
                Body::Plain(x) => param_called(x, name),
                Body::Guarded(gs) => gs.iter().any(|(g, x)| param_called(g, name) || param_called(x, name)),
            })
        }),
        Ex::Rec(fs) => fs.iter().any(|(_, x)| param_called(x, name)),
        Ex::Arr(es) => es.iter().any(|x| param_called(x, name)),
        Ex::Update(x, fs) => param_called(x, name) || fs.iter().any(|(_, y)| param_called(y, name)),
        _ => false,
    }
}

pub(super) fn has_rec_let(e: &Ex) -> bool {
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
pub(super) fn selector(e: &Ex) -> Option<String> {
    let Ex::Abs(d, body) = e else { return None };
    let Ex::Case(ss, alts) = &**body else { return None };
    let ([Ex::Var(s)], [Alt { binders, body: Body::Plain(Ex::Accessor(l, inner)) }]) = (ss.as_slice(), alts.as_slice()) else { return None };
    let ([Binder::Var(v)], Ex::Var(w)) = (binders.as_slice(), &**inner) else { return None };
    (s == d && v == w).then(|| l.clone())
}

/// Function fields of a record declaration become declarations of their own (`name$label`), so a known
/// dictionary's method is a direct call target.
pub(super) fn lift_fields(key: &str, e: &mut Ex, out: &mut Vec<(String, Ex)>) {
    let Ex::Rec(fs) = e else { return };
    for (l, x) in fs.iter_mut() {
        if matches!(x, Ex::Abs(..)) && closed(x) {
            let n = format!("{key}\x24{l}");
            out.push((n.clone(), std::mem::replace(x, Ex::Global(n))));
        }
    }
}
