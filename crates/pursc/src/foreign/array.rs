//! Arrays: Data.Array and Data.Array.ST on the runtime's array cells (array.rs), the array instances of Foldable,
//! Traversable, Unfoldable, FunctorWithIndex and Apply, and the ST runners that the mutable array foreigns need.
use super::{rt, Foreign, Fx};
use crate::corefn::Ex;
use crate::ir::Op;

pub const EXT: &[Foreign] = &[
    rt("Data.Array.rangeImpl", "rt_arr_range", 2),
    rt("Test.Main.makeArray", "rt_test_make_array", 1),
    rt("Data.Array.replicateImpl", "rt_arr_replicate", 2),
    rt("Data.Array.fromFoldableImpl", "rt_arr_from_foldable", 2),
    rt("Data.Array.unconsImpl", "rt_arr_uncons", 3),
    rt("Data.Array.indexImpl", "rt_arr_index", 4),
    rt("Data.Array.findMapImpl", "rt_arr_find_map", 4),
    rt("Data.Array.findIndexImpl", "rt_arr_find_index", 4),
    rt("Data.Array.findLastIndexImpl", "rt_arr_find_last_index", 4),
    rt("Data.Array._insertAt", "rt_arr_insert_at", 5),
    rt("Data.Array._deleteAt", "rt_arr_delete_at", 4),
    rt("Data.Array._updateAt", "rt_arr_update_at", 5),
    rt("Data.Array.reverse", "rt_arr_reverse", 1),
    rt("Data.Array.concat", "rt_arr_concat_all", 1),
    rt("Data.Array.filterImpl", "rt_arr_filter", 2),
    rt("Data.Array.partitionImpl", "rt_arr_partition", 2),
    rt("Data.Array.scanlImpl", "rt_arr_scanl", 3),
    rt("Data.Array.scanrImpl", "rt_arr_scanr", 3),
    rt("Data.Array.sortByImpl", "rt_arr_sort_by", 3),
    rt("Data.Array.sliceImpl", "rt_arr_slice", 3),
    rt("Data.Array.zipWithImpl", "rt_arr_zip_with", 3),
    rt("Data.Array.anyImpl", "rt_arr_any", 2),
    rt("Data.Array.allImpl", "rt_arr_all", 2),
    rt("Data.Array.unsafeIndexImpl", "rt_arr_unsafe_index", 2),
    rt("Data.Foldable.foldrArray", "rt_arr_foldr", 3),
    rt("Data.Foldable.foldlArray", "rt_arr_foldl", 3),
    rt("Data.Traversable.traverseArrayImpl", "rt_arr_traverse", 5),
    rt("Data.Unfoldable.unfoldrArrayImpl", "rt_arr_unfoldr", 6),
    rt("Data.FunctorWithIndex.mapWithIndexArray", "rt_arr_map_with_index", 2),
    rt("Control.Apply.arrayApply", "rt_arr_apply", 2),
    rt("Data.Unfoldable1.unfoldr1ArrayImpl", "rt_arr_unfoldr1", 6),
    rt("Data.Array.NonEmpty.Internal.foldr1Impl", "rt_nea_foldr1", 2),
    rt("Data.Array.NonEmpty.Internal.foldl1Impl", "rt_nea_foldl1", 2),
    rt("Data.Array.NonEmpty.Internal.traverse1Impl", "rt_nea_traverse1", 4),
    rt("Data.Array.ST.Partial.peekImpl", "rt_st_arr_peek_partial", 2),
    rt("Data.Array.ST.Partial.pokeImpl", "rt_st_arr_poke_partial", 3),
    rt("Data.Array.ST.new", "rt_st_arr_new", 1),
    rt("Data.Array.ST.peekImpl", "rt_st_arr_peek", 4),
    rt("Data.Array.ST.pokeImpl", "rt_st_arr_poke", 3),
    rt("Data.Array.ST.lengthImpl", "rt_st_arr_length", 1),
    rt("Data.Array.ST.popImpl", "rt_st_arr_pop", 3),
    rt("Data.Array.ST.pushImpl", "rt_st_arr_push", 2),
    rt("Data.Array.ST.pushAllImpl", "rt_st_arr_push_all", 2),
    rt("Data.Array.ST.shiftImpl", "rt_st_arr_shift", 3),
    rt("Data.Array.ST.unshiftAllImpl", "rt_st_arr_unshift_all", 2),
    rt("Data.Array.ST.spliceImpl", "rt_st_arr_splice", 4),
    rt("Data.Array.ST.freezeImpl", "rt_st_arr_freeze", 1),
    rt("Data.Array.ST.unsafeFreezeImpl", "rt_st_arr_freeze", 1),
    rt("Data.Array.ST.thawImpl", "rt_st_arr_thaw", 1),
    rt("Data.Array.ST.unsafeThawImpl", "rt_st_arr_thaw", 1),
    rt("Data.Array.ST.cloneImpl", "rt_st_arr_clone", 1),
    rt("Data.Array.ST.sortByImpl", "rt_st_arr_sort_by", 3),
    rt("Data.Array.ST.toAssocArrayImpl", "rt_st_arr_to_assoc", 1),
];

pub fn foreign(k: &str) -> Option<Fx> {
    Some(Fx::Op(match k {
        "Data.Functor.arrayMap" => Op::ArrMap,
        "Control.Bind.arrayBind" => Op::ArrBind,
        "Data.Semigroup.concatArray" => Op::ArrConcat,
        "Data.Show.showArrayImpl" => Op::ShowArr,
        "Data.Eq.eqArrayImpl" => Op::ArrEq,
        "Data.Ord.ordArrayImpl" => Op::ArrOrd,
        "Data.Array.length" => Op::ALen,
        _ => return None,
    }))
}

/// The ST runners of `Control.Monad.ST.Uncurried`: an ST action is a function of unit, so `runSTFnN f x..` is
/// `\f x.. -> \u -> f x..`, and the uncurried foreign runs when the action does.
pub fn shim(k: &str) -> Option<Ex> {
    let n: usize = k.strip_prefix("Control.Monad.ST.Uncurried.runSTFn")?.parse().ok()?;
    if !(1..=10).contains(&n) { return None }
    let names: Vec<String> = std::iter::once("f".to_string()).chain((0..n).map(|i| format!("x{i}"))).chain(std::iter::once("u".to_string())).collect();
    let body = (0..n).fold(Ex::Var("f".into()), |g, i| Ex::App(Box::new(g), Box::new(Ex::Var(format!("x{i}")))));
    Some(names.into_iter().rev().fold(body, |b, x| Ex::Abs(x, Box::new(b))))
}
