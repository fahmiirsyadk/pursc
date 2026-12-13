//! Native IR -> textual LLVM IR (`clang -O3`), sharing value representation and ABI with `codegen.rs`.
use crate::codegen::{
    collect_allocs, collect_const_imms, collect_const_ints, find_int_const_cmp, find_range_cmp,
    header, is_cold_tail, known_rec_offset, static_str_bytes, APPLY, APPLY2, ARR_BIND, ARR_CONCAT,
    ARR_EQ, ARR_MAP, ARR_ORD, ALLOC, BIND_E, CANDIDATE, COPY, COUNT_REUSE, FOR_E, FREE, FREE_RAW, HINTS,
    IMMORTAL, IMMORTAL_RC, LOG_E, PATTERN_FAIL, PRINT, PURE_E, RUNTIME, SERVE, SHOW_ARR,
    SHOW_INT, SHOW_STR, STR_APPEND, STR_APPEND3, STR_CMP, STR_EQ, STR_SPLIT_MASK, UNTIL_E, WHILE_E,
};
use crate::foreign;
use crate::ir::*;
use crate::rc::{FieldKind, Owned, Rc};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

fn sym(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 3);
    out.push_str("@\"");
    for b in name.bytes() {
        match b {
            b'"' => out.push_str("\\22"),
            b'\\' => out.push_str("\\5C"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:02X}");
            }
        }
    }
    out.push('"');
    out
}

fn llvm_params(n: usize) -> String {
    (0..n).map(|_| "i64").collect::<Vec<_>>().join(", ")
}

fn rt_decl_attrs(sym_name: &str, inline_alloc: bool) -> &'static str {
    match sym_name {
        "rt_pattern_fail" => " cold noreturn",
        "rt_free" | "rt_free_raw" | "rt_copy" => " cold nounwind",
        "rt_alloc" => if inline_alloc { " cold nounwind" } else { " nounwind" },
        "rt_immortal" | "rt_cycle_store" | "rt_count_reuse" => " nounwind",
        "rt_throw_exception" => " cold",
        _ => "",
    }
}

pub fn emit(p: &Program, rc: &Rc, inline_alloc: bool) -> Result<String> {
    let mut out = String::with_capacity(64 * 1024);
    let _ = writeln!(out, "; ModuleID = 'pursc'");
    let _ = writeln!(out, "@pursc_inline_alloc = global i8 {}, align 1", u8::from(inline_alloc));
    let masks: Vec<String> = rc.raw_masks().iter().map(|m| format!("i16 {}", *m as i16)).collect();
    let _ = writeln!(out, "@pursc_raw_masks = constant [256 x i16] [{}], align 2", masks.join(", "));
    let rec_bits: Vec<String> = rc.rec_raw_bits().iter().map(|w| format!("i64 {}", *w as i64)).collect();
    let _ = writeln!(out, "@pursc_rec_raw_bits = constant [64 x i64] [{}], align 8", rec_bits.join(", "));
    let _ = writeln!(out, "@FREE = external global [16 x i64]");
    let _ = writeln!(out, "@BUMP = external global [2 x i64]");
    let _ = writeln!(out, "@HINTS = external global [{HINTS} x i64]");
    let frames: Vec<(usize, &str)> = p.frames().collect();
    let names: String = frames.iter().flat_map(|(_, k)| k.bytes()).map(|b| match b {
        b'"' | b'\\' | ..b' ' | 0x7f.. => format!("\\{b:02X}"),
        _ => (b as char).to_string(),
    }).collect();
    let names_len: usize = frames.iter().map(|(_, k)| k.len()).sum();
    let _ = writeln!(out, "@pursc_frame_names = private constant [{names_len} x i8] c\"{names}\"");
    let mut at = 0;
    let entries: Vec<String> = frames.iter().map(|&(f, k)| {
        let e = format!("{{ ptr, ptr, i64 }} {{ ptr {}, ptr getelementptr (i8, ptr @pursc_frame_names, i64 {at}), i64 {} }}", sym(&p.funcs[f].name), k.len());
        at += k.len();
        e
    }).collect();
    let _ = writeln!(out, "@pursc_frames = constant {{ i64, [{} x {{ ptr, ptr, i64 }}] }} {{ i64 {}, [{} x {{ ptr, ptr, i64 }}] [{}] }}, align 8", frames.len(), frames.len(), frames.len(), entries.join(", "));

    let exts_count = foreign::exts().count();
    let rt_syms: Vec<(&str, usize)> = RUNTIME
        .iter()
        .copied()
        .chain(foreign::exts().map(|e| (e.sym, e.runtime_arity())))
        .chain(p.user_exts.iter().map(|u| (u.symbol.as_str(), u.arity)))
        .collect();

    let mut declared: HashSet<&str> = HashSet::new();
    for &(name, arity) in &rt_syms {
        if !declared.insert(name) {
            continue;
        }
        let attrs = rt_decl_attrs(name, inline_alloc);
        let _ = writeln!(out, "declare i64 {}({}){attrs}", sym(name), llvm_params(arity));
    }

    let needs_eh = rc.cleanups.iter().any(|m| m.values().any(|cl| !cl.is_empty()));
    if needs_eh {
        let _ = writeln!(out, "declare i32 @rust_eh_personality(...)");
        let _ = writeln!(out, "declare void @_Unwind_Resume(ptr)");
    }
    let _ = writeln!(out, "declare void @llvm.assume(i1)");

    let escaping = collect_escaping(p);
    let fastcc: Vec<bool> = (0..p.funcs.len()).map(|i| !escaping.contains(&i)).collect();
    let nounwind = compute_nounwind(p);

    for (i, st) in p.statics.iter().enumerate() {
        match st {
            Static::Str(s) => {
                let bytes = static_str_bytes(s);
                let words: Vec<String> = bytes
                    .chunks_exact(8)
                    .map(|c| format!("i64 {}", i64::from_le_bytes(c.try_into().unwrap())))
                    .collect();
                let _ = writeln!(
                    out,
                    "@pursc_static{i} = internal global [{} x i64] [{}], align 8",
                    words.len(),
                    words.join(", ")
                );
            }
            Static::Cell(tag, ws) => {
                let mut words = Vec::with_capacity(1 + ws.len());
                words.push(format!("i64 {}", header(IMMORTAL_RC, *tag, ws.len()) as i64));
                for (k, w) in ws.iter().enumerate() {
                    let fk = if *tag == REC {
                        if k % 2 == 1 {
                            match ws[k - 1] { SVal::Imm(lbl) => rc.rec_field_kind(lbl), _ => FieldKind::Tagged }
                        } else {
                            FieldKind::Tagged
                        }
                    } else {
                        rc.field_kind(*tag, ws.len() as u16, k as u16)
                    };
                    match (fk, *w) {
                        (FieldKind::RawInt, SVal::Int(n)) => words.push(format!("i64 {}", ((n >> 1) as i32) as i64)),
                        (FieldKind::RawNum, SVal::Ref(j)) if rc.num_statics.contains_key(&j) => {
                            words.push(format!("i64 {}", rc.num_statics[&j]));
                        }
                        (_, SVal::Imm(n) | SVal::Int(n)) => words.push(format!("i64 {n}")),
                        (_, SVal::Ref(j)) => {
                            words.push(format!("i64 ptrtoint (ptr @pursc_static{j} to i64)"));
                        }
                        (_, SVal::Code(f)) => {
                            let fn_sym = sym(&p.funcs[f].name);
                            words.push(format!("i64 ptrtoint (ptr {fn_sym} to i64)"));
                        }
                    }
                }
                let _ = writeln!(
                    out,
                    "@pursc_static{i} = internal global [{} x i64] [{}], align 8",
                    words.len(),
                    words.join(", ")
                );
            }
        }
    }

    for i in 0..p.ncafs {
        let _ = writeln!(out, "@pursc_caf{i} = internal global i64 {UNIT}, align 8");
    }

    let mut const_imms = HashMap::new();
    for f in &p.funcs {
        collect_const_imms(&f.body, &mut const_imms);
    }
    let _ = writeln!(out);
    for (i, f) in p.funcs.iter().enumerate() {
        emit_func(&mut out, p, rc, inline_alloc, &rt_syms, exts_count, &fastcc, &nounwind, &const_imms, i, f);
    }

    let _ = writeln!(out, "!0 = !{{!\"branch_weights\", i32 2000, i32 1}}");
    let _ = writeln!(out, "!1 = !{{!\"branch_weights\", i32 1, i32 2000}}");
    Ok(out)
}

fn collect_escaping(p: &Program) -> HashSet<usize> {
    fn walk_t(t: &T, out: &mut HashSet<usize>) {
        match t {
            T::Let(_, r, b) => {
                if let Rhs::Clo(f, _) = r {
                    out.insert(*f);
                } else if let Rhs::Block(bt) = r {
                    walk_t(bt, out);
                }
                walk_t(b, out);
            }
            T::Tail(Rhs::Clo(f, _)) => {
                out.insert(*f);
            }
            T::Tail(Rhs::Block(bt)) => walk_t(bt, out),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) | T::Let2(_, _, _, _, b) => walk_t(b, out),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
                walk_t(a, out);
                walk_t(b, out);
            }
            T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
        }
    }
    let mut escaping = HashSet::new();
    for (i, f) in p.funcs.iter().enumerate() {
        if f.name == "pursc_main" || f.closure {
            escaping.insert(i);
        }
        walk_t(&f.body, &mut escaping);
    }
    for st in &p.statics {
        if let Static::Cell(_, ws) = st {
            for w in ws {
                if let SVal::Code(f) = *w {
                    escaping.insert(f);
                }
            }
        }
    }
    let twos: Vec<usize> = escaping.iter().filter_map(|f| p.entry2.get(f).copied()).collect();
    escaping.extend(twos);
    escaping
}

fn compute_nounwind(p: &Program) -> Vec<bool> {
    fn op_may_unwind(op: Op) -> bool {
        matches!(
            op,
            Op::SAppend
                | Op::SEq
                | Op::OrdStr
                | Op::ShowInt
                | Op::ShowStr
                | Op::PureE
                | Op::BindE
                | Op::UntilE
                | Op::WhileE
                | Op::ForE
                | Op::Log
                | Op::ArrMap
                | Op::ArrBind
                | Op::ArrConcat
                | Op::ShowArr
                | Op::ArrEq
                | Op::ArrOrd
                | Op::Serve
                | Op::Ext(_)
                | Op::UserExt(..)
        )
    }
    fn walk_rhs(r: &Rhs, direct: &mut bool, calls: &mut Vec<usize>) {
        match r {
            Rhs::Apply(..) | Rhs::Apply2(..) | Rhs::Print(_) => *direct = true,
            Rhs::Prim(op, _) if op_may_unwind(*op) => *direct = true,
            Rhs::Call(f, _) => calls.push(*f),
            Rhs::Block(bt) => walk_t(bt, direct, calls),
            _ => {}
        }
    }
    fn walk_t(t: &T, direct: &mut bool, calls: &mut Vec<usize>) {
        match t {
            T::Let(_, r, b) => {
                walk_rhs(r, direct, calls);
                walk_t(b, direct, calls);
            }
            T::Let2(_, _, g, _, b) => {
                calls.push(*g);
                walk_t(b, direct, calls);
            }
            T::Tail(r) => walk_rhs(r, direct, calls),
            T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => walk_t(b, direct, calls),
            T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
                walk_t(a, direct, calls);
                walk_t(b, direct, calls);
            }
            T::Fail => *direct = true,
            T::Ret(_) | T::Ret2(..) | T::Jump(_) => {}
        }
    }
    let n = p.funcs.len();
    let mut nounwind = vec![true; n];
    let mut callees = vec![Vec::new(); n];
    for (i, f) in p.funcs.iter().enumerate() {
        let mut direct = false;
        walk_t(&f.body, &mut direct, &mut callees[i]);
        if direct {
            nounwind[i] = false;
        }
    }
    loop {
        let mut changed = false;
        for i in 0..n {
            if nounwind[i] && callees[i].iter().any(|&c| !nounwind[c]) {
                nounwind[i] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    nounwind
}

#[allow(clippy::too_many_arguments)]
fn emit_func(
    out: &mut String,
    p: &Program,
    rc: &Rc,
    inline_alloc: bool,
    rt_syms: &[(&str, usize)],
    exts_count: usize,
    fastcc: &[bool],
    nounwind: &[bool],
    const_imms: &HashMap<V, i64>,
    me: usize,
    f: &Func,
) {
    let mut const_ints = HashMap::new();
    collect_const_ints(&f.body, &mut const_ints);
    let mut allocs = HashMap::new();
    collect_allocs(&f.body, &mut allocs);

    let has_eh = rc.cleanups[me].values().any(|cl| !cl.is_empty());
    let link = if f.name == "pursc_main" { "" } else { "internal " };
    let cc = if fastcc[me] { "fastcc " } else { "" };
    let mut attrs = String::new();
    if f.name.contains("$cold") {
        attrs.push_str(" cold noinline");
    }
    if nounwind[me] && !has_eh {
        attrs.push_str(" nounwind");
    }
    let pers = if has_eh { " personality ptr @rust_eh_personality" } else { "" };
    let params_sig: String = (0..f.params.len())
        .map(|k| format!("i64 %arg{k}"))
        .collect::<Vec<_>>()
        .join(", ");
    let ret_ty = if f.ret2 { "{ i64, i64 }" } else { "i64" };
    let _ = writeln!(out, "define {link}{cc}{ret_ty} {}({params_sig}){attrs}{pers} {{", sym(&f.name));

    let mut cg = LlvmCg {
        entry_allocas: String::new(),
        body: String::new(),
        funcs: &p.funcs,
        entry2: &p.entry2,
        rc,
        rt_syms,
        fastcc,
        nounwind,
        user_base: RUNTIME.len() + exts_count,
        me,
        params: &f.params,
        has_self_loop: has_self_tail(&f.body, me),
        inline_alloc,
        next_tmp: 0,
        next_blk: 0,
        terminated: false,
        vars: HashMap::new(),
        cond_slots: HashMap::new(),
        joins: HashMap::new(),
        raw_blocks: HashSet::new(),
        num_blocks: HashSet::new(),
        cond: None,
        int_cmps: HashMap::new(),
        range_cmps: HashMap::new(),
        const_ints,
        const_imms,
        allocs,
        pads: HashMap::new(),
        pending: vec![],
    };

    for (k, &v) in f.params.iter().enumerate() {
        let arg = format!("%arg{k}");
        let slot = cg.var_slot(v);
        if rc.raw.contains(&v) {
            let t = cg.tmp();
            let _ = writeln!(cg.body, "  {t} = trunc i64 {arg} to i32");
            let _ = writeln!(cg.body, "  store i32 {t}, ptr {slot}");
        } else {
            let _ = writeln!(cg.body, "  store i64 {arg}, ptr {slot}");
        }
    }
    let _ = writeln!(cg.body, "  br label %lp");
    cg.label("lp");
    cg.t(&f.body, None);
    cg.flush_pads();

    out.push_str("entry:\n");
    out.push_str(&cg.entry_allocas);
    out.push_str(&cg.body);
    out.push_str("}\n\n");
}

struct BlockDest {
    label: String,
    slot: String,
    ty: &'static str,
}

#[derive(Clone, Copy)]
enum Prof {
    None,
    Likely,
    Unlikely,
}

struct LlvmCg<'p> {
    entry_allocas: String,
    body: String,
    funcs: &'p [Func],
    entry2: &'p HashMap<usize, usize>,
    rc: &'p Rc,
    rt_syms: &'p [(&'p str, usize)],
    fastcc: &'p [bool],
    nounwind: &'p [bool],
    user_base: usize,
    me: usize,
    params: &'p [V],
    has_self_loop: bool,
    inline_alloc: bool,
    next_tmp: usize,
    next_blk: usize,
    terminated: bool,
    vars: HashMap<V, String>,
    cond_slots: HashMap<V, String>,
    joins: HashMap<Jn, String>,
    raw_blocks: HashSet<String>,
    num_blocks: HashSet<String>,
    cond: Option<(V, String)>,
    int_cmps: HashMap<V, (V, Op, i32)>,
    range_cmps: HashMap<V, (V, i32, u32, bool)>,
    const_ints: HashMap<V, i64>,
    const_imms: &'p HashMap<V, i64>,
    allocs: HashMap<V, Vec<V>>,
    pads: HashMap<Vec<Owned>, String>,
    pending: Vec<(String, Vec<Owned>)>,
}

impl LlvmCg<'_> {
    fn tmp(&mut self) -> String {
        let n = self.next_tmp;
        self.next_tmp += 1;
        format!("%t{n}")
    }

    fn blk(&mut self, prefix: &str) -> String {
        let n = self.next_blk;
        self.next_blk += 1;
        format!("{prefix}_{n}")
    }

    fn label(&mut self, lbl: &str) {
        let _ = writeln!(self.body, "{lbl}:");
        self.terminated = false;
    }

    fn br(&mut self, dst: &str) {
        if !self.terminated {
            let _ = writeln!(self.body, "  br label %{dst}");
            self.terminated = true;
        }
    }

    fn brif(&mut self, cond: &str, t_lbl: &str, f_lbl: &str, prof: Prof) {
        if !self.terminated {
            let suffix = match prof {
                Prof::None => "",
                Prof::Likely => ", !prof !0",
                Prof::Unlikely => ", !prof !1",
            };
            let _ = writeln!(self.body, "  br i1 {cond}, label %{t_lbl}, label %{f_lbl}{suffix}");
            self.terminated = true;
        }
    }

    fn var_slot(&mut self, v: V) -> String {
        if let Some(s) = self.vars.get(&v) {
            return s.clone();
        }
        let s = format!("%v.{v}");
        let ty = if self.rc.raw.contains(&v) { "i32" } else { "i64" };
        let _ = writeln!(self.entry_allocas, "  {s} = alloca {ty}");
        self.vars.insert(v, s.clone());
        s
    }

    fn cond_slot(&mut self, v: V) -> String {
        if let Some(s) = self.cond_slots.get(&v) {
            return s.clone();
        }
        let s = format!("%c.{v}");
        let _ = writeln!(self.entry_allocas, "  {s} = alloca i1");
        self.cond_slots.insert(v, s.clone());
        s
    }

    fn nat(&mut self, v: V) -> String {
        let slot = self.var_slot(v);
        let ty = if self.rc.raw.contains(&v) { "i32" } else { "i64" };
        let t = self.tmp();
        let _ = writeln!(self.body, "  {t} = load {ty}, ptr {slot}");
        t
    }

    fn def_var(&mut self, v: V, val: &str) {
        let slot = self.var_slot(v);
        let ty = if self.rc.raw.contains(&v) { "i32" } else { "i64" };
        let _ = writeln!(self.body, "  store {ty} {val}, ptr {slot}");
    }

    fn conv(&mut self, x: String, from_raw: bool, to_raw: bool) -> String {
        match (from_raw, to_raw) {
            (true, false) => {
                let s64 = self.tmp();
                let sh = self.tmp();
                let r = self.tmp();
                let _ = writeln!(self.body, "  {s64} = sext i32 {x} to i64");
                let _ = writeln!(self.body, "  {sh} = shl i64 {s64}, 1");
                let _ = writeln!(self.body, "  {r} = or i64 {sh}, 1");
                r
            }
            (false, true) => {
                let sh = self.tmp();
                let r = self.tmp();
                let _ = writeln!(self.body, "  {sh} = ashr i64 {x}, 1");
                let _ = writeln!(self.body, "  {r} = trunc i64 {sh} to i32");
                r
            }
            _ => x,
        }
    }

    fn get(&mut self, v: V) -> String {
        let x = self.nat(v);
        self.conv(x, self.rc.raw.contains(&v), false)
    }

    fn rw(&mut self, v: V) -> String {
        let x = self.nat(v);
        self.conv(x, self.rc.raw.contains(&v), true)
    }

    fn vals(&mut self, vs: &[V], want: &[bool]) -> Vec<String> {
        vs.iter()
            .zip(want)
            .map(|(v, &w)| {
                let x = self.nat(*v);
                self.conv(x, self.rc.raw.contains(v), w)
            })
            .collect()
    }

    fn call_vals(&mut self, vs: &[V], want: &[bool]) -> Vec<String> {
        vs.iter()
            .zip(want)
            .map(|(v, &w)| {
                if w {
                    let x32 = self.rw(*v);
                    let x64 = self.tmp();
                    let _ = writeln!(self.body, "  {x64} = sext i32 {x32} to i64");
                    x64
                } else {
                    self.get(*v)
                }
            })
            .collect()
    }

    fn call_sym(&mut self, target_sym: &str, args: &[String], tail: bool, cc: &str) -> String {
        let arg_list = args.iter().map(|a| format!("i64 {a}")).collect::<Vec<_>>().join(", ");
        let t = self.tmp();
        let prefix = if tail { "tail call" } else { "call" };
        let _ = writeln!(self.body, "  {t} = {prefix} {cc}i64 {}({arg_list})", sym(target_sym));
        t
    }

    fn ensure_pad(&mut self, cl: &[Owned]) -> String {
        let mut key = cl.to_vec();
        key.sort();
        match self.pads.get(&key) {
            Some(b) => b.clone(),
            None => {
                let b = self.blk("pad");
                self.pads.insert(key.clone(), b.clone());
                self.pending.push((b.clone(), key));
                b
            }
        }
    }

    fn call_pad(&mut self, target_sym: &str, args: &[String], cl: &[Owned], cc: &str) -> String {
        if cl.is_empty() {
            return self.call_sym(target_sym, args, false, cc);
        }
        let pad = self.ensure_pad(cl);
        let ok = self.blk("ok");
        let arg_list = args.iter().map(|a| format!("i64 {a}")).collect::<Vec<_>>().join(", ");
        let r = self.tmp();
        let _ = writeln!(
            self.body,
            "  {r} = invoke {cc}i64 {}({arg_list})\n          to label %{ok} unwind label %{pad}",
            sym(target_sym)
        );
        self.label(&ok);
        r
    }

    fn call2_sym(&mut self, target_sym: &str, args: &[String], tail: bool, cc: &str) -> String {
        let arg_list = args.iter().map(|a| format!("i64 {a}")).collect::<Vec<_>>().join(", ");
        let t = self.tmp();
        let prefix = if tail { "tail call" } else { "call" };
        let _ = writeln!(self.body, "  {t} = {prefix} {cc}{{ i64, i64 }} {}({arg_list})", sym(target_sym));
        t
    }

    fn call2_pad(&mut self, f: usize, args: &[String], cl: &[Owned]) -> (String, String) {
        let cc = if self.fastcc[f] { "fastcc " } else { "" };
        let target_sym = self.funcs[f].name.clone();
        let pair = if cl.is_empty() {
            self.call2_sym(&target_sym, args, false, cc)
        } else {
            let pad = self.ensure_pad(cl);
            let ok = self.blk("ok");
            let arg_list = args.iter().map(|a| format!("i64 {a}")).collect::<Vec<_>>().join(", ");
            let r = self.tmp();
            let _ = writeln!(
                self.body,
                "  {r} = invoke {cc}{{ i64, i64 }} {}({arg_list})\n          to label %{ok} unwind label %{pad}",
                sym(&target_sym)
            );
            self.label(&ok);
            r
        };
        let (v0, v1) = (self.tmp(), self.tmp());
        let _ = writeln!(self.body, "  {v0} = extractvalue {{ i64, i64 }} {pair}, 0");
        let _ = writeln!(self.body, "  {v1} = extractvalue {{ i64, i64 }} {pair}, 1");
        (v0, v1)
    }

    fn conv_ret2_word(&mut self, mut v: String, from_raw: bool, to_raw: bool) -> String {
        if from_raw == to_raw {
            return v;
        }
        if from_raw {
            let t = self.tmp();
            let _ = writeln!(self.body, "  {t} = trunc i64 {v} to i32");
            v = t;
        }
        v = self.conv(v, from_raw, to_raw);
        if to_raw {
            let t = self.tmp();
            let _ = writeln!(self.body, "  {t} = sext i32 {v} to i64");
            v = t;
        }
        v
    }

    fn ret2_pair(&mut self, v0: &str, v1: &str) {
        if self.terminated {
            return;
        }
        let (p0, p1) = (self.tmp(), self.tmp());
        let _ = writeln!(self.body, "  {p0} = insertvalue {{ i64, i64 }} undef, i64 {v0}, 0");
        let _ = writeln!(self.body, "  {p1} = insertvalue {{ i64, i64 }} {p0}, i64 {v1}, 1");
        let _ = writeln!(self.body, "  ret {{ i64, i64 }} {p1}");
        self.terminated = true;
    }

    fn abi_i64(&mut self, v: V, to_raw: bool) -> String {
        let x = self.nat(v);
        let c = self.conv(x, self.rc.raw.contains(&v), to_raw);
        if to_raw {
            let ext = self.tmp();
            let _ = writeln!(self.body, "  {ext} = sext i32 {c} to i64");
            ext
        } else {
            c
        }
    }

    fn rt(&mut self, i: usize, args: &[String]) -> String {
        let s = self.rt_syms[i].0;
        self.call_sym(s, args, false, "")
    }

    fn rt_pad(&mut self, i: usize, args: &[String], cl: &[Owned]) -> String {
        let s = self.rt_syms[i].0;
        self.call_pad(s, args, cl, "")
    }

    fn flush_pads(&mut self) {
        for (pad, cl) in std::mem::take(&mut self.pending) {
            self.label(&pad);
            let exn = self.tmp();
            let _ = writeln!(self.body, "  {exn} = landingpad {{ ptr, i32 }}\n          cleanup");
            for o in &cl {
                match o {
                    Owned::Ref(v) => {
                        let x = self.nat(*v);
                        self.dec(&x);
                    }
                    Owned::Token(t) => {
                        let x = self.nat(*t);
                        self.free_tok(&x, *t);
                    }
                }
            }
            let _ = writeln!(self.body, "  resume {{ ptr, i32 }} {exn}");
            self.terminated = true;
        }
    }

    fn scalar(&self, v: V) -> bool {
        self.rc.scalar.contains(&v) || self.rc.raw.contains(&v) || self.rc.num_raw.contains(&v)
    }

    fn cleanup(&self, v: V) -> Vec<Owned> {
        self.rc.cleanups[self.me].get(&v).cloned().unwrap_or_default()
    }

    fn ret_raw(&self, k: Option<&BlockDest>) -> bool {
        match k {
            None => self.rc.ret_raw[self.me],
            Some(b) => self.raw_blocks.contains(&b.label),
        }
    }

    fn ret_num(&self, k: Option<&BlockDest>) -> bool {
        match k {
            None => self.rc.ret_num[self.me],
            Some(b) => self.num_blocks.contains(&b.label),
        }
    }

    fn ptr_of(&mut self, x: &str) -> String {
        let p = self.tmp();
        let _ = writeln!(self.body, "  {p} = inttoptr i64 {x} to ptr");
        p
    }

    fn align_suffix(ty: &str, byte_off: i32) -> &'static str {
        match (ty, byte_off) {
            ("i64", o) if o % 8 == 0 => ", align 8",
            ("i32", o) if o % 4 == 0 => ", align 4",
            ("i16", o) if o % 2 == 0 => ", align 2",
            _ => "",
        }
    }

    fn load_at(&mut self, base_i64: &str, byte_off: i32, ty: &str) -> String {
        let p = self.ptr_of(base_i64);
        let addr = if byte_off == 0 {
            p
        } else {
            let g = self.tmp();
            let _ = writeln!(self.body, "  {g} = getelementptr inbounds i8, ptr {p}, i64 {byte_off}");
            g
        };
        let r = self.tmp();
        let align = Self::align_suffix(ty, byte_off);
        let _ = writeln!(self.body, "  {r} = load {ty}, ptr {addr}{align}");
        r
    }

    fn store_at(&mut self, base_i64: &str, byte_off: i32, ty: &str, val: &str) {
        let p = self.ptr_of(base_i64);
        let addr = if byte_off == 0 {
            p
        } else {
            let g = self.tmp();
            let _ = writeln!(self.body, "  {g} = getelementptr inbounds i8, ptr {p}, i64 {byte_off}");
            g
        };
        let align = Self::align_suffix(ty, byte_off);
        let _ = writeln!(self.body, "  store {ty} {val}, ptr {addr}{align}");
    }

    fn if_ptr(&mut self, x: &str, then: impl FnOnce(&mut Self)) {
        let (bp, done) = (self.blk("ptr"), self.blk("pdone"));
        let low = self.tmp();
        let is_imm = self.tmp();
        let _ = writeln!(self.body, "  {low} = and i64 {x}, 1");
        let _ = writeln!(self.body, "  {is_imm} = icmp ne i64 {low}, 0");
        self.brif(&is_imm, &done, &bp, Prof::None);
        self.label(&bp);
        then(self);
        self.br(&done);
        self.label(&done);
    }

    fn inc(&mut self, x: &str) {
        self.if_ptr(x, |s| {
            let p = s.ptr_of(x);
            let rc = s.tmp();
            let rc1 = s.tmp();
            let _ = writeln!(s.body, "  {rc} = load i32, ptr {p}, align 4");
            let _ = writeln!(s.body, "  {rc1} = add i32 {rc}, 1");
            let _ = writeln!(s.body, "  store i32 {rc1}, ptr {p}, align 4");
        });
    }

    fn dec(&mut self, x: &str) {
        self.if_ptr(x, |s| {
            let p = s.ptr_of(x);
            let rc = s.tmp();
            let one = s.tmp();
            let (bf, bd, done) = (s.blk("free"), s.blk("dec"), s.blk("ddone"));
            let _ = writeln!(s.body, "  {rc} = load i32, ptr {p}, align 4");
            let _ = writeln!(s.body, "  {one} = icmp eq i32 {rc}, 1");
            s.brif(&one, &bf, &bd, Prof::Unlikely);
            s.label(&bf);
            s.rt(FREE, &[x.to_string()]);
            s.br(&done);
            s.label(&bd);
            let rc1 = s.tmp();
            let _ = writeln!(s.body, "  {rc1} = add i32 {rc}, -1");
            let _ = writeln!(s.body, "  store i32 {rc1}, ptr {p}, align 4");
            s.br(&done);
            s.label(&done);
        });
    }

    fn ret(&mut self, mut x: String, k: Option<&BlockDest>) {
        if self.terminated {
            return;
        }
        match k {
            None => {
                if self.rc.ret_raw[self.me] {
                    let x64 = self.tmp();
                    let _ = writeln!(self.body, "  {x64} = sext i32 {x} to i64");
                    x = x64;
                }
                let _ = writeln!(self.body, "  ret i64 {x}");
                self.terminated = true;
            }
            Some(b) => {
                let _ = writeln!(self.body, "  store {} {x}, ptr {}", b.ty, b.slot);
                self.br(&b.label);
            }
        }
    }

    fn t(&mut self, t: &T, k: Option<&BlockDest>) {
        match t {
            T::Let(v, r, body) => {
                let num = self.rc.num_raw.contains(v);
                let (x, raw) = match r {
                    Rhs::Prim(
                        op @ (Op::Eq
                        | Op::Ne
                        | Op::Lt
                        | Op::Le
                        | Op::Gt
                        | Op::Ge
                        | Op::NumEq
                        | Op::NumLt
                        | Op::NumLe
                        | Op::NumGt
                        | Op::NumGe
                        | Op::SEmpty),
                        a,
                    ) => {
                        let cond = if matches!(op, Op::SEmpty) {
                            self.s_empty_cond(a[0])
                        } else if op.num_cmp() {
                            self.num_cmp(*op, a)
                        } else {
                            if let Some((vx, norm_op, c)) = find_int_const_cmp(self.rc, &self.const_ints, *op, a) {
                                self.int_cmps.insert(*v, (vx, norm_op, c));
                            }
                            self.icmp(*op, a)
                        };
                        let cs = self.cond_slot(*v);
                        let _ = writeln!(self.body, "  store i1 {cond}, ptr {cs}");
                        self.cond = Some((*v, cond.clone()));
                        (self.to_bool(&cond), false)
                    }
                    Rhs::Prim(op @ (Op::And | Op::Or), a) if a.len() == 2 => {
                        if let Some((vx, lo, span, outside)) = find_range_cmp(&self.int_cmps, *op, a) {
                            let cond = self.emit_range_cmp(vx, lo, span, outside);
                            self.range_cmps.insert(*v, (vx, lo, span, outside));
                            let cs = self.cond_slot(*v);
                            let _ = writeln!(self.body, "  store i1 {cond}, ptr {cs}");
                            self.cond = Some((*v, cond.clone()));
                            (self.to_bool(&cond), false)
                        } else if self.cond_slots.contains_key(&a[0]) && self.cond_slots.contains_key(&a[1]) {
                            let (c0, c1) = (self.load_cond(a[0]), self.load_cond(a[1]));
                            let cond = self.tmp();
                            let mnem = if matches!(op, Op::And) { "and" } else { "or" };
                            let _ = writeln!(self.body, "  {cond} = {mnem} i1 {c0}, {c1}");
                            let cs = self.cond_slot(*v);
                            let _ = writeln!(self.body, "  store i1 {cond}, ptr {cs}");
                            self.cond = Some((*v, cond.clone()));
                            (self.to_bool(&cond), false)
                        } else {
                            self.cond = None;
                            self.rhs(r, &self.cleanup(*v), num)
                        }
                    }
                    Rhs::Block(bt) => {
                        self.cond = None;
                        self.block_val(bt, num, self.rc.raw.contains(v))
                    }
                    r => {
                        self.cond = None;
                        self.rhs(r, &self.cleanup(*v), num)
                    }
                };
                let x = self.conv(x, raw, self.rc.raw.contains(v));
                self.def_var(*v, &x);
                self.t(body, k);
            }
            T::Let2(v0, v1, f, args, body) => {
                self.cond = None;
                let want: Vec<bool> = self.funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(args, &want);
                let cl = self.cleanup(*v0);
                let (mut r0, mut r1) = self.call2_pad(*f, &xs, &cl);
                let [raw0, raw1] = self.rc.ret2_raw[*f];
                if raw0 {
                    let t = self.tmp();
                    let _ = writeln!(self.body, "  {t} = trunc i64 {r0} to i32");
                    r0 = t;
                }
                if raw1 {
                    let t = self.tmp();
                    let _ = writeln!(self.body, "  {t} = trunc i64 {r1} to i32");
                    r1 = t;
                }
                let r0 = self.conv(r0, raw0, self.rc.raw.contains(v0));
                let r1 = self.conv(r1, raw1, self.rc.raw.contains(v1));
                self.def_var(*v0, &r0);
                self.def_var(*v1, &r1);
                self.t(body, k);
            }
            T::Dup(v, body) => {
                if !self.rc.scalar.contains(v) {
                    let x = self.nat(*v);
                    self.inc(&x);
                }
                self.t(body, k);
            }
            T::Drop(v, body) => {
                if self.rc.tokens.contains(v) {
                    let x = self.nat(*v);
                    self.free_tok(&x, *v);
                } else if !self.rc.scalar.contains(v) {
                    let x = self.nat(*v);
                    self.dec(&x);
                }
                self.t(body, k);
            }
            T::Ret(v) => {
                let x = self.nat(*v);
                let x = self.conv(x, self.rc.raw.contains(v), self.ret_raw(k));
                self.ret(x, k);
            }
            T::Ret2(a, b) => {
                let [r0, r1] = self.rc.ret2_raw[self.me];
                let va = self.abi_i64(*a, r0);
                let vb = self.abi_i64(*b, r1);
                self.ret2_pair(&va, &vb);
            }
            T::Tail(Rhs::Call(f, args)) if *f == self.me && k.is_none() => {
                let params = self.params;
                let want: Vec<bool> = params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.vals(args, &want);
                for (p, x) in params.iter().zip(xs) {
                    self.def_var(*p, &x);
                }
                self.br("lp");
            }
            T::Tail(Rhs::Call(f, args))
                if k.is_none()
                    && self.funcs[self.me].ret2
                    && self.rc.ret2_raw[*f] == self.rc.ret2_raw[self.me] =>
            {
                let want: Vec<bool> = self.funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(args, &want);
                let cc = if self.fastcc[*f] { "fastcc " } else { "" };
                let pair = self.call2_sym(&self.funcs[*f].name, &xs, true, cc);
                let _ = writeln!(self.body, "  ret {{ i64, i64 }} {pair}");
                self.terminated = true;
            }
            T::Tail(Rhs::Call(f, args)) if k.is_none() && self.funcs[self.me].ret2 => {
                let want: Vec<bool> = self.funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(args, &want);
                let (r0, r1) = self.call2_pad(*f, &xs, &[]);
                let [fr0, fr1] = self.rc.ret2_raw[*f];
                let [mr0, mr1] = self.rc.ret2_raw[self.me];
                let r0 = self.conv_ret2_word(r0, fr0, mr0);
                let r1 = self.conv_ret2_word(r1, fr1, mr1);
                self.ret2_pair(&r0, &r1);
            }
            T::Tail(Rhs::Call(f, args)) if k.is_none() && !self.funcs[self.me].ret2 && self.rc.ret_raw[*f] == self.rc.ret_raw[self.me] => {
                let want: Vec<bool> = self.funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(args, &want);
                let cc = if self.fastcc[*f] { "fastcc " } else { "" };
                let res = self.call_sym(&self.funcs[*f].name, &xs, true, cc);
                let _ = writeln!(self.body, "  ret i64 {res}");
                self.terminated = true;
            }
            T::Tail(Rhs::Apply(f, x)) if k.is_none() && !self.rc.ret_raw[self.me] => {
                let (fv, xv) = (self.get(*f), self.get(*x));
                let res = self.call_sym(self.rt_syms[APPLY].0, &[fv, xv], true, "");
                let _ = writeln!(self.body, "  ret i64 {res}");
                self.terminated = true;
            }
            T::Tail(Rhs::Apply2(f, x, y)) if k.is_none() && !self.rc.ret_raw[self.me] => {
                let (fv, xv, yv) = (self.get(*f), self.get(*x), self.get(*y));
                let res = self.call_sym(self.rt_syms[APPLY2].0, &[fv, xv, yv], true, "");
                let _ = writeln!(self.body, "  ret i64 {res}");
                self.terminated = true;
            }
            T::Tail(Rhs::Block(bt)) => {
                self.cond = None;
                self.t(bt, k);
            }
            T::Tail(r) => {
                let num = self.ret_num(k);
                let (x, raw) = self.rhs(r, &[], num);
                let x = self.conv(x, raw, self.ret_raw(k));
                self.ret(x, k);
            }
            T::If(c, a, b) => {
                let cond = match self.cond.take() {
                    Some((v, cond)) if v == *c => cond,
                    _ => match self.range_cmps.get(c).copied() {
                        Some((x, lo, span, outside)) => self.emit_range_cmp(x, lo, span, outside),
                        None => match self.int_cmps.get(c).copied() {
                            Some((x, op, val)) => self.emit_int_const_cmp(x, op, val),
                            None => {
                                if self.cond_slots.contains_key(c) {
                                    self.load_cond(*c)
                                } else {
                                    let cv = self.get(*c);
                                    let t = self.tmp();
                                    let _ = writeln!(self.body, "  {t} = icmp eq i64 {cv}, {TRUE}");
                                    t
                                }
                            }
                        },
                    },
                };
                self.branch(&cond, a, b, k);
            }
            T::IsCtor(x, tag, nf, sole, a, b) => {
                self.cond = None;
                let xv = self.get(*x);
                if *nf == 0 {
                    let cond = self.tmp();
                    let _ = writeln!(self.body, "  {cond} = icmp eq i64 {xv}, {}", imm(*tag as i64));
                    self.branch(&cond, a, b, k);
                } else {
                    let (bc, bb) = (self.blk("ctor"), self.blk("alt"));
                    let cold_b = is_cold_tail(b, self.funcs);
                    let cold_a = is_cold_tail(a, self.funcs);
                    let low = self.tmp();
                    let is_imm = self.tmp();
                    let _ = writeln!(self.body, "  {low} = and i64 {xv}, 1");
                    let _ = writeln!(self.body, "  {is_imm} = icmp ne i64 {low}, 0");
                    self.brif(&is_imm, &bb, &bc, if cold_b { Prof::Unlikely } else { Prof::None });
                    self.label(&bc);
                    if !*sole {
                        let tg16 = self.load_at(&xv, 4, "i16");
                        let cond = self.tmp();
                        let _ = writeln!(self.body, "  {cond} = icmp eq i16 {tg16}, {tag}");
                        let ba = self.blk("hit");
                        let prof = match (cold_a, cold_b) {
                            (true, false) => Prof::Unlikely,
                            (false, true) => Prof::Likely,
                            _ => Prof::None,
                        };
                        self.brif(&cond, &ba, &bb, prof);
                        self.label(&ba);
                    }
                    self.t(a, k);
                    self.label(&bb);
                    self.t(b, k);
                }
            }
            T::Join(j, jb, m) => {
                let bj = self.blk("join");
                self.cond = None;
                self.joins.insert(*j, bj.clone());
                self.t(m, k);
                self.label(&bj);
                self.t(jb, k);
            }
            T::Cell(_, _, _, body) => self.t(body, k),
            T::Jump(j) => {
                let target = self.joins[j].clone();
                self.br(&target);
            }
            T::Fail => {
                self.rt(PATTERN_FAIL, &[]);
                if !self.terminated {
                    let _ = writeln!(self.body, "  unreachable");
                    self.terminated = true;
                }
            }
        }
    }

    fn load_cond(&mut self, c: V) -> String {
        let s = self.cond_slots[&c].clone();
        let t = self.tmp();
        let _ = writeln!(self.body, "  {t} = load i1, ptr {s}");
        t
    }

    fn block_val(&mut self, t: &T, num: bool, raw: bool) -> (String, bool) {
        let label = self.blk("bdone");
        let ty = if raw { "i32" } else { "i64" };
        let slot = format!("%b.{}", self.next_tmp);
        self.next_tmp += 1;
        let _ = writeln!(self.entry_allocas, "  {slot} = alloca {ty}");
        if num {
            self.num_blocks.insert(label.clone());
        }
        if raw {
            self.raw_blocks.insert(label.clone());
        }
        let dest = BlockDest { label, slot, ty };
        self.t(t, Some(&dest));
        self.label(&dest.label);
        let res = self.tmp();
        let _ = writeln!(self.body, "  {res} = load {ty}, ptr {}", dest.slot);
        (res, raw)
    }

    fn branch(&mut self, cond: &str, a: &T, b: &T, k: Option<&BlockDest>) {
        let (ba, bb) = (self.blk("then"), self.blk("else"));
        let mut prof = match (is_cold_tail(a, self.funcs), is_cold_tail(b, self.funcs)) {
            (true, false) => Prof::Unlikely,
            (false, true) => Prof::Likely,
            _ => Prof::None,
        };
        if matches!(prof, Prof::None) && k.is_none() && self.has_self_loop {
            let ta = has_self_tail(a, self.me);
            let tb = has_self_tail(b, self.me);
            if !ta && tb {
                prof = Prof::Unlikely;
            } else if ta && !tb {
                prof = Prof::Likely;
            }
        }
        self.cond = None;
        self.brif(cond, &ba, &bb, prof);
        self.label(&ba);
        self.t(a, k);
        self.label(&bb);
        self.t(b, k);
    }

    fn alloc(&mut self, tag: u16, n: usize) -> String {
        if !self.inline_alloc || n >= 16 {
            let t = tag.to_string();
            let nv = n.to_string();
            return self.rt(ALLOC, &[t, nv]);
        }
        let slot = self.tmp();
        let head = self.tmp();
        let has_head = self.tmp();
        let _ = writeln!(self.body, "  {slot} = getelementptr inbounds [16 x i64], ptr @FREE, i64 0, i64 {n}");
        let _ = writeln!(self.body, "  {head} = load i64, ptr {slot}, align 8");
        let _ = writeln!(self.body, "  {has_head} = icmp ne i64 {head}, 0");
        let (hit, abump, bump_ok, miss, done) = (
            self.blk("ahit"),
            self.blk("abump"),
            self.blk("abok"),
            self.blk("amiss"),
            self.blk("adone"),
        );
        let res_slot = format!("%a.{}", self.next_tmp);
        self.next_tmp += 1;
        let _ = writeln!(self.entry_allocas, "  {res_slot} = alloca i64");
        self.brif(&has_head, &hit, &abump, Prof::Likely);

        let hdr = ((1u64 | (tag as u64) << 32 | (n as u64) << 48) as i64).to_string();
        self.label(&hit);
        let next = self.load_at(&head, 8, "i64");
        let _ = writeln!(self.body, "  store i64 {next}, ptr {slot}, align 8");
        self.store_at(&head, 0, "i64", &hdr);
        let _ = writeln!(self.body, "  store i64 {head}, ptr {res_slot}, align 8");
        self.br(&done);

        self.label(&abump);
        let cur = self.tmp();
        let end_ptr = self.tmp();
        let end = self.tmp();
        let rem = self.tmp();
        let ok = self.tmp();
        let bytes = 8 * (n.max(1) + 1);
        let _ = writeln!(self.body, "  {cur} = load i64, ptr @BUMP, align 8");
        let _ = writeln!(self.body, "  {end_ptr} = getelementptr inbounds [2 x i64], ptr @BUMP, i64 0, i64 1");
        let _ = writeln!(self.body, "  {end} = load i64, ptr {end_ptr}, align 8");
        let _ = writeln!(self.body, "  {rem} = sub i64 {end}, {cur}");
        let _ = writeln!(self.body, "  {ok} = icmp uge i64 {rem}, {bytes}");
        self.brif(&ok, &bump_ok, &miss, Prof::Likely);

        self.label(&bump_ok);
        let next_cur = self.tmp();
        let _ = writeln!(self.body, "  {next_cur} = add i64 {cur}, {bytes}");
        let _ = writeln!(self.body, "  store i64 {next_cur}, ptr @BUMP, align 8");
        self.store_at(&cur, 0, "i64", &hdr);
        let _ = writeln!(self.body, "  store i64 {cur}, ptr {res_slot}, align 8");
        self.br(&done);

        self.label(&miss);
        let p = self.rt(ALLOC, &[tag.to_string(), n.to_string()]);
        let _ = writeln!(self.body, "  store i64 {p}, ptr {res_slot}, align 8");
        self.br(&done);

        self.label(&done);
        let r = self.tmp();
        let _ = writeln!(self.body, "  {r} = load i64, ptr {res_slot}, align 8");
        r
    }

    fn free_cell(&mut self, x: &str, n: u16) {
        if !self.inline_alloc || n >= 16 {
            self.rt(FREE_RAW, &[x.to_string()]);
            return;
        }
        let slot = self.tmp();
        let head = self.tmp();
        let _ = writeln!(self.body, "  {slot} = getelementptr inbounds [16 x i64], ptr @FREE, i64 0, i64 {n}");
        let _ = writeln!(self.body, "  {head} = load i64, ptr {slot}, align 8");
        self.store_at(x, 8, "i64", &head);
        let _ = writeln!(self.body, "  store i64 {x}, ptr {slot}, align 8");
    }

    fn free_tok(&mut self, x: &str, t: V) {
        if self.inline_alloc {
            if let Some(&nf) = self.rc.tok_nf.get(&t).filter(|&&n| n < 16) {
                let (bf, done) = (self.blk("ft"), self.blk("ftdone"));
                let nz = self.tmp();
                let _ = writeln!(self.body, "  {nz} = icmp ne i64 {x}, 0");
                self.brif(&nz, &bf, &done, Prof::None);
                self.label(&bf);
                self.free_cell(x, nf);
                self.br(&done);
                self.label(&done);
                return;
            }
        }
        self.rt(FREE_RAW, &[x.to_string()]);
    }

    fn encode_field(&mut self, fk: FieldKind, arg: V) -> String {
        match fk {
            FieldKind::RawInt => {
                let v32 = self.rw(arg);
                let x = self.tmp();
                let _ = writeln!(self.body, "  {x} = sext i32 {v32} to i64");
                x
            }
            FieldKind::RawNum => {
                debug_assert!(self.rc.num_raw.contains(&arg));
                self.get(arg)
            }
            FieldKind::Tagged => self.get(arg),
        }
    }

    fn store_ctor_field(&mut self, p: &str, tag: u16, nf: u16, i: usize, arg: V) {
        let x = self.encode_field(self.rc.field_kind(tag, nf, i as u16), arg);
        self.store_at(p, 8 + 8 * i as i32, "i64", &x);
    }

    fn store_ctor_fields(&mut self, p: &str, tag: u16, args: &[V]) {
        if tag == REC && args.len() % 2 == 0 {
            for (j, pair) in args.chunks_exact(2).enumerate() {
                let kv = self.get(pair[0]);
                self.store_at(p, 8 + 16 * j as i32, "i64", &kv);
                let fk = self.const_imms.get(&pair[0]).map_or(FieldKind::Tagged, |&lbl| self.rc.rec_field_kind(lbl));
                let x = self.encode_field(fk, pair[1]);
                self.store_at(p, 16 + 16 * j as i32, "i64", &x);
            }
            return;
        }
        let nf = args.len() as u16;
        for (i, &a) in args.iter().enumerate() {
            self.store_ctor_field(p, tag, nf, i, a);
        }
    }

    fn num_operand(&mut self, v: V) -> String {
        let bits = if self.rc.num_raw.contains(&v) {
            self.nat(v)
        } else {
            let p = self.get(v);
            self.load_at(&p, 8, "i64")
        };
        let d = self.tmp();
        let _ = writeln!(self.body, "  {d} = bitcast i64 {bits} to double");
        d
    }

    fn num_result(&mut self, op: Op, a: &[V], num: bool) -> String {
        let r = match op {
            Op::IntToNum => {
                let i = self.rw(a[0]);
                let d = self.tmp();
                let _ = writeln!(self.body, "  {d} = sitofp i32 {i} to double");
                d
            }
            _ => {
                let (x, y) = (self.num_operand(a[0]), self.num_operand(a[1]));
                let d = self.tmp();
                let mnem = match op {
                    Op::NumAdd => "fadd",
                    Op::NumSub => "fsub",
                    Op::NumMul => "fmul",
                    _ => "fdiv",
                };
                let _ = writeln!(self.body, "  {d} = {mnem} double {x}, {y}");
                d
            }
        };
        let bits = self.tmp();
        let _ = writeln!(self.body, "  {bits} = bitcast double {r} to i64");
        if num {
            bits
        } else {
            let p = self.alloc(NUM, 1);
            self.store_at(&p, 8, "i64", &bits);
            p
        }
    }

    fn num_cmp(&mut self, op: Op, a: &[V]) -> String {
        let (x, y) = (self.num_operand(a[0]), self.num_operand(a[1]));
        let cc = match op {
            Op::NumEq => "oeq",
            Op::NumLt => "olt",
            Op::NumLe => "ole",
            Op::NumGt => "ogt",
            _ => "oge",
        };
        let c = self.tmp();
        let _ = writeln!(self.body, "  {c} = fcmp {cc} double {x}, {y}");
        c
    }

    fn s_empty_cond(&mut self, v: V) -> String {
        let s = self.get(v);
        let (bp, bi, done) = (self.blk("sep"), self.blk("sei"), self.blk("sed"));
        let ptr = self.tmp();
        let is_ptr = self.tmp();
        let _ = writeln!(self.body, "  {ptr} = and i64 {s}, 1");
        let _ = writeln!(self.body, "  {is_ptr} = icmp eq i64 {ptr}, 0");
        self.brif(&is_ptr, &bp, &bi, Prof::Likely);
        self.label(&bp);
        let len = self.load_at(&s, 8, "i64");
        let is_z = self.tmp();
        let _ = writeln!(self.body, "  {is_z} = icmp eq i64 {len}, 0");
        self.br(&done);
        self.label(&bi);
        self.br(&done);
        self.label(&done);
        let res = self.tmp();
        let _ = writeln!(self.body, "  {res} = phi i1 [ {is_z}, %{bp} ], [ false, %{bi} ]");
        res
    }

    fn emit_int_const_cmp(&mut self, x: V, op: Op, k: i32) -> String {
        let xv = self.nat(x);
        let cc = match op {
            Op::Lt => "slt",
            Op::Le => "sle",
            Op::Gt => "sgt",
            _ => "sge",
        };
        let c = self.tmp();
        let _ = writeln!(self.body, "  {c} = icmp {cc} i32 {xv}, {k}");
        c
    }

    fn emit_range_cmp(&mut self, x: V, lo: i32, span: u32, outside: bool) -> String {
        let xv = self.nat(x);
        let diff = if lo == 0 {
            xv
        } else {
            let d = self.tmp();
            let _ = writeln!(self.body, "  {d} = add i32 {xv}, {}", lo.wrapping_neg());
            d
        };
        let cc = if outside { "ugt" } else { "ule" };
        let c = self.tmp();
        let _ = writeln!(self.body, "  {c} = icmp {cc} i32 {diff}, {span}");
        c
    }

    fn to_bool(&mut self, c: &str) -> String {
        let z = self.tmp();
        let s = self.tmp();
        let r = self.tmp();
        let _ = writeln!(self.body, "  {z} = zext i1 {c} to i64");
        let _ = writeln!(self.body, "  {s} = shl i64 {z}, 1");
        let _ = writeln!(self.body, "  {r} = or i64 {s}, 1");
        r
    }

    fn ordering(&mut self, lt: &str, eq: &str, ords: [String; 3]) -> String {
        let ge = self.tmp();
        let r = self.tmp();
        let _ = writeln!(self.body, "  {ge} = select i1 {eq}, i64 {}, i64 {}", ords[1], ords[2]);
        let _ = writeln!(self.body, "  {r} = select i1 {lt}, i64 {}, i64 {ge}", ords[0]);
        r
    }

    fn cmp_operands(&mut self, u: V, v: V) -> (String, String, &'static str) {
        if self.rc.raw.contains(&u) && self.rc.raw.contains(&v) {
            (self.nat(u), self.nat(v), "i32")
        } else {
            (self.get(u), self.get(v), "i64")
        }
    }

    fn icmp(&mut self, op: Op, a: &[V]) -> String {
        let (x, y, ty) = self.cmp_operands(a[0], a[1]);
        let cc = match op {
            Op::Eq => "eq",
            Op::Ne => "ne",
            Op::Lt => "slt",
            Op::Le => "sle",
            Op::Gt => "sgt",
            _ => "sge",
        };
        let c = self.tmp();
        let _ = writeln!(self.body, "  {c} = icmp {cc} {ty} {x}, {y}");
        c
    }

    fn rhs(&mut self, r: &Rhs, cl: &[Owned], num: bool) -> (String, bool) {
        match r {
            Rhs::Imm(n) => (n.to_string(), false),
            Rhs::Int(n) => ((*n as i32).to_string(), true),
            Rhs::Prim(op, a) if op.yields_num() => (self.num_result(*op, a, num), false),
            Rhs::Prim(op, a) if op.num_cmp() => {
                let c = self.num_cmp(*op, a);
                (self.to_bool(&c), false)
            }
            Rhs::Prim(op, a) => self.prim(*op, a, cl),
            Rhs::Call(f, a) => {
                let want: Vec<bool> = self.funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(a, &want);
                let cc = if self.fastcc[*f] { "fastcc " } else { "" };
                let call_cl: &[Owned] = if self.nounwind[*f] { &[] } else { cl };
                let res = self.call_pad(&self.funcs[*f].name, &xs, call_cl, cc);
                if self.rc.ret_raw[*f] {
                    let r32 = self.tmp();
                    let _ = writeln!(self.body, "  {r32} = trunc i64 {res} to i32");
                    (r32, true)
                } else {
                    (res, false)
                }
            }
            Rhs::Alloc(tag, a) => {
                let p = self.alloc(*tag, a.len());
                self.store_ctor_fields(&p, *tag, a);
                (p, false)
            }
            Rhs::Clo(f, caps) => {
                let e2 = self.entry2.get(f).copied();
                let skip = 1 + e2.is_some() as usize;
                let p = self.alloc(if e2.is_some() { CLO2 } else { CLO }, caps.len() + skip);
                let fn_i64 = self.tmp();
                let _ = writeln!(self.body, "  {fn_i64} = ptrtoint ptr {} to i64", sym(&self.funcs[*f].name));
                self.store_at(&p, 8, "i64", &fn_i64);
                if let Some(g) = e2 {
                    let fn2 = self.tmp();
                    let _ = writeln!(self.body, "  {fn2} = ptrtoint ptr {} to i64", sym(&self.funcs[g].name));
                    self.store_at(&p, 16, "i64", &fn2);
                }
                for (i, &a) in caps.iter().enumerate() {
                    let x = self.get(a);
                    self.store_at(&p, 8 + 8 * (skip + i) as i32, "i64", &x);
                }
                (p, false)
            }
            Rhs::Apply(f, x) => {
                let (fv, xv) = (self.get(*f), self.get(*x));
                (self.rt_pad(APPLY, &[fv, xv], cl), false)
            }
            Rhs::Apply2(f, x, y) => {
                let (fv, xv, yv) = (self.get(*f), self.get(*x), self.get(*y));
                (self.rt_pad(APPLY2, &[fv, xv, yv], cl), false)
            }
            Rhs::Select(x, k) => {
                let xv = self.get(*x);
                if self.rc.rec_raw.contains(k) {
                    let v = match known_rec_offset(self.rc, *x, *k) {
                        Some(off) => self.load_at(&xv, off, "i32"),
                        None => {
                            let s = self.field_slot_impl(&xv, *k);
                            self.load_at(&s, 0, "i32")
                        }
                    };
                    (v, true)
                } else {
                    let v = match known_rec_offset(self.rc, *x, *k) {
                        Some(off) => self.load_at(&xv, off, "i64"),
                        None => {
                            let s = self.field_slot_impl(&xv, *k);
                            self.load_at(&s, 0, "i64")
                        }
                    };
                    if !self.rc.rec_scalar.contains(k) {
                        self.inc(&v);
                    }
                    (v, false)
                }
            }
            Rhs::Copy(x) => {
                let xv = self.get(*x);
                let (unique, shared, done) = (self.blk("cuniq"), self.blk("cshared"), self.blk("cdone"));
                let slot = format!("%cp.{}", self.next_tmp);
                self.next_tmp += 1;
                let _ = writeln!(self.entry_allocas, "  {slot} = alloca i64");
                let rc = self.load_at(&xv, 0, "i32");
                let one = self.tmp();
                let _ = writeln!(self.body, "  {one} = icmp eq i32 {rc}, 1");
                self.brif(&one, &unique, &shared, Prof::Likely);
                self.label(&unique);
                let _ = writeln!(self.body, "  store i64 {xv}, ptr {slot}");
                self.br(&done);
                self.label(&shared);
                let c = self.rt(COPY, &[xv]);
                let _ = writeln!(self.body, "  store i64 {c}, ptr {slot}");
                self.br(&done);
                self.label(&done);
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = load i64, ptr {slot}");
                (r, false)
            }
            Rhs::Set(r, k, v) => {
                let rv = self.get(*r);
                let vv = self.encode_field(self.rc.rec_field_kind(*k), *v);
                if let Some(off) = known_rec_offset(self.rc, *r, *k) {
                    if !self.rc.rec_scalar.contains(k) {
                        let old = self.load_at(&rv, off, "i64");
                        self.store_at(&rv, off, "i64", &vv);
                        self.dec(&old);
                    } else {
                        self.store_at(&rv, off, "i64", &vv);
                    }
                } else {
                    let s = self.field_slot_impl(&rv, *k);
                    if !self.rc.rec_scalar.contains(k) {
                        let old = self.load_at(&s, 0, "i64");
                        self.store_at(&s, 0, "i64", &vv);
                        self.dec(&old);
                    } else {
                        self.store_at(&s, 0, "i64", &vv);
                    }
                }
                (rv, false)
            }
            Rhs::AllocAt(tok, tag, a) => {
                let tv = self.get(*tok);
                let origin = self.rc.tok_origin.get(tok).copied();
                let (reuse, fresh, done) = (self.blk("reuse"), self.blk("fresh"), self.blk("adone"));
                let slot = format!("%aa.{}", self.next_tmp);
                self.next_tmp += 1;
                let _ = writeln!(self.entry_allocas, "  {slot} = alloca i64");
                let has_tok = self.tmp();
                let _ = writeln!(self.body, "  {has_tok} = icmp ne i64 {tv}, 0");
                self.brif(&has_tok, &reuse, &fresh, Prof::Likely);

                self.label(&reuse);
                if !self.inline_alloc { self.rt(COUNT_REUSE, &[]); }
                if origin.is_none_or(|(_, orig_tag)| orig_tag != *tag) {
                    let hdr = (1u64 | (*tag as u64) << 32 | (a.len() as u64) << 48) as i64;
                    self.store_at(&tv, 0, "i64", &hdr.to_string());
                }
                for (i, &arg) in a.iter().enumerate() {
                    let unchanged = origin.is_some_and(|(orig_cell, orig_tag)| {
                        self.rc.field_kind(orig_tag, a.len() as u16, i as u16) == self.rc.field_kind(*tag, a.len() as u16, i as u16)
                            && self.rc.field_src.get(&arg) == Some(&(orig_cell, i as u16))
                    });
                    if !unchanged {
                        self.store_ctor_field(&tv, *tag, a.len() as u16, i, arg);
                    }
                }
                let _ = writeln!(self.body, "  store i64 {tv}, ptr {slot}");
                self.br(&done);

                self.label(&fresh);
                let p = self.rt(ALLOC, &[tag.to_string(), a.len().to_string()]);
                self.store_ctor_fields(&p, *tag, a);
                let _ = writeln!(self.body, "  store i64 {p}, ptr {slot}");
                self.br(&done);

                self.label(&done);
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = load i64, ptr {slot}");
                (r, false)
            }
            Rhs::Field(x, i, sh) => {
                let xv = self.get(*x);
                let off = 8 + 8 * *i as i32;
                if sh.is_some_and(|(tag, nf)| self.rc.field_raw.contains(&(tag, nf, *i))) {
                    (self.load_at(&xv, off, "i32"), true)
                } else {
                    (self.load_at(&xv, off, "i64"), false)
                }
            }
            Rhs::Block(t) => self.block_val(t, num, false),
            Rhs::DropSpec { x, nf, kept, reuse, mask } => {
                let xv = self.get(*x);
                let (uniq, shared, done) = (self.blk("duniq"), self.blk("dshared"), self.blk("dsdone"));
                let slot = format!("%ds.{}", self.next_tmp);
                self.next_tmp += 1;
                let _ = writeln!(self.entry_allocas, "  {slot} = alloca i64");
                let rc = self.load_at(&xv, 0, "i32");
                let one = self.tmp();
                let _ = writeln!(self.body, "  {one} = icmp eq i32 {rc}, 1");
                self.brif(&one, &uniq, &shared, Prof::Likely);

                self.label(&uniq);
                for i in (0..*nf).filter(|i| !kept.iter().any(|(_, k)| k == i) && (*i >= 64 || (mask >> i) & 1 == 0)) {
                    let f = self.load_at(&xv, 8 + 8 * i as i32, "i64");
                    self.dec(&f);
                }
                if *reuse {
                    let nn = self.tmp();
                    let _ = writeln!(self.body, "  {nn} = icmp ne i64 {xv}, 0");
                    let _ = writeln!(self.body, "  call void @llvm.assume(i1 {nn})");
                    let _ = writeln!(self.body, "  store i64 {xv}, ptr {slot}");
                } else {
                    self.free_cell(&xv, *nf);
                    let _ = writeln!(self.body, "  store i64 0, ptr {slot}");
                }
                self.br(&done);

                self.label(&shared);
                for &(v, _) in kept {
                    let f = self.get(v);
                    self.inc(&f);
                }
                let rc1 = self.tmp();
                let _ = writeln!(self.body, "  {rc1} = add i32 {rc}, -1");
                self.store_at(&xv, 0, "i32", &rc1);
                let _ = writeln!(self.body, "  store i64 0, ptr {slot}");
                self.br(&done);

                self.label(&done);
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = load i64, ptr {slot}");
                (r, false)
            }
            Rhs::FreeToken(t) => {
                let tv = self.nat(*t);
                self.free_tok(&tv, *t);
                (UNIT.to_string(), false)
            }
            Rhs::Print(x) => {
                let xv = self.get(*x);
                self.rt(PRINT, &[xv]);
                (UNIT.to_string(), false)
            }
            Rhs::Static(i) => match self.rc.num_statics.get(i) {
                Some(&bits) if num => (bits.to_string(), false),
                _ => {
                    let r = self.tmp();
                    let _ = writeln!(self.body, "  {r} = ptrtoint ptr @pursc_static{i} to i64");
                    (r, false)
                }
            },
            Rhs::Global(k) => {
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = load i64, ptr @pursc_caf{k}, align 8");
                (r, false)
            }
            Rhs::SetGlobal(k, v) => {
                let x = self.get(*v);
                let _ = writeln!(self.body, "  store i64 {x}, ptr @pursc_caf{k}, align 8");
                self.rt(IMMORTAL, &[x]);
                (UNIT.to_string(), false)
            }
        }
    }

    fn field_slot_impl(&mut self, r: &str, label: i64) -> String {
        let (probe, head, next, fail, hit, scanned, done) = (
            self.blk("hprobe"),
            self.blk("hhead"),
            self.blk("hnext"),
            self.blk("hfail"),
            self.blk("hhit"),
            self.blk("hscan"),
            self.blk("hdone"),
        );
        let idx = ((label >> 1) as usize) % HINTS;
        let hint = self.tmp();
        let _ = writeln!(self.body, "  {hint} = getelementptr inbounds [{HINTS} x i64], ptr @HINTS, i64 0, i64 {idx}");

        let nf16 = self.load_at(r, 6, "i16");
        let nf = self.tmp();
        let words = self.tmp();
        let end = self.tmp();
        let off = self.tmp();
        let inb = self.tmp();
        let _ = writeln!(self.body, "  {nf} = zext i16 {nf16} to i64");
        let _ = writeln!(self.body, "  {words} = shl i64 {nf}, 3");
        let _ = writeln!(self.body, "  {end} = add i64 {words}, 8");
        let _ = writeln!(self.body, "  {off} = load i64, ptr {hint}, align 8");
        let _ = writeln!(self.body, "  {inb} = icmp slt i64 {off}, {end}");

        let i_slot = format!("%hi.{}", self.next_tmp);
        let a_slot = format!("%ha.{}", self.next_tmp);
        let v_slot = format!("%hv.{}", self.next_tmp);
        self.next_tmp += 1;
        let _ = writeln!(self.entry_allocas, "  {i_slot} = alloca i64");
        let _ = writeln!(self.entry_allocas, "  {a_slot} = alloca i64");
        let _ = writeln!(self.entry_allocas, "  {v_slot} = alloca i64");

        let _ = writeln!(self.body, "  store i64 8, ptr {i_slot}");
        self.brif(&inb, &probe, &head, Prof::Likely);

        self.label(&probe);
        let pa = self.tmp();
        let _ = writeln!(self.body, "  {pa} = add i64 {r}, {off}");
        let pl = self.load_at(&pa, 0, "i64");
        let _ = writeln!(self.body, "  store i64 {pa}, ptr {a_slot}");
        let pfound = self.tmp();
        let _ = writeln!(self.body, "  {pfound} = icmp eq i64 {pl}, {label}");
        self.brif(&pfound, &hit, &head, Prof::Likely);

        self.label(&head);
        let cur_i = self.tmp();
        let _ = writeln!(self.body, "  {cur_i} = load i64, ptr {i_slot}");
        let addr = self.tmp();
        let _ = writeln!(self.body, "  {addr} = add i64 {r}, {cur_i}");
        let l_val = self.load_at(&addr, 0, "i64");
        let found = self.tmp();
        let _ = writeln!(self.body, "  {found} = icmp eq i64 {l_val}, {label}");
        self.brif(&found, &scanned, &next, Prof::None);

        self.label(&next);
        let j = self.tmp();
        let more = self.tmp();
        let _ = writeln!(self.body, "  {j} = add i64 {cur_i}, 16");
        let _ = writeln!(self.body, "  store i64 {j}, ptr {i_slot}");
        let _ = writeln!(self.body, "  {more} = icmp slt i64 {j}, {end}");
        self.brif(&more, &head, &fail, Prof::Likely);

        self.label(&fail);
        let _ = writeln!(self.body, "  unreachable");
        self.terminated = true;

        self.label(&scanned);
        let _ = writeln!(self.body, "  store i64 {cur_i}, ptr {hint}, align 8");
        let _ = writeln!(self.body, "  store i64 {addr}, ptr {a_slot}");
        self.br(&hit);

        self.label(&hit);
        let ha = self.tmp();
        let hv = self.tmp();
        let _ = writeln!(self.body, "  {ha} = load i64, ptr {a_slot}");
        let _ = writeln!(self.body, "  {hv} = add i64 {ha}, 8");
        let _ = writeln!(self.body, "  store i64 {hv}, ptr {v_slot}");
        self.br(&done);

        self.label(&done);
        let out = self.tmp();
        let _ = writeln!(self.body, "  {out} = load i64, ptr {v_slot}");
        out
    }

    fn prim(&mut self, op: Op, a: &[V], cl: &[Owned]) -> (String, bool) {
        match op {
            Op::Fill(i) => {
                let (c, v) = (self.get(a[0]), self.get(a[1]));
                self.store_at(&c, 8 + 8 * i as i32, "i64", &v);
                (UNIT.to_string(), false)
            }
            Op::Ext(i) if foreign::ext(i).sym == "rt_ref_read" => {
                let r = self.get(a[0]);
                let v = self.load_at(&r, 8, "i64");
                if !self.rc.ref_scalar.contains(&a[0]) {
                    self.inc(&v);
                }
                (v, false)
            }
            Op::Ext(i) if matches!(foreign::ext(i).sym, "rt_ref_write" | "rt_st_write") => {
                let is_st = foreign::ext(i).sym == "rt_st_write";
                let (v, r) = (self.get(a[0]), self.get(a[1]));
                let scalar = self.scalar(a[0]);
                if self.rc.ref_scalar.contains(&a[1]) {
                    self.store_at(&r, 8, "i64", &v);
                } else {
                    if !scalar {
                        self.inc(&v);
                    }
                    let old = self.load_at(&r, 8, "i64");
                    self.store_at(&r, 8, "i64", &v);
                    self.dec(&old);
                    if !scalar && !self.allocs.get(&a[0]).is_some_and(|fs| fs.iter().all(|f| self.scalar(*f))) {
                        self.if_ptr(&v, |s| {
                            s.rt(CANDIDATE, &[r.clone(), v.clone()]);
                        });
                    }
                }
                if is_st {
                    if !scalar {
                        self.inc(&v);
                    }
                    (v, false)
                } else {
                    (UNIT.to_string(), false)
                }
            }
            Op::Add | Op::Sub | Op::Mul => {
                let (x, y) = (self.rw(a[0]), self.rw(a[1]));
                let mnem = match op {
                    Op::Add => "add",
                    Op::Sub => "sub",
                    _ => "mul",
                };
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = {mnem} i32 {x}, {y}");
                (r, true)
            }
            Op::Div | Op::Mod => {
                if let Some(&d) = self.const_ints.get(&a[1]).filter(|&&d| d >= 1 && d <= i32::MAX as i64) {
                    let x32 = self.rw(a[0]);
                    if d == 1 {
                        return (if matches!(op, Op::Mod) { "0".into() } else { x32 }, true);
                    }
                    if (d as u64).is_power_of_two() {
                        let r = self.tmp();
                        if matches!(op, Op::Mod) {
                            let _ = writeln!(self.body, "  {r} = and i32 {x32}, {}", d - 1);
                        } else {
                            let _ = writeln!(self.body, "  {r} = ashr i32 {x32}, {}", d.trailing_zeros());
                        }
                        return (r, true);
                    }
                    let x = self.tmp();
                    let _ = writeln!(self.body, "  {x} = sext i32 {x32} to i64");
                    let m = (((1u128 << 64) + (d as u128) - 1) / (d as u128)) as i64;
                    let x128 = self.tmp();
                    let p128 = self.tmp();
                    let s128 = self.tmp();
                    let q0 = self.tmp();
                    let qd = self.tmp();
                    let rem = self.tmp();
                    let adj = self.tmp();
                    let _ = writeln!(self.body, "  {x128} = sext i64 {x} to i128");
                    let _ = writeln!(self.body, "  {p128} = mul i128 {x128}, {m}");
                    let _ = writeln!(self.body, "  {s128} = ashr i128 {p128}, 64");
                    let _ = writeln!(self.body, "  {q0} = trunc i128 {s128} to i64");
                    let _ = writeln!(self.body, "  {qd} = mul i64 {q0}, {d}");
                    let _ = writeln!(self.body, "  {rem} = sub i64 {x}, {qd}");
                    let _ = writeln!(self.body, "  {adj} = icmp sge i64 {rem}, {d}");
                    if matches!(op, Op::Mod) {
                        let r64 = self.tmp();
                        let r32 = self.tmp();
                        let _ = writeln!(self.body, "  {r64} = select i1 {adj}, i64 0, i64 {rem}");
                        let _ = writeln!(self.body, "  {r32} = trunc i64 {r64} to i32");
                        return (r32, true);
                    } else {
                        let q1 = self.tmp();
                        let q = self.tmp();
                        let q32 = self.tmp();
                        let _ = writeln!(self.body, "  {q1} = add i64 {q0}, 1");
                        let _ = writeln!(self.body, "  {q} = select i1 {adj}, i64 {q1}, i64 {q0}");
                        let _ = writeln!(self.body, "  {q32} = trunc i64 {q} to i32");
                        return (q32, true);
                    }
                }
                let (x32, b32) = (self.rw(a[0]), self.rw(a[1]));
                let x = self.tmp();
                let b = self.tmp();
                let zero = self.tmp();
                let bs = self.tmp();
                let r = self.tmp();
                let neg = self.tmp();
                let blt0 = self.tmp();
                let negb = self.tmp();
                let ab = self.tmp();
                let radj = self.tmp();
                let r2 = self.tmp();
                let _ = writeln!(self.body, "  {x} = sext i32 {x32} to i64");
                let _ = writeln!(self.body, "  {b} = sext i32 {b32} to i64");
                let _ = writeln!(self.body, "  {zero} = icmp eq i64 {b}, 0");
                let _ = writeln!(self.body, "  {bs} = select i1 {zero}, i64 1, i64 {b}");
                let _ = writeln!(self.body, "  {r} = srem i64 {x}, {bs}");
                let _ = writeln!(self.body, "  {neg} = icmp slt i64 {r}, 0");
                let _ = writeln!(self.body, "  {blt0} = icmp slt i64 {bs}, 0");
                let _ = writeln!(self.body, "  {negb} = sub i64 0, {bs}");
                let _ = writeln!(self.body, "  {ab} = select i1 {blt0}, i64 {negb}, i64 {bs}");
                let _ = writeln!(self.body, "  {radj} = add i64 {r}, {ab}");
                let _ = writeln!(self.body, "  {r2} = select i1 {neg}, i64 {radj}, i64 {r}");
                let n = if matches!(op, Op::Mod) {
                    r2
                } else {
                    let d = self.tmp();
                    let q = self.tmp();
                    let _ = writeln!(self.body, "  {d} = sub i64 {x}, {r2}");
                    let _ = writeln!(self.body, "  {q} = sdiv i64 {d}, {bs}");
                    q
                };
                let n2 = self.tmp();
                let n32 = self.tmp();
                let _ = writeln!(self.body, "  {n2} = select i1 {zero}, i64 0, i64 {n}");
                let _ = writeln!(self.body, "  {n32} = trunc i64 {n2} to i32");
                (n32, true)
            }
            Op::Max | Op::Min => {
                let (x, y, ty) = self.cmp_operands(a[0], a[1]);
                let raw = self.rc.raw.contains(&a[0]) && self.rc.raw.contains(&a[1]);
                let cc = if matches!(op, Op::Max) { "sgt" } else { "slt" };
                let c = self.tmp();
                let r = self.tmp();
                let _ = writeln!(self.body, "  {c} = icmp {cc} {ty} {x}, {y}");
                let _ = writeln!(self.body, "  {r} = select i1 {c}, {ty} {x}, {ty} {y}");
                (r, raw)
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq | Op::Ne => {
                let c = self.icmp(op, a);
                (self.to_bool(&c), false)
            }
            Op::OrdInt => {
                let (x, y, ty) = self.cmp_operands(a[3], a[4]);
                let lt = self.tmp();
                let eq = self.tmp();
                let _ = writeln!(self.body, "  {lt} = icmp slt {ty} {x}, {y}");
                let _ = writeln!(self.body, "  {eq} = icmp eq {ty} {x}, {y}");
                let ords = [self.get(a[0]), self.get(a[1]), self.get(a[2])];
                (self.ordering(&lt, &eq, ords), false)
            }
            Op::AIdx => {
                let xs = self.get(a[0]);
                let i32 = self.rw(a[1]);
                let i64 = self.tmp();
                let off = self.tmp();
                let addr = self.tmp();
                let _ = writeln!(self.body, "  {i64} = sext i32 {i32} to i64");
                let _ = writeln!(self.body, "  {off} = shl i64 {i64}, 3");
                let _ = writeln!(self.body, "  {addr} = add i64 {xs}, {off}");
                let v = self.load_at(&addr, 16, "i64");
                self.inc(&v);
                (v, false)
            }
            Op::SEmpty => {
                let c = self.s_empty_cond(a[0]);
                (self.to_bool(&c), false)
            }
            _ => {
                let x: Vec<String> = a.iter().map(|v| self.get(*v)).collect();
                (self.prim_tagged(op, &x, cl), false)
            }
        }
    }

    fn prim_tagged(&mut self, op: Op, x: &[String], cl: &[Owned]) -> String {
        match op {
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Max | Op::Min | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq | Op::Ne | Op::OrdInt | Op::SEmpty | Op::AIdx => unreachable!("prim handles {op:?}"),
            Op::NumAdd | Op::NumSub | Op::NumMul | Op::NumDiv | Op::NumEq | Op::NumLt | Op::NumLe | Op::NumGt | Op::NumGe | Op::IntToNum => unreachable!("rhs handles {op:?}"),
            Op::And => {
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = and i64 {}, {}", x[0], x[1]);
                r
            }
            Op::Or => {
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = or i64 {}, {}", x[0], x[1]);
                r
            }
            Op::Not => {
                let r = self.tmp();
                let _ = writeln!(self.body, "  {r} = xor i64 {}, 2", x[0]);
                r
            }
            Op::OrdStr => {
                let r = self.rt(STR_CMP, &x[3..]);
                let lt = self.tmp();
                let eq = self.tmp();
                let _ = writeln!(self.body, "  {lt} = icmp slt i64 {r}, 0");
                let _ = writeln!(self.body, "  {eq} = icmp eq i64 {r}, 0");
                self.ordering(&lt, &eq, [x[0].clone(), x[1].clone(), x[2].clone()])
            }
            Op::SAppend => self.rt(STR_APPEND, x),
            Op::SAppend3 => self.rt(STR_APPEND3, x),
            Op::SEq => self.rt(STR_EQ, x),
            Op::ShowInt => self.rt(SHOW_INT, x),
            Op::ShowStr => self.rt(SHOW_STR, x),
            Op::PureE => self.rt(PURE_E, x),
            Op::BindE => self.rt(BIND_E, x),
            Op::UntilE => self.rt(UNTIL_E, x),
            Op::WhileE => self.rt(WHILE_E, x),
            Op::ForE => self.rt(FOR_E, x),
            Op::Log => self.rt(LOG_E, x),
            Op::ArrMap => self.rt_pad(ARR_MAP, x, cl),
            Op::ArrBind => self.rt_pad(ARR_BIND, x, cl),
            Op::ArrConcat => self.rt(ARR_CONCAT, x),
            Op::ShowArr => self.rt_pad(SHOW_ARR, x, cl),
            Op::ArrEq => self.rt_pad(ARR_EQ, x, cl),
            Op::ArrOrd => self.rt_pad(ARR_ORD, x, cl),
            Op::SplitMask => self.rt_pad(STR_SPLIT_MASK, x, cl),
            Op::Serve => self.rt_pad(SERVE, x, cl),
            Op::Ext(i) => self.rt_pad(RUNTIME.len() + i, x, cl),
            Op::UserExt(i, _) => self.rt_pad(self.user_base + i, x, cl),
            Op::Fill(_) => unreachable!("Fill is emitted in prim"),
            Op::ALen => {
                let n = self.load_at(&x[0], 8, "i64");
                let sh = self.tmp();
                let r = self.tmp();
                let _ = writeln!(self.body, "  {sh} = shl i64 {n}, 1");
                let _ = writeln!(self.body, "  {r} = or i64 {sh}, 1");
                r
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foreign;
    use crate::repr;

    fn ext_op(sym_name: &str) -> Op {
        Op::Ext(foreign::exts().position(|e| e.sym == sym_name).unwrap())
    }

    #[test]
    fn emits_valid_llvm_ir_for_raw_loop_statics_and_eh() {
        let throw_op = ext_op("rt_throw_exception");
        let ref_new = ext_op("rt_ref_new");
        let ref_read = ext_op("rt_ref_read");
        let loop_body = T::Let(
            12,
            Rhs::Int(0),
            bx(T::Let(
                13,
                Rhs::Prim(Op::Eq, vec![10, 12]),
                bx(T::If(
                    13,
                    bx(T::Ret(10)),
                    bx(T::Let(
                        14,
                        Rhs::Prim(ref_read, vec![11, 12]),
                        bx(T::Let(
                            15,
                            Rhs::Int(1),
                            bx(T::Let(
                                16,
                                Rhs::Prim(Op::Sub, vec![10, 15]),
                                bx(T::Tail(Rhs::Call(0, vec![16, 11]))),
                            )),
                        )),
                    )),
                )),
            )),
        );
        let main_body = T::Let(
            1,
            Rhs::Static(0),
            bx(T::Let(
                2,
                Rhs::Int(10),
                bx(T::Let(
                    3,
                    Rhs::Imm(UNIT),
                    bx(T::Let(
                        4,
                        Rhs::Prim(ref_new, vec![2, 3]),
                        bx(T::Let(
                            6,
                            Rhs::Alloc(0, vec![4]),
                            bx(T::Let(
                                5,
                                Rhs::Prim(throw_op, vec![1, 3]),
                                bx(T::Let(
                                    7,
                                    Rhs::Call(0, vec![2, 4]),
                                    bx(T::Let(
                                        8,
                                        Rhs::Alloc(0, vec![6, 7]),
                                        bx(T::Ret(8)),
                                    )),
                                )),
                            )),
                        )),
                    )),
                )),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "go$cold0".into(), params: vec![10, 11], body: loop_body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![
                Static::Str(vec![b'h' as u16, b'i' as u16]),
                Static::Cell(0, vec![SVal::Int(imm(7)), SVal::Ref(0), SVal::Code(0)]),
            ],
            ncafs: 1,
            nvars: 16,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, r, &prog.funcs);
        let prog = Program {
            funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(),
            ..prog
        };
        let ll = emit(&prog, &rc, true).unwrap();
        assert!(ll.contains("@pursc_inline_alloc = global i8 1"));
        assert!(ll.contains("@pursc_raw_masks = constant [256 x i16]"));
        assert!(ll.contains("@pursc_rec_raw_bits = constant [64 x i64]"));
        assert!(ll.contains("@BUMP = external global [2 x i64]"));
        assert!(ll.contains("declare i32 @rust_eh_personality(...)"));
        assert!(ll.contains("declare void @llvm.assume(i1)"));
        assert!(ll.contains("landingpad { ptr, i32 }"));
        assert!(ll.contains("add i32") || ll.contains("sub i32"));
        assert!(ll.contains("cold noinline"));
        assert!(ll.contains("@pursc_static0 = internal global"));
        assert!(ll.contains("ptrtoint (ptr @\"go$cold0\" to i64)"));
        assert_eq!(ll.matches("declare i64 @\"rt_ref_read\"").count(), 1);
    }

    #[test]
    fn emits_fastcc_and_nounwind_for_non_escaping_pure_func() {
        let helper_body = T::Let(
            2,
            Rhs::Int(1),
            bx(T::Let(
                3,
                Rhs::Prim(Op::Add, vec![1, 2]),
                bx(T::Ret(3)),
            )),
        );
        let main_body = T::Let(
            4,
            Rhs::Int(41),
            bx(T::Let(
                5,
                Rhs::Call(0, vec![4]),
                bx(T::Ret(5)),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "helper".into(), params: vec![1], body: helper_body, closure: false, ret2: false },
                Func { name: "pursc_main".into(), params: vec![], body: main_body, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 8,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, r, &prog.funcs);
        let prog = Program {
            funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(),
            ..prog
        };
        let ll = emit(&prog, &rc, true).unwrap();
        assert!(ll.contains("define internal fastcc i64 @\"helper\"(i64 %arg0) nounwind"));
        assert!(ll.contains("call fastcc i64 @\"helper\""));
        assert!(ll.contains("define i64 @\"pursc_main\"() nounwind"));
    }

    #[test]
    fn emits_cold_slow_paths_aligned_rc_and_tail_apply() {
        let apply_body = T::Let(
            3,
            Rhs::Alloc(0, vec![2]),
            bx(T::Let(
                4,
                Rhs::Alloc(0, vec![3, 3]),
                bx(T::Tail(Rhs::Apply(1, 4))),
            )),
        );
        let prog = Program {
            funcs: vec![Func {
                name: "pursc_main".into(),
                params: vec![1, 2],
                body: apply_body,
                closure: false,
                ret2: false,
            }],
            statics: vec![],
            ncafs: 0,
            nvars: 5,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, r, &prog.funcs);
        let prog = Program {
            funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(),
            ..prog
        };
        let ll_inline = emit(&prog, &rc, true).unwrap();
        assert!(ll_inline.contains("declare i64 @\"rt_free\"(i64) cold nounwind"));
        assert!(ll_inline.contains("declare i64 @\"rt_alloc\"(i64, i64) cold nounwind"));
        assert!(ll_inline.lines().any(|l| l.contains("load i32, ptr") && l.ends_with(", align 4")));
        assert!(ll_inline.lines().any(|l| l.contains("store i32") && l.ends_with(", align 4")));
        assert!(ll_inline.contains("tail call i64 @\"rt_apply\"("));

        let ll_checked = emit(&prog, &rc, false).unwrap();
        assert!(ll_checked.contains("declare i64 @\"rt_alloc\"(i64, i64) nounwind"));
    }

    #[test]
    fn emits_two_word_ret2_signature_extract_and_tail_call() {
        let leaf = T::Let(3, Rhs::Imm(FALSE), bx(T::Let(4, Rhs::Int(0), bx(T::Ret2(3, 4)))));
        let worker = T::If(1, bx(leaf), bx(T::Let(5, Rhs::Imm(TRUE), bx(T::Ret2(5, 2)))));
        let tail_helper = T::Tail(Rhs::Call(0, vec![6, 7]));
        let caller = T::Let(
            8,
            Rhs::Int(1),
            bx(T::Let(
                9,
                Rhs::Int(42),
                bx(T::Let2(10, 11, 1, vec![8, 9], bx(T::If(10, bx(T::Ret(11)), bx(T::Ret(8)))))),
            )),
        );
        let prog = Program {
            funcs: vec![
                Func { name: "w$unboxed".into(), params: vec![1, 2], body: worker, closure: false, ret2: true },
                Func { name: "h$unboxed".into(), params: vec![6, 7], body: tail_helper, closure: false, ret2: true },
                Func { name: "pursc_main".into(), params: vec![], body: caller, closure: false, ret2: false },
            ],
            statics: vec![],
            ncafs: 0,
            nvars: 12,
            missing: Default::default(),
            user_exts: vec![],
            user_libs: vec![],
            box_label: None,
            origins: Default::default(), names: Default::default(), entry2: Default::default(),
        };
        let r = repr::analyze(&prog);
        let mut rc = Rc::new(prog.nvars, r, &prog.funcs);
        let prog = Program {
            funcs: prog.funcs.into_iter().enumerate().map(|(i, f)| rc.func(i, f)).collect(),
            ..prog
        };
        let ll = emit(&prog, &rc, true).unwrap();
        assert!(ll.contains("define internal fastcc { i64, i64 } @\"w$unboxed\"(i64 %arg0, i64 %arg1) nounwind"));
        assert!(ll.contains("insertvalue { i64, i64 } undef"));
        assert!(ll.contains("tail call fastcc { i64, i64 } @\"w$unboxed\"("));
        assert!(ll.contains("extractvalue { i64, i64 }"));
    }
}
