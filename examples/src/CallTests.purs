module CallTests where

-- | Calls of functions the compiler does not know, with one, two and more arguments at a time: lambdas of
-- | several arguments, partial applications of top-level functions, constructors and foreign operators,
-- | over-application, closures held in data, and the runtime's own callbacks (sorts, folds, zips).
import Prelude

import Control.Monad.ST as ST
import Control.Monad.ST.Ref as STRef
import Data.Array as A
import Data.Foldable (foldl, foldr, for_, sum)
import Data.FoldableWithIndex (foldlWithIndex)
import Data.Function.Uncurried (mkFn2, runFn2)
import Data.List as L
import Data.Map as M
import Data.Maybe (Maybe(..), fromMaybe)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Console (log)
import Effect.Ref as Ref
import Foreign.Object as O

data Op = Op String (Int -> Int -> Int)

add3 :: Int -> Int -> Int -> Int
add3 a b c = a * 100 + b * 10 + c

-- | Returns a function after taking two arguments, so a call with three over-applies it.
scale :: Int -> Int -> (Int -> Int)
scale a b = \c -> (a + b) * c

twice :: forall a. (a -> a -> a) -> a -> a -> a
twice f x y = f (f x y) (f y x)

applyAll :: Array (Int -> Int -> Int) -> Int -> Int -> Array Int
applyAll fs x y = map (\f -> f x y) fs

-- | Takes the function's arguments one at a time and then two at a time.
mixed :: (Int -> Int -> Int -> Int) -> Int
mixed f = let g = f 1 in g 2 3 + f 4 5 6 + (f 7 8) 9

makeAdder :: Int -> Int -> Int -> Int
makeAdder base = \a b -> base + a * b

-- | A recursive local function that captures a lambda of two arguments.
countdown :: (Int -> Int -> Int) -> Int -> Int
countdown f n = go n 0
  where
  go 0 acc = acc
  go k acc = go (k - 1) (f acc k)

main :: Effect Unit
main = do
  let ops = [ Op "add" (+), Op "sub" (-), Op "lam" (\a b -> a * 3 + b), Op "max" max, Op "add3" (add3 1), Op "adder" (makeAdder 5) ]
  for_ ops \(Op name f) -> log $ name <> " " <> show (f 7 2) <> " " <> show (twice f 3 4)
  log $ show $ applyAll [ (+), (*), \a b -> a - b, add3 9 ] 6 7
  log $ show $ mixed add3
  log $ show $ mixed (\a b c -> a + b * c)
  log $ show $ mixed (\a -> \b -> \c -> a - b - c)
  log $ show $ scale 2 3 4
  let s = scale 1
  log $ show $ s 2 5
  log $ show $ countdown (\acc k -> acc + k * k) 100
  log $ show $ countdown (makeAdder 1) 20
  -- constructors and partial applications in the runtime's callbacks
  log $ show $ A.zipWith Tuple [ 1, 2, 3 ] [ "a", "b", "c" ]
  log $ show $ A.zipWith (add3 4) [ 1, 2, 3 ] [ 7, 8, 9 ]
  log $ show $ A.sortBy (\a b -> compare (b `mod` 7) (a `mod` 7) <> compare a b) (A.range 1 20)
  log $ show $ foldl (\acc x -> acc * 2 + x) 0 [ 1, 0, 1, 1 ]
  log $ show $ foldr (\x acc -> acc * 2 + x) 0 [ 1, 0, 1, 1 ]
  log $ show $ foldl (flip L.Cons) L.Nil (A.range 1 5)
  log $ show $ L.foldl (\acc x -> acc - x) 100 (L.range 1 10)
  log $ show $ L.foldr (\x acc -> x - acc) 0 (L.range 1 10)
  log $ show $ foldlWithIndex (\i acc x -> acc + i * x) 0 [ 5, 6, 7 ]
  log $ show $ runFn2 (mkFn2 \a b -> a * b - 1) 6 7
  -- maps and objects with closures inside
  let m = M.fromFoldable (map (\i -> Tuple i (\a b -> a * i + b)) (A.range 1 5))
  log $ show $ map (\f -> f 10 1) (M.values m)
  log $ show (M.toUnfoldable (M.unionWith (\a b -> a * 10 + b) (M.fromFoldable [ Tuple 1 1, Tuple 2 2 ]) (M.fromFoldable [ Tuple 2 3, Tuple 3 4 ])) :: Array (Tuple Int Int))
  log $ show $ O.fold (\acc k v -> acc <> k <> show v) "" (O.fromFoldable [ Tuple "x" 1, Tuple "y" 2 ])
  log $ show $ O.foldMaybe (\acc k v -> if v > 1 then Just (acc + v) else Nothing) 0 (O.fromFoldable [ Tuple "a" 1, Tuple "b" 2, Tuple "c" 3 ])
  -- effects
  r <- Ref.new 0
  let bump = \a b -> Ref.modify_ (\x -> x + a * b) r
  for_ (A.range 1 10) \i -> bump i 2
  Ref.read r >>= (log <<< show)
  log $ show $ ST.run do
    ref <- STRef.new 1
    for_ (A.range 1 6) \i -> STRef.modify (\x -> x * i) ref
    STRef.read ref
  log $ show $ sum (map (fromMaybe 0) [ Just 1, Nothing, Just 3 ])
