//! `Record.Unsafe`: records addressed by a label. A label is an immediate of the record cells, so the label
//! must be known at compile time: the lowering replaces a string literal by its label before the call.
use super::Ext;

/// The imports whose first argument is a label.
pub const LABELED: &[&str] = &["Record.Unsafe.unsafeHas", "Record.Unsafe.unsafeGet", "Record.Unsafe.unsafeSet", "Record.Unsafe.unsafeDelete"];

pub const EXT: &[Ext] = &[
    ("Record.Unsafe.unsafeHas", "rt_record_has", 2, false, None),
    ("Record.Unsafe.unsafeGet", "rt_record_get", 2, false, None),
    ("Record.Unsafe.unsafeSet", "rt_record_set", 3, false, None),
    ("Record.Unsafe.unsafeDelete", "rt_record_delete", 2, false, None),
];
