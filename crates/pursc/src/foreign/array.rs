//! Arrays: Data.Array and Data.Array.ST on the runtime's array cells (array.rs), the array instances of Foldable,
//! Traversable, Unfoldable, FunctorWithIndex and Apply, and the ST runners that the mutable array foreigns need.
use super::{rt, Foreign, Fx};
use crate::corefn::{Alt, Binder, Body, Ex, Lit};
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
        "Data.Array.unsafeIndexImpl" => Op::AIdx,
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

fn app(h: Ex, x: Ex) -> Ex { Ex::App(Box::new(h), Box::new(x)) }
fn var(s: &str) -> Ex { Ex::Var(s.to_string()) }
fn gbl(s: &str) -> Ex { Ex::Global(s.to_string()) }
fn lam(x: &str, b: Ex) -> Ex { Ex::Abs(x.to_string(), Box::new(b)) }
fn int(k: i64) -> Ex { Ex::Lit(Lit::Int(k)) }

fn if_bool(cond: Ex, then_e: Ex, else_e: Ex) -> Ex {
    Ex::Case(
        vec![cond],
        vec![
            Alt { binders: vec![Binder::Lit(Lit::Bool(true))], body: Body::Plain(then_e) },
            Alt { binders: vec![Binder::Lit(Lit::Bool(false))], body: Body::Plain(else_e) },
        ],
    )
}

/// Replaces `Data.Foldable.foldlArray` / `foldrArray` with a tail-recursive index loop over `xs`,
/// allowing `f` to inline and specialize at the call site without going through `rt_apply`.
pub fn fold_array_body(f: Ex, init: Ex, xs: Ex, left: bool, n: usize) -> Ex {
    let go = format!("$fa_go{n}");
    let i = format!("$fa_i{n}");
    let acc = format!("$fa_acc{n}");
    let len = format!("$fa_len{n}");
    let xs_len = app(gbl("Data.Array.length"), xs.clone());
    let elem = app(app(gbl("Data.Array.unsafeIndexImpl"), xs), var(&i));
    let (cond, next_i, step_acc, init_i) = if left {
        (
            app(app(gbl("Data.Ord.lessThan<Data.Ord.ordInt>"), var(&i)), var(&len)),
            app(app(gbl("Data.Semiring.intAdd"), var(&i)), int(1)),
            app(app(f, var(&acc)), elem),
            int(0),
        )
    } else {
        (
            app(app(gbl("Data.Ord.greaterThanOrEq<Data.Ord.ordInt>"), var(&i)), int(0)),
            app(app(gbl("Data.Ring.intSub"), var(&i)), int(1)),
            app(app(f, elem), var(&acc)),
            app(gbl("Data.Ring.intSub"), xs_len.clone()),
        )
    };
    let loop_body = if_bool(cond, app(app(var(&go), next_i), step_acc), var(&acc));
    let go_fn = lam(&i, lam(&acc, loop_body));
    if left {
        Ex::Let(
            vec![(len, xs_len, false), (go.clone(), go_fn, true)],
            Box::new(app(app(var(&go), init_i), init)),
        )
    } else {
        let start = app(init_i, int(1));
        Ex::Let(vec![(go.clone(), go_fn, true)], Box::new(app(app(var(&go), start), init)))
    }
}

/// Replaces `Data.Array.indexImpl just nothing xs i` with inline bounds checks and `Op::AIdx`,
/// keeping `Just` open to deforest and leaving `xs` and `i` unboxed when possible.
pub fn index_array_body(just: Ex, nothing: Ex, xs: Ex, i: Ex) -> Ex {
    let zero_ok = app(app(gbl("Data.Ord.lessThanOrEq<Data.Ord.ordInt>"), int(0)), i.clone());
    let len_ok = app(app(gbl("Data.Ord.lessThan<Data.Ord.ordInt>"), i.clone()), app(gbl("Data.Array.length"), xs.clone()));
    let elem = app(app(gbl("Data.Array.unsafeIndexImpl"), xs), i);
    if_bool(zero_ok, if_bool(len_ok, app(just, elem), nothing.clone()), nothing)
}
