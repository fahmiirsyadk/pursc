//! Representation analysis: which values are always immediates (Int, Boolean, nullary constructors), so
//! reference counting can skip them, and which are always Ints, so codegen can keep them untagged.
//! A value is scalar unless a pointer can reach it along a flow edge, and an Int when no non-Int source
//! reaches it and an Int source does. Flow runs from arguments to parameters, from returns to call results,
//! from constructor arguments to the fields of that constructor (per tag, arity and index, whole program),
//! and from matched fields to the variables that read them.
use crate::lower::*;
use std::collections::{HashMap, HashSet};

/// Scalar variables, Int variables, constructor fields as (tag, arity, index), and per function whether
/// its result is an Int.
#[derive(Default)]
pub struct Repr { pub vars: HashSet<V>, pub raw: HashSet<V>, pub fields: HashSet<(u16, u16, u16)>, pub ret_raw: Vec<bool> }

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key { Var(V), Ret(usize), Fld(u16, u16, u16) }

/// Tags from this value up belong to the runtime and the reserved cell kinds, never to a constructor.
const RESERVED: u16 = 0xFF00;
/// Constructors that the runtime builds itself (`Left`, `Right` of Aff's `attempt`), so their fields are unknown.
const RUNTIME_SHAPES: [(u16, u16); 2] = [(0, 1), (1, 1)];

#[derive(Default)]
struct Graph { ids: HashMap<Key, usize>, succ: Vec<Vec<usize>>, pointers: Vec<usize>, immediates: Vec<usize>, ints: Vec<usize> }

pub fn analyze(p: &Program) -> Repr {
    let mut g = Graph::default();
    for (i, f) in p.funcs.iter().enumerate() {
        for &v in &f.params {
            g.id(Key::Var(v));
            if f.closure { g.pointer_src(Key::Var(v)) }
        }
        if f.closure { g.imm_src(Key::Ret(i)) }
        g.walk(&f.body, Key::Ret(i), p);
    }
    for s in &p.statics {
        let Static::Cell(tag, ws) = s else { continue };
        if *tag >= RESERVED { continue }
        for (i, w) in ws.iter().enumerate() {
            let k = Key::Fld(*tag, ws.len() as u16, i as u16);
            if matches!(w, SVal::Imm(_)) { g.imm_src(k) } else { g.pointer_src(k) }
        }
    }
    for (t, n) in RUNTIME_SHAPES {
        for i in 0..n { g.pointer_src(Key::Fld(t, n, i)) }
    }
    let pointer = spread(&g.succ, &g.pointers);
    let imm = spread(&g.succ, &g.immediates);
    let int = spread(&g.succ, &g.ints);
    let is_int = |k: Key| g.ids.get(&k).is_some_and(|&i| !pointer[i] && !imm[i] && int[i]);
    let mut r = Repr { ret_raw: (0..p.funcs.len()).map(|i| is_int(Key::Ret(i))).collect(), ..Repr::default() };
    for (&k, &i) in &g.ids {
        match k {
            Key::Var(v) => {
                if !pointer[i] { r.vars.insert(v); }
                if is_int(k) { r.raw.insert(v); }
            }
            Key::Fld(t, n, f) => { if !pointer[i] { r.fields.insert((t, n, f)); } }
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

impl Graph {
    fn id(&mut self, k: Key) -> usize {
        if let Some(&i) = self.ids.get(&k) { return i }
        let i = self.succ.len();
        self.ids.insert(k, i);
        self.succ.push(vec![]);
        i
    }

    fn edge(&mut self, from: Key, to: Key) {
        let f = self.id(from);
        let t = self.id(to);
        self.succ[f].push(t);
    }

    /// A pointer: not scalar, so not Int either.
    fn pointer_src(&mut self, k: Key) {
        let i = self.id(k);
        self.pointers.push(i);
        self.immediates.push(i);
    }

    /// An immediate that is not an Int: a Boolean, a nullary constructor or unit.
    fn imm_src(&mut self, k: Key) {
        let i = self.id(k);
        self.immediates.push(i);
    }

    fn int_src(&mut self, k: Key) {
        let i = self.id(k);
        self.ints.push(i);
    }

    fn walk(&mut self, t: &T, dest: Key, p: &Program) {
        match t {
            T::Let(v, r, b) => { self.rhs(r, Key::Var(*v), p); self.walk(b, dest, p) }
            T::Ret(x) => self.edge(Key::Var(*x), dest),
            T::Tail(r) => self.rhs(r, dest, p),
            T::If(_, a, b) | T::IsCtor(_, _, _, a, b) | T::Join(_, a, b) => { self.walk(a, dest, p); self.walk(b, dest, p) }
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => self.walk(b, dest, p),
            T::Jump(_) | T::Fail => {}
        }
    }

    fn rhs(&mut self, r: &Rhs, dest: Key, p: &Program) {
        match r {
            Rhs::Imm(_) | Rhs::Print(_) | Rhs::SetGlobal(..) => self.imm_src(dest),
            Rhs::Int(_) => self.int_src(dest),
            Rhs::Prim(op, a) if !op.allocates() => match op {
                Op::Max | Op::Min => for x in a { self.edge(Key::Var(*x), dest) },
                Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => self.int_src(dest),
                _ => self.imm_src(dest),
            },
            Rhs::Call(f, a) => {
                for (x, q) in a.iter().zip(&p.funcs[*f].params) { self.edge(Key::Var(*x), Key::Var(*q)) }
                self.edge(Key::Ret(*f), dest);
            }
            Rhs::Alloc(tag, a) => {
                if *tag < RESERVED {
                    for (i, x) in a.iter().enumerate() { self.edge(Key::Var(*x), Key::Fld(*tag, a.len() as u16, i as u16)) }
                }
                self.pointer_src(dest)
            }
            Rhs::Field(_, i, Some((tag, nf))) if *tag < RESERVED => {
                self.edge(Key::Fld(*tag, *nf, *i), dest);
                self.imm_src(dest);
            }
            Rhs::Block(t) => self.walk(t, dest, p),
            _ => self.pointer_src(dest),
        }
    }
}
