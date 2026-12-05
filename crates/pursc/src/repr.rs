//! Representation analysis: which values are always immediates (Int, Boolean, nullary constructors), so
//! reference counting can skip them, which are always Ints, so codegen can keep them untagged, and which
//! records have a single monomorphic sorted layout or scalar-only fields.
use crate::lower::*;
use std::collections::{HashMap, HashSet};

/// Scalar variables, Int variables, constructor fields as (tag, arity, index), per function whether
/// its result is an Int, record scalar labels, and monomorphic record shapes.
#[derive(Default)]
pub struct Repr {
    pub vars: HashSet<V>,
    pub raw: HashSet<V>,
    pub fields: HashSet<(u16, u16, u16)>,
    pub ret_raw: Vec<bool>,
    pub rec_scalar: HashSet<i64>,
    pub rec_shapes: Vec<Vec<i64>>,
    pub rec_shape: HashMap<V, usize>,
    /// Scalar Number variables: they hold the f64 bits, never a boxed cell (see `analyze`).
    pub num_raw: HashSet<V>,
    pub ret_num: Vec<bool>,
    /// Bits of the Number literal statics.
    pub num_statics: HashMap<usize, i64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key { Var(V), Ret(usize), Fld(u16, u16, u16), RecFld(i64) }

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
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_imms(b, out),
        T::Tail(Rhs::Block(bt)) => collect_imms(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_imms(a, out);
            collect_imms(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Jump(_) | T::Fail => {}
    }
}

pub fn analyze(p: &Program) -> Repr {
    let mut g = Graph::default();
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
                    if matches!(c[1], SVal::Imm(_)) {
                        g.imm_src(Key::RecFld(k));
                    } else {
                        g.pointer_src(Key::RecFld(k));
                    }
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
            if matches!(w, SVal::Imm(_)) { g.imm_src(k) } else { g.pointer_src(k) }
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
            }
        }
        if f.closure { g.imm_src(Key::Ret(i)) }
        g.walk(&f.body, Key::Ret(i), p);
    }
    for f in &p.funcs { scan_uses(&f.body, &mut g) }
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
    if g.disable_rec_scalar {
        let rec_keys: Vec<Key> = g.ids.keys().copied().filter(|k| matches!(k, Key::RecFld(_))).collect();
        for k in rec_keys { g.pointer_src(k); }
    }
    let pointer = spread(&g.succ, &g.pointers);
    let imm = spread(&g.succ, &g.immediates);
    let int = spread(&g.succ, &g.ints);
    let shapes = spread_shapes(&g.shape_succ, &g.shape_seeds);
    let is_int = |k: Key| g.ids.get(&k).is_some_and(|&i| !pointer[i] && !imm[i] && int[i]);
    let mut r = Repr {
        ret_raw: (0..p.funcs.len()).map(|i| is_int(Key::Ret(i))).collect(),
        ret_num: (0..p.funcs.len()).map(|i| g.ids.get(&Key::Ret(i)).is_some_and(|&j| num_ok(j))).collect(),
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
            Key::Fld(t, n, f) => { if !pointer[i] { r.fields.insert((t, n, f)); } }
            Key::RecFld(l) => { if !pointer[i] { r.rec_scalar.insert(l); } }
            Key::Ret(_) => {}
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

    fn walk(&mut self, t: &T, dest: Key, p: &Program) {
        match t {
            T::Let(v, r, b) => { self.rhs(r, Key::Var(*v), p); self.walk(b, dest, p) }
            T::Ret(x) => self.edge_both(Key::Var(*x), dest),
            T::Tail(r) => self.rhs(r, dest, p),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { self.walk(a, dest, p); self.walk(b, dest, p) }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => self.walk(b, dest, p),
            T::Jump(_) | T::Fail => {}
        }
    }

    fn rhs(&mut self, r: &Rhs, dest: Key, p: &Program) {
        match r {
            Rhs::Imm(_) | Rhs::Print(_) | Rhs::SetGlobal(..) => {
                self.imm_src(dest);
                self.shape_top(dest);
            }
            Rhs::Int(_) => {
                self.int_src(dest);
                self.shape_top(dest);
            }
            Rhs::Prim(op, a) => {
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
                            Op::Ext(i) => {
                                let ext = crate::foreign::ext(*i);
                                if ext.1.starts_with("rt_record_") || ext.1.starts_with("rt_builder_") {
                                    self.disable_rec_scalar = true;
                                }
                                if !crate::foreign::labels(*i).is_empty() && a.len() > ext.2 {
                                    for arg in &a[ext.2..] {
                                        if let Some(&k) = self.imm_vals.get(arg) {
                                            self.pointer_src(Key::RecFld(k));
                                        } else {
                                            self.disable_rec_scalar = true;
                                        }
                                    }
                                }
                            }
                            Op::Serve if a.len() > 2 => {
                                for arg in &a[2..] {
                                    if let Some(&k) = self.imm_vals.get(arg) {
                                        self.pointer_src(Key::RecFld(k));
                                    } else {
                                        self.disable_rec_scalar = true;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.shape_top(dest);
            }
            Rhs::Call(f, a) => {
                for (x, q) in a.iter().zip(&p.funcs[*f].params) { self.edge_both(Key::Var(*x), Key::Var(*q)) }
                self.edge_both(Key::Ret(*f), dest);
            }
            Rhs::Alloc(tag, a) => {
                self.pointer_src(dest);
                if *tag == REC {
                    if a.len() % 2 == 0 && a.chunks_exact(2).all(|c| self.imm_vals.contains_key(&c[0])) {
                        let mut labels = Vec::with_capacity(a.len() / 2);
                        for c in a.chunks_exact(2) {
                            let k = self.imm_vals[&c[0]];
                            labels.push(k);
                            self.edge_both(Key::Var(c[1]), Key::RecFld(k));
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
                        for (i, x) in a.iter().enumerate() { self.edge_both(Key::Var(*x), Key::Fld(*tag, a.len() as u16, i as u16)) }
                    }
                    self.shape_top(dest);
                }
            }
            Rhs::Field(_, i, Some((tag, nf))) if *tag < RESERVED => {
                self.edge_both(Key::Fld(*tag, *nf, *i), dest);
                self.imm_src(dest);
            }
            Rhs::Select(_, k) => {
                self.edge_both(Key::RecFld(*k), dest);
                self.imm_src(dest);
            }
            Rhs::Copy(r) => {
                self.shape_edge(Key::Var(*r), dest);
                self.pointer_src(dest);
            }
            Rhs::Set(r, k, v) => {
                self.edge_both(Key::Var(*v), Key::RecFld(*k));
                self.shape_edge(Key::Var(*r), dest);
                self.pointer_src(dest);
            }
            Rhs::Static(si) => {
                if num_static(p, *si).is_some() { self.num_root_src(dest) } else { self.pointer_src(dest) }
                if let Some(sid) = self.static_shapes[*si] {
                    self.shape_one(dest, sid);
                } else {
                    self.shape_top(dest);
                }
            }
            Rhs::Block(t) => self.walk(t, dest, p),
            _ => {
                self.pointer_src(dest);
                self.shape_top(dest);
            }
        }
    }
}

fn scan_uses(t: &T, g: &mut Graph) {
    match t {
        T::Let(_, r, b) => { scan_rhs(r, g); scan_uses(b, g) }
        T::Dup(_, b) | T::Drop(_, b) => scan_uses(b, g),
        T::Tail(r) => scan_rhs(r, g),
        T::Ret(_) | T::Jump(_) | T::Fail => {}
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
        Rhs::Clo(_, a) | Rhs::Alloc(_, a) => g.forbidden.extend(a.iter().copied()),
        Rhs::AllocAt(t, _, a) => {
            g.forbidden.insert(*t);
            g.forbidden.extend(a.iter().copied());
        }
        Rhs::Apply(f, x) => { g.forbidden.insert(*f); g.forbidden.insert(*x); }
        Rhs::Field(x, ..) | Rhs::Select(x, _) | Rhs::Copy(x) | Rhs::Print(x) | Rhs::FreeToken(x) => { g.forbidden.insert(*x); }
        Rhs::Set(x, _, v) => { g.forbidden.insert(*x); g.forbidden.insert(*v); }
        Rhs::SetGlobal(_, v) => { g.forbidden.insert(*v); }
        Rhs::DropSpec { x, kept, .. } => {
            g.forbidden.insert(*x);
            g.forbidden.extend(kept.iter().map(|(v, _)| *v));
        }
    }
}
