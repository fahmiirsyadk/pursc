module CFold where

import Prelude
import Effect (Effect)
import Effect.Console (log)

data Expr
  = Var Int
  | Val Int
  | Add Expr Expr
  | Mul Expr Expr

mkExpr :: Int -> Int -> Expr
mkExpr 0 v = if v == 0 then Var 1 else Val v
mkExpr n v =
  let a = mkExpr (n - 1) (v + 1)
      b = mkExpr (n - 1) (if v > 0 then v - 1 else 0)
  in if n `mod` 2 == 0 then Add a b else Mul a b

constFolding :: Expr -> Expr
constFolding (Add l r) =
  case constFolding l, constFolding r of
    Val a, Val b -> Val ((a + b) `mod` 10007)
    Val a, Add (Val b) x -> Add (Val ((a + b) `mod` 10007)) x
    Add (Val a) x, Val b -> Add (Val ((a + b) `mod` 10007)) x
    l', r' -> Add l' r'
constFolding (Mul l r) =
  case constFolding l, constFolding r of
    Val a, Val b -> Val ((a * b) `mod` 10007)
    Val a, Mul (Val b) x -> Mul (Val ((a * b) `mod` 10007)) x
    Mul (Val a) x, Val b -> Mul (Val ((a * b) `mod` 10007)) x
    l', r' -> Mul l' r'
constFolding e = e

eval :: Expr -> Int
eval (Var x) = x
eval (Val v) = v `mod` 10007
eval (Add l r) = (eval l + eval r) `mod` 10007
eval (Mul l r) = (eval l * eval r) `mod` 10007

main :: Effect Unit
main = log (show (eval (constFolding (mkExpr 20 1))))
