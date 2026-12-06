//! Loop-carried monomorphic record unboxing (worker/wrapper): keeps a loop's monomorphic record
//! parameter in field variables across self-tail calls and materializes the record only on exit paths.
use crate::ir::*;
use crate::repr::Repr;
use std::collections::HashMap;

const MAX_FIELDS: usize = 8;
const MAX_WORKER_PARAMS: usize = 12;

pub fn run(mut prog: Program, repr: &Repr) -> (Program, bool) {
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
            };
            prog.funcs.push(worker);
            changed = true;
            break;
        }
    }

    prog.nvars = nvars;
    (prog, changed)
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
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_imms(b, out),
        T::Tail(Rhs::Block(bt)) => collect_imms(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_imms(a, out);
            collect_imms(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
    }
}

fn has_jump(t: &T, target: Jn) -> bool {
    match t {
        T::Jump(j) => *j == target,
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => has_jump(b, target),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            has_jump(a, target) || has_jump(b, target)
        }
        T::Tail(_) | T::Ret(_) | T::Fail => false,
    }
}

#[derive(Clone)]
struct Env {
    virt: HashMap<V, Vec<V>>,
    subst: HashMap<V, V>,
}

impl Env {
    fn sub(&self, mut v: V) -> V {
        while let Some(&w) = self.subst.get(&v) {
            if w == v {
                break;
            }
            v = w;
        }
        v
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
                Func { name: "loop".into(), params: vec![1, 2], body, closure: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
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
                Func { name: "loop".into(), params: vec![1, 2], body, closure: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
        };
        let repr = repr::analyze(&prog);
        let (out, changed) = run(prog, &repr);
        assert!(!changed);
        assert_eq!(out.funcs.len(), 2);
    }
}
