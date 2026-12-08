module Deriv where

import Prelude hiding (add, mul)
import Effect (Effect)
import Effect.Console (log)

data Expr
  = Val Int
  | Var String
  | Add Expr Expr
  | Mul Expr Expr
  | Pow Expr Expr
  | Ln Expr

add :: Expr -> Expr -> Expr
add (Val 0) g = g
add f (Val 0) = f
add (Val a) (Val b) = Val (a + b)
add f g = Add f g

mul :: Expr -> Expr -> Expr
mul (Val 0) _ = Val 0
mul _ (Val 0) = Val 0
mul (Val 1) g = g
mul f (Val 1) = f
mul (Val a) (Val b) = Val (a * b)
mul f g = Mul f g

pow :: Expr -> Expr -> Expr
pow (Val 0) _ = Val 0
pow _ (Val 0) = Val 1
pow f (Val 1) = f
pow f g = Pow f g

ln :: Expr -> Expr
ln (Val 1) = Val 0
ln f = Ln f

deriv :: String -> Expr -> Expr
deriv _ (Val _) = Val 0
deriv x (Var y) = if x == y then Val 1 else Val 0
deriv x (Add f g) = add (deriv x f) (deriv x g)
deriv x (Mul f g) = add (mul f (deriv x g)) (mul g (deriv x f))
deriv x (Pow f g) =
  mul (pow f g) (add (mul (mul g (deriv x f)) (pow f (Val (-1)))) (mul (ln f) (deriv x g)))
deriv x (Ln f) = mul (deriv x f) (pow f (Val (-1)))

count :: Expr -> Int
count (Val _) = 1
count (Var _) = 1
count (Add f g) = 1 + count f + count g
count (Mul f g) = 1 + count f + count g
count (Pow f g) = 1 + count f + count g
count (Ln f) = 1 + count f

nestDeriv :: Int -> Expr -> Expr
nestDeriv 0 e = e
nestDeriv n e = nestDeriv (n - 1) (deriv "x" e)

main :: Effect Unit
main = log (show (count (nestDeriv 9 (Pow (Var "x") (Var "x")))))
