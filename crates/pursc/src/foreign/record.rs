//! `Record.Unsafe`: records addressed by a label. A label is an immediate of the record cells, so the label
//! must be known at compile time: the lowering replaces a string literal by its label before the call.
use super::Ext;

/// The imports that take the program's label table after their arguments: the record ops, and the one that reads
/// a record's labels back as names.
pub const LABELED: &[&str] = &[
    "Pursc.Object.fromRecord",
    "Record.Unsafe.unsafeHas",
    "Record.Unsafe.unsafeGet",
    "Record.Unsafe.unsafeSet",
    "Record.Unsafe.unsafeDelete",
    "Record.Builder.unsafeInsert",
    "Record.Builder.unsafeModify",
    "Record.Builder.unsafeDelete",
    "Record.Builder.unsafeRename",
];

/// The Builder updates that consume their record, with the index of the record argument: the runtime may update it in place.
pub const CONSUMES: &[(&str, usize)] = &[("Record.Builder.unsafeInsert", 2), ("Record.Builder.unsafeModify", 2), ("Record.Builder.unsafeDelete", 1), ("Record.Builder.unsafeRename", 2)];

pub const EXT: &[Ext] = &[
    ("Record.Unsafe.unsafeHas", "rt_record_has", 2, false, None),
    ("Record.Unsafe.unsafeGet", "rt_record_get", 2, false, None),
    ("Record.Unsafe.unsafeSet", "rt_record_set", 3, false, None),
    ("Record.Unsafe.unsafeDelete", "rt_record_delete", 2, false, None),
    ("Record.Unsafe.Union.unsafeUnionFn", "rt_record_union", 2, false, None),
    ("Record.Builder.copyRecord", "rt_builder_copy", 1, false, None),
    ("Record.Builder.unsafeInsert", "rt_builder_insert", 3, false, None),
    ("Record.Builder.unsafeModify", "rt_builder_modify", 3, false, None),
    ("Record.Builder.unsafeDelete", "rt_builder_delete", 2, false, None),
    ("Record.Builder.unsafeRename", "rt_builder_rename", 3, false, None),
];
