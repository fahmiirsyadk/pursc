//! Loop-carried monomorphic record unboxing and two-word return unboxing via worker/wrapper splits.
use crate::ir::*;
use crate::repr::Repr;
use std::collections::{BTreeSet, HashMap, HashSet};

const RESERVED: u16 = 0xFF00;
const MAX_FIELDS: usize = 8;
const MAX_WORKER_PARAMS: usize = 12;

pub fn run(mut prog: Program, repr: &Repr) -> (Program, bool) {
    let rec_changed = unbox_record_loops(&mut prog, repr);
    let ret_changed = unbox_returns(&mut prog, repr);
    (prog, rec_changed || ret_changed)
}

fn unbox_record_loops(prog: &mut Program, repr: &Repr) -> bool {
    let mut imm_vals = HashMap::new();
    for f in &prog.funcs {
        collect_imms(&f.body, &mut imm_vals);
    }

    let orig_len = prog.funcs.len();
    let mut changed = false;
    let mut nvars = prog.nvars;

    for fi in 0..orig_len {
        if prog.funcs[fi].closure || !has_self_tail(&prog.funcs[fi].body, fi) {
            continue;
        }
        let params = prog.funcs[fi].params.clone();
        for (pi, &p) in params.iter().enumerate() {
            let Some(&sid) = repr.rec_shape.get(&p) else { continue };
            let labels = &repr.rec_shapes[sid];
            if labels.is_empty()
                || labels.len() > MAX_FIELDS
                || params.len() - 1 + labels.len() > MAX_WORKER_PARAMS
                || prog.box_label.is_some_and(|bl| labels.contains(&bl))
            {
                continue;
            }
            if !can_unbox(fi, pi, p, labels, &prog.funcs[fi].body, &imm_vals) {
                continue;
            }

            let wi = prog.funcs.len();
            let field_params: Vec<V> = (0..labels.len())
                .map(|_| {
                    nvars += 1;
                    nvars
                })
                .collect();
            let mut worker_params = Vec::with_capacity(params.len() - 1 + field_params.len());
            worker_params.extend_from_slice(&params[..pi]);
            worker_params.extend_from_slice(&field_params);
            worker_params.extend_from_slice(&params[pi + 1..]);

            let orig_func = &prog.funcs[fi];
            let mut rw = Rewriter {
                fi,
                wi,
                pi,
                labels,
                imm_vals: &imm_vals,
                nvars: &mut nvars,
            };
            let mut state = Env {
                virt: HashMap::from([(p, field_params)]),
                subst: HashMap::new(),
            };
            let worker_body = rw.rewrite(orig_func.body.clone(), &mut state);
            let worker_name = format!("{}$unboxed", orig_func.name);
            let worker = Func {
                name: worker_name,
                params: worker_params,
                body: worker_body,
                closure: false,
                ret2: false,
            };

            let w_params: Vec<V> = (0..params.len())
                .map(|_| {
                    nvars += 1;
                    nvars
                })
                .collect();
            let s_vars: Vec<V> = (0..labels.len())
                .map(|_| {
                    nvars += 1;
                    nvars
                })
                .collect();
            let mut call_args = Vec::with_capacity(w_params.len() - 1 + s_vars.len());
            call_args.extend_from_slice(&w_params[..pi]);
            call_args.extend_from_slice(&s_vars);
            call_args.extend_from_slice(&w_params[pi + 1..]);

            let mut wrapper_body = T::Tail(Rhs::Call(wi, call_args));
            for (&sv, &lbl) in s_vars.iter().zip(labels).rev() {
                wrapper_body = T::Let(sv, Rhs::Select(w_params[pi], lbl), bx(wrapper_body));
            }
            prog.funcs[fi] = Func {
                name: prog.funcs[fi].name.clone(),
                params: w_params,
                body: wrapper_body,
                closure: false,
                ret2: false,
            };
            prog.funcs.push(worker);
            changed = true;
            break;
        }
    }

    prog.nvars = nvars;
    changed
}

fn collect_imms(t: &T, out: &mut HashMap<V, i64>) {
    match t {
        T::Let(v, Rhs::Imm(n), b) => {
            out.insert(*v, *n);
            collect_imms(b, out);
        }
        T::Let(_, Rhs::Block(bt), b) => {
            collect_imms(bt, out);
            collect_imms(b, out);
        }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_imms(b, out),
        T::Tail(Rhs::Block(bt)) => collect_imms(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_imms(a, out);
            collect_imms(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
    }
}

fn has_jump(t: &T, target: Jn) -> bool {
    match t {
        T::Jump(j) => *j == target,
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => has_jump(b, target),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            has_jump(a, target) || has_jump(b, target)
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Fail => false,
    }
}

fn sub_var(subst: &HashMap<V, V>, mut v: V) -> V {
    while let Some(&w) = subst.get(&v) {
        if w == v {
            break;
        }
        v = w;
    }
    v
}

#[derive(Clone)]
struct Env {
    virt: HashMap<V, Vec<V>>,
    subst: HashMap<V, V>,
}

impl Env {
    fn sub(&self, v: V) -> V {
        sub_var(&self.subst, v)
    }
}

fn sorted_rec_fields(
    kv: &[V],
    labels: &[i64],
    imm_vals: &HashMap<V, i64>,
    env: &Env,
) -> Option<Vec<V>> {
    if kv.len() != 2 * labels.len() {
        return None;
    }
    let mut fields = Vec::with_capacity(labels.len());
    for (c, &expected_lbl) in kv.chunks_exact(2).zip(labels) {
        if imm_vals.get(&env.sub(c[0])) != Some(&expected_lbl) {
            return None;
        }
        let val = env.sub(c[1]);
        if env.virt.contains_key(&val) {
            return None;
        }
        fields.push(val);
    }
    Some(fields)
}

struct Validator<'a> {
    fi: usize,
    pi: usize,
    labels: &'a [i64],
    imm_vals: &'a HashMap<V, i64>,
    saw_benefit: bool,
}

impl Validator<'_> {
    fn check_rhs_escape(&self, r: &Rhs, env: &Env, can_reach_tail: bool) -> bool {
        let mut bad = false;
        let mut check_v = |v: V| {
            if env.virt.contains_key(&env.sub(v)) && can_reach_tail {
                bad = true;
            }
        };
        match r {
            Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => {}
            Rhs::Prim(Op::Fill(_), a) => {
                if env.virt.contains_key(&env.sub(a[0])) {
                    return false;
                }
                for &v in a {
                    check_v(v);
                }
            }
            Rhs::Prim(_, a) | Rhs::Call(_, a) | Rhs::Clo(_, a) | Rhs::Alloc(_, a) => {
                for &v in a {
                    check_v(v);
                }
            }
            Rhs::Apply(f, x) => {
                check_v(*f);
                check_v(*x);
            }
            Rhs::Apply2(f, x, y) => {
                check_v(*f);
                check_v(*x);
                check_v(*y);
            }
            Rhs::AllocAt(t, _, a) => {
                check_v(*t);
                for &v in a {
                    check_v(v);
                }
            }
            Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::FreeToken(x) | Rhs::Print(x) | Rhs::SetGlobal(_, x) => {
                check_v(*x);
            }
            Rhs::Set(r, _, v) => {
                check_v(*r);
                check_v(*v);
            }
            Rhs::DropSpec { x, kept, .. } => {
                if env.virt.contains_key(&env.sub(*x)) {
                    return false;
                }
                for &(v, _) in kept {
                    check_v(v);
                }
            }
            Rhs::Block(_) => unreachable!("checked separately"),
        }
        !bad
    }

    fn walk(&mut self, t: &T, env: &mut Env, in_block: bool, can_reach_tail: bool) -> bool {
        match t {
            T::Let(v, r, b) => {
                let b_tail = !in_block && (can_reach_tail || has_self_tail(b, self.fi));
                match r {
                    Rhs::Select(rx, lbl) => {
                        let sx = env.sub(*rx);
                        if let Some(fs) = env.virt.get(&sx) {
                            let Some(idx) = self.labels.iter().position(|&l| l == *lbl) else {
                                return false;
                            };
                            env.subst.insert(*v, fs[idx]);
                            self.saw_benefit = true;
                            return self.walk(b, env, in_block, can_reach_tail);
                        }
                    }
                    Rhs::Copy(rx) => {
                        let sx = env.sub(*rx);
                        if let Some(fs) = env.virt.get(&sx).cloned() {
                            env.virt.insert(*v, fs);
                            self.saw_benefit = true;
                            return self.walk(b, env, in_block, can_reach_tail);
                        }
                    }
                    Rhs::Set(rx, lbl, val) => {
                        let sx = env.sub(*rx);
                        let sv = env.sub(*val);
                        if let Some(mut fs) = env.virt.get(&sx).cloned() {
                            if env.virt.contains_key(&sv) {
                                return false;
                            }
                            let Some(idx) = self.labels.iter().position(|&l| l == *lbl) else {
                                return false;
                            };
                            fs[idx] = sv;
                            env.virt.insert(*v, fs);
                            self.saw_benefit = true;
                            return self.walk(b, env, in_block, can_reach_tail);
                        } else if env.virt.contains_key(&sv) && b_tail {
                            return false;
                        }
                    }
                    Rhs::Alloc(REC, kv) => {
                        if let Some(fs) = sorted_rec_fields(kv, self.labels, self.imm_vals, env) {
                            env.virt.insert(*v, fs);
                            return self.walk(b, env, in_block, can_reach_tail);
                        } else if !self.check_rhs_escape(r, env, b_tail) {
                            return false;
                        }
                    }
                    Rhs::Block(bt) => {
                        let mut b_env = env.clone();
                        if !self.walk(bt, &mut b_env, true, b_tail) {
                            return false;
                        }
                    }
                    other => {
                        if !self.check_rhs_escape(other, env, b_tail) {
                            return false;
                        }
                    }
                }
                self.walk(b, env, in_block, can_reach_tail)
            }
            T::Let2(..) => unreachable!("return unboxing runs after record-loop unboxing"),
            T::Tail(Rhs::Call(g, args)) if *g == self.fi && !in_block => {
                if args.len() <= self.pi || !env.virt.contains_key(&env.sub(args[self.pi])) {
                    return false;
                }
                for (j, &a) in args.iter().enumerate() {
                    if j != self.pi && env.virt.contains_key(&env.sub(a)) {
                        return false;
                    }
                }
                true
            }
            T::Tail(Rhs::Block(bt)) => {
                let mut b_env = env.clone();
                self.walk(bt, &mut b_env, true, can_reach_tail)
            }
            T::Tail(r) => self.check_rhs_escape(r, env, false),
            T::Ret(v) => {
                if env.virt.contains_key(&env.sub(*v)) && in_block && can_reach_tail {
                    return false;
                }
                true
            }
            T::Ret2(..) => unreachable!("return unboxing runs after record-loop unboxing"),
            T::Dup(v, b) | T::Drop(v, b) => {
                if env.virt.contains_key(&env.sub(*v)) {
                    return false;
                }
                self.walk(b, env, in_block, can_reach_tail)
            }
            T::Cell(v, _, _, b) => {
                if env.virt.contains_key(&env.sub(*v)) {
                    return false;
                }
                self.walk(b, env, in_block, can_reach_tail)
            }
            T::If(c, a, b) | T::IsCtor(c, _, _, _, a, b) => {
                if env.virt.contains_key(&env.sub(*c)) {
                    return false;
                }
                let mut ea = env.clone();
                let mut eb = env.clone();
                self.walk(a, &mut ea, in_block, can_reach_tail)
                    && self.walk(b, &mut eb, in_block, can_reach_tail)
            }
            T::Join(j, jb, m) => {
                let jb_tail = !in_block && (can_reach_tail || has_self_tail(jb, self.fi));
                let m_tail = !in_block
                    && (can_reach_tail
                        || has_self_tail(m, self.fi)
                        || (has_jump(m, *j) && has_self_tail(jb, self.fi)));
                let mut ej = env.clone();
                let mut em = env.clone();
                self.walk(jb, &mut ej, in_block, jb_tail) && self.walk(m, &mut em, in_block, m_tail)
            }
            T::Jump(_) | T::Fail => true,
        }
    }
}

fn can_unbox(
    fi: usize,
    pi: usize,
    p: V,
    labels: &[i64],
    body: &T,
    imm_vals: &HashMap<V, i64>,
) -> bool {
    let placeholders: Vec<V> = (0..labels.len()).map(|i| V::MAX - i as u32).collect();
    let mut env = Env {
        virt: HashMap::from([(p, placeholders)]),
        subst: HashMap::new(),
    };
    let mut v = Validator {
        fi,
        pi,
        labels,
        imm_vals,
        saw_benefit: false,
    };
    v.walk(body, &mut env, false, false) && v.saw_benefit
}

struct Rewriter<'a> {
    fi: usize,
    wi: usize,
    pi: usize,
    labels: &'a [i64],
    imm_vals: &'a HashMap<V, i64>,
    nvars: &'a mut V,
}

impl Rewriter<'_> {
    fn map_rhs_vars(r: Rhs, mut f: impl FnMut(V) -> V) -> Rhs {
        match r {
            Rhs::Prim(op, a) => Rhs::Prim(op, a.into_iter().map(f).collect()),
            Rhs::Call(g, a) => Rhs::Call(g, a.into_iter().map(f).collect()),
            Rhs::Clo(g, a) => Rhs::Clo(g, a.into_iter().map(f).collect()),
            Rhs::Apply(g, x) => Rhs::Apply(f(g), f(x)),
            Rhs::Apply2(g, x, y) => Rhs::Apply2(f(g), f(x), f(y)),
            Rhs::Alloc(tag, a) => Rhs::Alloc(tag, a.into_iter().map(f).collect()),
            Rhs::AllocAt(t, tag, a) => {
                let t2 = f(t);
                Rhs::AllocAt(t2, tag, a.into_iter().map(f).collect())
            }
            Rhs::Field(x, i, sh) => Rhs::Field(f(x), i, sh),
            Rhs::Select(x, k) => Rhs::Select(f(x), k),
            Rhs::Copy(x) => Rhs::Copy(f(x)),
            Rhs::Set(r, k, v) => Rhs::Set(f(r), k, f(v)),
            Rhs::SetGlobal(i, v) => Rhs::SetGlobal(i, f(v)),
            Rhs::Print(v) => Rhs::Print(f(v)),
            Rhs::FreeToken(v) => Rhs::FreeToken(f(v)),
            Rhs::DropSpec { x, nf, kept, reuse, mask } => Rhs::DropSpec {
                x: f(x),
                nf,
                kept: kept.into_iter().map(|(v, i)| (f(v), i)).collect(),
                reuse,
                mask,
            },
            other => other,
        }
    }

    fn materialize_lets(&mut self, fs: &[V]) -> (Vec<(V, Rhs)>, V) {
        let mut lets = Vec::with_capacity(self.labels.len() + 1);
        let mut kv = Vec::with_capacity(self.labels.len() * 2);
        for (&lbl, &fv) in self.labels.iter().zip(fs) {
            *self.nvars += 1;
            let lv = *self.nvars;
            lets.push((lv, Rhs::Imm(lbl)));
            kv.push(lv);
            kv.push(fv);
        }
        *self.nvars += 1;
        let rec_var = *self.nvars;
        lets.push((rec_var, Rhs::Alloc(REC, kv)));
        (lets, rec_var)
    }

    fn emit_materialize(&mut self, fs: &[V], make_cont: impl FnOnce(V) -> T) -> T {
        let (lets, rec_var) = self.materialize_lets(fs);
        lets.into_iter().rev().fold(make_cont(rec_var), |k, (lv, lr)| T::Let(lv, lr, bx(k)))
    }

    fn rewrite_escaping_rhs(&mut self, r: Rhs, env: &Env, build: impl FnOnce(Rhs) -> T) -> T {
        let mut escaped: Vec<(V, Vec<V>)> = vec![];
        let r_sub = Self::map_rhs_vars(r, |v| {
            let sv = env.sub(v);
            if let Some(fs) = env.virt.get(&sv) {
                if !escaped.iter().any(|(ev, _)| *ev == sv) {
                    escaped.push((sv, fs.clone()));
                }
            }
            sv
        });
        if escaped.is_empty() {
            return build(r_sub);
        }
        let mut mat_map = HashMap::with_capacity(escaped.len());
        let mut prefix = vec![];
        for (virt_v, fs) in escaped {
            let (lets, rec_v) = self.materialize_lets(&fs);
            prefix.extend(lets);
            mat_map.insert(virt_v, rec_v);
        }
        let r_mat = Self::map_rhs_vars(r_sub, |v| *mat_map.get(&v).unwrap_or(&v));
        prefix.into_iter().rev().fold(build(r_mat), |k, (lv, lr)| T::Let(lv, lr, bx(k)))
    }

    fn rewrite(&mut self, t: T, env: &mut Env) -> T {
        match t {
            T::Let(v, r, b) => match r {
                Rhs::Select(rx, lbl) => {
                    let sx = env.sub(rx);
                    if let Some(fs) = env.virt.get(&sx) {
                        let idx = self.labels.iter().position(|&l| l == lbl).unwrap();
                        env.subst.insert(v, fs[idx]);
                        return self.rewrite(*b, env);
                    }
                    T::Let(v, Rhs::Select(sx, lbl), bx(self.rewrite(*b, env)))
                }
                Rhs::Copy(rx) => {
                    let sx = env.sub(rx);
                    if let Some(fs) = env.virt.get(&sx).cloned() {
                        env.virt.insert(v, fs);
                        return self.rewrite(*b, env);
                    }
                    T::Let(v, Rhs::Copy(sx), bx(self.rewrite(*b, env)))
                }
                Rhs::Set(rx, lbl, val) => {
                    let sx = env.sub(rx);
                    let sv = env.sub(val);
                    if let Some(mut fs) = env.virt.get(&sx).cloned() {
                        let idx = self.labels.iter().position(|&l| l == lbl).unwrap();
                        fs[idx] = sv;
                        env.virt.insert(v, fs);
                        return self.rewrite(*b, env);
                    }
                    let b2 = self.rewrite(*b, env);
                    self.rewrite_escaping_rhs(Rhs::Set(sx, lbl, sv), env, |r| T::Let(v, r, bx(b2)))
                }
                Rhs::Alloc(REC, kv) => {
                    if let Some(fs) = sorted_rec_fields(&kv, self.labels, self.imm_vals, env) {
                        env.virt.insert(v, fs);
                        return self.rewrite(*b, env);
                    }
                    let b2 = self.rewrite(*b, env);
                    self.rewrite_escaping_rhs(Rhs::Alloc(REC, kv), env, |r| T::Let(v, r, bx(b2)))
                }
                Rhs::Block(bt) => {
                    let mut b_env = env.clone();
                    let bt2 = self.rewrite(*bt, &mut b_env);
                    let b2 = self.rewrite(*b, env);
                    T::Let(v, Rhs::Block(bx(bt2)), bx(b2))
                }
                other => {
                    let b2 = self.rewrite(*b, env);
                    self.rewrite_escaping_rhs(other, env, |r| T::Let(v, r, bx(b2)))
                }
            },
            T::Tail(Rhs::Call(g, args)) if g == self.fi => {
                let mut new_args = Vec::with_capacity(args.len() - 1 + self.labels.len());
                for (j, a) in args.into_iter().enumerate() {
                    let sa = env.sub(a);
                    if j == self.pi {
                        let fs = &env.virt[&sa];
                        new_args.extend_from_slice(fs);
                    } else {
                        new_args.push(sa);
                    }
                }
                T::Tail(Rhs::Call(self.wi, new_args))
            }
            T::Tail(Rhs::Block(bt)) => {
                let mut b_env = env.clone();
                T::Tail(Rhs::Block(bx(self.rewrite(*bt, &mut b_env))))
            }
            T::Tail(r) => self.rewrite_escaping_rhs(r, env, T::Tail),
            T::Ret(v) => {
                let sv = env.sub(v);
                if let Some(fs) = env.virt.get(&sv).cloned() {
                    return self.emit_materialize(&fs, T::Ret);
                }
                T::Ret(sv)
            }
            T::Ret2(..) | T::Let2(..) => unreachable!("return unboxing runs after record-loop unboxing"),
            T::If(c, a, b) => {
                let sc = env.sub(c);
                let mut ea = env.clone();
                let mut eb = env.clone();
                T::If(sc, bx(self.rewrite(*a, &mut ea)), bx(self.rewrite(*b, &mut eb)))
            }
            T::IsCtor(x, tag, nf, sole, a, b) => {
                let sx = env.sub(x);
                let mut ea = env.clone();
                let mut eb = env.clone();
                T::IsCtor(
                    sx,
                    tag,
                    nf,
                    sole,
                    bx(self.rewrite(*a, &mut ea)),
                    bx(self.rewrite(*b, &mut eb)),
                )
            }
            T::Join(j, jb, m) => {
                let mut ej = env.clone();
                let mut em = env.clone();
                T::Join(j, bx(self.rewrite(*jb, &mut ej)), bx(self.rewrite(*m, &mut em)))
            }
            T::Dup(v, b) => T::Dup(env.sub(v), bx(self.rewrite(*b, env))),
            T::Drop(v, b) => T::Drop(env.sub(v), bx(self.rewrite(*b, env))),
            T::Cell(x, tag, nf, b) => T::Cell(env.sub(x), tag, nf, bx(self.rewrite(*b, env))),
            T::Jump(j) => T::Jump(j),
            T::Fail => T::Fail,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetShape {
    Maybe { null_imm: i64, just_tag: u16, raw_payload: bool },
    Tuple { tag: u16 },
    Either { tag0: u16, tag1: u16 },
}

impl RetShape {
    fn arity(self) -> u16 {
        match self {
            RetShape::Maybe { .. } | RetShape::Either { .. } => 1,
            RetShape::Tuple { .. } => 2,
        }
    }

    fn field_var(self, r0: V, r1: V, idx: u16) -> V {
        match self {
            RetShape::Maybe { .. } | RetShape::Either { .. } => r1,
            RetShape::Tuple { .. } => if idx == 0 { r0 } else { r1 },
        }
    }
}

enum ExitKind {
    Null(i64),
    Alloc(u16, Vec<V>),
}

fn rhs_mentions(r: &Rhs, v: V) -> bool {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) => false,
        Rhs::Prim(_, a) | Rhs::Call(_, a) | Rhs::Clo(_, a) | Rhs::Alloc(_, a) => a.contains(&v),
        Rhs::Apply(f, x) => *f == v || *x == v,
        Rhs::Apply2(f, x, y) => *f == v || *x == v || *y == v,
        Rhs::AllocAt(t, _, a) => *t == v || a.contains(&v),
        Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::FreeToken(x) | Rhs::Print(x) | Rhs::SetGlobal(_, x) => *x == v,
        Rhs::Set(r, _, val) => *r == v || *val == v,
        Rhs::DropSpec { x, kept, .. } => *x == v || kept.iter().any(|(kv, _)| *kv == v),
        Rhs::Block(bt) => tree_mentions(bt, v),
    }
}

fn tree_mentions(t: &T, v: V) -> bool {
    match t {
        T::Let(_, r, b) => rhs_mentions(r, v) || tree_mentions(b, v),
        T::Let2(_, _, _, a, b) => a.contains(&v) || tree_mentions(b, v),
        T::Tail(r) => rhs_mentions(r, v),
        T::Ret(x) | T::Dup(x, _) | T::Drop(x, _) | T::If(x, _, _) | T::IsCtor(x, ..) | T::Cell(x, ..) if *x == v => true,
        T::Ret2(a, b) => *a == v || *b == v,
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => tree_mentions(b, v),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => tree_mentions(a, v) || tree_mentions(b, v),
        T::Ret(_) | T::Jump(_) | T::Fail => false,
    }
}

fn only_returned(c: V, t: &T) -> bool {
    match t {
        T::Ret(_) => true,
        T::Ret2(a, b) => *a != c && *b != c,
        T::Let(_, r, b) => !rhs_mentions(r, c) && only_returned(c, b),
        T::Let2(_, _, _, a, b) => !a.contains(&c) && only_returned(c, b),
        T::Tail(Rhs::Block(bt)) => only_returned(c, bt),
        T::Tail(r) => !rhs_mentions(r, c),
        T::Dup(x, b) | T::Drop(x, b) | T::Cell(x, _, _, b) => *x != c && only_returned(c, b),
        T::If(x, a, b) | T::IsCtor(x, _, _, _, a, b) => *x != c && only_returned(c, a) && only_returned(c, b),
        T::Join(_, jb, m) => only_returned(c, jb) && only_returned(c, m),
        T::Jump(_) | T::Fail => true,
    }
}

fn scan_exits(
    fi: usize,
    t: &T,
    local_imm: &mut HashMap<V, i64>,
    local_alloc: &mut HashMap<V, (u16, Vec<V>)>,
    used_allocs: &mut HashSet<V>,
    exits: &mut Vec<ExitKind>,
) -> bool {
    match t {
        T::Let(v, Rhs::Imm(n), b) => {
            local_imm.insert(*v, *n);
            let ok = scan_exits(fi, b, local_imm, local_alloc, used_allocs, exits);
            local_imm.remove(v);
            ok
        }
        T::Let(c, Rhs::Alloc(tag, fs), b) if *tag < RESERVED && (fs.len() == 1 || fs.len() == 2) && only_returned(*c, b) => {
            local_alloc.insert(*c, (*tag, fs.clone()));
            used_allocs.insert(*c);
            let ok = scan_exits(fi, b, local_imm, local_alloc, used_allocs, exits);
            local_alloc.remove(c);
            ok
        }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => {
            scan_exits(fi, b, local_imm, local_alloc, used_allocs, exits)
        }
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            scan_exits(fi, a, local_imm, local_alloc, used_allocs, exits)
                && scan_exits(fi, b, local_imm, local_alloc, used_allocs, exits)
        }
        T::Tail(Rhs::Call(g, _)) if *g == fi => true,
        T::Tail(Rhs::Block(bt)) => scan_exits(fi, bt, local_imm, local_alloc, used_allocs, exits),
        T::Tail(Rhs::Imm(n)) => {
            exits.push(ExitKind::Null(*n));
            true
        }
        T::Tail(Rhs::Alloc(tag, fs)) if *tag < RESERVED && (fs.len() == 1 || fs.len() == 2) => {
            exits.push(ExitKind::Alloc(*tag, fs.clone()));
            true
        }
        T::Ret(x) => {
            if let Some((tag, fs)) = local_alloc.get(x) {
                exits.push(ExitKind::Alloc(*tag, fs.clone()));
                true
            } else if let Some(&n) = local_imm.get(x) {
                exits.push(ExitKind::Null(n));
                true
            } else {
                false
            }
        }
        T::Jump(_) | T::Fail => true,
        T::Tail(_) | T::Ret2(..) => false,
    }
}

fn analyze_ret_shape(fi: usize, f: &Func, repr: &Repr) -> Option<(RetShape, HashSet<V>)> {
    if f.closure || f.ret2 || f.name == "pursc_main" {
        return None;
    }
    let mut local_imm = HashMap::new();
    let mut local_alloc = HashMap::new();
    let mut used_allocs = HashSet::new();
    let mut exits = Vec::new();
    if !scan_exits(fi, &f.body, &mut local_imm, &mut local_alloc, &mut used_allocs, &mut exits) || exits.is_empty() {
        return None;
    }
    let mut nulls = BTreeSet::new();
    let mut alloc_shapes = BTreeSet::new();
    for e in &exits {
        match e {
            ExitKind::Null(n) => { nulls.insert(*n); }
            ExitKind::Alloc(tag, fs) => { alloc_shapes.insert((*tag, fs.len())); }
        }
    }
    let shape = match (nulls.len(), alloc_shapes.len()) {
        (1, 1) => {
            let null_imm = *nulls.iter().next().unwrap();
            let (just_tag, ar) = *alloc_shapes.iter().next().unwrap();
            if ar != 1 || null_imm < 1 || (null_imm & 1) == 0 || ((null_imm as u64) >> 1) >= RESERVED as u64 {
                return None;
            }
            let raw_payload = exits.iter().all(|e| match e {
                ExitKind::Null(_) => true,
                ExitKind::Alloc(_, fs) => repr.raw.contains(&fs[0]),
            });
            RetShape::Maybe { null_imm, just_tag, raw_payload }
        }
        (0, 1) => {
            let (tag, ar) = *alloc_shapes.iter().next().unwrap();
            if ar != 2 {
                return None;
            }
            RetShape::Tuple { tag }
        }
        (0, 2) => {
            let mut it = alloc_shapes.iter().copied();
            let (t0, a0) = it.next().unwrap();
            let (t1, a1) = it.next().unwrap();
            if a0 != 1 || a1 != 1 {
                return None;
            }
            RetShape::Either { tag0: t0, tag1: t1 }
        }
        _ => return None,
    };
    Some((shape, used_allocs))
}

fn is_non_escaping(v: V, t: &T, shape: RetShape) -> bool {
    match t {
        T::Let(_, r, b) => {
            let r_ok = match r {
                Rhs::Field(x, i, _) if *x == v => *i < shape.arity(),
                Rhs::Block(bt) => is_non_escaping(v, bt, shape),
                other => !rhs_mentions(other, v),
            };
            r_ok && is_non_escaping(v, b, shape)
        }
        T::Let2(_, _, _, a, b) => !a.contains(&v) && is_non_escaping(v, b, shape),
        T::Tail(Rhs::Block(bt)) => is_non_escaping(v, bt, shape),
        T::Tail(Rhs::Field(x, i, _)) if *x == v => *i < shape.arity(),
        T::Tail(r) => !rhs_mentions(r, v),
        T::Ret(x) => *x != v,
        T::Ret2(a, b) => *a != v && *b != v,
        T::Dup(x, b) | T::Drop(x, b) => *x != v && is_non_escaping(v, b, shape),
        T::If(c, a, b) => *c != v && is_non_escaping(v, a, shape) && is_non_escaping(v, b, shape),
        T::IsCtor(x, tag, nf, _, a, b) => {
            let test_ok = if *x == v {
                match shape {
                    RetShape::Maybe { null_imm, just_tag, .. } => {
                        (*nf == 0 && imm(*tag as i64) == null_imm) || (*nf == 1 && *tag == just_tag)
                    }
                    RetShape::Tuple { tag: t } => *nf == 2 && *tag == t,
                    RetShape::Either { tag0, tag1 } => *nf == 1 && (*tag == tag0 || *tag == tag1),
                }
            } else {
                true
            };
            test_ok && is_non_escaping(v, a, shape) && is_non_escaping(v, b, shape)
        }
        T::Cell(x, tag, nf, b) => {
            let cell_ok = *x != v || match shape {
                RetShape::Maybe { just_tag, .. } => *tag == just_tag && *nf == 1,
                RetShape::Tuple { tag: t } => *tag == t && *nf == 2,
                RetShape::Either { tag0, tag1 } => (*tag == tag0 || *tag == tag1) && *nf == 1,
            };
            cell_ok && is_non_escaping(v, b, shape)
        }
        T::Join(_, jb, m) => is_non_escaping(v, jb, shape) && is_non_escaping(v, m, shape),
        T::Jump(_) | T::Fail => true,
    }
}

fn find_non_escaping_call(t: &T, fi: usize, shape: RetShape) -> bool {
    match t {
        T::Let(v, Rhs::Call(g, _), b) if *g == fi => {
            is_non_escaping(*v, b, shape) || find_non_escaping_call(b, fi, shape)
        }
        T::Let(_, r, b) => {
            let in_r = match r {
                Rhs::Block(bt) => find_non_escaping_call(bt, fi, shape),
                _ => false,
            };
            in_r || find_non_escaping_call(b, fi, shape)
        }
        T::Tail(Rhs::Block(bt)) => find_non_escaping_call(bt, fi, shape),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) | T::Let2(_, _, _, _, b) => {
            find_non_escaping_call(b, fi, shape)
        }
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            find_non_escaping_call(a, fi, shape) || find_non_escaping_call(b, fi, shape)
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}

fn fresh_v(nvars: &mut V) -> V {
    *nvars += 1;
    *nvars
}

fn emit_null_ret2(shape: RetShape, nvars: &mut V) -> T {
    let raw_payload = matches!(shape, RetShape::Maybe { raw_payload: true, .. });
    let t = fresh_v(nvars);
    let u = fresh_v(nvars);
    let dummy = if raw_payload { Rhs::Int(0) } else { Rhs::Imm(UNIT) };
    T::Let(t, Rhs::Imm(FALSE), bx(T::Let(u, dummy, bx(T::Ret2(t, u)))))
}

fn emit_alloc_ret2(shape: RetShape, tag: u16, fs: Vec<V>, nvars: &mut V) -> T {
    match shape {
        RetShape::Maybe { .. } => {
            let t = fresh_v(nvars);
            T::Let(t, Rhs::Imm(TRUE), bx(T::Ret2(t, fs[0])))
        }
        RetShape::Tuple { .. } => T::Ret2(fs[0], fs[1]),
        RetShape::Either { tag0, .. } => {
            let t = fresh_v(nvars);
            let flag = if tag == tag0 { FALSE } else { TRUE };
            T::Let(t, Rhs::Imm(flag), bx(T::Ret2(t, fs[0])))
        }
    }
}

fn rewrite_worker_body(
    t: T,
    fi: usize,
    wi: usize,
    shape: RetShape,
    unboxed_allocs: &HashSet<V>,
    local_alloc: &mut HashMap<V, (u16, Vec<V>)>,
    nvars: &mut V,
) -> T {
    match t {
        T::Let(c, Rhs::Alloc(tag, fs), b) if unboxed_allocs.contains(&c) => {
            local_alloc.insert(c, (tag, fs));
            let b2 = rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars);
            local_alloc.remove(&c);
            b2
        }
        T::Let(v, r, b) => T::Let(v, r, bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars))),
        T::Let2(v0, v1, g, a, b) => {
            T::Let2(v0, v1, g, a, bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars)))
        }
        T::Dup(v, b) => T::Dup(v, bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars))),
        T::Drop(v, b) => T::Drop(v, bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars))),
        T::Cell(x, tag, nf, b) => T::Cell(x, tag, nf, bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars))),
        T::If(c, a, b) => T::If(
            c,
            bx(rewrite_worker_body(*a, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
            bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
        ),
        T::IsCtor(x, tag, nf, sole, a, b) => T::IsCtor(
            x,
            tag,
            nf,
            sole,
            bx(rewrite_worker_body(*a, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
            bx(rewrite_worker_body(*b, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
        ),
        T::Join(j, jb, m) => T::Join(
            j,
            bx(rewrite_worker_body(*jb, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
            bx(rewrite_worker_body(*m, fi, wi, shape, unboxed_allocs, local_alloc, nvars)),
        ),
        T::Tail(Rhs::Block(bt)) => rewrite_worker_body(*bt, fi, wi, shape, unboxed_allocs, local_alloc, nvars),
        T::Tail(Rhs::Call(g, args)) if g == fi => T::Tail(Rhs::Call(wi, args)),
        T::Tail(Rhs::Imm(_)) => emit_null_ret2(shape, nvars),
        T::Tail(Rhs::Alloc(tag, fs)) => emit_alloc_ret2(shape, tag, fs, nvars),
        T::Ret(x) => match local_alloc.get(&x).cloned() {
            Some((tag, fs)) => emit_alloc_ret2(shape, tag, fs, nvars),
            None => emit_null_ret2(shape, nvars),
        },
        other => other,
    }
}

fn rewrite_ret_calls(
    t: T,
    workers: &HashMap<usize, (usize, RetShape)>,
    virt_rets: &mut HashMap<V, (RetShape, V, V)>,
    subst: &mut HashMap<V, V>,
    nvars: &mut V,
) -> T {
    match t {
        T::Let(v, Rhs::Field(x, i, sh), b) => {
            let sx = sub_var(subst, x);
            if let Some(&(shape, r0, r1)) = virt_rets.get(&sx) {
                subst.insert(v, shape.field_var(r0, r1, i));
                let out = rewrite_ret_calls(*b, workers, virt_rets, subst, nvars);
                subst.remove(&v);
                return out;
            }
            T::Let(v, Rhs::Field(sx, i, sh), bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars)))
        }
        T::Let(v, Rhs::Call(fi, args), b) if workers.contains_key(&fi) && is_non_escaping(v, &b, workers[&fi].1) => {
            let (wi, shape) = workers[&fi];
            let args2 = args.into_iter().map(|a| sub_var(subst, a)).collect();
            let (r0, r1) = (fresh_v(nvars), fresh_v(nvars));
            virt_rets.insert(v, (shape, r0, r1));
            let b2 = rewrite_ret_calls(*b, workers, virt_rets, subst, nvars);
            virt_rets.remove(&v);
            T::Let2(r0, r1, wi, args2, bx(b2))
        }
        T::Let(v, r, b) => {
            let r2 = match r {
                Rhs::Block(bt) => Rhs::Block(bx(rewrite_ret_calls(*bt, workers, virt_rets, subst, nvars))),
                other => Rewriter::map_rhs_vars(other, |x| sub_var(subst, x)),
            };
            T::Let(v, r2, bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars)))
        }
        T::Let2(v0, v1, g, args, b) => {
            let args2 = args.into_iter().map(|x| sub_var(subst, x)).collect();
            T::Let2(v0, v1, g, args2, bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars)))
        }
        T::Tail(Rhs::Block(bt)) => T::Tail(Rhs::Block(bx(rewrite_ret_calls(*bt, workers, virt_rets, subst, nvars)))),
        T::Tail(Rhs::Field(x, i, sh)) => {
            let sx = sub_var(subst, x);
            if let Some(&(shape, r0, r1)) = virt_rets.get(&sx) {
                return T::Ret(shape.field_var(r0, r1, i));
            }
            T::Tail(Rhs::Field(sx, i, sh))
        }
        T::Tail(r) => T::Tail(Rewriter::map_rhs_vars(r, |x| sub_var(subst, x))),
        T::Ret(x) => T::Ret(sub_var(subst, x)),
        T::Ret2(a, b) => T::Ret2(sub_var(subst, a), sub_var(subst, b)),
        T::Dup(x, b) => T::Dup(sub_var(subst, x), bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars))),
        T::Drop(x, b) => T::Drop(sub_var(subst, x), bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars))),
        T::If(c, a, b) => T::If(
            sub_var(subst, c),
            bx(rewrite_ret_calls(*a, workers, virt_rets, subst, nvars)),
            bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars)),
        ),
        T::IsCtor(x, tag, nf, sole, a, b) => {
            let sx = sub_var(subst, x);
            let a2 = rewrite_ret_calls(*a, workers, virt_rets, subst, nvars);
            let b2 = rewrite_ret_calls(*b, workers, virt_rets, subst, nvars);
            if let Some(&(shape, r0, _)) = virt_rets.get(&sx) {
                return match shape {
                    RetShape::Maybe { null_imm, .. } if nf == 0 && imm(tag as i64) == null_imm => T::If(r0, bx(b2), bx(a2)),
                    RetShape::Maybe { .. } => T::If(r0, bx(a2), bx(b2)),
                    RetShape::Tuple { .. } => a2,
                    RetShape::Either { tag0, .. } if tag == tag0 => T::If(r0, bx(b2), bx(a2)),
                    RetShape::Either { .. } => T::If(r0, bx(a2), bx(b2)),
                };
            }
            T::IsCtor(sx, tag, nf, sole, bx(a2), bx(b2))
        }
        T::Cell(x, tag, nf, b) => {
            let sx = sub_var(subst, x);
            if virt_rets.contains_key(&sx) {
                return rewrite_ret_calls(*b, workers, virt_rets, subst, nvars);
            }
            T::Cell(sx, tag, nf, bx(rewrite_ret_calls(*b, workers, virt_rets, subst, nvars)))
        }
        T::Join(j, jb, m) => T::Join(
            j,
            bx(rewrite_ret_calls(*jb, workers, virt_rets, subst, nvars)),
            bx(rewrite_ret_calls(*m, workers, virt_rets, subst, nvars)),
        ),
        T::Jump(j) => T::Jump(j),
        T::Fail => T::Fail,
    }
}

fn unbox_returns(prog: &mut Program, repr: &Repr) -> bool {
    let orig_len = prog.funcs.len();
    let mut candidates = Vec::new();
    for fi in 0..orig_len {
        let Some((shape, unboxed_allocs)) = analyze_ret_shape(fi, &prog.funcs[fi], repr) else {
            continue;
        };
        if prog.funcs.iter().any(|caller| find_non_escaping_call(&caller.body, fi, shape)) {
            candidates.push((fi, shape, unboxed_allocs));
        }
    }
    if candidates.is_empty() {
        return false;
    }

    let mut nvars = prog.nvars;
    let mut workers: HashMap<usize, (usize, RetShape)> = HashMap::with_capacity(candidates.len());
    let mut wrappers: HashSet<usize> = HashSet::with_capacity(candidates.len());

    for (fi, shape, unboxed_allocs) in candidates {
        let wi = prog.funcs.len();
        let orig_name = prog.funcs[fi].name.clone();
        let orig_params = prog.funcs[fi].params.clone();
        let orig_body = std::mem::replace(&mut prog.funcs[fi].body, T::Fail);

        let mut local_alloc = HashMap::new();
        let worker_body = rewrite_worker_body(orig_body, fi, wi, shape, &unboxed_allocs, &mut local_alloc, &mut nvars);
        prog.funcs.push(Func {
            name: format!("{orig_name}$unboxed"),
            params: orig_params.clone(),
            body: worker_body,
            closure: false,
            ret2: true,
        });

        let w_params: Vec<V> = orig_params.iter().map(|_| fresh_v(&mut nvars)).collect();
        let wrapper_body = match shape {
            RetShape::Maybe { null_imm, just_tag, .. } => {
                let (has, val, z) = (fresh_v(&mut nvars), fresh_v(&mut nvars), fresh_v(&mut nvars));
                T::Let2(
                    has,
                    val,
                    wi,
                    w_params.clone(),
                    bx(T::If(
                        has,
                        bx(T::Tail(Rhs::Alloc(just_tag, vec![val]))),
                        bx(T::Let(z, Rhs::Imm(null_imm), bx(T::Ret(z)))),
                    )),
                )
            }
            RetShape::Tuple { tag } => {
                let (f0, f1) = (fresh_v(&mut nvars), fresh_v(&mut nvars));
                T::Let2(f0, f1, wi, w_params.clone(), bx(T::Tail(Rhs::Alloc(tag, vec![f0, f1]))))
            }
            RetShape::Either { tag0, tag1 } => {
                let (is1, val) = (fresh_v(&mut nvars), fresh_v(&mut nvars));
                T::Let2(
                    is1,
                    val,
                    wi,
                    w_params.clone(),
                    bx(T::If(
                        is1,
                        bx(T::Tail(Rhs::Alloc(tag1, vec![val]))),
                        bx(T::Tail(Rhs::Alloc(tag0, vec![val]))),
                    )),
                )
            }
        };
        prog.funcs[fi] = Func {
            name: orig_name,
            params: w_params,
            body: wrapper_body,
            closure: false,
            ret2: false,
        };
        workers.insert(fi, (wi, shape));
        wrappers.insert(fi);
    }

    for (idx, f) in prog.funcs.iter_mut().enumerate() {
        if wrappers.contains(&idx) {
            continue;
        }
        let body = std::mem::replace(&mut f.body, T::Fail);
        let mut virt_rets = HashMap::new();
        let mut subst = HashMap::new();
        f.body = rewrite_ret_calls(body, &workers, &mut virt_rets, &mut subst, &mut nvars);
    }

    prog.nvars = nvars;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repr;

    #[test]
    fn unboxes_monomorphic_record_loop_and_materializes_on_exit() {
        // f(n=1, p=2): if n == 0 then Ret(p)
        // else let x = Select(p, 129); p2 = Copy(p); p3 = Set(p2, 129, x); Tail(Call(0, [n, p3]))
        let body = T::If(
            1,
            bx(T::Ret(2)),
            bx(T::Let(
                3,
                Rhs::Select(2, 129),
                bx(T::Let(
                    4,
                    Rhs::Copy(2),
                    bx(T::Let(
                        5,
                        Rhs::Set(4, 129, 3),
                        bx(T::Tail(Rhs::Call(0, vec![1, 5]))),
                    )),
                )),
            )),
        );
        // main builds a { x: 10, y: 20 } so Repr sees sorted shape [129, 131] for param 2.
        let main_body = T::Let(
            6,
            Rhs::Imm(129),
            bx(T::Let(
                7,
                Rhs::Imm(131),
                bx(T::Let(
                    8,
                    Rhs::Int(10),
                    bx(T::Let(
                        9,
                        Rhs::Int(20),
                        bx(T::Let(
                            10,
                            Rhs::Alloc(REC, vec![6, 8, 7, 9]),
                            bx(T::Tail(Rhs::Call(0, vec![8, 10]))),
                        )),
                    )),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "loop".into(), params: vec![1, 2], body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let repr = repr::analyze(&prog);
        let (out, changed) = run(prog, &repr);
        assert!(changed);
        assert_eq!(out.funcs.len(), 3);
        let wrapper_s = format!("{:?}", out.funcs[0].body);
        assert!(wrapper_s.contains("Call(2,"), "Wrapper should tail-call worker: {wrapper_s}");
        assert!(wrapper_s.contains("Select("), "Wrapper should load fields: {wrapper_s}");
        let worker_s = format!("{:?}", out.funcs[2].body);
        assert!(!worker_s.contains("Copy(") && !worker_s.contains("Set("), "Worker loop should drop Copy/Set: {worker_s}");
        assert!(worker_s.contains("Alloc(65534"), "Worker exit should materialize record: {worker_s}");
        assert!(worker_s.contains("Call(2,"), "Worker self-tail should call worker 2: {worker_s}");
    }

    #[test]
    fn rejects_loop_where_virtual_record_escapes_before_tail_call() {
        let body = T::Let(
            3,
            Rhs::Print(2),
            bx(T::Tail(Rhs::Call(0, vec![1, 2]))),
        );
        let main_body = T::Let(
            6,
            Rhs::Imm(129),
            bx(T::Let(
                8,
                Rhs::Int(10),
                bx(T::Let(
                    10,
                    Rhs::Alloc(REC, vec![6, 8]),
                    bx(T::Tail(Rhs::Call(0, vec![8, 10]))),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "loop".into(), params: vec![1, 2], body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let repr = repr::analyze(&prog);
        let (out, changed) = run(prog, &repr);
        assert!(!changed);
        assert_eq!(out.funcs.len(), 2);
    }

    #[test]
    fn unboxes_maybe_tuple_and_either_returns() {
        let f_maybe = T::If(
            1,
            bx(T::Let(3, Rhs::Imm(1), bx(T::Ret(3)))),
            bx(T::Tail(Rhs::Alloc(1, vec![1]))),
        );
        let f_tuple = T::Tail(Rhs::Alloc(0, vec![4, 5]));
        let f_either = T::If(
            6,
            bx(T::Tail(Rhs::Alloc(0, vec![7]))),
            bx(T::Tail(Rhs::Alloc(1, vec![8]))),
        );
        let tuple_br = T::Let(
            20,
            Rhs::Call(1, vec![10, 12]),
            bx(T::Cell(
                20,
                0,
                2,
                bx(T::Let(
                    21,
                    Rhs::Field(20, 0, Some((0, 2))),
                    bx(T::Let(
                        22,
                        Rhs::Field(20, 1, Some((0, 2))),
                        bx(T::Let(23, Rhs::Prim(Op::Add, vec![21, 22]), bx(T::Ret(23)))),
                    )),
                )),
            )),
        );
        let either_br = T::Let(
            24,
            Rhs::Field(15, 0, Some((1, 1))),
            bx(T::Let(
                25,
                Rhs::Call(2, vec![10, 24, 12]),
                bx(T::IsCtor(
                    25,
                    0,
                    1,
                    false,
                    bx(T::Cell(25, 0, 1, bx(T::Let(26, Rhs::Field(25, 0, Some((0, 1))), bx(T::Ret(26)))))),
                    bx(T::Cell(25, 1, 1, bx(T::Let(27, Rhs::Field(25, 0, Some((1, 1))), bx(T::Ret(27)))))),
                )),
            )),
        );
        let caller_body = T::Let(
            15,
            Rhs::Call(0, vec![10, 11]),
            bx(T::IsCtor(
                15,
                0,
                0,
                false,
                bx(tuple_br),
                bx(T::Cell(15, 1, 1, bx(either_br))),
            )),
        );
        let esc_body = T::Tail(Rhs::Call(0, vec![30, 31]));
        let prog = Program {
            funcs: vec![
                Func { name: "f_maybe".into(), params: vec![1, 2], body: f_maybe, closure: false, ret2: false },
                Func { name: "f_tuple".into(), params: vec![4, 5], body: f_tuple, closure: false, ret2: false },
                Func { name: "f_either".into(), params: vec![6, 7, 8], body: f_either, closure: false, ret2: false },
                Func { name: "caller".into(), params: vec![10, 11, 12], body: caller_body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![30, 31], body: esc_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 31,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let repr = repr::analyze(&prog);
        let (out, changed) = run(prog, &repr);
        assert!(changed);
        assert_eq!(out.funcs.len(), 8);
        assert!(out.funcs[5].ret2 && out.funcs[6].ret2 && out.funcs[7].ret2);
        assert!(!out.funcs[0].ret2 && format!("{:?}", out.funcs[0].body).contains("Let2("));
        let caller_s = format!("{:?}", out.funcs[3].body);
        assert!(!caller_s.contains("IsCtor(") && !caller_s.contains("Field("), "caller should destructure Let2 directly: {caller_s}");
        assert!(caller_s.matches("Let2(").count() == 3, "Expected 3 unboxed Let2 calls: {caller_s}");
    }
}
