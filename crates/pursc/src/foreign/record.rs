//! `Record.Unsafe`: records addressed by a label. A label is an immediate of the record cells, so the label
//! must be known at compile time: the lowering replaces a string literal by its label before the call. The imports that
//! look a label up by name take the program's label table after their arguments (`Foreign::table`), and the Builder
//! updates name the record argument they consume, which the runtime may update in place (`Foreign::consumes`).
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Record.Unsafe.unsafeHas", "rt_record_has", 2).table().opaque_record(),
    rt("Record.Unsafe.unsafeGet", "rt_record_get", 2).table().opaque_record(),
    rt("Record.Unsafe.unsafeSet", "rt_record_set", 3).table().opaque_record(),
    rt("Record.Unsafe.unsafeDelete", "rt_record_delete", 2).table().opaque_record(),
    rt("Record.Unsafe.Union.unsafeUnionFn", "rt_record_union", 2).opaque_record(),
    rt("Record.Builder.copyRecord", "rt_builder_copy", 1).opaque_record(),
    rt("Record.Builder.unsafeInsert", "rt_builder_insert", 3).table().consumes(2).opaque_record(),
    rt("Record.Builder.unsafeModify", "rt_builder_modify", 3).table().consumes(2).opaque_record(),
    rt("Record.Builder.unsafeDelete", "rt_builder_delete", 2).table().consumes(1).opaque_record(),
    rt("Record.Builder.unsafeRename", "rt_builder_rename", 3).table().consumes(2).opaque_record(),
];
