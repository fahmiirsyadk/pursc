module Tests where

import Prelude

import Effect (Effect, forE)
import Effect.Console (log, logShow)
import Effect.Ref as Ref
import Effect.Unsafe (unsafePerformEffect)
import Util (List(..), Maybe(..), (:), filter, find, foldl, foldr, for_, fromMaybe, joinWith, length, range, sum)

data Shape = Circle Int | Rect Int Int | Dot

derive instance eqShape :: Eq Shape
derive instance ordShape :: Ord Shape

instance showShape :: Show Shape where
  show (Circle r) = "Circle " <> show r
  show (Rect w h) = "Rect " <> show w <> " " <> show h
  show Dot = "Dot"

data Pt = Pt Int Int
data Fns = Fns (Int -> Int)
data Tagged = Tagged String Int

area :: Shape -> Int
area (Circle r) = 3 * r * r
area (Rect w h) = w * h
area Dot = 0

classify :: Int -> Int
classify 0 = 100
classify 1 = 101
classify n = if n < 0 then negate n else n `div` 2

second :: List Int -> Int
second (_ : y : _) = y
second _ = -1

shared :: List Int -> Int
shared xs = sum xs + sum (map (_ * 2) xs) + length xs

nested :: Int -> Int
nested n =
  let a = n * 3
      b = case a of
        9 -> 1
        _ -> 2
  in a + b

collatz :: Int -> Int -> Int
collatz 1 steps = steps
collatz n steps = collatz (if n `mod` 2 == 0 then n `div` 2 else 3 * n + 1) (steps + 1)

applyTwice :: forall a. (a -> a) -> a -> a
applyTwice f = f <<< f

adder :: Int -> Int -> Int
adder a b = a + b

pick :: Int -> Int -> Int
pick n = if n > 0 then (_ + n) else (_ - n)

mapLin :: Int -> Int -> List Int -> List Int
mapLin a b = map \y -> a * y + b

ptVal :: Pt -> Int
ptVal (Pt a b) = a + b

ptSum :: List Pt -> Int
ptSum = foldr (\p acc -> ptVal p + acc) 0

runFns :: Fns -> Int
runFns (Fns f) = f 10

mkSum :: List Int -> (Int -> Int)
mkSum xs = let f = \k -> k + sum xs in f

sumTo :: Int -> Int
sumTo n = go n 0
  where
  go k acc = if k == 0 then acc else go (k - 1) (acc + k)

scaledSum :: Int -> List Int -> Int
scaledSum n xs = sum (f <$> xs)
  where
  f x = x * n

class Named a where
  nameOf :: a -> Int

class Named a <= Describe a where
  describe :: a -> Int

class MyShow a where
  myShow :: a -> Int
  twice :: a -> Int

instance namedInt :: Named Int where
  nameOf x = x + 1

instance describeInt :: Describe Int where
  describe x = nameOf x * 2

instance myShowInt :: MyShow Int where
  myShow x = x * 10
  twice x = x + x

instance myShowLs :: MyShow a => MyShow (List a) where
  myShow Nil = 0
  myShow (x : xs) = myShow x + myShow xs
  twice xs = myShow xs * 2

showAll :: forall a. MyShow a => a -> Int
showAll x = myShow x + twice x

both :: forall a. Describe a => a -> Int
both x = nameOf x + describe x

mkPt :: Int -> Int -> { px :: Int, py :: Int }
mkPt a b = { px: a, py: b }

sumPt :: { px :: Int, py :: Int } -> Int
sumPt p = p.px + p.py

movePt :: Int -> { px :: Int, py :: Int } -> { px :: Int, py :: Int }
movePt d p = p { px = p.px + d }

prodPt :: { px :: Int, py :: Int } -> Int
prodPt { px, py } = px * py

nestedRec :: { inner :: { v :: Int }, tag :: Int }
nestedRec = { inner: { v: 3 }, tag: 1 }

ops :: { f :: Int -> Int, g :: Int -> Int -> Int }
ops = { f: \x -> x * 2, g: \a b -> a - b }

mkOps :: Int -> { f :: Int -> Int, g :: Int -> Int }
mkOps k = { f: \x -> x + k, g: \a -> a * k }

squares :: List Int
squares = (\x -> x * x) <$> range 1 100

total :: Int
total = sum squares

sumTimes :: Int -> Int
sumTimes n = if n == 0 then 0 else total + sumTimes (n - 1)

names :: List String
names = "ann" : "bob" : "cy" : Nil

opsList :: List (Int -> Int)
opsList = adder 1 : (_ * 2) : adder 10 : Nil

applyAll :: List (Int -> Int) -> Int -> Int
applyAll fs x = foldl (#) x fs

config :: { title :: String, size :: Int, inner :: { flag :: Boolean } }
config = { title: "cfg", size: 3, inner: { flag: true } }

banner :: String
banner = "== " <> config.title <> " =="

person :: { name :: String, age :: Int }
person = { name: "Ada", age: 36 }

repeatStr :: Int -> String -> String -> String
repeatStr n str acc = if n == 0 then acc else repeatStr (n - 1) str (acc <> str)

color :: String -> Int
color "red" = 1
color "green" = 2
color "héllo" = 3
color _ = 0

ordName :: String -> String -> String
ordName a b = case compare a b of
  LT -> "lt"
  GT -> "gt"
  EQ -> "eq"

cmpInt :: Int -> Int -> String
cmpInt a b = case compare a b of
  LT -> "less"
  GT -> "greater"
  EQ -> "equal"

greet :: { name :: String, age :: Int } -> String
greet p = "Hello, " <> p.name <> " (" <> show p.age <> ")"

tagName :: Tagged -> String
tagName (Tagged str n) = str <> "#" <> show n

mkGreeter :: String -> String -> String
mkGreeter pre = \who -> pre <> ", " <> who

label :: Int -> String
label n = "n=" <> show n

flag :: Boolean -> Int
flag b = if b then 1 else 0

report :: String -> Int -> Effect Unit
report name n = do
  when (n > 100) $ log (name <> " is big")
  unless (n > 100) do
    log (name <> " = " <> show n)
    log (name <> " doubled = " <> show (n * 2))

countdown :: Int -> Effect Unit
countdown n
  | n <= 0 = log "liftoff"
  | otherwise = do
      log (show n)
      countdown (n - 1)

firstBig :: List Int -> Maybe Int
firstBig = find (_ > 3)

arrDesc :: Array Int -> String
arrDesc [] = "empty"
arrDesc [x] = "one " <> show x
arrDesc [x, y] = "two " <> show (x + y)
arrDesc _ = "many"

arrStr :: Array String -> String
arrStr [a, b] = b <> a
arrStr xs = show xs

arrNested :: Array (Array Int) -> Int
arrNested [[a], [b, c]] = a + b * c
arrNested _ = -1

arrConst :: Array Int
arrConst = [1, -2, 3]

firstOf :: Array (Array Int) -> Array Int
firstOf [a, _] = a
firstOf _ = []

grow :: Int -> Array Int
grow 0 = []
grow n = [n] <> grow (n - 1)

data Op = Add Int Int | Mul Int Int | Neg Int | Nop

step :: Op -> Int -> Int
step (Add a 0) n = n + a
step (Add a b) n | a == b = n * 2 + a
step (Add a b) n = n + a + b
step (Mul 0 _) _ = 0
step (Mul _ _) n | n > 10 = n
step (Mul a b) n | a > b = n * a
step (Mul a _) n = n * a + 1
step (Neg k) n | k < 0 = negate n
step _ n = n - 1

data Expr = Lit Int | Bin String Expr Expr | Var String

eval :: Expr -> Int
eval (Bin "+" (Lit 0) e) = eval e
eval (Bin "+" e (Lit 0)) = eval e
eval (Bin "*" (Lit 1) e) = eval e
eval (Bin "+" a b) = eval a + eval b
eval (Bin "*" a _) | eval a == 0 = 0
eval (Bin op a b) = if op == "-" then eval a - eval b else eval a * eval b
eval (Lit n) = n
eval (Var "x") = 10
eval (Var _) = 0

size :: Expr -> Int
size (Bin _ a b) = 1 + size a + size b
size _ = 1

dup :: Expr -> String
dup t@(Bin op (Lit 0) _) = op <> show (size t)
dup t@(Bin _ l r) = show (size l) <> "/" <> show (size r) <> "/" <> show (size t)
dup t = "leaf " <> show (size t)

data Cell = Cell { k :: Int, v :: Array Int } | Gap | Two Cell Cell

describeCell :: Cell -> String
describeCell (Cell { k: 0, v: [] }) = "zero"
describeCell (Cell { k, v: [x] }) | k > x = "dom " <> show x
describeCell c@(Cell { v: [_, _] }) = "pair " <> show (cellSize c)
describeCell (Two (Cell { k: 1 }) Gap) = "one-gap"
describeCell (Two a@(Cell r) _) = "two " <> show r.k <> " " <> describeCell a
describeCell (Two a b) = "two? " <> describeCell a <> "|" <> describeCell b
describeCell (Cell r) = "cell " <> show r.k
describeCell Gap = "gap"

cellSize :: Cell -> Int
cellSize (Cell _) = 1
cellSize _ = 0

kind :: String -> Int -> String
kind "a" 0 = "a0"
kind "a" n | n > 5 = "a-big"
kind s 1 | s == "b" = "b1"
kind "b" _ = "b*"
kind _ n | n < 0 = "neg"
kind s _ = "other " <> s

bools :: Boolean -> Boolean -> Int
bools true true = 1
bools _ true = 3
bools false _ = 2
bools true false = 4

pairs :: Int -> Int -> Int
pairs x y = case x, y of
  0, 0 -> 0
  0, n | n > 3 -> n
  n, 0 | n > 3 -> -n
  n, m | n == m -> 2 * n
  _, _ -> 1

arrMatch :: Array Int -> Int
arrMatch [0, x] | x > 2 = x
arrMatch [x, 0] = 100 + x
arrMatch [1] = 7
arrMatch [a, b, c] | a == c = a + b
arrMatch [] = -5
arrMatch _ = 99

counter :: Ref.Ref Int
counter = unsafePerformEffect (Ref.new 0)

memo :: Int -> Int
memo = let t = unsafePerformEffect (Ref.modify (_ + 1) counter) in \y -> t + y

main :: Effect Unit
main = do
  log "pursc tests"
  logShow $ sum (range 1 100)
  logShow $ length (range 1 100000)
  logShow $ sum $ (_ * 2) <$> range 1 10
  logShow $ sum (range 1 5 <> range 6 10)
  logShow $ sum $ filter (\x -> x `mod` 2 == 0) (range 1 20)
  logShow $ area (Circle 2) + area (Rect 3 4) + area Dot
  logShow $ classify 0 + classify 1 + classify (-7) + classify 9
  logShow $ second (range 5 9)
  logShow $ second (range 5 5)
  logShow $ shared (range 1 10)
  logShow $ nested 3 + nested 4
  logShow $ collatz 27 0
  logShow $ (-7) `div` 2
  logShow $ (-7) `mod` 2
  logShow $ 2147483647 + 1
  logShow $ sum $ (\x -> x * x) <$> range 1 10
  logShow $ sum $ filter (\x -> x `mod` 3 == 0) (range 1 10)
  logShow $ sum (mapLin 2 1 (range 1 4))
  logShow $ ((_ + 1) <<< (_ * 2)) 5
  logShow $ flip (\a b -> a - b) 1 10
  logShow $ const 7 (ptVal (Pt 1 2))
  let add3 = adder 3
  logShow $ add3 10
  logShow $ pick 3 4 + pick (-2) 10
  logShow $ runFns (Fns (_ * 3))
  logShow $ sumTo 10000
  logShow $ scaledSum 2 (range 1 3)
  logShow $ ptSum (Pt 7 <$> range 1 3)
  logShow $ mkSum (range 1 5) 1 + mkSum (range 1 5) 2
  logShow $ applyTwice (_ * 10) 3
  logShow $ applyTwice (adder 1 <<< adder 2) 0
  logShow $ sum (flip adder 100 <$> range 1 3)
  logShow $ sumPt (mkPt 3 4)
  logShow $ sumPt (movePt 10 (mkPt 3 4))
  logShow $ prodPt (mkPt 3 4)
  logShow $ nestedRec.inner.v + nestedRec.tag
  logShow $ ops.f 5 + ops.g 10 3
  logShow $ (mkOps 5).f 1 + (mkOps 2).g 3
  logShow $ sumPt (movePt 1 (movePt 2 (mkPt 0 0)))
  logShow $ showAll (3 :: Int)
  logShow $ showAll (range 1 3)
  logShow $ both (4 :: Int)
  logShow $ myShow (range 1 3) + twice (5 :: Int)
  logShow $ myShow (7 :: Int)
  let g = ops.g
  logShow $ g 9 1
  let p0 = mkPt 1 2
  logShow $ sumPt (movePt 5 p0) + sumPt p0
  logShow total
  logShow $ sumTimes 1000
  logShow $ applyAll opsList 5
  log banner
  logShow config.size
  log $ if config.inner.flag then "flag on" else "flag off"
  log "héllo ✓ 😀"
  logShow "héllo ✓ 😀"
  logShow "quote\" backslash\\ newline\n tab\t end"
  logShow "bell\x07 del\x7f! ctl\x01x cr\r nul\x00"
  logShow $ "del\x7f" <> "9 ctl\x1f" <> "0"
  logShow "via logShow"
  log $ joinWith ", " $ (_ <> "!") <$> names
  log $ greet person
  log $ greet (person { name = "Grace" })
  log $ tagName (Tagged "item" 42)
  let hi = mkGreeter "Hi"
  log $ hi "Bob" <> " / " <> hi "Eve"
  log $ label (-17)
  logShow $ color "red" + color "green" * 10 + color "héllo" * 100 + color "blue" * 1000
  log $ ordName "apple" "banana" <> ordName "b" "a" <> ordName "same" "same" <> ordName "z" "é" <> ordName "" "a"
  log $ cmpInt 1 2 <> " " <> cmpInt 3 3 <> " " <> cmpInt 5 4
  logShow $ flag ("abc" == "abc" && "abc" /= "abd" && "abc" < "abd" && "b" > "abc" && "x" <= "x" && "y" >= "x")
  let big = repeatStr 10000 "ab" ""
  let big2 = repeatStr 100 (repeatStr 100 "ab" "") ""
  logShow $ flag (big == big2)
  logShow $ flag (big == (big <> "a"))
  log $ repeatStr 5 "xy" "<" <> ">"
  log ""
  log "prelude"
  logShow $ range 1 5
  logShow names
  logShow true
  logShow $ show 12 <> show (-3)
  logShow $ Circle 2 == Circle 2
  logShow $ Circle 2 /= Rect 1 2
  logShow $ compare (Rect 1 2) (Rect 1 3)
  logShow $ compare Dot (Circle 9)
  logShow $ Rect 5 0 < Rect 1 9
  logShow $ max (Circle 1) (Rect 0 0)
  logShow $ max 3 7 + min 3 7
  log $ max "pear" "apple" <> min "pear" "apple"
  logShow $ compare 1 2
  logShow $ range 1 3 == range 1 3
  logShow $ compare (range 1 3) (range 1 4)
  logShow $ Just 3
  logShow $ (_ + 1) <$> Just 3
  logShow $ (_ + 1) <$> (Nothing :: Maybe Int)
  logShow $ Just 1 < Just 2
  logShow $ compare Nothing (Just 1)
  logShow $ fromMaybe 0 (firstBig (range 1 10))
  logShow $ firstBig (range 1 3)
  logShow $ map show (Just 5 : Nothing : Nil)
  logShow $ (identity <<< negate) 4 # (_ * 3)
  report "small" 21
  report "large" 1000
  for_ (range 1 3) \i -> log ("item " <> show i)
  for_ names log
  forE 0 3 \i -> logShow (i * i)
  countdown 3
  n <- pure 41
  let m = n + 1
  logShow m
  when (m == 42) $ log "answer"
  logShow [1, 2, 3]
  logShow ([] :: Array Int)
  logShow [[1], [2, 3]]
  logShow ["a", "b\"q"]
  logShow ([1, 2] == [1, 2])
  logShow ([1, 2] == [1])
  logShow ([1, 2] == [1, 3])
  logShow (compare [1, 2] [1, 3])
  logShow (compare [1, 2] [1])
  logShow (compare [2] [1, 5])
  logShow (compare ([] :: Array Int) [])
  logShow (map (_ * 2) [1, 2, 3])
  logShow ([1, 2] >>= \x -> [x, x * 10])
  logShow ([1] <> [2, 3] <> [])
  logShow (["x"] <> ["y"])
  let arr45 = [4, 5]
  logShow (arr45 <> arr45)
  logShow (map show arr45)
  log $ arrDesc [] <> ", " <> arrDesc [4] <> ", " <> arrDesc [4, 5] <> ", " <> arrDesc [1, 2, 3]
  log $ arrStr ["p", "q"] <> " " <> arrStr ["r"]
  logShow $ arrNested [[2], [3, 4]]
  logShow $ arrNested [[2]]
  logShow arrConst
  logShow $ grow 5
  logShow $ firstOf [[1, 2], [3]] <> [9]
  logShow $ firstOf [grow 3, [7]]
  logShow $ arrDesc (grow 2)
  logShow $ arrDesc (grow 300)
  let s1 = "ab" <> "cd"
  logShow (s1 <> s1 <> s1)
  log (repeatStr 3 s1 "" <> s1 <> s1)
  logShow (repeatStr 40 "xy" "" == repeatStr 40 "xy" "")
  logShow [step (Add 2 0) 5, step (Add 3 3) 4, step (Add 1 2) 4, step (Mul 0 9) 7, step (Mul 2 3) 20, step (Mul 5 2) 4, step (Mul 1 2) 4, step (Neg (-1)) 6, step (Neg 1) 6, step Nop 6]
  logShow $ eval (Bin "+" (Lit 0) (Bin "*" (Lit 3) (Var "x")))
  logShow $ eval (Bin "+" (Bin "*" (Lit 0) (Var "x")) (Lit 0))
  logShow $ eval (Bin "*" (Lit 1) (Bin "-" (Lit 9) (Var "y")))
  logShow $ eval (Bin "*" (Bin "-" (Lit 2) (Lit 2)) (Var "x"))
  logShow $ eval (Bin "+" (Lit 4) (Var "x")) + eval (Bin "-" (Var "x") (Var "z"))
  log $ dup (Bin "+" (Lit 0) (Lit 1)) <> " " <> dup (Bin "*" (Var "a") (Bin "+" (Lit 1) (Lit 2))) <> " " <> dup (Lit 3)
  log $ describeCell (Cell { k: 0, v: [] }) <> ", " <> describeCell (Cell { k: 5, v: [2] }) <> ", " <> describeCell (Cell { k: 1, v: [2] })
  log $ describeCell (Cell { k: 3, v: [4, 5] }) <> ", " <> describeCell (Two (Cell { k: 1, v: [] }) Gap)
  log $ describeCell (Two (Cell { k: 7, v: [] }) (Cell { k: 2, v: [1, 2, 3] })) <> ", " <> describeCell (Two Gap Gap) <> ", " <> describeCell Gap
  log $ kind "a" 0 <> " " <> kind "a" 9 <> " " <> kind "a" 3 <> " " <> kind "b" 1 <> " " <> kind "b" 2 <> " " <> kind "c" (-1) <> " " <> kind "c" 1
  logShow [bools true true, bools false true, bools true false, bools false false]
  logShow [pairs 0 0, pairs 0 5, pairs 0 1, pairs 7 0, pairs 2 0, pairs 4 4, pairs 1 2]
  logShow [arrMatch [0, 9], arrMatch [0, 1], arrMatch [3, 0], arrMatch [1], arrMatch [4, 5, 4], arrMatch [4, 5, 6], arrMatch [], arrMatch [0, 0, 0]]
  logShow $ memo 1
  logShow $ memo 2
  Ref.read counter >>= logShow
  log "done"
