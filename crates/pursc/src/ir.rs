//! The Native IR: the ANF terms that lowering produces and the later passes (opt, repr, rc, trmc, outline, codegen)
//! read and rewrite, the primitive ops with what each one does, and the program's static data.
use crate::foreign;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

pub type V = u32;
pub type Jn = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Add, Sub, Mul, Div, Mod, Eq, Ne, Lt, Le, Gt, Ge, Max, Min, And, Or, Not, OrdInt, SAppend, SAppend3, SEq, SEmpty, OrdStr, ShowInt, ShowStr,
    NumAdd, NumSub, NumMul, NumDiv, NumEq, NumLt, NumLe, NumGt, NumGe, IntToNum,
    PureE, BindE, UntilE, WhileE, ForE, Log,
    ArrMap, ArrBind, ArrConcat, ShowArr, ArrEq, ArrOrd, ALen, AIdx, SplitMask, Serve,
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
        matches!(self, Op::SAppend | Op::SAppend3 | Op::ShowInt | Op::ShowStr | Op::PureE | Op::BindE | Op::UntilE | Op::WhileE | Op::ForE | Op::Log | Op::ArrMap | Op::ArrBind | Op::ArrConcat | Op::ShowArr | Op::AIdx | Op::SplitMask | Op::Serve | Op::Ext(_) | Op::UserExt(..))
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
    /// Runs PureScript code (a callback of an array or serve op) or a foreign that may throw, so it can unwind.
    pub fn may_unwind(self) -> bool {
        matches!(self, Op::ArrMap | Op::ArrBind | Op::ShowArr | Op::ArrEq | Op::ArrOrd | Op::Serve | Op::Ext(_) | Op::UserExt(..))
    }
    pub fn arity(self) -> usize {
        match self {
            Op::Not | Op::SEmpty | Op::IntToNum | Op::ShowInt | Op::ShowStr | Op::PureE | Op::UntilE | Op::Log | Op::ALen => 1,
            Op::SAppend3 | Op::ForE | Op::ArrEq | Op::ArrOrd => 3,
            Op::SplitMask => 4,
            Op::OrdInt | Op::OrdStr => 5,
            Op::Ext(i) => foreign::ext(i).arity,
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
    /// Applies a closure to two arguments, consuming all three. A closure whose code takes two arguments at once
    /// (`Program::entry2`) is entered directly; any other is applied to each argument in turn.
    Apply2(V, V, V),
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
    /// Returns two words directly from an unboxed worker function.
    Ret2(V, V),
    /// Calls an unboxed two-word worker function and binds both return words.
    Let2(V, V, usize, Vec<V>, Box<T>),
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

/// If `ret2` is true, returns two words via `Ret2` instead of boxing a single heap value.
pub struct Func { pub name: String, pub params: Vec<V>, pub body: T, pub closure: bool, pub ret2: bool }
/// A word of static data: an immediate, the address of another static cell, or a function address.
#[derive(Clone, Copy, Debug)]
pub enum SVal { Imm(i64), Int(i64), Ref(usize), Code(usize) }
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
    /// For stack traces. Derived functions (`f$cold0`, `f$unboxed`) share their source's entry.
    pub origins: HashMap<String, String>,
    /// Constructor names, for the reuse report.
    pub names: Names,
    /// Closure code that takes one argument, by function, to the code of the same closure that takes two at once.
    /// Such closures are `CLO2` cells: `[code, raw][two-argument code, raw][captured...]`.
    pub entry2: HashMap<usize, usize>,
}

/// The source names of constructor cells. Tags count from 0 within each type, so a tag alone names nothing.
#[derive(Default)]
pub struct Names {
    /// A variable matched against a constructor, by (variable, tag): the constructor's name.
    pub cells: HashMap<(V, u16), String>,
    /// Every constructor the program builds or matches, by (tag, field count).
    pub shapes: HashMap<(u16, u16), BTreeSet<String>>,
    /// The constructors each declaration's code names, by its origin (as in `Program::origins`).
    pub decls: HashMap<String, BTreeSet<String>>,
}

impl Program {
    pub fn frames(&self) -> impl Iterator<Item = (usize, &str)> {
        self.funcs.iter().enumerate().filter_map(|(i, f)| {
            let base = &f.name[..f.name.find('$').unwrap_or(f.name.len())];
            self.origins.get(base).map(|k| (i, k.as_str()))
        })
    }
}

pub const fn imm(n: i64) -> i64 { (n << 1) | 1 }
pub const TRUE: i64 = imm(1);
pub const FALSE: i64 = imm(0);
pub const UNIT: i64 = imm(0);
pub const NULLISH: i64 = imm(i32::MIN as i64 - 1);
pub const CLO: u16 = crate::registry::CLO as u16;
pub const CLO2: u16 = crate::registry::CLO2 as u16;
pub const REC: u16 = crate::registry::REC as u16;
pub const STR: u16 = crate::registry::STR as u16;
pub const WSTR: u16 = crate::registry::WSTR as u16;
pub const ARR: u16 = crate::registry::ARR as u16;
pub const NUM: u16 = crate::registry::NUM as u16;

pub fn bx(t: T) -> Box<T> { Box::new(t) }

/// Applies `f` to each sub-tree of `t`, including blocks that are values.
pub fn each_child(t: &mut T, f: &mut dyn FnMut(&mut T)) {
    match t {
        T::Let(_, r, b) => { if let Rhs::Block(bt) = r { f(&mut **bt) } f(&mut **b) }
        T::Tail(Rhs::Block(bt)) => f(&mut **bt),
        T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) | T::Let2(_, _, _, _, b) => f(&mut **b),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { f(&mut **a); f(&mut **b) }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
    }
}

/// Whether `t` reaches a direct self-tail-call `Call(fi, _)` outside nested value blocks.
pub fn has_self_tail(t: &T, fi: usize) -> bool {
    match t {
        T::Tail(Rhs::Call(g, _)) => *g == fi,
        T::Let(_, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) | T::Let2(_, _, _, _, b) => has_self_tail(b, fi),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            has_self_tail(a, fi) || has_self_tail(b, fi)
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => false,
    }
}
