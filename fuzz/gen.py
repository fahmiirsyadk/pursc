#!/usr/bin/env python3
"""Writes a random, well-typed PureScript program for differential testing: `gen.py SEED > Main.purs`.

The program mixes what the optimizer and reference counting have to get right: shared and unique arrays, records and
trees (in-place reuse), closures that capture values, local recursion (recursive boxes), Lazy values and `fix`, Refs
that point at themselves, ST arrays, Maybe, and pattern matching on two scrutinees with guards. Its output is a list of
numbers, which must be the same on Node and in every pursc build, and a --checked build must end with 0 live cells.

Int arithmetic stays where JavaScript's doubles are exact: products are by small literals and sums are reduced
modulo a prime, so `|0` on Node and 32-bit wrapping in pursc agree.
"""
import random
import sys

INT, BOOL, ARR, TREE, MAY, REC, FUN, LAZY = "Int", "Boolean", "Array Int", "Tree", "Maybe Int", "R", "Int -> Int", "Lazy Int"
TYPES = [INT, BOOL, ARR, TREE, MAY, REC, FUN, LAZY]

PRELUDE = r"""module Main where

import Prelude

import Control.Lazy (fix)
import Control.Monad.ST as ST
import Data.Array as A
import Data.Array.ST as STA
import Data.Foldable (foldl, sum)
import Data.Lazy (Lazy, defer, force)
import Data.List.Lazy as L
import Data.Maybe (Maybe(..), fromMaybe, isJust, maybe)
import Effect (Effect, forE)
import Effect.Console (log)
import Effect.Ref as Ref

type R = { x :: Int, ys :: Array Int, t :: Tree }

data Tree = Leaf | Node Tree Int Tree

m :: Int -> Int
m v = v `mod` 1000003

insert :: Int -> Tree -> Tree
insert v Leaf = Node Leaf v Leaf
insert v t@(Node l w r)
  | v < w = Node (insert v l) w r
  | v > w = Node l w (insert v r)
  | otherwise = t

total :: Tree -> Int
total Leaf = 0
total (Node l v r) = m (total l + v + total r)

size :: Tree -> Int
size Leaf = 0
size (Node l _ r) = size l + 1 + size r

mapTree :: (Int -> Int) -> Tree -> Tree
mapTree _ Leaf = Leaf
mapTree f (Node l v r) = Node (mapTree f l) (f v) (mapTree f r)

toArray :: Tree -> Array Int
toArray Leaf = []
toArray (Node l v r) = toArray l <> [v] <> toArray r

fromArray :: Array Int -> Tree
fromArray = foldl (flip insert) Leaf

data Knot = Knot Int (Ref.Ref Knot)

data P = P Int (Lazy P)

-- A cell whose Lazy field's value is the cell itself.
selfLazy :: Int -> P
selfLazy i = let p = P i (defer \_ -> p) in p

forceSelf :: P -> Int
forceSelf (P v l) = case force l of P w _ -> m (v + w)
"""


class Gen:
    def __init__(self, seed):
        self.r = random.Random(seed)
        self.n = 0
        self.helpers = []

    def fresh(self, p="v"):
        self.n += 1
        return f"{p}{self.n}"

    def lit(self):
        v = self.r.choice([0, 1, 2, 3, 5, 7, 10, 42, 100, 999, -1, -7])
        return f"({v})" if v < 0 else str(v)

    def var(self, env, t):
        vs = [v for v, vt in env if vt == t]
        return self.r.choice(vs) if vs else None

    def e(self, t, env, d):
        """An expression of type `t`, as one line, wrapped in parentheses where it needs them."""
        r = self.r
        v = self.var(env, t)
        if d <= 0 or r.random() < 0.15:
            if v and r.random() < 0.7:
                return v
            return self.leaf(t, env)
        if v and r.random() < 0.25:
            return v
        if r.random() < 0.12:
            # A let that binds a value used more than once, so it is shared.
            bt = r.choice(TYPES)
            x = self.fresh("x")
            bound = self.e(bt, env, d - 1)
            body = self.e(t, env + [(x, bt), (x, bt)], d - 1)
            return f"(let {x} = {bound} in {body})"
        return getattr(self, "g_" + {INT: "int", BOOL: "bool", ARR: "arr", TREE: "tree", MAY: "may", REC: "rec", FUN: "fun", LAZY: "lazy"}[t])(env, d - 1)

    def leaf(self, t, env):
        r = self.r
        if t == INT:
            return self.lit()
        if t == BOOL:
            return r.choice(["true", "false"])
        if t == ARR:
            items = ", ".join(self.lit() for _ in range(r.randint(0, 4)))
            return f"[{items}]" if items else "([] :: Array Int)"
        if t == TREE:
            return r.choice(["Leaf", f"(Node Leaf {self.lit()} Leaf)", f"(fromArray [{self.lit()}, {self.lit()}, {self.lit()}])"])
        if t == MAY:
            return r.choice(["Nothing", f"(Just {self.lit()})"])
        if t == REC:
            return f"{{ x: {self.lit()}, ys: [{self.lit()}], t: Leaf }}"
        if t == FUN:
            return r.choice([f"(_ + {self.lit()})", "(\\q -> q)", f"(\\q -> m (q * {r.randint(2, 7)}))", "(\\q -> q `div` 3)"])
        if t == LAZY:
            return f"(defer \\_ -> {self.lit()})"

    def lam(self, env, d, body_t=INT):
        q = self.fresh("q")
        return f"(\\{q} -> {self.e(body_t, env + [(q, INT)], d)})"

    def g_int(self, env, d):
        r = self.r
        c = r.randint(0, 22)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"(m ({e(INT)} + {e(INT)}))"
        if c == 1: return f"(m ({e(INT)} * {r.randint(2, 7)}))"
        if c == 2: return f"(if {e(BOOL)} then {e(INT)} else {e(INT)})"
        if c == 3: return f"(maybe {e(INT)} {self.lam(env, d)} {e(MAY)})"
        if c == 4: return f"(total {e(TREE)})"
        if c == 5: return f"(A.length {e(ARR)})"
        if c == 6: return f"(m (sum {e(ARR)}))"
        if c == 7: return f"({e(REC)}).x"
        if c == 8: return f"({e(FUN)} {e(INT)})"
        if c == 9: return f"(force {e(LAZY)})"
        if c == 10: return f"(fromMaybe {e(INT)} (A.index {e(ARR)} {e(INT)}))"
        if c == 11: return f"(size {e(TREE)})"
        if c == 12: return f"(foldl (\\a b -> m (a * 3 + b)) {e(INT)} {e(ARR)})"
        if c == 13: return f"({e(INT)} `div` {r.choice([2, 3, 5])})"
        if c == 14: return f"({e(INT)} `mod` {r.choice([2, 3, 5])})"
        if c == 15: return self.local_rec(env, d)
        if c == 16: return f"(total (({e(REC)}).t))"
        if c == 17: return self.call_case(env, d)
        if c == 20: return f"(forceSelf (selfLazy {e(INT)}))"
        if c == 21:
            # `fix` ties a Lazy to a cell that its own value holds.
            sf = self.fresh("self")
            return f"(case force (fix \\{sf} -> defer \\_ -> P {e(INT)} {sf}) of P a l -> m (a + forceSelf (P 1 l)))"
        if c == 22:
            # A cyclic lazy list, whose tail is the list itself.
            return f"(m (sum (L.take {r.randint(1, 9)} (L.cycle (L.fromFoldable (A.cons {e(INT)} {e(ARR)}))))))"
        if c == 18:
            # Two local functions that call each other, so each closure holds the other.
            name = self.fresh("mr")
            ctx = [("p", INT), ("k", INT)]
            self.helpers.append("\n".join([
                f"{name} :: Int -> Int -> Int",
                f"{name} p k0 = ev (k0 `mod` 9)",
                "  where",
                f"  ev k = if k <= 0 then {self.e(INT, ctx, 2)} else od (k - 1)",
                f"  od k = if k <= 0 then {self.e(INT, ctx, 2)} else m (ev (k - 1) + p)",
            ]))
            return f"({name} {e(INT)} {e(INT)})"
        return f"(foldl (\\a g -> m (a + g a)) {e(INT)} [{e(FUN)}, {e(FUN)}, {e(FUN)}])"

    def local_rec(self, env, d):
        """A local recursive function: its closure is held by a recursive box."""
        go, k, acc = self.fresh("go"), self.fresh("k"), self.fresh("acc")
        step = self.e(INT, env + [(k, INT), (acc, INT)], d)
        start = self.e(INT, env, d)
        return f"(let {go} {k} {acc} = if {k} <= 0 then {acc} else {go} ({k} - 1) (m ({acc} + {step})) in {go} ({self.r.randint(0, 6)}) {start})"

    def call_case(self, env, d):
        """Calls a new top-level function that matches a tree and a Maybe together, with guards."""
        name = self.fresh("c")
        l, v, rr, w, k = "l", "v", "r", "w", "k"
        sub = lambda extra: self.e(INT, [(k, INT)] + extra, max(d - 1, 1))
        guard = self.e(BOOL, [(k, INT), (v, INT), (w, INT)], 1)
        lines = [
            f"{name} :: Tree -> Maybe Int -> Int -> Int",
            f"{name} t mb {k} = case t, mb of",
            f"  Node {l} {v} {rr}, Just {w} | {guard} -> {sub([(l, TREE), (v, INT), (rr, TREE), (w, INT)])}",
            f"  Node {l} {v} _, Nothing -> {sub([(l, TREE), (v, INT)])}",
            f"  Leaf, Just {w} -> {sub([(w, INT)])}",
            f"  _, _ -> {sub([])}",
        ]
        self.helpers.append("\n".join(lines))
        return f"({name} {self.e(TREE, env, d)} {self.e(MAY, env, d)} {self.e(INT, env, d)})"

    def g_bool(self, env, d):
        c = self.r.randint(0, 5)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"({e(INT)} < {e(INT)})"
        if c == 1: return f"({e(INT)} == {e(INT)})"
        if c == 2: return f"(not {e(BOOL)})"
        if c == 3: return f"({e(BOOL)} && {e(BOOL)})"
        if c == 4: return f"(isJust {e(MAY)})"
        return f"(A.null {e(ARR)})"

    def g_arr(self, env, d):
        r = self.r
        c = r.randint(0, 11)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"(map {e(FUN)} {e(ARR)})"
        if c == 1: return f"(A.filter (\\q -> q `mod` 2 == 0) {e(ARR)})"
        if c == 2: return f"({e(ARR)} <> {e(ARR)})"
        if c == 3: return f"(A.snoc {e(ARR)} {e(INT)})"
        if c == 4: return f"(A.cons {e(INT)} {e(ARR)})"
        if c == 5: return f"(A.reverse {e(ARR)})"
        if c == 6: return f"(A.range 0 ({e(INT)} `mod` 8))"
        if c == 7: return f"({e(REC)}).ys"
        if c == 8: return f"(toArray {e(TREE)})"
        if c == 9: return f"(fromMaybe ([] :: Array Int) (A.updateAt 0 {e(INT)} {e(ARR)}))"
        if c == 10: return f"(A.sort {e(ARR)})"
        # ST: an array built by pushes and pokes into a mutable copy.
        a = self.fresh("sa")
        return (f"(ST.run (STA.thaw {e(ARR)} >>= \\{a} -> STA.push {e(INT)} {a} *> "
                f"STA.poke 0 {e(INT)} {a} *> STA.unsafeFreeze {a}))")

    def g_tree(self, env, d):
        c = self.r.randint(0, 4)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"(insert {e(INT)} {e(TREE)})"
        if c == 1: return f"(Node {e(TREE)} {e(INT)} {e(TREE)})"
        if c == 2: return f"(mapTree {e(FUN)} {e(TREE)})"
        if c == 3: return f"(fromArray {e(ARR)})"
        return f"({e(REC)}).t"

    def g_may(self, env, d):
        c = self.r.randint(0, 3)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"(Just {e(INT)})"
        if c == 1: return f"(A.head {e(ARR)})"
        if c == 2: return f"(map {e(FUN)} {e(MAY)})"
        return f"(A.find (\\q -> q > {e(INT)}) {e(ARR)})"

    def g_rec(self, env, d):
        c = self.r.randint(0, 2)
        e = lambda t: self.e(t, env, d)
        if c == 0: return f"{{ x: {e(INT)}, ys: {e(ARR)}, t: {e(TREE)} }}"
        if c == 1: return f"(({e(REC)}) {{ x = {e(INT)} }})"
        return f"(({e(REC)}) {{ ys = {e(ARR)}, t = {e(TREE)} }})"

    def g_fun(self, env, d):
        c = self.r.randint(0, 4)
        if c == 4:
            f, q, q0 = self.fresh("rf"), self.fresh("q"), self.fresh("q")
            base = self.e(INT, env, d)
            step = self.e(INT, env + [(q, INT)], d)
            return (f"(\\{q0} -> (fix \\{f} {q} -> if {q} <= 0 then {base} else m ({f} ({q} - 1) + {step})) "
                    f"({q0} `mod` 10))")
        if c == 0: return self.lam(env, d)
        if c == 1: return f"({self.e(FUN, env, d)} <<< {self.e(FUN, env, d)})"
        if c == 2: return f"(\\q -> m (q + {self.e(INT, env, d)}))"
        return f"(\\q -> force (map (_ + q) {self.e(LAZY, env, d)}))"

    def g_lazy(self, env, d):
        c = self.r.randint(0, 3)
        if c == 0: return f"(defer \\_ -> {self.e(INT, env, d)})"
        if c == 1: return f"(map {self.e(FUN, env, d)} {self.e(LAZY, env, d)})"
        if c == 2:
            # `fix` ties the Lazy to the thunk that computes it.
            s = self.fresh("self")
            return f"(fix \\{s} -> defer \\_ -> {self.e(INT, env, d)})"
        return f"(defer \\_ -> force {self.e(LAZY, env, d)} + 1)"

    def program(self, nfun=8, depth=5):
        fns = []
        for i in range(nfun):
            body = self.e(INT, [("n", INT), ("n", INT)], depth)
            fns.append(f"f{i} :: Int -> Int\nf{i} n = m ({body})")
        eff = []
        for i in range(3):
            init = self.e(INT, [("n", INT)], 3)
            step = self.e(INT, [("n", INT), ("s", INT)], 3)
            eff.append("\n".join([
                f"e{i} :: Int -> Effect Int",
                f"e{i} n = do",
                f"  ref <- Ref.new ({init})",
                f"  knot <- Ref.newWithSelf \\self -> Knot n self",
                f"  forE 0 (n `mod` 5) \\_ -> Ref.modify_ (\\s -> m ({step})) ref",
                f"  Knot k _ <- Ref.read knot",
                f"  loop <- Ref.new (pure 0)",
                f"  Ref.write (Ref.read loop >>= \\_ -> Ref.read ref) loop",
                f"  fromLoop <- join (Ref.read loop)",
                f"  s <- Ref.read ref",
                f"  pure (m (s + k + fromLoop))",
            ]))
        calls = " + ".join(f"f{i} i" for i in range(nfun))
        main = "\n".join([
            "main :: Effect Unit",
            "main = do",
            "  acc <- Ref.new 0",
            "  forE 0 300 \\i -> do",
            "    a <- e0 i",
            "    b <- e1 i",
            "    c <- e2 i",
            f"    Ref.modify_ (\\s -> m (s * 3 + m ({calls}) + a + b + c)) acc",
            *[f"  log (show (f{i} ({k})))" for i in range(nfun) for k in (0, 7, -3)],
            "  Ref.read acc >>= show >>> log",
        ])
        return "\n\n".join([PRELUDE] + self.helpers + fns + eff + [main]) + "\n"


if __name__ == "__main__":
    seed = int(sys.argv[1])
    g = Gen(seed)
    sys.stdout.write(g.program(depth=int(sys.argv[2]) if len(sys.argv) > 2 else 5))
