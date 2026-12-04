//! `Foreign.Object` and `Foreign.Object.ST`, implemented in `crates/pursrt/src/object.rs`.
use super::Ext;
use crate::corefn::Ex;

/// `fromHomogeneous` is `unsafeCoerce` in the library, which is right only where a record and an object share a
/// representation. A record's pairs are labels, so the object is built from the record by the runtime import.
pub fn rebind(k: &str) -> Option<Ex> {
    let lam = |x: &str, b: Ex| Ex::Abs(x.into(), Box::new(b));
    let from_record = Ex::App(Box::new(Ex::Global("Pursc.Object.fromRecord".into())), Box::new(Ex::Var("r".into())));
    (k == "Foreign.Object.fromHomogeneous").then(|| lam("$__unused", lam("r", from_record)))
}

pub const EXT: &[Ext] = &[
    ("Pursc.Object.fromRecord", "rt_obj_from_record", 1, false, None),
    ("Foreign.Object.empty", "rt_obj_empty", 0, false, None),
    ("Foreign.Object.size", "rt_obj_size", 1, false, None),
    ("Foreign.Object._lookup", "rt_obj_lookup", 4, false, None),
    ("Foreign.Object.keys", "rt_obj_keys", 1, false, None),
    ("Foreign.Object.toArrayWithKey", "rt_obj_to_array_with_key", 2, false, None),
    ("Foreign.Object._fmapObject", "rt_obj_fmap", 2, false, None),
    ("Foreign.Object._mapWithKey", "rt_obj_map_with_key", 2, false, None),
    ("Foreign.Object.all", "rt_obj_all", 2, false, None),
    ("Foreign.Object._foldM", "rt_obj_fold_m", 4, false, None),
    ("Foreign.Object._foldSCObject", "rt_obj_fold_sc", 4, false, None),
    ("Foreign.Object.Unsafe.unsafeIndex", "rt_obj_unsafe_index", 2, false, None),
    ("Foreign.Object._copyST", "rt_obj_copy_st", 2, false, None),
    ("Foreign.Object.runST", "rt_obj_run_st", 1, false, None),
    ("Foreign.Object._lookupST", "rt_obj_lookup_st", 5, false, None),
    ("Foreign.Object.ST.new", "rt_obj_st_new", 1, false, None),
    ("Foreign.Object.ST.peekImpl", "rt_obj_st_peek", 5, false, None),
    ("Foreign.Object.ST.poke", "rt_obj_st_poke", 4, false, None),
    ("Foreign.Object.ST.delete", "rt_obj_st_delete", 3, false, None),
    ("Foreign.Object.ST.Unsafe.unsafeFreeze", "rt_obj_st_unsafe_freeze", 2, false, None),
];
