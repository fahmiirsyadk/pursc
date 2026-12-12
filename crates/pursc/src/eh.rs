//! The `.eh_frame` section of the generated code. Each function gets the FDE Cranelift's unwind info describes. The
//! functions with landing pads also name the personality routine `pursc_personality` (pursrt's `unwind.rs`) and point
//! at their LSDA, the call-site table the personality reads. Written as cranelift-object's `.eh_frame` is, with
//! pc-relative relocations only, so the object needs no text relocations.
//!
//! On Mach-O (arm64 only), the section is `__TEXT,__eh_frame` and ld64 turns it into compact unwind entries. arm64
//! Mach-O has no pc-relative data relocation, so the object crate writes each one as a `SUBTRACTOR`/`UNSIGNED`
//! pair. ld64 also requires the personality to be reached through the GOT, as clang emits it.
//!
//! On ELF the personality is reached through `DW.ref.pursc_personality`, a pointer to it in the object's own data, as
//! GCC and clang emit it. A pc-relative reference straight to the routine cannot be resolved when the runtime is a
//! shared library (`--dev` on Linux), since the routine is then outside the executable.
use anyhow::{anyhow, Result};
use cranelift_codegen::isa::unwind::UnwindInfo;
use cranelift_object::object::{
    write::{Object, Relocation as ObjectRelocation, StandardSection, Symbol, SymbolId, SymbolSection},
    Architecture, BinaryFormat, RelocationEncoding, RelocationFlags, RelocationKind, SymbolFlags, SymbolKind, SymbolScope,
};
use gimli::constants::{DwEhPe, DW_EH_PE_absptr, DW_EH_PE_indirect, DW_EH_PE_pcrel, DW_EH_PE_sdata4, DW_EH_PE_sdata2, DW_EH_PE_sdata8, DW_EH_PE_udata2, DW_EH_PE_udata4, DW_EH_PE_udata8};
use gimli::write::{Address, CommonInformationEntry, EhFrame, EndianVec, FrameTable, RelocateWriter, Relocation, RelocationTarget};

/// A function's unwind info, and the LSDA of a function with landing pads.
pub struct Fde {
    pub func: SymbolId,
    pub info: UnwindInfo,
    pub lsda: Option<SymbolId>,
}

/// Writes `.eh_frame` for `fdes`. `cie` is the plain System V CIE of the target; functions with an LSDA use a copy of
/// it that names `personality`.
pub fn write(object: &mut Object<'static>, cie: CommonInformationEntry, align: u64, personality: Option<SymbolId>, fdes: Vec<Fde>) -> Result<()> {
    let mut symbols = vec![];
    let mut table = FrameTable::default();
    let (format, arch) = (object.format(), object.architecture());
    if format == BinaryFormat::MachO && arch != Architecture::Aarch64 {
        return Err(anyhow!("Mach-O .eh_frame is supported on arm64 only"));
    }
    let pe = DwEhPe(DW_EH_PE_pcrel.0 | DW_EH_PE_sdata4.0);
    let personality_pe = DwEhPe(DW_EH_PE_indirect.0 | pe.0);
    let personality = match personality {
        Some(p) if format != BinaryFormat::MachO => Some(personality_ref(object, p)?),
        p => p,
    };
    let mut cie = cie;
    cie.fde_address_encoding = pe;
    let plain = table.add_cie(cie.clone());
    let with_lsda = personality.map(|p| {
        let mut c = cie;
        c.personality = Some((personality_pe, symbol_address(&mut symbols, p)));
        c.lsda_encoding = Some(pe);
        table.add_cie(c)
    });
    for fde in fdes {
        let UnwindInfo::SystemV(sysv) = fde.info else { continue };
        let mut f = sysv.to_fde(symbol_address(&mut symbols, fde.func));
        let cie = match (fde.lsda, with_lsda) {
            (Some(lsda), Some(cie)) => {
                f.lsda = Some(symbol_address(&mut symbols, lsda));
                cie
            }
            (Some(_), None) => return Err(anyhow!("a function with an LSDA needs the personality routine")),
            (None, _) => plain,
        };
        table.add_fde(cie, f);
    }
    let mut eh = EhFrame(Section { writer: EndianVec::new(gimli::RunTimeEndian::Little), relocations: vec![] });
    table.write_eh_frame(&mut eh).map_err(|e| anyhow!("failed to write .eh_frame: {e}"))?;
    let EhFrame(Section { writer, relocations }) = eh;
    let section = object.section_id(StandardSection::EhFrame);
    object.append_section_data(section, &writer.into_vec(), align);
    for r in relocations {
        let RelocationTarget::Symbol(i) = r.target else { continue };
        let flags = relocation_flags(r.eh_pe, r.size, format)?;
        object
            .add_relocation(section, ObjectRelocation { offset: r.offset as u64, symbol: symbols[i], addend: r.addend, flags })
            .map_err(|e| anyhow!("failed to record .eh_frame relocation: {e}"))?;
    }
    Ok(())
}

/// `DW.ref.pursc_personality`: a pointer-sized slot in the object's data that holds the personality routine's
/// address, for the CIE to reach it indirectly. The slot is local, so the pc-relative reference to it resolves within
/// the executable, and its absolute relocation becomes a dynamic one when the routine is in a shared library.
fn personality_ref(object: &mut Object<'static>, personality: SymbolId) -> Result<SymbolId> {
    let name = [b"DW.ref.".as_slice(), &object.symbol(personality).name].concat();
    let slot = object.add_symbol(Symbol {
        name,
        value: 0,
        size: 0,
        kind: SymbolKind::Data,
        scope: SymbolScope::Compilation,
        weak: false,
        section: SymbolSection::Undefined,
        flags: SymbolFlags::None,
    });
    let section = object.section_id(StandardSection::Data);
    let offset = object.add_symbol_data(slot, section, &[0; 8], 8);
    object
        .add_relocation(section, ObjectRelocation {
            offset,
            symbol: personality,
            addend: 0,
            flags: RelocationFlags::Generic { kind: RelocationKind::Absolute, encoding: RelocationEncoding::Generic, size: 64 },
        })
        .map_err(|e| anyhow!("failed to record the personality pointer: {e}"))?;
    Ok(slot)
}

fn symbol_address(symbols: &mut Vec<SymbolId>, s: SymbolId) -> Address {
    symbols.push(s);
    Address::Symbol { symbol: symbols.len() - 1, addend: 0 }
}

struct Section {
    writer: EndianVec<gimli::RunTimeEndian>,
    relocations: Vec<Relocation>,
}

impl RelocateWriter for Section {
    type Writer = EndianVec<gimli::RunTimeEndian>;

    fn writer(&self) -> &Self::Writer { &self.writer }

    fn writer_mut(&mut self) -> &mut Self::Writer { &mut self.writer }

    fn relocate(&mut self, relocation: Relocation) { self.relocations.push(relocation) }
}

/// The object crate's flags for a gimli `.eh_frame` relocation.
/// An indirect pointer is to the GOT on Mach-O and to `DW.ref.pursc_personality` on ELF, which is pc-relative.
fn relocation_flags(eh_pe: Option<DwEhPe>, size: u8, format: BinaryFormat) -> Result<RelocationFlags> {
    let Some(pe) = eh_pe else {
        return Ok(RelocationFlags::Generic { kind: RelocationKind::Absolute, encoding: RelocationEncoding::Generic, size: size * 8 });
    };
    let (application, encoding) = (pe.application(), pe.format());
    let kind = if pe.is_indirect() && format == BinaryFormat::MachO {
        RelocationKind::GotRelative
    } else if application == DW_EH_PE_absptr {
        RelocationKind::Absolute
    } else if application == DW_EH_PE_pcrel {
        RelocationKind::Relative
    } else {
        return Err(anyhow!("unsupported eh_frame pointer application {application:?}"));
    };
    let bits = if encoding == DW_EH_PE_absptr {
        size * 8
    } else if encoding == DW_EH_PE_udata2 || encoding == DW_EH_PE_sdata2 {
        16
    } else if encoding == DW_EH_PE_udata4 || encoding == DW_EH_PE_sdata4 {
        32
    } else if encoding == DW_EH_PE_udata8 || encoding == DW_EH_PE_sdata8 {
        64
    } else {
        return Err(anyhow!("unsupported eh_frame pointer format {encoding:?}"));
    };
    Ok(RelocationFlags::Generic { kind, encoding: RelocationEncoding::Generic, size: bits })
}
