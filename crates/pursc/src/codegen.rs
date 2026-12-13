//! Native IR -> machine code with Cranelift, written as a relocatable object file.
//!
//! Value representation (stage 0, uniform): one 64-bit word. Odd = immediate
//! (Int n is `n<<1|1`, Boolean, nullary constructors); even = pointer to a heap cell
//! `[rc:u32 | tag:u16 | nfields:u16][field0]...`.
use crate::eh;
use crate::foreign;
use crate::ir::*;
use crate::rc::{FieldKind, Owned, Rc};
use anyhow::{anyhow, Result};
use cranelift_codegen::MachExceptionHandler;
use cranelift_codegen::ir::{Endianness, condcodes::{FloatCC, IntCC}, types::{F64, I32, I64}, AbiParam, Block, BlockArg, BlockCall, ExceptionTableData, ExceptionTableItem, FuncRef, GlobalValue, InstBuilder, MemFlagsData, Signature, TrapCode, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{default_libcall_names, DataDescription, DataId, FuncId, Linkage, Module, ModuleReloc};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::{HashMap, HashSet};

macro_rules! runtime {
    ($($name:ident = $sym:literal, $arity:expr;)*) => {
        pub(crate) const RUNTIME: &[(&str, usize)] = &[$(($sym, $arity)),*];
        runtime!(@index 0usize; $($name)*);
    };
    (@index $i:expr; $name:ident $($rest:ident)*) => {
        pub(crate) const $name: usize = $i;
        runtime!(@index $i + 1; $($rest)*);
    };
    (@index $i:expr;) => {};
}

runtime! {
    ALLOC = "rt_alloc", 2;
    FREE = "rt_free", 1;
    FREE_RAW = "rt_free_raw", 1;
    PRINT = "rt_print", 1;
    APPLY = "rt_apply", 2;
    APPLY2 = "rt_apply2", 3;
    COPY = "rt_copy", 1;
    IMMORTAL = "rt_immortal", 1;
    STR_APPEND = "rt_str_append", 2;
    STR_APPEND3 = "rt_str_append3", 3;
    STR_EQ = "rt_str_eq", 2;
    STR_CMP = "rt_str_cmp", 2;
    STR_SPLIT_MASK = "rt_str_split_mask", 4;
    SHOW_INT = "rt_show_int", 1;
    SHOW_STR = "rt_show_str", 1;
    PURE_E = "rt_pure_e", 1;
    BIND_E = "rt_bind_e", 2;
    UNTIL_E = "rt_until_e", 1;
    WHILE_E = "rt_while_e", 2;
    FOR_E = "rt_for_e", 3;
    LOG_E = "rt_log_e", 1;
    ARR_MAP = "rt_arr_map", 2;
    ARR_BIND = "rt_arr_bind", 2;
    ARR_CONCAT = "rt_arr_concat", 2;
    SHOW_ARR = "rt_show_arr", 2;
    ARR_EQ = "rt_arr_eq", 3;
    ARR_ORD = "rt_arr_ord", 3;
    SERVE = "rt_serve", 2;
    PATTERN_FAIL = "rt_pattern_fail", 0;
    CANDIDATE = "rt_cycle_store", 2;
    COUNT_REUSE = "rt_count_reuse", 0;
}
pub(crate) const HINTS: usize = 4096;
pub(crate) const IMMORTAL_RC: u64 = 1 << 30;

pub(crate) fn header(rc: u64, tag: u16, n: usize) -> u64 { rc | (tag as u64) << 32 | (n as u64 & 0xFFFF) << 48 }

pub(crate) fn static_str_bytes(s: &[u16]) -> Vec<u8> {
    let wide = s.iter().any(|&c| c > 255);
    let data: Vec<u8> = if wide { s.iter().flat_map(|c| c.to_le_bytes()).collect() } else { s.iter().map(|&c| c as u8).collect() };
    let mut v = header(IMMORTAL_RC, if wide { WSTR } else { STR }, 2 + data.len().div_ceil(8)).to_le_bytes().to_vec();
    v.extend((s.len() as u64).to_le_bytes());
    v.extend((s.len() as u64).to_le_bytes());
    v.extend(&data);
    v.resize(24 + 8 * data.len().div_ceil(8), 0);
    v
}

/// `inline_alloc`: pop/push the runtime free lists in generated code (fast). Off routes every
/// allocation and free through the runtime, which keeps exact counts for leak checking. `target: None` is the host.
fn module(target: Option<&str>) -> Result<ObjectModule> {
    let mut flags = settings::builder();
    flags.set("opt_level", "speed")?;
    flags.set("is_pic", "true")?;
    flags.set("unwind_info", "true")?;
    let isa = match target {
        Some(t) => cranelift_codegen::isa::lookup_by_name(t).map_err(|e| anyhow!("target {t}: {e}"))?,
        None => cranelift_native::builder().map_err(|e| anyhow!(e))?,
    };
    Ok(ObjectModule::new(ObjectBuilder::new(isa.finish(settings::Flags::new(flags))?, "pursc", default_libcall_names())?))
}

/// An object defining the read-only, 8-byte aligned data symbol `name`, linked beside either backend's code.
pub fn data_object(target: Option<&str>, name: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
    let mut m = module(target)?;
    let id = m.declare_data(name, Linkage::Export, false, false)?;
    let mut d = DataDescription::new();
    d.set_align(8);
    d.define(bytes.into_boxed_slice());
    m.define_data(id, &d)?;
    Ok(m.finish().object.write()?)
}

pub fn emit(p: &Program, rc: &Rc, inline_alloc: bool, target: Option<&str>) -> Result<Vec<u8>> {
    let mut m = module(target)?;
    let sig = |m: &ObjectModule, n: usize, nrets: usize| -> Signature {
        let mut s = m.make_signature();
        s.params.extend((0..n).map(|_| AbiParam::new(I64)));
        s.returns.extend((0..nrets).map(|_| AbiParam::new(I64)));
        s
    };
    let exts_count = foreign::exts().count();
    let names = RUNTIME
        .iter()
        .copied()
        .chain(foreign::exts().map(|e| (e.sym, e.runtime_arity())))
        .chain(p.user_exts.iter().map(|u| (u.symbol.as_str(), u.arity)));
    let rt = names.map(|(n, a)| m.declare_function(n, Linkage::Import, &sig(&m, a, 1))).collect::<Result<Vec<_>, _>>()?;
    let fns = p.funcs.iter().map(|f| {
        let link = if f.name == "pursc_main" { Linkage::Export } else { Linkage::Local };
        m.declare_function(&f.name, link, &sig(&m, f.params.len(), if f.ret2 { 2 } else { 1 }))
    }).collect::<Result<Vec<_>, _>>()?;
    let statics = (0..p.statics.len()).map(|i| m.declare_data(&format!("pursc_static{i}"), Linkage::Local, true, false)).collect::<Result<Vec<_>, _>>()?;
    for (id, st) in statics.iter().zip(&p.statics) {
        let mut d = DataDescription::new();
        d.set_align(8);
        let bytes = match st {
            Static::Str(s) => static_str_bytes(s),
            Static::Cell(tag, ws) => {
                let mut v = header(IMMORTAL_RC, *tag, ws.len()).to_le_bytes().to_vec();
                for (k, w) in ws.iter().enumerate() {
                    let off = 8 + 8 * k as u32;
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
                        (FieldKind::RawInt, SVal::Int(n)) => { v.extend((((n >> 1) as i32) as i64).to_le_bytes()); continue }
                        (FieldKind::RawNum, SVal::Ref(j)) if rc.num_statics.contains_key(&j) => {
                            v.extend(rc.num_statics[&j].to_le_bytes());
                            continue;
                        }
                        (_, SVal::Imm(n) | SVal::Int(n)) => { v.extend(n.to_le_bytes()); continue }
                        (_, SVal::Ref(j)) => { let gv = m.declare_data_in_data(statics[j], &mut d); d.write_data_addr(off, gv, 0); }
                        (_, SVal::Code(f)) => { let fr = m.declare_func_in_data(fns[f], &mut d); d.write_function_addr(off, fr); }
                    }
                    v.extend([0; 8]);
                }
                v
            }
        };
        d.define(bytes.into_boxed_slice());
        m.define_data(*id, &d)?;
    }
    let cafs = (0..p.ncafs).map(|i| {
        let id = m.declare_data(&format!("pursc_caf{i}"), Linkage::Local, true, false)?;
        let mut d = DataDescription::new();
        d.set_align(8);
        d.define(UNIT.to_le_bytes().into());
        m.define_data(id, &d)?;
        Ok(id)
    }).collect::<Result<Vec<_>>>()?;

    let flag = m.declare_data("pursc_inline_alloc", Linkage::Export, false, false)?;
    let mut d = DataDescription::new();
    d.define(Box::new([inline_alloc as u8]));
    m.define_data(flag, &d)?;
    let masks_id = m.declare_data("pursc_raw_masks", Linkage::Export, false, false)?;
    let mut md = DataDescription::new();
    md.set_align(2);
    let mut mask_bytes = Vec::with_capacity(512);
    for w in rc.raw_masks() { mask_bytes.extend(w.to_le_bytes()); }
    md.define(mask_bytes.into_boxed_slice());
    m.define_data(masks_id, &md)?;
    let rec_bits_id = m.declare_data("pursc_rec_raw_bits", Linkage::Export, false, false)?;
    let mut rd = DataDescription::new();
    rd.set_align(8);
    let mut rec_bytes = Vec::with_capacity(512);
    for w in rc.rec_raw_bits() { rec_bytes.extend(w.to_le_bytes()); }
    rd.define(rec_bytes.into_boxed_slice());
    m.define_data(rec_bits_id, &rd)?;
    let frames: Vec<(usize, &str)> = p.frames().collect();
    let names_id = m.declare_data("pursc_frame_names", Linkage::Local, false, false)?;
    let mut nd = DataDescription::new();
    nd.define(frames.iter().flat_map(|(_, k)| k.bytes()).collect::<Vec<u8>>().into_boxed_slice());
    m.define_data(names_id, &nd)?;
    let frames_id = m.declare_data("pursc_frames", Linkage::Export, false, false)?;
    let mut fd = DataDescription::new();
    fd.set_align(8);
    let mut words = (frames.len() as u64).to_le_bytes().to_vec();
    let mut name_at = 0;
    for (k, (f, name)) in frames.iter().enumerate() {
        let off = 8 + 24 * k as u32;
        let fr = m.declare_func_in_data(fns[*f], &mut fd);
        fd.write_function_addr(off, fr);
        let gv = m.declare_data_in_data(names_id, &mut fd);
        fd.write_data_addr(off + 8, gv, name_at);
        words.extend([0u8; 16]);
        words.extend((name.len() as u64).to_le_bytes());
        name_at += name.len() as i64;
    }
    fd.define(words.into_boxed_slice());
    m.define_data(frames_id, &fd)?;
    let mut const_imms = HashMap::new();
    for f in &p.funcs { collect_const_imms(&f.body, &mut const_imms); }
    let free_lists = m.declare_data("FREE", Linkage::Import, true, false)?;
    let bump_data = m.declare_data("BUMP", Linkage::Import, true, false)?;
    let hints_data = m.declare_data("HINTS", Linkage::Import, true, false)?;
    let mut fctx = FunctionBuilderContext::new();
    let resume_sig = sig(&m, 1, 1);
    let resume = m.declare_function("_Unwind_Resume", Linkage::Import, &resume_sig)?;
    let mut unwind = vec![];
    let mut pads: Vec<Vec<(u32, u32)>> = vec![];
    let mut ctxs = Vec::with_capacity(p.funcs.len());
    for (i, f) in p.funcs.iter().enumerate() {
        let mut ctx = m.make_context();
        ctx.func.signature = sig(&m, f.params.len(), if f.ret2 { 2 } else { 1 });
        let mut b = FunctionBuilder::new(&mut ctx.func, &mut fctx);
        let free = inline_alloc.then(|| m.declare_data_in_func(free_lists, b.func));
        let bump = inline_alloc.then(|| m.declare_data_in_func(bump_data, b.func));
        let hints = m.declare_data_in_func(hints_data, b.func);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let lp = b.create_block();
        let mut const_ints = HashMap::new();
        collect_const_ints(&f.body, &mut const_ints);
        let mut allocs = HashMap::new();
        collect_allocs(&f.body, &mut allocs);
        let mut cg = Cg {
            b, m: &mut m, rt_ids: &rt, fn_ids: &fns, static_ids: &statics, caf_ids: &cafs, funcs: &p.funcs, entry2: &p.entry2, vars: HashMap::new(),
            rt: vec![None; rt.len()], user_base: RUNTIME.len() + exts_count, callees: vec![None; fns.len()], statics: vec![None; statics.len()], cafs: vec![None; cafs.len()],
            joins: HashMap::new(), num_blocks: HashSet::new(), raw_blocks: HashSet::new(), rc, me: i, params: &f.params, has_self_loop: has_self_tail(&f.body, i), lp, free, bump, hints, cond: None, conds: HashMap::new(), int_cmps: HashMap::new(), range_cmps: HashMap::new(), const_ints, const_imms: &const_imms, allocs, resume, pads: HashMap::new(), pending: vec![],
        };
        for (k, v) in f.params.iter().enumerate() {
            let mut x = cg.b.block_params(entry)[k];
            if cg.rc.raw.contains(v) { x = cg.b.ins().ireduce(I32, x); }
            let var = cg.var(*v);
            cg.b.def_var(var, x);
        }
        cg.b.ins().jump(lp, &[]);
        cg.b.switch_to_block(lp);
        cg.t(&f.body, None);
        cg.flush_pads();
        cg.b.seal_all_blocks();
        cg.b.finalize(cg.m.isa().frontend_config());
        ctxs.push((i, ctx));
    }
    let isa = m.isa();
    let ctxs = crate::pkg::par_map(ctxs, |(i, mut ctx)| {
        ctx.compile(isa, &mut Default::default()).map_err(|e| anyhow!("{}: {:?}", p.funcs[i].name, e.inner))?;
        Ok(ctx)
    })?;
    for (ctx, &id) in ctxs.iter().zip(&fns) {
        let code = ctx.compiled_code().unwrap();
        let relocs = code.buffer.relocs().iter().map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, id)).collect::<Vec<_>>();
        m.define_function_bytes(id, code.buffer.min_alignment as u64, code.buffer.data(), &relocs)?;
        pads.push(code.buffer.call_sites().flat_map(|c| { let ret = c.ret_addr; c.exception_handlers.iter().map(move |h| (ret, handler_offset(h))) }).collect());
        unwind.push(code.create_unwind_info(m.isa())?);
    }
    let mut lsdas = vec![None; p.funcs.len()];
    for (i, sites) in pads.iter_mut().enumerate().filter(|(_, s)| !s.is_empty()) {
        sites.sort();
        let id = m.declare_data(&format!("pursc_lsda{i}"), Linkage::Local, false, false)?;
        let mut d = DataDescription::new();
        d.set_align(4);
        let mut bytes = (sites.len() as u32).to_le_bytes().to_vec();
        for (ret, pad) in sites.iter() {
            bytes.extend(ret.to_le_bytes());
            bytes.extend(pad.to_le_bytes());
        }
        d.define(bytes.into_boxed_slice());
        m.define_data(id, &d)?;
        lsdas[i] = Some(id);
    }
    let personality = match lsdas.iter().any(Option::is_some) {
        true => Some(m.declare_function("pursc_personality", Linkage::Import, &sig(&m, 5, 1))?),
        false => None,
    };
    let cie = m.isa().create_systemv_cie().ok_or_else(|| anyhow!("target has no System V CIE"))?;
    let align = m.isa().triple().pointer_width().map_err(|_| anyhow!("target has no pointer width"))?.bytes().into();
    let mut product = m.finish();
    let fdes = unwind.into_iter().enumerate().zip(&fns).filter_map(|((i, info), f)| {
        Some(eh::Fde { func: product.function_symbol(*f), info: info?, lsda: lsdas[i].map(|d| product.data_symbol(d)) })
    }).collect();
    let personality = personality.map(|f| product.function_symbol(f));
    eh::write(&mut product.object, cie, align, personality, fdes)?;
    Ok(product.object.write()?)
}

fn handler_offset(h: &MachExceptionHandler) -> u32 {
    let MachExceptionHandler::Default(at) = h else { unreachable!("pursc emits only default handlers") };
    at.as_offset()
}

struct Cg<'a, 'p> {
    b: FunctionBuilder<'a>,
    m: &'p mut ObjectModule,
    rt_ids: &'p [FuncId],
    fn_ids: &'p [FuncId],
    static_ids: &'p [DataId],
    caf_ids: &'p [DataId],
    funcs: &'p [Func],
    entry2: &'p HashMap<usize, usize>,
    vars: HashMap<V, Variable>,
    rt: Vec<Option<FuncRef>>,
    user_base: usize,
    callees: Vec<Option<FuncRef>>,
    statics: Vec<Option<GlobalValue>>,
    cafs: Vec<Option<GlobalValue>>,
    joins: HashMap<Jn, Block>,
    num_blocks: HashSet<Block>,
    raw_blocks: HashSet<Block>,
    rc: &'p Rc,
    resume: FuncId,
    pads: HashMap<Vec<Owned>, Block>,
    pending: Vec<(Block, Vec<Owned>)>,
    me: usize,
    params: &'p [V],
    has_self_loop: bool,
    lp: Block,
    free: Option<GlobalValue>,
    bump: Option<GlobalValue>,
    hints: GlobalValue,
    cond: Option<(V, Value)>,
    conds: HashMap<V, Value>,
    int_cmps: HashMap<V, (V, Op, i32)>,
    range_cmps: HashMap<V, (V, i32, u32, bool)>,
    const_ints: HashMap<V, i64>,
    const_imms: &'p HashMap<V, i64>,
    allocs: HashMap<V, Vec<V>>,
}

pub(crate) fn is_cold_tail(mut t: &T, funcs: &[Func]) -> bool {
    loop {
        match t {
            T::Cell(_, _, _, b) | T::Drop(_, b) => t = b,
            T::Tail(Rhs::Call(g, _)) => return funcs[*g].name.contains("$cold"),
            _ => return false,
        }
    }
}

pub(crate) fn collect_allocs(t: &T, out: &mut HashMap<V, Vec<V>>) {
    match t {
        T::Let(v, Rhs::Alloc(_, fs) | Rhs::AllocAt(_, _, fs), b) => { out.insert(*v, fs.clone()); collect_allocs(b, out) }
        T::Let(_, Rhs::Block(bt), b) => { collect_allocs(bt, out); collect_allocs(b, out) }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_allocs(b, out),
        T::Tail(Rhs::Block(bt)) => collect_allocs(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => { collect_allocs(a, out); collect_allocs(b, out) }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
    }
}

pub(crate) fn collect_const_imms(t: &T, out: &mut HashMap<V, i64>) {
    match t {
        T::Let(v, Rhs::Imm(n), b) => {
            out.insert(*v, *n);
            collect_const_imms(b, out);
        }
        T::Let(_, Rhs::Block(bt), b) => {
            collect_const_imms(bt, out);
            collect_const_imms(b, out);
        }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_const_imms(b, out),
        T::Tail(Rhs::Block(bt)) => collect_const_imms(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_const_imms(a, out);
            collect_const_imms(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
    }
}

pub(crate) fn collect_const_ints(t: &T, out: &mut HashMap<V, i64>) {
    match t {
        T::Let(v, Rhs::Int(n), b) => {
            out.insert(*v, *n);
            collect_const_ints(b, out);
        }
        T::Let(_, Rhs::Block(bt), b) => {
            collect_const_ints(bt, out);
            collect_const_ints(b, out);
        }
        T::Let(_, _, b) | T::Let2(_, _, _, _, b) | T::Dup(_, b) | T::Drop(_, b) | T::Cell(_, _, _, b) => collect_const_ints(b, out),
        T::Tail(Rhs::Block(bt)) => collect_const_ints(bt, out),
        T::If(_, a, b) | T::IsCtor(_, _, _, _, a, b) | T::Join(_, a, b) => {
            collect_const_ints(a, out);
            collect_const_ints(b, out);
        }
        T::Tail(_) | T::Ret(_) | T::Ret2(..) | T::Jump(_) | T::Fail => {}
    }
}

const F: MemFlagsData = MemFlagsData::trusted();
/// Bit casts between an f64 and its bits: the verifier wants an explicit endianness.
const FB: MemFlagsData = MemFlagsData::new().with_endianness(Endianness::Little);

impl Cg<'_, '_> {
    fn var(&mut self, v: V) -> Variable {
        if let Some(x) = self.vars.get(&v) { return *x }
        let ty = if self.rc.raw.contains(&v) { I32 } else { I64 };
        let x = self.b.declare_var(ty);
        self.vars.insert(v, x);
        x
    }

    fn call(&mut self, f: FuncRef, args: &[Value]) -> Value {
        let c = self.b.ins().call(f, args);
        self.b.inst_results(c)[0]
    }

    fn rt(&mut self, i: usize, args: &[Value]) -> Value { let f = self.rt_ref(i); self.call(f, args) }

    fn pad_block(&mut self, cl: &[Owned]) -> Block {
        let mut key = cl.to_vec();
        key.sort();
        match self.pads.get(&key) {
            Some(b) => *b,
            None => {
                let b = self.b.create_block();
                self.b.append_block_param(b, I64);
                self.b.append_block_param(b, I64);
                self.pads.insert(key.clone(), b);
                self.pending.push((b, key));
                b
            }
        }
    }

    /// A call that can unwind, with the references the frame owns across it. Its exception edge goes to a landing pad
    /// that releases `cl` and resumes the unwind.
    fn call_pad(&mut self, f: FuncRef, args: &[Value], cl: &[Owned]) -> Value {
        if cl.is_empty() { return self.call(f, args) }
        let pad = self.pad_block(cl);
        let sig = self.b.func.dfg.ext_funcs[f].signature;
        let ok = self.b.create_block();
        self.b.append_block_param(ok, I64);
        let normal = BlockCall::new(ok, [BlockArg::TryCallRet(0)], &mut self.b.func.dfg.value_lists);
        let exn = BlockCall::new(pad, [BlockArg::TryCallExn(0), BlockArg::TryCallExn(1)], &mut self.b.func.dfg.value_lists);
        let table = self.b.func.dfg.exception_tables.push(ExceptionTableData::new(sig, normal, [ExceptionTableItem::Default(exn)]));
        self.b.ins().try_call(f, args, table);
        self.b.switch_to_block(ok);
        self.b.block_params(ok)[0]
    }

    fn call2(&mut self, f: usize, args: &[V], cl: &[Owned]) -> (Value, Value) {
        let want: Vec<bool> = self.funcs[f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
        let xs = self.call_vals(args, &want);
        let c = self.callee(f);
        if cl.is_empty() {
            let call = self.b.ins().call(c, &xs);
            let rs = self.b.inst_results(call);
            return (rs[0], rs[1]);
        }
        let pad = self.pad_block(cl);
        let sig = self.b.func.dfg.ext_funcs[c].signature;
        let ok = self.b.create_block();
        self.b.append_block_param(ok, I64);
        self.b.append_block_param(ok, I64);
        let normal = BlockCall::new(ok, [BlockArg::TryCallRet(0), BlockArg::TryCallRet(1)], &mut self.b.func.dfg.value_lists);
        let exn = BlockCall::new(pad, [BlockArg::TryCallExn(0), BlockArg::TryCallExn(1)], &mut self.b.func.dfg.value_lists);
        let table = self.b.func.dfg.exception_tables.push(ExceptionTableData::new(sig, normal, [ExceptionTableItem::Default(exn)]));
        self.b.ins().try_call(c, &xs, table);
        self.b.switch_to_block(ok);
        let ps = self.b.block_params(ok);
        (ps[0], ps[1])
    }

    fn rt_pad(&mut self, i: usize, args: &[Value], cl: &[Owned]) -> Value { let f = self.rt_ref(i); self.call_pad(f, args, cl) }

    /// Emits the landing pads the function's call sites branch to. Each receives the exception on its two payload
    /// registers, releases its owned references and resumes the unwind. Called after the body, when every block
    /// the pads branch from is filled, so that switching blocks is legal.
    fn flush_pads(&mut self) {
        for (pad, cl) in std::mem::take(&mut self.pending) {
            self.b.set_cold_block(pad);
            self.b.switch_to_block(pad);
            let exn = self.b.block_params(pad)[0];
            for o in &cl {
                match o {
                    Owned::Ref(v) => { let x = self.nat(*v); self.dec(x) }
                    Owned::Token(t) => { let x = self.nat(*t); self.free_tok(x, *t); }
                }
            }
            let resume = self.m.declare_func_in_func(self.resume, self.b.func);
            self.b.ins().call(resume, &[exn]);
            self.b.ins().trap(TrapCode::unwrap_user(1));
        }
    }

    /// A function or data reference is declared in this function the first time it is used, since declaring all of
    /// them in every function costs more than compiling the small ones.
    fn rt_ref(&mut self, i: usize) -> FuncRef { *self.rt[i].get_or_insert_with(|| self.m.declare_func_in_func(self.rt_ids[i], self.b.func)) }
    fn callee(&mut self, f: usize) -> FuncRef { *self.callees[f].get_or_insert_with(|| self.m.declare_func_in_func(self.fn_ids[f], self.b.func)) }
    fn static_ref(&mut self, i: usize) -> GlobalValue { *self.statics[i].get_or_insert_with(|| self.m.declare_data_in_func(self.static_ids[i], self.b.func)) }
    fn caf_ref(&mut self, k: usize) -> GlobalValue { *self.cafs[k].get_or_insert_with(|| self.m.declare_data_in_func(self.caf_ids[k], self.b.func)) }

    fn if_ptr(&mut self, x: Value, then: impl FnOnce(&mut Self)) {
        let (bp, done) = (self.b.create_block(), self.b.create_block());
        let low = self.b.ins().band_imm_s(x, 1);
        self.b.ins().brif(low, done, &[], bp, &[]);
        self.b.switch_to_block(bp);
        then(self);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
    }

    fn inc(&mut self, x: Value) {
        self.if_ptr(x, |s| {
            let rc = s.b.ins().load(I32, F, x, 0);
            let rc = s.b.ins().iadd_imm_s(rc, 1);
            s.b.ins().store(F, rc, x, 0);
        });
    }

    fn dec(&mut self, x: Value) {
        self.if_ptr(x, |s| {
            let rc = s.b.ins().load(I32, F, x, 0);
            let (bf, bd, done) = (s.b.create_block(), s.b.create_block(), s.b.create_block());
            s.b.set_cold_block(bf);
            let one = s.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
            s.b.ins().brif(one, bf, &[], bd, &[]);
            s.b.switch_to_block(bf);
            s.rt(FREE, &[x]);
            s.b.ins().jump(done, &[]);
            s.b.switch_to_block(bd);
            let rc = s.b.ins().iadd_imm_s(rc, -1);
            s.b.ins().store(F, rc, x, 0);
            s.b.ins().jump(done, &[]);
            s.b.switch_to_block(done);
        });
    }

    fn conv_ret2_word(&mut self, v: Value, from_raw: bool, to_raw: bool) -> Value {
        if from_raw == to_raw { return v; }
        let t = if from_raw { self.b.ins().ireduce(I32, v) } else { v };
        let c = self.conv(t, from_raw, to_raw);
        if to_raw { self.b.ins().sextend(I64, c) } else { c }
    }

    fn ret(&mut self, mut x: Value, k: Option<Block>) {
        match k {
            None => {
                if self.rc.ret_raw[self.me] { x = self.b.ins().sextend(I64, x); }
                self.b.ins().return_(&[x]);
            }
            Some(blk) => { self.b.ins().jump(blk, &[x.into()]); }
        }
    }

    fn t(&mut self, t: &T, k: Option<Block>) {
        match t {
            T::Let(v, r, body) => {
                let num = self.rc.num_raw.contains(v);
                let (x, raw) = match r {
                    Rhs::Prim(op @ (Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::NumEq | Op::NumLt | Op::NumLe | Op::NumGt | Op::NumGe | Op::SEmpty), a) => {
                        let cond = if matches!(op, Op::SEmpty) {
                            self.s_empty_cond(a[0])
                        } else if op.num_cmp() {
                            self.num_cmp(*op, a)
                        } else {
                            if let Some((vx, norm_op, c)) = self.as_int_const_cmp(*op, a) {
                                self.int_cmps.insert(*v, (vx, norm_op, c));
                            }
                            self.icmp(*op, a)
                        };
                        self.cond = Some((*v, cond));
                        self.conds.insert(*v, cond);
                        (self.to_bool(cond), false)
                    }
                    Rhs::Prim(op @ (Op::And | Op::Or), a) if a.len() == 2 => {
                        if let Some((vx, lo, span, outside)) = self.as_range_cmp(*op, a) {
                            let cond = self.emit_range_cmp(vx, lo, span, outside);
                            self.range_cmps.insert(*v, (vx, lo, span, outside));
                            self.cond = Some((*v, cond));
                            self.conds.insert(*v, cond);
                            (self.to_bool(cond), false)
                        } else if self.conds.contains_key(&a[0]) && self.conds.contains_key(&a[1]) {
                            let (x, y) = (self.conds[&a[0]], self.conds[&a[1]]);
                            let cond = if matches!(op, Op::And) { self.b.ins().band(x, y) } else { self.b.ins().bor(x, y) };
                            self.cond = Some((*v, cond));
                            self.conds.insert(*v, cond);
                            (self.to_bool(cond), false)
                        } else {
                            self.cond = None;
                            self.rhs(r, &self.cleanup(*v), num)
                        }
                    }
                    Rhs::Block(bt) => { self.cond = None; self.block_val(bt, num, self.rc.raw.contains(v)) }
                    r => { self.cond = None; self.rhs(r, &self.cleanup(*v), num) }
                };
                let x = self.conv(x, raw, self.rc.raw.contains(v));
                let var = self.var(*v);
                self.b.def_var(var, x);
                self.t(body, k);
            }
            T::Let2(v0, v1, f, args, body) => {
                self.cond = None;
                let (mut r0, mut r1) = self.call2(*f, args, &self.cleanup(*v0));
                let [raw0, raw1] = self.rc.ret2_raw[*f];
                if raw0 { r0 = self.b.ins().ireduce(I32, r0); }
                if raw1 { r1 = self.b.ins().ireduce(I32, r1); }
                let r0 = self.conv(r0, raw0, self.rc.raw.contains(v0));
                let r1 = self.conv(r1, raw1, self.rc.raw.contains(v1));
                let (var0, var1) = (self.var(*v0), self.var(*v1));
                self.b.def_var(var0, r0);
                self.b.def_var(var1, r1);
                self.t(body, k);
            }
            T::Dup(v, body) => {
                if !self.rc.scalar.contains(v) { let x = self.nat(*v); self.inc(x); }
                self.t(body, k);
            }
            T::Drop(v, body) => {
                if self.rc.tokens.contains(v) { let x = self.nat(*v); self.free_tok(x, *v); } else if !self.rc.scalar.contains(v) { let x = self.nat(*v); self.dec(x); }
                self.t(body, k);
            }
            T::Ret(v) => {
                let x = self.nat(*v);
                let x = self.conv(x, self.rc.raw.contains(v), self.ret_raw(k));
                self.ret(x, k);
            }
            T::Ret2(a, b) => {
                debug_assert!(k.is_none() && self.funcs[self.me].ret2);
                let [r0, r1] = self.rc.ret2_raw[self.me];
                let va = self.nat(*a);
                let va = self.conv(va, self.rc.raw.contains(a), r0);
                let va = if r0 { self.b.ins().sextend(I64, va) } else { va };
                let vb = self.nat(*b);
                let vb = self.conv(vb, self.rc.raw.contains(b), r1);
                let vb = if r1 { self.b.ins().sextend(I64, vb) } else { vb };
                self.b.ins().return_(&[va, vb]);
            }
            T::Tail(Rhs::Call(f, args)) if *f == self.me && k.is_none() => {
                let params = self.params;
                let want: Vec<bool> = params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.vals(args, &want);
                for (p, x) in params.iter().zip(xs) { let var = self.var(*p); self.b.def_var(var, x); }
                self.b.ins().jump(self.lp, &[]);
            }
            T::Tail(Rhs::Call(f, args)) if k.is_none() && self.funcs[self.me].ret2 => {
                let (r0, r1) = self.call2(*f, args, &[]);
                let [fr0, fr1] = self.rc.ret2_raw[*f];
                let [mr0, mr1] = self.rc.ret2_raw[self.me];
                let r0 = self.conv_ret2_word(r0, fr0, mr0);
                let r1 = self.conv_ret2_word(r1, fr1, mr1);
                self.b.ins().return_(&[r0, r1]);
            }
            T::Tail(Rhs::Block(bt)) => { self.cond = None; self.t(bt, k); }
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
                            None => match self.conds.get(c) {
                                Some(&cond) => cond,
                                None => { let cv = self.get(*c); self.b.ins().icmp_imm_s(IntCC::Equal, cv, TRUE) }
                            },
                        },
                    },
                };
                self.branch(cond, a, b, k);
            }
            T::IsCtor(x, tag, nf, sole, a, b) => {
                self.cond = None;
                let xv = self.get(*x);
                if *nf == 0 {
                    let cond = self.b.ins().icmp_imm_s(IntCC::Equal, xv, imm(*tag as i64));
                    self.branch(cond, a, b, k);
                } else {
                    let (bc, bb) = (self.b.create_block(), self.b.create_block());
                    if is_cold_tail(b, self.funcs) { self.b.set_cold_block(bb); }
                    let low = self.b.ins().band_imm_s(xv, 1);
                    self.b.ins().brif(low, bb, &[], bc, &[]);
                    self.b.switch_to_block(bc);
                    if !*sole {
                        let tg = self.b.ins().uload16(I64, F, xv, 4);
                        let cond = self.b.ins().icmp_imm_s(IntCC::Equal, tg, *tag as i64);
                        let ba = self.b.create_block();
                        if is_cold_tail(a, self.funcs) { self.b.set_cold_block(ba); }
                        self.b.ins().brif(cond, ba, &[], bb, &[]);
                        self.b.switch_to_block(ba);
                    } else if is_cold_tail(a, self.funcs) {
                        self.b.set_cold_block(bc);
                    }
                    self.t(a, k);
                    self.b.switch_to_block(bb);
                    self.t(b, k);
                }
            }
            T::Join(j, jb, m) => {
                let bj = self.b.create_block();
                if is_cold_tail(jb, self.funcs) { self.b.set_cold_block(bj); }
                self.cond = None;
                self.joins.insert(*j, bj);
                self.t(m, k);
                self.b.switch_to_block(bj);
                self.t(jb, k);
            }
            T::Cell(_, _, _, body) => self.t(body, k),
            T::Jump(j) => { self.b.ins().jump(self.joins[j], &[]); }
            T::Fail => { self.rt(PATTERN_FAIL, &[]); self.b.ins().trap(TrapCode::unwrap_user(1)); }
        }
    }

    fn cleanup(&self, v: V) -> Vec<Owned> { self.rc.cleanups[self.me].get(&v).cloned().unwrap_or_default() }

    fn ret_raw(&self, k: Option<Block>) -> bool {
        match k { None => self.rc.ret_raw[self.me], Some(b) => self.raw_blocks.contains(&b) }
    }

    fn ret_num(&self, k: Option<Block>) -> bool {
        match k { None => self.rc.ret_num[self.me], Some(b) => self.num_blocks.contains(&b) }
    }

    fn block_val(&mut self, t: &T, num: bool, raw: bool) -> (Value, bool) {
        let done = self.b.create_block();
        self.b.append_block_param(done, if raw { I32 } else { I64 });
        if num { self.num_blocks.insert(done); }
        if raw { self.raw_blocks.insert(done); }
        self.t(t, Some(done));
        self.b.switch_to_block(done);
        (self.b.block_params(done)[0], raw)
    }

    fn branch(&mut self, cond: Value, a: &T, b: &T, k: Option<Block>) {
        let (ba, bb) = (self.b.create_block(), self.b.create_block());
        if is_cold_tail(a, self.funcs) { self.b.set_cold_block(ba); }
        if is_cold_tail(b, self.funcs) { self.b.set_cold_block(bb); }
        if k.is_none() && self.has_self_loop {
            let ta = has_self_tail(a, self.me);
            let tb = has_self_tail(b, self.me);
            if !ta && tb { self.b.set_cold_block(ba); }
            if ta && !tb { self.b.set_cold_block(bb); }
        }
        self.cond = None;
        self.b.ins().brif(cond, ba, &[], bb, &[]);
        self.b.switch_to_block(ba);
        self.t(a, k);
        self.b.switch_to_block(bb);
        self.t(b, k);
    }

    fn alloc(&mut self, tag: u16, n: usize) -> Value {
        let (t, nv) = (self.b.ins().iconst(I64, tag as i64), self.b.ins().iconst(I64, n as i64));
        let (Some(free), Some(bump)) = (self.free.filter(|_| n < 16), self.bump) else { return self.rt(ALLOC, &[t, nv]) };
        let base = self.b.ins().symbol_value(I64, free);
        let slot = self.b.ins().iadd_imm_s(base, 8 * n as i64);
        let head = self.b.ins().load(I64, F, slot, 0);
        let (hit, try_bump, bump_ok, miss, done) = (
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
            self.b.create_block(),
        );
        self.b.set_cold_block(miss);
        self.b.append_block_param(done, I64);
        self.b.ins().brif(head, hit, &[], try_bump, &[]);
        let hdr = 1 | (tag as i64) << 32 | (n as i64) << 48;

        self.b.switch_to_block(hit);
        let next = self.b.ins().load(I64, F, head, 8);
        self.b.ins().store(F, next, slot, 0);
        let hdr_hit = self.b.ins().iconst(I64, hdr);
        self.b.ins().store(F, hdr_hit, head, 0);
        self.b.ins().jump(done, &[head.into()]);

        self.b.switch_to_block(try_bump);
        let bbase = self.b.ins().symbol_value(I64, bump);
        let cur = self.b.ins().load(I64, F, bbase, 0);
        let end = self.b.ins().load(I64, F, bbase, 8);
        let rem = self.b.ins().isub(end, cur);
        let bytes = 8 * (n.max(1) + 1) as i64;
        let ok = self.b.ins().icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, rem, bytes);
        self.b.ins().brif(ok, bump_ok, &[], miss, &[]);

        self.b.switch_to_block(bump_ok);
        let next_cur = self.b.ins().iadd_imm_s(cur, bytes);
        self.b.ins().store(F, next_cur, bbase, 0);
        let hdr_bump = self.b.ins().iconst(I64, hdr);
        self.b.ins().store(F, hdr_bump, cur, 0);
        self.b.ins().jump(done, &[cur.into()]);

        self.b.switch_to_block(miss);
        let p = self.rt(ALLOC, &[t, nv]);
        self.b.ins().jump(done, &[p.into()]);
        self.b.switch_to_block(done);
        self.b.block_params(done)[0]
    }

    fn free_cell(&mut self, x: Value, n: u16) {
        let Some(free) = self.free.filter(|_| n < 16) else { self.rt(FREE_RAW, &[x]); return };
        let base = self.b.ins().symbol_value(I64, free);
        let slot = self.b.ins().iadd_imm_s(base, 8 * n as i64);
        let head = self.b.ins().load(I64, F, slot, 0);
        self.b.ins().store(F, head, x, 8);
        self.b.ins().store(F, x, slot, 0);
    }

    fn free_tok(&mut self, x: Value, t: V) {
        if let (Some(_), Some(&nf)) = (self.free, self.rc.tok_nf.get(&t).filter(|&&n| n < 16)) {
            let (bf, done) = (self.b.create_block(), self.b.create_block());
            self.b.ins().brif(x, bf, &[], done, &[]);
            self.b.switch_to_block(bf);
            self.free_cell(x, nf);
            self.b.ins().jump(done, &[]);
            self.b.switch_to_block(done);
        } else {
            self.rt(FREE_RAW, &[x]);
        }
    }

    fn known_rec_offset(&self, r: V, label: i64) -> Option<i32> {
        known_rec_offset(self.rc, r, label)
    }

    /// Address of the value of field `label` in record `r`. The slot where this label was last found
    /// (`HINTS`, indexed by label) is probed first; otherwise the label pairs are scanned and the hint is
    /// updated. A missing label traps, which the typed source cannot produce.
    fn field_slot(&mut self, r: Value, label: i64) -> Value {
        let (probe, head, next, fail, hit, scanned, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(head);
        self.b.set_cold_block(next);
        self.b.set_cold_block(fail);
        self.b.set_cold_block(scanned);
        self.b.append_block_param(head, I64);
        self.b.append_block_param(hit, I64);
        self.b.append_block_param(done, I64);
        let base = self.b.ins().symbol_value(I64, self.hints);
        let hint = self.b.ins().iadd_imm_s(base, 8 * ((label >> 1) as usize % HINTS) as i64);
        let nf = self.b.ins().uload16(I64, F, r, 6);
        let words = self.b.ins().ishl_imm_s(nf, 3);
        let end = self.b.ins().iadd_imm_s(words, 8);
        let first = self.b.ins().iconst(I64, 8);
        let want = self.b.ins().iconst(I64, label);
        let off = self.b.ins().load(I64, F, hint, 0);
        let inb = self.b.ins().icmp(IntCC::SignedLessThan, off, end);
        self.b.ins().brif(inb, probe, &[], head, &[first.into()]);
        self.b.switch_to_block(probe);
        let pa = self.b.ins().iadd(r, off);
        let pl = self.b.ins().load(I64, F, pa, 0);
        let pfound = self.b.ins().icmp(IntCC::Equal, pl, want);
        self.b.ins().brif(pfound, hit, &[pa.into()], head, &[first.into()]);
        self.b.switch_to_block(head);
        let i = self.b.block_params(head)[0];
        let addr = self.b.ins().iadd(r, i);
        let l = self.b.ins().load(I64, F, addr, 0);
        let found = self.b.ins().icmp(IntCC::Equal, l, want);
        self.b.ins().brif(found, scanned, &[], next, &[]);
        self.b.switch_to_block(next);
        let j = self.b.ins().iadd_imm_s(i, 16);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, j, end);
        self.b.ins().brif(more, head, &[j.into()], fail, &[]);
        self.b.switch_to_block(fail);
        self.b.ins().trap(TrapCode::unwrap_user(1));
        self.b.switch_to_block(scanned);
        self.b.ins().store(F, i, hint, 0);
        self.b.ins().jump(hit, &[addr.into()]);
        self.b.switch_to_block(hit);
        let a = self.b.block_params(hit)[0];
        let v = self.b.ins().iadd_imm_s(a, 8);
        self.b.ins().jump(done, &[v.into()]);
        self.b.switch_to_block(done);
        self.b.block_params(done)[0]
    }

    fn encode_field(&mut self, fk: FieldKind, arg: V) -> Value {
        match fk {
            FieldKind::RawInt => {
                let v32 = self.rw(arg);
                self.b.ins().sextend(I64, v32)
            }
            FieldKind::RawNum => {
                debug_assert!(self.rc.num_raw.contains(&arg));
                self.get(arg)
            }
            FieldKind::Tagged => self.get(arg),
        }
    }

    fn store_ctor_field(&mut self, p: Value, tag: u16, nf: u16, i: usize, arg: V) {
        let x = self.encode_field(self.rc.field_kind(tag, nf, i as u16), arg);
        self.b.ins().store(F, x, p, 8 + 8 * i as i32);
    }

    fn store_ctor_fields(&mut self, p: Value, tag: u16, args: &[V]) {
        if tag == REC && args.len() % 2 == 0 {
            for (j, pair) in args.chunks_exact(2).enumerate() {
                let kv = self.get(pair[0]);
                self.b.ins().store(F, kv, p, 8 + 16 * j as i32);
                let fk = self.const_imms.get(&pair[0]).map_or(FieldKind::Tagged, |&lbl| self.rc.rec_field_kind(lbl));
                let x = self.encode_field(fk, pair[1]);
                self.b.ins().store(F, x, p, 16 + 16 * j as i32);
            }
            return;
        }
        let nf = args.len() as u16;
        for (i, a) in args.iter().enumerate() {
            self.store_ctor_field(p, tag, nf, i, *a);
        }
    }

    fn scalar(&self, v: V) -> bool { self.rc.scalar.contains(&v) || self.rc.raw.contains(&v) || self.rc.num_raw.contains(&v) }

    fn nat(&mut self, v: V) -> Value { let x = self.var(v); self.b.use_var(x) }

    fn get(&mut self, v: V) -> Value { let x = self.nat(v); self.conv(x, self.rc.raw.contains(&v), false) }

    fn rw(&mut self, v: V) -> Value { let x = self.nat(v); self.conv(x, self.rc.raw.contains(&v), true) }

    fn conv(&mut self, x: Value, from_raw: bool, to_raw: bool) -> Value {
        match (from_raw, to_raw) {
            (true, false) => {
                let x64 = self.b.ins().sextend(I64, x);
                let n = self.b.ins().ishl_imm_s(x64, 1);
                self.b.ins().bor_imm_s(n, 1)
            }
            (false, true) => {
                let n = self.b.ins().sshr_imm_s(x, 1);
                self.b.ins().ireduce(I32, n)
            }
            _ => x,
        }
    }

    fn vals(&mut self, vs: &[V], want: &[bool]) -> Vec<Value> {
        vs.iter().zip(want).map(|(v, &w)| { let x = self.nat(*v); self.conv(x, self.rc.raw.contains(v), w) }).collect()
    }

    fn call_vals(&mut self, vs: &[V], want: &[bool]) -> Vec<Value> {
        vs.iter().zip(want).map(|(v, &w)| {
            if w {
                let x = self.rw(*v);
                self.b.ins().sextend(I64, x)
            } else {
                self.get(*v)
            }
        }).collect()
    }

    fn num_operand(&mut self, v: V) -> Value {
        if self.rc.num_raw.contains(&v) {
            let x = self.nat(v);
            self.b.ins().bitcast(F64, FB, x)
        } else {
            let p = self.get(v);
            self.b.ins().load(F64, F, p, 8)
        }
    }

    fn num_result(&mut self, op: Op, a: &[V], num: bool) -> Value {
        let r = match op {
            Op::IntToNum => { let i = self.rw(a[0]); self.b.ins().fcvt_from_sint(F64, i) }
            _ => {
                let (x, y) = (self.num_operand(a[0]), self.num_operand(a[1]));
                match op {
                    Op::NumAdd => self.b.ins().fadd(x, y),
                    Op::NumSub => self.b.ins().fsub(x, y),
                    Op::NumMul => self.b.ins().fmul(x, y),
                    _ => self.b.ins().fdiv(x, y),
                }
            }
        };
        if num {
            self.b.ins().bitcast(I64, FB, r)
        } else {
            let p = self.alloc(NUM, 1);
            self.b.ins().store(F, r, p, 8);
            p
        }
    }

    fn num_cmp(&mut self, op: Op, a: &[V]) -> Value {
        let (x, y) = (self.num_operand(a[0]), self.num_operand(a[1]));
        let cc = match op {
            Op::NumEq => FloatCC::Equal,
            Op::NumLt => FloatCC::LessThan,
            Op::NumLe => FloatCC::LessThanOrEqual,
            Op::NumGt => FloatCC::GreaterThan,
            _ => FloatCC::GreaterThanOrEqual,
        };
        self.b.ins().fcmp(cc, x, y)
    }

    fn rhs(&mut self, r: &Rhs, cl: &[Owned], num: bool) -> (Value, bool) {
        match r {
            Rhs::Imm(n) => (self.b.ins().iconst(I64, *n), false),
            Rhs::Int(n) => (self.b.ins().iconst(I32, *n as i32 as i64), true),
            Rhs::Prim(op, a) if op.yields_num() => (self.num_result(*op, a, num), false),
            Rhs::Prim(op, a) if op.num_cmp() => { let c = self.num_cmp(*op, a); (self.to_bool(c), false) }
            Rhs::Prim(op, a) => self.prim(*op, a, cl),
            Rhs::Call(f, a) => {
                let funcs = self.funcs;
                debug_assert_eq!(self.rc.ret_num[*f], num);
                let want: Vec<bool> = funcs[*f].params.iter().map(|p| self.rc.raw.contains(p)).collect();
                let xs = self.call_vals(a, &want);
                let c = self.callee(*f);
                let mut res = self.call_pad(c, &xs, cl);
                if self.rc.ret_raw[*f] { res = self.b.ins().ireduce(I32, res); }
                (res, self.rc.ret_raw[*f])
            }
            Rhs::Alloc(tag, a) => {
                let p = self.alloc(*tag, a.len());
                self.store_ctor_fields(p, *tag, a);
                (p, false)
            }
            Rhs::Clo(f, caps) => {
                let e2 = self.entry2.get(f).copied();
                let skip = 1 + e2.is_some() as usize;
                let p = self.alloc(if e2.is_some() { CLO2 } else { CLO }, caps.len() + skip);
                let c = self.callee(*f);
                let code = self.b.ins().func_addr(I64, c);
                self.b.ins().store(F, code, p, 8);
                if let Some(g) = e2 {
                    let c2 = self.callee(g);
                    let code2 = self.b.ins().func_addr(I64, c2);
                    self.b.ins().store(F, code2, p, 16);
                }
                for (i, a) in caps.iter().enumerate() {
                    let x = self.get(*a);
                    self.b.ins().store(F, x, p, 8 + 8 * (skip + i) as i32);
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
                    let v = match self.known_rec_offset(*x, *k) {
                        Some(off) => self.b.ins().load(I32, F, xv, off),
                        None => {
                            let s = self.field_slot(xv, *k);
                            self.b.ins().load(I32, F, s, 0)
                        }
                    };
                    (v, true)
                } else {
                    let v = match self.known_rec_offset(*x, *k) {
                        Some(off) => self.b.ins().load(I64, F, xv, off),
                        None => {
                            let s = self.field_slot(xv, *k);
                            self.b.ins().load(I64, F, s, 0)
                        }
                    };
                    if !self.rc.rec_scalar.contains(k) { self.inc(v); }
                    (v, false)
                }
            }
            Rhs::Copy(x) => {
                let xv = self.get(*x);
                let (unique, shared, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(shared);
                self.b.append_block_param(done, I64);
                let rc = self.b.ins().load(I32, F, xv, 0);
                let one = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
                self.b.ins().brif(one, unique, &[], shared, &[]);
                self.b.switch_to_block(unique);
                self.b.ins().jump(done, &[xv.into()]);
                self.b.switch_to_block(shared);
                let c = self.rt(COPY, &[xv]);
                self.b.ins().jump(done, &[c.into()]);
                self.b.switch_to_block(done);
                (self.b.block_params(done)[0], false)
            }
            Rhs::Set(r, k, v) => {
                let rv = self.get(*r);
                let vv = self.encode_field(self.rc.rec_field_kind(*k), *v);
                if let Some(off) = self.known_rec_offset(*r, *k) {
                    if !self.rc.rec_scalar.contains(k) {
                        let old = self.b.ins().load(I64, F, rv, off);
                        self.b.ins().store(F, vv, rv, off);
                        self.dec(old);
                    } else {
                        self.b.ins().store(F, vv, rv, off);
                    }
                } else {
                    let s = self.field_slot(rv, *k);
                    if !self.rc.rec_scalar.contains(k) {
                        let old = self.b.ins().load(I64, F, s, 0);
                        self.b.ins().store(F, vv, s, 0);
                        self.dec(old);
                    } else {
                        self.b.ins().store(F, vv, s, 0);
                    }
                }
                (rv, false)
            }
            Rhs::AllocAt(tok, tag, a) => {
                let tv = self.get(*tok);
                let origin = self.rc.tok_origin.get(tok).copied();
                let (reuse, fresh, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(fresh);
                self.b.append_block_param(done, I64);
                self.b.ins().brif(tv, reuse, &[], fresh, &[]);
                self.b.switch_to_block(reuse);
                if self.free.is_none() { self.rt(COUNT_REUSE, &[]); }
                if origin.is_none_or(|(_, orig_tag)| orig_tag != *tag) {
                    let hdr = self.b.ins().iconst(I64, 1 | (*tag as i64) << 32 | (a.len() as i64) << 48);
                    self.b.ins().store(F, hdr, tv, 0);
                }
                for (i, arg) in a.iter().enumerate() {
                    let unchanged = origin.is_some_and(|(orig_cell, orig_tag)| {
                        self.rc.field_kind(orig_tag, a.len() as u16, i as u16) == self.rc.field_kind(*tag, a.len() as u16, i as u16)
                            && self.rc.field_src.get(arg) == Some(&(orig_cell, i as u16))
                    });
                    if !unchanged {
                        self.store_ctor_field(tv, *tag, a.len() as u16, i, *arg);
                    }
                }
                self.b.ins().jump(done, &[tv.into()]);
                self.b.switch_to_block(fresh);
                let (t, nv) = (self.b.ins().iconst(I64, *tag as i64), self.b.ins().iconst(I64, a.len() as i64));
                let p = self.rt(ALLOC, &[t, nv]);
                self.store_ctor_fields(p, *tag, a);
                self.b.ins().jump(done, &[p.into()]);
                self.b.switch_to_block(done);
                (self.b.block_params(done)[0], false)
            }
            Rhs::Field(x, i, sh) => {
                let xv = self.get(*x);
                let off = 8 + 8 * *i as i32;
                if sh.is_some_and(|(tag, nf)| self.rc.field_raw.contains(&(tag, nf, *i))) {
                    (self.b.ins().load(I32, F, xv, off), true)
                } else {
                    (self.b.ins().load(I64, F, xv, off), false)
                }
            }
            Rhs::Block(t) => self.block_val(t, num, false),
            Rhs::DropSpec { x, nf, kept, reuse, mask } => {
                let xv = self.get(*x);
                let (uniq, shared, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(shared);
                self.b.append_block_param(done, I64);
                let rc = self.b.ins().load(I32, F, xv, 0);
                let one = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
                self.b.ins().brif(one, uniq, &[], shared, &[]);
                self.b.switch_to_block(uniq);
                for i in (0..*nf).filter(|i| !kept.iter().any(|(_, k)| k == i) && (*i >= 64 || (mask >> i) & 1 == 0)) {
                    let f = self.b.ins().load(I64, F, xv, 8 + 8 * i as i32);
                    self.dec(f);
                }
                let res = if *reuse { xv } else { self.free_cell(xv, *nf); self.b.ins().iconst(I64, 0) };
                self.b.ins().jump(done, &[res.into()]);
                self.b.switch_to_block(shared);
                for (v, _) in kept { let f = self.get(*v); self.inc(f); }
                let rc = self.b.ins().iadd_imm_s(rc, -1);
                self.b.ins().store(F, rc, xv, 0);
                let zero = self.b.ins().iconst(I64, 0);
                self.b.ins().jump(done, &[zero.into()]);
                self.b.switch_to_block(done);
                (self.b.block_params(done)[0], false)
            }
            Rhs::FreeToken(t) => {
                let tv = self.nat(*t);
                self.free_tok(tv, *t);
                (self.b.ins().iconst(I64, UNIT), false)
            }
            Rhs::Print(x) => {
                let xv = self.get(*x);
                self.rt(PRINT, &[xv]);
                (self.b.ins().iconst(I64, UNIT), false)
            }
            Rhs::Static(i) => match self.rc.num_statics.get(i) {
                Some(&bits) if num => (self.b.ins().iconst(I64, bits), false),
                _ => { let s = self.static_ref(*i); (self.b.ins().symbol_value(I64, s), false) }
            },
            Rhs::Global(k) => {
                let c = self.caf_ref(*k);
                let a = self.b.ins().symbol_value(I64, c);
                (self.b.ins().load(I64, F, a, 0), false)
            }
            Rhs::SetGlobal(k, v) => {
                let c = self.caf_ref(*k);
                let (a, x) = (self.b.ins().symbol_value(I64, c), self.get(*v));
                self.b.ins().store(F, x, a, 0);
                self.rt(IMMORTAL, &[x]);
                (self.b.ins().iconst(I64, UNIT), false)
            }
        }
    }

    fn as_int_const_cmp(&self, op: Op, a: &[V]) -> Option<(V, Op, i32)> {
        find_int_const_cmp(self.rc, &self.const_ints, op, a)
    }

    fn as_range_cmp(&self, op: Op, a: &[V]) -> Option<(V, i32, u32, bool)> {
        find_range_cmp(&self.int_cmps, op, a)
    }

    fn emit_int_const_cmp(&mut self, x: V, op: Op, k: i32) -> Value {
        let xv = self.nat(x);
        let cc = match op {
            Op::Lt => IntCC::SignedLessThan,
            Op::Le => IntCC::SignedLessThanOrEqual,
            Op::Gt => IntCC::SignedGreaterThan,
            _ => IntCC::SignedGreaterThanOrEqual,
        };
        self.b.ins().icmp_imm_s(cc, xv, k as i64)
    }

    fn emit_range_cmp(&mut self, x: V, lo: i32, span: u32, outside: bool) -> Value {
        let xv = self.nat(x);
        let diff = if lo == 0 { xv } else { self.b.ins().iadd_imm_s(xv, lo.wrapping_neg() as i64) };
        let cc = if outside { IntCC::UnsignedGreaterThan } else { IntCC::UnsignedLessThanOrEqual };
        self.b.ins().icmp_imm_s(cc, diff, span as i64)
    }

    fn to_bool(&mut self, c: Value) -> Value {
        let c = self.b.ins().uextend(I64, c);
        let c = self.b.ins().ishl_imm_s(c, 1);
        self.b.ins().bor_imm_s(c, 1)
    }

    fn ordering(&mut self, lt: Value, eq: Value, ords: [Value; 3]) -> Value {
        let ge = self.b.ins().select(eq, ords[1], ords[2]);
        self.b.ins().select(lt, ords[0], ge)
    }

    fn icmp(&mut self, op: Op, a: &[V]) -> Value {
        let (x, y) = self.cmp_operands(a[0], a[1]);
        let cc = match op { Op::Eq => IntCC::Equal, Op::Ne => IntCC::NotEqual, Op::Lt => IntCC::SignedLessThan, Op::Le => IntCC::SignedLessThanOrEqual, Op::Gt => IntCC::SignedGreaterThan, _ => IntCC::SignedGreaterThanOrEqual };
        self.b.ins().icmp(cc, x, y)
    }

    fn s_empty_cond(&mut self, v: V) -> Value {
        let s = self.get(v);
        let ptr = self.b.ins().band_imm_s(s, 1);
        let is_ptr = self.b.ins().icmp_imm_s(IntCC::Equal, ptr, 0);
        let b_ptr = self.b.create_block();
        let b_imm = self.b.create_block();
        let done = self.b.create_block();
        self.b.set_cold_block(b_imm);
        let out = self.b.append_block_param(done, cranelift_codegen::ir::types::I8);
        self.b.ins().brif(is_ptr, b_ptr, &[], b_imm, &[]);
        self.b.switch_to_block(b_ptr);
        let len = self.b.ins().load(I64, F, s, 8);
        let c = self.b.ins().icmp_imm_s(IntCC::Equal, len, 0);
        self.b.ins().jump(done, &[BlockArg::Value(c)]);
        self.b.switch_to_block(b_imm);
        let z = self.b.ins().iconst(cranelift_codegen::ir::types::I8, 0);
        self.b.ins().jump(done, &[BlockArg::Value(z)]);
        self.b.switch_to_block(done);
        out
    }

    fn cmp_operands(&mut self, u: V, v: V) -> (Value, Value) {
        if self.rc.raw.contains(&u) && self.rc.raw.contains(&v) { (self.nat(u), self.nat(v)) } else { (self.get(u), self.get(v)) }
    }

    /// 32-bit wrapping Int ops with Euclidean div/mod (`x / 0 = 0`).
    fn prim(&mut self, op: Op, a: &[V], cl: &[Owned]) -> (Value, bool) {
        match op {
            Op::Fill(i) => {
                let (c, v) = (self.get(a[0]), self.get(a[1]));
                self.b.ins().store(F, v, c, 8 + 8 * i as i32);
                (self.b.ins().iconst(I64, UNIT), false)
            }
            Op::Ext(i) if foreign::ext(i).sym == "rt_ref_read" => {
                let r = self.get(a[0]);
                let v = self.b.ins().load(I64, F, r, 8);
                if !self.rc.ref_scalar.contains(&a[0]) { self.inc(v); }
                (v, false)
            }
            Op::Ext(i) if matches!(foreign::ext(i).sym, "rt_ref_write" | "rt_st_write") => {
                let is_st = foreign::ext(i).sym == "rt_st_write";
                let (v, r) = (self.get(a[0]), self.get(a[1]));
                let scalar = self.scalar(a[0]);
                if self.rc.ref_scalar.contains(&a[1]) {
                    self.b.ins().store(F, v, r, 8);
                } else {
                    if !scalar { self.inc(v); }
                    let old = self.b.ins().load(I64, F, r, 8);
                    self.b.ins().store(F, v, r, 8);
                    self.dec(old);
                    if !scalar && !self.allocs.get(&a[0]).is_some_and(|fs| fs.iter().all(|f| self.scalar(*f))) {
                        self.if_ptr(v, |s| { s.rt(CANDIDATE, &[r, v]); });
                    }
                }
                if is_st {
                    if !scalar { self.inc(v); }
                    (v, false)
                } else {
                    (self.b.ins().iconst(I64, UNIT), false)
                }
            }
            Op::Add | Op::Sub | Op::Mul => {
                let (x, y) = (self.rw(a[0]), self.rw(a[1]));
                let n = match op { Op::Add => self.b.ins().iadd(x, y), Op::Sub => self.b.ins().isub(x, y), _ => self.b.ins().imul(x, y) };
                (n, true)
            }
            Op::Div | Op::Mod => {
                if let Some(&d) = self.const_ints.get(&a[1]).filter(|&&d| d >= 1 && d <= i32::MAX as i64) {
                    let x32 = self.rw(a[0]);
                    if d == 1 {
                        return (if matches!(op, Op::Mod) { self.b.ins().iconst(I32, 0) } else { x32 }, true);
                    }
                    if (d as u64).is_power_of_two() {
                        let n = if matches!(op, Op::Mod) {
                            self.b.ins().band_imm_s(x32, d - 1)
                        } else {
                            self.b.ins().sshr_imm_s(x32, d.trailing_zeros() as i64)
                        };
                        return (n, true);
                    }
                    let x = self.b.ins().sextend(I64, x32);
                    let m = (((1u128 << 64) + (d as u128) - 1) / (d as u128)) as i64;
                    let mv = self.b.ins().iconst(I64, m);
                    let q0 = self.b.ins().smulhi(x, mv);
                    let dv = self.b.ins().iconst(I64, d);
                    let qd = self.b.ins().imul(q0, dv);
                    let rem = self.b.ins().isub(x, qd);
                    let adj = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, rem, d);
                    if matches!(op, Op::Mod) {
                        let z = self.b.ins().iconst(I64, 0);
                        let r = self.b.ins().select(adj, z, rem);
                        return (self.b.ins().ireduce(I32, r), true);
                    } else {
                        let q1 = self.b.ins().iadd_imm_s(q0, 1);
                        let q = self.b.ins().select(adj, q1, q0);
                        return (self.b.ins().ireduce(I32, q), true);
                    }
                }
                let (x32, b32) = (self.rw(a[0]), self.rw(a[1]));
                let (x, b) = (self.b.ins().sextend(I64, x32), self.b.ins().sextend(I64, b32));
                let zero = self.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
                let one = self.b.ins().iconst(I64, 1);
                let bs = self.b.ins().select(zero, one, b);
                let r = self.b.ins().srem(x, bs);
                let neg = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, r, 0);
                let ab = self.b.ins().iabs(bs);
                let radj = self.b.ins().iadd(r, ab);
                let r = self.b.ins().select(neg, radj, r);
                let n = if matches!(op, Op::Mod) { r } else { let d = self.b.ins().isub(x, r); self.b.ins().sdiv(d, bs) };
                let z = self.b.ins().iconst(I64, 0);
                let n = self.b.ins().select(zero, z, n);
                (self.b.ins().ireduce(I32, n), true)
            }
            Op::Max | Op::Min => {
                let (x, y) = self.cmp_operands(a[0], a[1]);
                let raw = self.rc.raw.contains(&a[0]) && self.rc.raw.contains(&a[1]);
                let cc = if matches!(op, Op::Max) { IntCC::SignedGreaterThan } else { IntCC::SignedLessThan };
                let c = self.b.ins().icmp(cc, x, y);
                (self.b.ins().select(c, x, y), raw)
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let (x, y) = self.cmp_operands(a[0], a[1]);
                let cc = match op { Op::Lt => IntCC::SignedLessThan, Op::Le => IntCC::SignedLessThanOrEqual, Op::Gt => IntCC::SignedGreaterThan, _ => IntCC::SignedGreaterThanOrEqual };
                let c = self.b.ins().icmp(cc, x, y);
                (self.to_bool(c), false)
            }
            Op::Eq | Op::Ne => {
                let (x, y) = self.cmp_operands(a[0], a[1]);
                let cc = if matches!(op, Op::Eq) { IntCC::Equal } else { IntCC::NotEqual };
                let c = self.b.ins().icmp(cc, x, y);
                (self.to_bool(c), false)
            }
            Op::OrdInt => {
                let (x, y) = self.cmp_operands(a[3], a[4]);
                let lt = self.b.ins().icmp(IntCC::SignedLessThan, x, y);
                let eq = self.b.ins().icmp(IntCC::Equal, x, y);
                let ords = [self.get(a[0]), self.get(a[1]), self.get(a[2])];
                (self.ordering(lt, eq, ords), false)
            }
            Op::AIdx => {
                let xs = self.get(a[0]);
                let i32 = self.rw(a[1]);
                let i64 = self.b.ins().sextend(I64, i32);
                let off = self.b.ins().ishl_imm_s(i64, 3);
                let addr = self.b.ins().iadd(xs, off);
                let v = self.b.ins().load(I64, F, addr, 16);
                self.inc(v);
                (v, false)
            }
            Op::SEmpty => {
                let c = self.s_empty_cond(a[0]);
                (self.to_bool(c), false)
            }
            _ => {
                let x: Vec<Value> = a.iter().map(|v| self.get(*v)).collect();
                (self.prim_tagged(op, &x, cl), false)
            }
        }
    }

    fn prim_tagged(&mut self, op: Op, x: &[Value], cl: &[Owned]) -> Value {
        match op {
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Max | Op::Min | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::Eq | Op::Ne | Op::OrdInt | Op::SEmpty | Op::AIdx => unreachable!("prim handles {op:?}"),
            Op::NumAdd | Op::NumSub | Op::NumMul | Op::NumDiv | Op::NumEq | Op::NumLt | Op::NumLe | Op::NumGt | Op::NumGe | Op::IntToNum => unreachable!("rhs handles {op:?}"),
            Op::And => self.b.ins().band(x[0], x[1]),
            Op::Or => self.b.ins().bor(x[0], x[1]),
            Op::Not => self.b.ins().bxor_imm_s(x[0], 2),
            Op::OrdStr => {
                let r = self.rt(STR_CMP, &x[3..]);
                let lt = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, r, 0);
                let eq = self.b.ins().icmp_imm_s(IntCC::Equal, r, 0);
                self.ordering(lt, eq, [x[0], x[1], x[2]])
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
                let n = self.b.ins().load(I64, F, x[0], 8);
                let n = self.b.ins().ishl_imm_s(n, 1);
                self.b.ins().bor_imm_s(n, 1)
            }
        }
    }
}

pub(crate) fn known_rec_offset(rc: &Rc, r: V, label: i64) -> Option<i32> {
    let &sid = rc.rec_shape.get(&r)?;
    let idx = rc.rec_shapes[sid].binary_search(&label).ok()?;
    Some(16 * (idx as i32 + 1))
}

pub(crate) fn find_int_const_cmp(rc: &Rc, const_ints: &HashMap<V, i64>, op: Op, a: &[V]) -> Option<(V, Op, i32)> {
    let flip = |op| match op {
        Op::Lt => Op::Gt,
        Op::Le => Op::Ge,
        Op::Gt => Op::Lt,
        Op::Ge => Op::Le,
        other => other,
    };
    if !matches!(op, Op::Lt | Op::Le | Op::Gt | Op::Ge) { return None }
    if rc.raw.contains(&a[0]) {
        if let Some(&k) = const_ints.get(&a[1]) {
            return i32::try_from(k).ok().map(|k32| (a[0], op, k32));
        }
    }
    if rc.raw.contains(&a[1]) {
        if let Some(&k) = const_ints.get(&a[0]) {
            return i32::try_from(k).ok().map(|k32| (a[1], flip(op), k32));
        }
    }
    None
}

pub(crate) fn find_range_cmp(int_cmps: &HashMap<V, (V, Op, i32)>, op: Op, a: &[V]) -> Option<(V, i32, u32, bool)> {
    let &(x0, op0, k0) = int_cmps.get(&a[0])?;
    let &(x1, op1, k1) = int_cmps.get(&a[1])?;
    if x0 != x1 { return None }
    let (lo, hi, outside) = match op {
        Op::Or => {
            let lower = |o, k: i32| match o { Op::Lt => Some(k), Op::Le => k.checked_add(1), _ => None };
            let upper = |o, k: i32| match o { Op::Gt => Some(k), Op::Ge => k.checked_sub(1), _ => None };
            let (lo, hi) = match (lower(op0, k0), upper(op1, k1)) {
                (Some(l), Some(h)) => (l, h),
                _ => (lower(op1, k1)?, upper(op0, k0)?),
            };
            (lo, hi, true)
        }
        Op::And => {
            let lower = |o, k: i32| match o { Op::Ge => Some(k), Op::Gt => k.checked_add(1), _ => None };
            let upper = |o, k: i32| match o { Op::Le => Some(k), Op::Lt => k.checked_sub(1), _ => None };
            let (lo, hi) = match (lower(op0, k0), upper(op1, k1)) {
                (Some(l), Some(h)) => (l, h),
                _ => (lower(op1, k1)?, upper(op0, k0)?),
            };
            (lo, hi, false)
        }
        _ => return None,
    };
    if lo > hi || lo == i32::MIN { return None }
    let span = (hi as i64 - lo as i64) as u64;
    if span > i32::MAX as u64 { return None }
    Some((x0, lo, span as u32, outside))
}

#[cfg(test)]
mod tests {
    #[test]
    fn const_euclidean_div_mod_matches_reference() {
        let ref_euclid = |x: i32, d: i32| -> (i32, i32) {
            let x = x as i64;
            let d = d as i64;
            let mut r = x % d;
            if r < 0 { r += d.abs(); }
            let q = (x - r) / d;
            (q as i32, r as i32)
        };
        let fast_euclid = |x: i32, d: i32| -> (i32, i32) {
            let x = x as i64;
            let d64 = d as i64;
            if d64 == 1 { return (x as i32, 0); }
            if (d64 as u64).is_power_of_two() {
                let r = x & (d64 - 1);
                let q = x >> d64.trailing_zeros();
                return (q as i32, r as i32);
            }
            let m = (((1u128 << 64) + (d64 as u128) - 1) / (d64 as u128)) as i64;
            let q0 = ((x as i128 * m as i128) >> 64) as i64;
            let rem = x.wrapping_sub(q0.wrapping_mul(d64));
            if rem >= d64 { ((q0 + 1) as i32, 0) } else { (q0 as i32, rem as i32) }
        };
        for d in [1, 2, 3, 4, 5, 7, 8, 10, 1000003, 1000000007, i32::MAX] {
            let xs = [i32::MIN, i32::MIN + 1, (-d).saturating_sub(1), -d, (-d).saturating_add(1), -1, 0, 1, d - 1, d, d.saturating_add(1), i32::MAX - 1, i32::MAX];
            for x in xs {
                assert_eq!(fast_euclid(x, d), ref_euclid(x, d), "mismatch for x={x}, d={d}");
            }
        }
    }

    #[test]
    fn unsigned_range_check_matches_signed_bounds() {
        let ranges = [
            (0i32, 1000i32),
            (0, 0),
            (-100, 100),
            (i32::MIN + 1, 0),
            (-1000, i32::MAX - 1000),
            (10, i32::MAX),
        ];
        for (lo, hi) in ranges {
            let span = (hi as i64 - lo as i64) as u64;
            assert!(span <= i32::MAX as u64);
            let span = span as u32;
            let pts = [
                i32::MIN,
                i32::MIN + 1,
                lo.saturating_sub(1),
                lo,
                lo.saturating_add(1),
                0,
                hi.saturating_sub(1),
                hi,
                hi.saturating_add(1),
                i32::MAX - 1,
                i32::MAX,
            ];
            for x in pts {
                let diff = (x as u32).wrapping_sub(lo as u32);
                assert_eq!(diff > span, x < lo || x > hi, "outside mismatch lo={lo} hi={hi} x={x}");
                assert_eq!(diff <= span, x >= lo && x <= hi, "inside mismatch lo={lo} hi={hi} x={x}");
            }
        }
    }
}
