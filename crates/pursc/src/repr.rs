//! Representation analysis: which values are always immediates (Int, Boolean, nullary constructors), so
//! reference counting can skip them, which are always Ints, so codegen can keep them untagged, and which
//! records have a single monomorphic sorted layout or scalar-only fields.
use crate::ir::*;
use std::collections::{HashMap, HashSet};

/// Scalar variables, Int variables, constructor fields as (tag, arity, index), per function whether
/// its result is an Int, record scalar labels, and monomorphic record shapes.
#[derive(Default)]
pub struct Repr {
    pub vars: HashSet<V>,
    pub raw: HashSet<V>,
    pub fields: HashSet<(u16, u16, u16)>,
    pub field_raw: HashSet<(u16, u16, u16)>,
    pub field_num: HashSet<(u16, u16, u16)>,
    pub ret_raw: Vec<bool>,
    pub rec_scalar: HashSet<i64>,
    pub rec_raw: HashSet<i64>,
    pub rec_num: HashSet<i64>,
    pub rec_shapes: Vec<Vec<i64>>,
    pub rec_shape: HashMap<V, usize>,
    /// `Ref`/`STRef` variables whose slot only ever holds scalar values (never heap pointers).
    pub ref_scalar: HashSet<V>,
    /// Scalar Number variables: they hold the f64 bits, never a boxed cell (see `analyze`).
    pub num_raw: HashSet<V>,
    pub ret_num: Vec<bool>,
    pub ret2_raw: Vec<[bool; 2]>,
    /// Bits of the Number literal statics.
    pub num_statics: HashMap<usize, i64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key { Var(V), Ret(usize), Ret2(usize, u8), Fld(u16, u16, u16), RecFld(i64), RefVal(V), RefRet(usize) }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape { Unset, One(usize), Top }

fn join_shape(a: Shape, b: Shape) -> Shape {
    match (a, b) {
        (Shape::Unset, x) | (x, Shape::Unset) => x,
        (Shape::One(x), Shape::One(y)) if x == y => Shape::One(x),
        _ => Shape::Top,
    }
}

/// Tags from this value up belong to the runtime and the reserved cell kinds, never to a constructor.
const RESERVED: u16 = 0xFF00;
/// Constructors that the runtime builds itself (`Left`, `Right` of Aff's `attempt`), so their fields are unknown.
const RUNTIME_SHAPES: [(u16, u16); 2] = [(0, 1), (1, 1)];

fn rec_label_ok(k: i64) -> bool { k > 0 && ((k as u64) >> 1) < 4096 }

#[derive(Default)]
struct Graph {
    ids: HashMap<Key, usize>,
    succ: Vec<Vec<usize>>,
    shape_succ: Vec<Vec<usize>>,
    pointers: Vec<usize>,
    immediates: Vec<usize>,
    ints: Vec<usize>,
    shape_seeds: Vec<(usize, Shape)>,
    imm_vals: HashMap<V, i64>,
    shape_map: HashMap<Vec<i64>, usize>,
    shapes: Vec<Vec<i64>>,
    static_shapes: Vec<Option<usize>>,
    disable_rec_scalar: bool,
    unbox_ctors: bool,
    parent: Vec<usize>,
    num_roots: Vec<usize>,
    bads: Vec<usize>,
    forbidden: HashSet<V>,
}

fn num_static(p: &Program, si: usize) -> Option<i64> {
    match &p.statics[si] {
        Static::Cell(NUM, ws) => match ws.as_slice() {
            [SVal::Imm(bits)] => Some(*bits),
            _ => None,
        },
        _ => None,
    }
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

pub fn analyze(p: &Program) -> Repr {
    let mut g = Graph { unbox_ctors: p.user_exts.is_empty(), ..Graph::default() };
    for f in &p.funcs {
        collect_imms(&f.body, &mut g.imm_vals);
    }
    for &(_, l) in crate::registry::label::ALL {
        g.pointer_src(Key::RecFld(l as i64));
    }
    if let Some(b) = p.box_label {
        g.pointer_src(Key::RecFld(b));
    }
    g.static_shapes = vec![None; p.statics.len()];
    for (si, s) in p.statics.iter().enumerate() {
        let Static::Cell(tag, ws) = s else { continue };
        if *tag == REC {
            if ws.len() % 2 == 0 && ws.chunks_exact(2).all(|c| matches!(c[0], SVal::Imm(_))) {
                let mut labels = Vec::with_capacity(ws.len() / 2);
                for c in ws.chunks_exact(2) {
                    let SVal::Imm(k) = c[0] else { unreachable!() };
                    labels.push(k);
                    match c[1] {
                        SVal::Int(_) => g.int_src(Key::RecFld(k)),
                        SVal::Imm(_) => g.imm_src(Key::RecFld(k)),
                        SVal::Ref(j) if num_static(p, j).is_some() => g.num_root_src(Key::RecFld(k)),
                        _ => g.pointer_src(Key::RecFld(k)),
                    }
                    if !rec_label_ok(k) { g.pointer_src(Key::RecFld(k)); }
                }
                if labels.windows(2).all(|w| w[0] < w[1]) {
                    g.static_shapes[si] = Some(g.intern_shape(labels));
                }
            }
            continue;
        }
        if *tag >= RESERVED { continue }
        for (i, w) in ws.iter().enumerate() {
            let k = Key::Fld(*tag, ws.len() as u16, i as u16);
            if g.unbox_ctors && *tag < 16 && ws.len() < 16 {
                match *w {
                    SVal::Int(_) => g.int_src(k),
                    SVal::Imm(_) => g.imm_src(k),
                    SVal::Ref(j) if num_static(p, j).is_some() => g.num_root_src(k),
                    _ => g.pointer_src(k),
                }
            } else if matches!(w, SVal::Imm(_) | SVal::Int(_)) {
                g.imm_src(k);
            } else {
                g.pointer_src(k);
            }
            g.shape_top(k);
        }
    }
    for (t, n) in RUNTIME_SHAPES {
        for i in 0..n {
            g.pointer_src(Key::Fld(t, n, i));
            g.shape_top(Key::Fld(t, n, i));
        }
    }
    for (i, f) in p.funcs.iter().enumerate() {
        for &v in &f.params {
            g.id(Key::Var(v));
            if f.closure {
                g.pointer_src(Key::Var(v));
                g.shape_top(Key::Var(v));
                g.poison_ref(v);
            }
        }
        if f.closure {
            g.imm_src(Key::Ret(i));
            g.pointer_src(Key::RefRet(i));
        }
        g.walk(&f.body, Key::Ret(i), f.ret2.then_some(i), p);
    }
    for f in &p.funcs { scan_uses(&f.body, &mut g) }
    if g.disable_rec_scalar {
        let rec_keys: Vec<Key> = g.ids.keys().copied().filter(|k| matches!(k, Key::RecFld(_))).collect();
        for k in rec_keys { g.pointer_src(k); }
    }
    let n = g.succ.len();
    let roots: Vec<usize> = (0..n).map(|i| g.find(i)).collect();
    let mut num_root = vec![false; n];
    let mut bad_root = vec![false; n];
    for &i in &g.num_roots { num_root[roots[i]] = true }
    for &i in &g.bads { bad_root[roots[i]] = true }
    for (&k, &i) in &g.ids {
        if let Key::Var(v) = k { if g.forbidden.contains(&v) { bad_root[roots[i]] = true } }
    }
    let num_ok = |i: usize| num_root[roots[i]] && !bad_root[roots[i]];
    let pointer = spread(&g.succ, &g.pointers);
    let imm = spread(&g.succ, &g.immediates);
    let int = spread(&g.succ, &g.ints);
    let shapes = spread_shapes(&g.shape_succ, &g.shape_seeds);
    let is_int = |k: Key| g.ids.get(&k).is_some_and(|&i| !pointer[i] && !imm[i] && int[i]);
    let mut r = Repr {
        ret_raw: (0..p.funcs.len()).map(|i| is_int(Key::Ret(i))).collect(),
        ret_num: (0..p.funcs.len()).map(|i| g.ids.get(&Key::Ret(i)).is_some_and(|&j| num_ok(j))).collect(),
        ret2_raw: (0..p.funcs.len()).map(|i| [is_int(Key::Ret2(i, 0)), is_int(Key::Ret2(i, 1))]).collect(),
        num_statics: (0..p.statics.len()).filter_map(|si| num_static(p, si).map(|b| (si, b))).collect(),
        rec_shapes: g.shapes,
        ..Repr::default()
    };
    for (&k, &i) in &g.ids {
        match k {
            Key::Var(v) => {
                if num_ok(i) {
                    r.vars.insert(v);
                    r.num_raw.insert(v);
                } else if !pointer[i] {
                    r.vars.insert(v);
                }
                if is_int(k) { r.raw.insert(v); }
                if let Shape::One(sid) = shapes[i] { r.rec_shape.insert(v, sid); }
            }
            Key::Fld(t, n, f) => {
                if g.unbox_ctors && t < 16 && n < 16 && num_ok(i) {
                    r.fields.insert((t, n, f));
                    r.field_num.insert((t, n, f));
                } else if !pointer[i] {
                    r.fields.insert((t, n, f));
                    if g.unbox_ctors && t < 16 && n < 16 && is_int(k) {
                        r.field_raw.insert((t, n, f));
                    }
                }
            }
            Key::RecFld(l) => {
                if !g.disable_rec_scalar && rec_label_ok(l) && num_ok(i) {
                    r.rec_scalar.insert(l);
                    r.rec_num.insert(l);
                } else if !pointer[i] {
                    r.rec_scalar.insert(l);
                    if !g.disable_rec_scalar && rec_label_ok(l) && is_int(k) {
                        r.rec_raw.insert(l);
                    }
                }
            }
            Key::RefVal(v) => { if !pointer[i] { r.ref_scalar.insert(v); } }
            Key::Ret(_) | Key::Ret2(..) | Key::RefRet(_) => {}
        }
    }
    r
}

/// Nodes reachable from `seeds` along the edges.
fn spread(succ: &[Vec<usize>], seeds: &[usize]) -> Vec<bool> {
    let mut marked = vec![false; succ.len()];
    let mut stack: Vec<usize> = seeds.to_vec();
    for &s in seeds { marked[s] = true }
    while let Some(n) = stack.pop() {
        for &m in &succ[n] { if !marked[m] { marked[m] = true; stack.push(m) } }
    }
    marked
}

fn spread_shapes(succ: &[Vec<usize>], seeds: &[(usize, Shape)]) -> Vec<Shape> {
    let mut state = vec![Shape::Unset; succ.len()];
    let mut stack = vec![];
    for &(id, s) in seeds {
        let next = join_shape(state[id], s);
        if next != state[id] {
            state[id] = next;
            stack.push(id);
        }
    }
    while let Some(n) = stack.pop() {
        let sn = state[n];
        for &m in &succ[n] {
            let next = join_shape(state[m], sn);
            if next != state[m] {
                state[m] = next;
                stack.push(m);
            }
        }
    }
    state
}

impl Graph {
    fn id(&mut self, k: Key) -> usize {
        if let Some(&i) = self.ids.get(&k) { return i }
        let i = self.succ.len();
        self.ids.insert(k, i);
        self.succ.push(vec![]);
        self.shape_succ.push(vec![]);
        self.parent.push(i);
        i
    }

    fn edge(&mut self, from: Key, to: Key) {
        let f = self.id(from);
        let t = self.id(to);
        self.succ[f].push(t);
    }

    fn ref_key(k: Key) -> Option<Key> {
        match k {
            Key::Var(v) => Some(Key::RefVal(v)),
            Key::Ret(f) => Some(Key::RefRet(f)),
            _ => None,
        }
    }

    fn ref_alias(&mut self, a: Key, b: Key) {
        self.edge(a, b);
        self.edge(b, a);
    }

    fn poison_ref(&mut self, v: V) {
        self.pointer_src(Key::RefVal(v));
    }

    fn poison_ref_key(&mut self, dest: Key) {
        if let Some(rk) = Self::ref_key(dest) {
            self.pointer_src(rk);
        }
    }

    fn shape_edge(&mut self, from: Key, to: Key) {
        let f = self.id(from);
        let t = self.id(to);
        self.shape_succ[f].push(t);
    }

    fn edge_both(&mut self, from: Key, to: Key) {
        let f = self.id(from);
        let t = self.id(to);
        self.succ[f].push(t);
        self.shape_succ[f].push(t);
        self.union(f, t);
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb { self.parent[ra] = rb }
    }

    /// A pointer: not scalar, so not Int either.
    fn pointer_src(&mut self, k: Key) {
        let i = self.id(k);
        self.pointers.push(i);
        self.immediates.push(i);
        self.bads.push(i);
    }

    /// An immediate that is not an Int: a Boolean, a nullary constructor or unit.
    fn imm_src(&mut self, k: Key) {
        let i = self.id(k);
        self.immediates.push(i);
        self.bads.push(i);
    }

    fn int_src(&mut self, k: Key) {
        let i = self.id(k);
        self.ints.push(i);
        self.bads.push(i);
    }

    /// A Number that is either a raw f64 or a boxed cell: boxed unless its whole class is num-raw.
    fn num_root_src(&mut self, k: Key) {
        let i = self.id(k);
        self.pointers.push(i);
        self.num_roots.push(i);
    }

    fn shape_top(&mut self, k: Key) {
        let i = self.id(k);
        self.shape_seeds.push((i, Shape::Top));
    }

    fn shape_one(&mut self, k: Key, sid: usize) {
        let i = self.id(k);
        self.shape_seeds.push((i, Shape::One(sid)));
    }

    fn intern_shape(&mut self, labels: Vec<i64>) -> usize {
        if let Some(&id) = self.shape_map.get(&labels) { return id }
        let id = self.shapes.len();
        self.shape_map.insert(labels.clone(), id);
        self.shapes.push(labels);
        id
    }

    fn walk(&mut self, t: &T, dest: Key, ret2_fn: Option<usize>, p: &Program) {
        match t {
            T::Let(v, r, b) => { self.rhs(r, Key::Var(*v), p); self.walk(b, dest, ret2_fn, p) }
            T::Let2(v0, v1, g, a, b) => {
                for (x, q) in a.iter().zip(&p.funcs[*g].params) {
                    self.edge_both(Key::Var(*x), Key::Var(*q));
                    self.ref_alias(Key::RefVal(*x), Key::RefVal(*q));
                }
                self.edge_both(Key::Ret2(*g, 0), Key::Var(*v0));
                self.edge_both(Key::Ret2(*g, 1), Key::Var(*v1));
                self.poison_ref(*v0);
                self.poison_ref(*v1);
                self.walk(b, dest, ret2_fn, p);
            }
            T::Ret(x) => {
                self.edge_both(Key::Var(*x), dest);
                if let Some(rk) = Self::ref_key(dest) {
                    self.ref_alias(Key::RefVal(*x), rk);
                }
            }
            T::Ret2(a, b) => {
                if let Some(fi) = ret2_fn {
                    self.edge_both(Key::Var(*a), Key::Ret2(fi, 0));
                    self.edge_both(Key::Var(*b), Key::Ret2(fi, 1));
                }
                self.poison_ref(*a);
                self.poison_ref(*b);
            }
            T::Tail(Rhs::Call(g, a)) if ret2_fn.is_some() && p.funcs[*g].ret2 => {
                let fi = ret2_fn.unwrap();
                for (x, q) in a.iter().zip(&p.funcs[*g].params) {
                    self.edge_both(Key::Var(*x), Key::Var(*q));
                    self.ref_alias(Key::RefVal(*x), Key::RefVal(*q));
                }
                self.edge_both(Key::Ret2(*g, 0), Key::Ret2(fi, 0));
                self.edge_both(Key::Ret2(*g, 1), Key::Ret2(fi, 1));
            }
            T::Tail(r) => self.rhs(r, dest, p),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { self.walk(a, dest, ret2_fn, p); self.walk(b, dest, ret2_fn, p) }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => self.walk(b, dest, ret2_fn, p),
            T::Jump(_) | T::Fail => {}
        }
    }

    fn rhs(&mut self, r: &Rhs, dest: Key, p: &Program) {
        match r {
            Rhs::Imm(_) | Rhs::Print(_) | Rhs::SetGlobal(..) => {
                match r {
                    Rhs::Print(x) | Rhs::SetGlobal(_, x) => self.poison_ref(*x),
                    _ => {}
                }
                self.imm_src(dest);
                self.shape_top(dest);
                self.poison_ref_key(dest);
            }
            Rhs::Int(_) => {
                self.int_src(dest);
                self.shape_top(dest);
                self.poison_ref_key(dest);
            }
            Rhs::Prim(Op::Ext(i), a) if crate::foreign::ext(*i).sym == "rt_ref_new" => {
                self.pointer_src(dest);
                self.shape_top(dest);
                self.poison_ref(a[0]);
                if let Some(rk) = Self::ref_key(dest) {
                    self.edge(Key::Var(a[0]), rk);
                }
            }
            Rhs::Prim(Op::Ext(i), a) if crate::foreign::ext(*i).sym == "rt_ref_read" => {
                self.edge(Key::RefVal(a[0]), dest);
                let di = self.id(dest);
                self.bads.push(di);
                self.shape_top(dest);
                self.poison_ref(a[1]);
                self.poison_ref_key(dest);
            }
            Rhs::Prim(Op::Ext(i), a) if crate::foreign::ext(*i).sym == "rt_ref_write" => {
                self.imm_src(dest);
                self.shape_top(dest);
                self.edge(Key::Var(a[0]), Key::RefVal(a[1]));
                self.poison_ref(a[0]);
                self.poison_ref(a[2]);
                self.poison_ref_key(dest);
            }
            Rhs::Prim(Op::Ext(i), a) if crate::foreign::ext(*i).sym == "rt_st_write" => {
                self.edge_both(Key::Var(a[0]), dest);
                let di = self.id(dest);
                self.bads.push(di);
                self.shape_top(dest);
                self.edge(Key::Var(a[0]), Key::RefVal(a[1]));
                self.poison_ref(a[0]);
                self.poison_ref(a[2]);
                self.poison_ref_key(dest);
            }
            Rhs::Prim(op, a) => {
                for &x in a { self.poison_ref(x); }
                match op {
                    Op::Max | Op::Min if !op.allocates() => {
                        for x in a { self.edge(Key::Var(*x), dest) }
                    }
                    Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod if !op.allocates() => self.int_src(dest),
                    _ if op.yields_num() => self.num_root_src(dest),
                    _ if !op.allocates() => self.imm_src(dest),
                    _ => {
                        self.pointer_src(dest);
                        match op {
                            Op::UserExt(..) => self.disable_rec_scalar = true,
                            Op::Ext(i) if crate::foreign::ext(*i).opaque_record => self.disable_rec_scalar = true,
                            _ => {}
                        }
                    }
                }
                self.shape_top(dest);
                self.poison_ref_key(dest);
            }
            Rhs::Call(f, a) => {
                for (x, q) in a.iter().zip(&p.funcs[*f].params) {
                    self.edge_both(Key::Var(*x), Key::Var(*q));
                    self.ref_alias(Key::RefVal(*x), Key::RefVal(*q));
                }
                self.edge_both(Key::Ret(*f), dest);
                if let Some(rk) = Self::ref_key(dest) {
                    self.ref_alias(Key::RefRet(*f), rk);
                }
            }
            Rhs::Alloc(tag, a) => {
                self.pointer_src(dest);
                self.poison_ref_key(dest);
                for &x in a { self.poison_ref(x); }
                if *tag == REC {
                    if a.len() % 2 == 0 && a.chunks_exact(2).all(|c| self.imm_vals.contains_key(&c[0])) {
                        let mut labels = Vec::with_capacity(a.len() / 2);
                        for c in a.chunks_exact(2) {
                            let k = self.imm_vals[&c[0]];
                            labels.push(k);
                            self.edge_both(Key::Var(c[1]), Key::RecFld(k));
                            if !rec_label_ok(k) { self.imm_src(Key::RecFld(k)); }
                        }
                        if labels.windows(2).all(|w| w[0] < w[1]) {
                            let sid = self.intern_shape(labels);
                            self.shape_one(dest, sid);
                        } else {
                            self.shape_top(dest);
                        }
                    } else {
                        self.disable_rec_scalar = true;
                        self.shape_top(dest);
                    }
                } else {
                    if *tag < RESERVED {
                        for (i, x) in a.iter().enumerate() {
                            let k = Key::Fld(*tag, a.len() as u16, i as u16);
                            self.edge_both(Key::Var(*x), k);
                            if !self.unbox_ctors || *tag >= 16 || a.len() >= 16 {
                                self.imm_src(k);
                            }
                        }
                    }
                    self.shape_top(dest);
                }
            }
            Rhs::Field(x, i, Some((tag, nf))) if *tag < RESERVED => {
                self.poison_ref(*x);
                self.poison_ref_key(dest);
                self.edge_both(Key::Fld(*tag, *nf, *i), dest);
                if !self.unbox_ctors || *tag >= 16 || *nf >= 16 {
                    self.imm_src(dest);
                }
            }
            Rhs::Select(x, k) => {
                self.poison_ref(*x);
                self.poison_ref_key(dest);
                self.edge_both(Key::RecFld(*k), dest);
                if !rec_label_ok(*k) {
                    let di = self.id(dest);
                    self.bads.push(di);
                }
            }
            Rhs::Copy(r) => {
                self.poison_ref(*r);
                self.poison_ref_key(dest);
                self.shape_edge(Key::Var(*r), dest);
                self.pointer_src(dest);
            }
            Rhs::Set(r, k, v) => {
                self.poison_ref(*r);
                self.poison_ref(*v);
                self.poison_ref_key(dest);
                self.edge_both(Key::Var(*v), Key::RecFld(*k));
                if !rec_label_ok(*k) { self.imm_src(Key::RecFld(*k)); }
                self.shape_edge(Key::Var(*r), dest);
                self.pointer_src(dest);
            }
            Rhs::Static(si) => {
                self.poison_ref_key(dest);
                if num_static(p, *si).is_some() { self.num_root_src(dest) } else { self.pointer_src(dest) }
                if let Some(sid) = self.static_shapes[*si] {
                    self.shape_one(dest, sid);
                } else {
                    self.shape_top(dest);
                }
            }
            Rhs::Block(t) => self.walk(t, dest, None, p),
            other => {
                match other {
                    Rhs::Clo(_, a) => for &x in a { self.poison_ref(x); },
                    Rhs::AllocAt(t, _, a) => {
                        self.poison_ref(*t);
                        for &x in a { self.poison_ref(x); }
                    }
                    Rhs::Apply(f, x) => { self.poison_ref(*f); self.poison_ref(*x); }
                    Rhs::Apply2(f, x, y) => { self.poison_ref(*f); self.poison_ref(*x); self.poison_ref(*y); }
                    Rhs::Field(x, ..) | Rhs::FreeToken(x) => self.poison_ref(*x),
                    Rhs::DropSpec { x, kept, .. } => {
                        self.poison_ref(*x);
                        for &(v, _) in kept { self.poison_ref(v); }
                    }
                    Rhs::Global(_) => {}
                    _ => {}
                }
                self.pointer_src(dest);
                self.shape_top(dest);
                self.poison_ref_key(dest);
            }
        }
    }
}

fn scan_uses(t: &T, g: &mut Graph) {
    match t {
        T::Let(_, r, b) => { scan_rhs(r, g); scan_uses(b, g) }
        T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) => scan_uses(b, g),
        T::Tail(r) => scan_rhs(r, g),
        T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
        T::If(c, a, b) => { g.forbidden.insert(*c); scan_uses(a, g); scan_uses(b, g) }
        T::IsCtor(x, _, _, _, a, b) => { g.forbidden.insert(*x); scan_uses(a, g); scan_uses(b, g) }
        T::Cell(v, _, _, b) => { g.forbidden.insert(*v); scan_uses(b, g) }
        T::Join(_, a, b) => { scan_uses(a, g); scan_uses(b, g) }
    }
}

/// Marks every variable a non-Number use reads. Num-raw vars may only be read as Number operands, call
/// arguments, returns and dups or drops, so codegen never has to box or unbox one at a use.
fn scan_rhs(r: &Rhs, g: &mut Graph) {
    match r {
        Rhs::Imm(_) | Rhs::Int(_) | Rhs::Static(_) | Rhs::Global(_) | Rhs::Call(..) => {}
        Rhs::Prim(op, a) => {
            if !op.num_op() { g.forbidden.extend(a.iter().copied()) }
        }
        Rhs::Block(t) => scan_uses(t, g),
        Rhs::Clo(_, a) => g.forbidden.extend(a.iter().copied()),
        Rhs::Alloc(tag, a) if *tag == REC => {
            if !g.disable_rec_scalar && a.len() % 2 == 0 && a.chunks_exact(2).all(|c| g.imm_vals.get(&c[0]).is_some_and(|&k| rec_label_ok(k))) {
                for c in a.chunks_exact(2) { g.forbidden.insert(c[0]); }
            } else {
                g.forbidden.extend(a.iter().copied());
            }
        }
        Rhs::Alloc(tag, a) => {
            if !g.unbox_ctors || *tag >= 16 || a.len() >= 16 {
                g.forbidden.extend(a.iter().copied());
            }
        }
        Rhs::AllocAt(t, _, a) => {
            g.forbidden.insert(*t);
            g.forbidden.extend(a.iter().copied());
        }
        Rhs::Apply(f, x) => { g.forbidden.insert(*f); g.forbidden.insert(*x); }
        Rhs::Apply2(f, x, y) => { g.forbidden.insert(*f); g.forbidden.insert(*x); g.forbidden.insert(*y); }
        Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::Print(x) | Rhs::FreeToken(x) => { g.forbidden.insert(*x); }
        Rhs::Set(x, k, v) => {
            g.forbidden.insert(*x);
            if g.disable_rec_scalar || !rec_label_ok(*k) { g.forbidden.insert(*v); }
        }
        Rhs::SetGlobal(_, v) => { g.forbidden.insert(*v); }
        Rhs::DropSpec { x, kept, .. } => {
            g.forbidden.insert(*x);
            g.forbidden.extend(kept.iter().map(|(v, _)| *v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foreign;

    fn ext_idx(sym: &str) -> Op {
        Op::Ext(foreign::exts().position(|e| e.sym == sym).unwrap())
    }

    #[test]
    fn tracks_scalar_ref_and_raw_int_reads_across_calls() {
        let ref_new = ext_idx("rt_ref_new");
        let ref_read = ext_idx("rt_ref_read");
        let ref_write = ext_idx("rt_ref_write");
        let go_body = T::Let(
            12,
            Rhs::Prim(ref_read, vec![10, 11]),
            bx(T::Let(
                13,
                Rhs::Int(1),
                bx(T::Let(
                    14,
                    Rhs::Prim(Op::Add, vec![12, 13]),
                    bx(T::Let(15, Rhs::Prim(ref_write, vec![14, 10, 11]), bx(T::Ret(12)))),
                )),
            )),
        );
        let main_body = T::Let(
            1,
            Rhs::Int(0),
            bx(T::Let(
                2,
                Rhs::Imm(UNIT),
                bx(T::Let(
                    3,
                    Rhs::Prim(ref_new, vec![1, 2]),
                    bx(T::Tail(Rhs::Call(0, vec![3, 2]))),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "go".into(), params: vec![10, 11], body: go_body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 15,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = analyze(&prog);
        assert!(r.ref_scalar.contains(&3) && r.ref_scalar.contains(&10));
        assert!(r.raw.contains(&12));
    }

    #[test]
    fn poisons_ref_on_heap_write_or_closure_capture() {
        let ref_new = ext_idx("rt_ref_new");
        let ref_read = ext_idx("rt_ref_read");
        let ref_write = ext_idx("rt_ref_write");
        let write_body = T::Let(
            20,
            Rhs::Int(5),
            bx(T::Let(
                21,
                Rhs::Alloc(0, vec![20]),
                bx(T::Tail(Rhs::Prim(ref_write, vec![21, 10, 11]))),
            )),
        );
        let clo_body = T::Let(1, Rhs::Int(0), bx(T::Ret(1)));
        let main_body = T::Let(
            1,
            Rhs::Int(0),
            bx(T::Let(
                2,
                Rhs::Imm(UNIT),
                bx(T::Let(
                    3,
                    Rhs::Prim(ref_new.clone(), vec![1, 2]),
                    bx(T::Let(
                        4,
                        Rhs::Prim(ref_new, vec![1, 2]),
                        bx(T::Let(
                            5,
                            Rhs::Call(0, vec![3, 2]),
                            bx(T::Let(
                                6,
                                Rhs::Prim(ref_read, vec![3, 2]),
                                bx(T::Tail(Rhs::Clo(1, vec![4]))),
                            )),
                        )),
                    )),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "wr".into(), params: vec![10, 11], body: write_body, closure: false, ret2: false },
                Func { name: "clo".into(), params: vec![30], body: clo_body, closure: true, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 30,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = analyze(&prog);
        assert!(!r.ref_scalar.contains(&3) && !r.ref_scalar.contains(&10));
        assert!(!r.ref_scalar.contains(&4));
        assert!(!r.raw.contains(&6));
    }

    #[test]
    fn unboxes_monomorphic_int_and_number_ctor_fields() {
        let body = T::Let(
            1,
            Rhs::Int(42),
            bx(T::Let(
                2,
                Rhs::Static(0),
                bx(T::Let(
                    3,
                    Rhs::Prim(Op::NumAdd, vec![2, 2]),
                    bx(T::Let(
                        4,
                        Rhs::Alloc(2, vec![1, 3]),
                        bx(T::Let(
                            5,
                            Rhs::Field(4, 0, Some((2, 2))),
                            bx(T::Let(
                                6,
                                Rhs::Field(4, 1, Some((2, 2))),
                                bx(T::Let(
                                    7,
                                    Rhs::Prim(Op::NumAdd, vec![6, 3]),
                                    bx(T::Let(
                                        8,
                                        Rhs::Alloc(3, vec![1]),
                                        bx(T::Let(
                                            9,
                                            Rhs::Imm(UNIT),
                                            bx(T::Let(
                                                10,
                                                Rhs::Alloc(3, vec![9]),
                                                bx(T::Let(
                                                    11,
                                                    Rhs::Field(10, 0, Some((3, 1))),
                                                    bx(T::Ret(11)),
                                                )),
                                            )),
                                        )),
                                    )),
                                )),
                            )),
                        )),
                    )),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![Func { name: "pursc_main".into(), params: vec![], body, closure: false, ret2: false }],
            statics: vec![Static::Cell(NUM, vec![SVal::Imm(1.5_f64.to_bits() as i64)])],
            ncafs: 0,
            nvars: 12,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = analyze(&prog);
        assert!(r.field_raw.contains(&(2, 2, 0)));
        assert!(r.field_num.contains(&(2, 2, 1)));
        assert!(r.raw.contains(&5));
        assert!(r.num_raw.contains(&6));
        assert!(!r.field_raw.contains(&(3, 1, 0)));
        assert!(!r.field_num.contains(&(3, 1, 0)));
    }

    #[test]
    fn unboxes_monomorphic_int_and_number_record_fields() {
        let l_count = imm(64);
        let l_x = imm(65);
        let mk_body = |extra: Option<Op>| {
            let tail = match extra {
                Some(op) => bx(T::Let(
                    9,
                    Rhs::Prim(op, vec![1, 5]),
                    bx(T::Ret(9)),
                )),
                None => bx(T::Ret(8)),
            };
            T::Let(
                1,
                Rhs::Imm(l_count),
                bx(T::Let(
                    2,
                    Rhs::Int(7),
                    bx(T::Let(
                        3,
                        Rhs::Imm(l_x),
                        bx(T::Let(
                            4,
                            Rhs::Static(0),
                            bx(T::Let(
                                5,
                                Rhs::Alloc(REC, vec![1, 2, 3, 4]),
                                bx(T::Let(
                                    6,
                                    Rhs::Select(5, l_count),
                                    bx(T::Let(
                                        7,
                                        Rhs::Select(5, l_x),
                                        bx(T::Let(
                                            8,
                                            Rhs::Prim(Op::NumAdd, vec![7, 4]),
                                            tail,
                                        )),
                                    )),
                                )),
                            )),
                        )),
                    )),
                )),
            )
        };
        let prog = Program {
            funcs: vec![Func { name: "pursc_main".into(), params: vec![], body: mk_body(None), closure: false, ret2: false }],
            statics: vec![Static::Cell(NUM, vec![SVal::Imm(2.5_f64.to_bits() as i64)])],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = analyze(&prog);
        assert!(r.rec_raw.contains(&l_count));
        assert!(r.rec_num.contains(&l_x));
        assert!(r.raw.contains(&6));
        assert!(r.num_raw.contains(&7));

        let unsafe_get = ext_idx("rt_record_get");
        let prog_opaque = Program {
            funcs: vec![Func { name: "pursc_main".into(), params: vec![], body: mk_body(Some(unsafe_get)), closure: false, ret2: false }],
            statics: vec![Static::Cell(NUM, vec![SVal::Imm(2.5_f64.to_bits() as i64)])],
            ncafs: 0,
            nvars: 10,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r_opaque = analyze(&prog_opaque);
        assert!(!r_opaque.rec_raw.contains(&l_count));
        assert!(!r_opaque.rec_num.contains(&l_x));
        assert!(!r_opaque.rec_scalar.contains(&l_count));
        assert!(!r_opaque.rec_scalar.contains(&l_x));
    }
}
