module ThrowTests where

import Prelude

import Data.Array as Array
import Data.Either (Either, either)
import Data.List (List(..), (:), length)
import Data.Maybe (Maybe(..))
import Data.String.Regex as Regex
import Data.String.Regex.Flags (global)
import Data.String.Regex.Unsafe (unsafeRegex)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (bracket, runAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Effect.Exception (Error, error, message, throwException, try)
import Effect.Exception.Unsafe (unsafeThrow)
import Foreign.Object (Object)
import Foreign.Object as Object
import Partial.Unsafe (unsafePartial)
import Test.Assert (assert')

-- Pattern match on a Maybe that has no clause for Nothing or for an empty list: a failed match throws.
headOf :: Partial => Maybe (List Int) -> Int
headOf (Just (x : _)) = x

-- A throw from Effect at the bottom of `n` frames. Every frame holds an owned list, a record and a closure across
-- the recursive call, so each one must release them as the exception unwinds through it.
depth :: Int -> List Int -> Effect Int
depth 0 xs = throwException (error ("bottom " <> show (length xs)))
depth n xs = do
  let rec = { n, tag: "frame" <> show n }
  let k = \x -> x + n + length xs
  v <- depth (n - 1) (n : xs)
  pure (v + k 1 + rec.n + length xs)

-- A matched cell that is a reuse candidate: its fields are kept while the throw happens in the middle of the rebuild.
bump :: Int -> List Int -> Effect (List Int)
bump _ Nil = pure Nil
bump k (x : rest) = do
  _ <- if x == k then throwException (error ("hit " <> show x)) else pure unit
  pure ((x + 1) : rest)

bumpAll :: Int -> List Int -> Effect (List Int)
bumpAll k xs = do
  r <- try (bump k xs >>= \ys -> bump k ys)
  pure (either (const (1 : xs)) identity r)

-- A failed pattern match inside a frame that holds a list.
patternFail :: List Int -> Effect String
patternFail xs = do
  r <- try (pure unit >>= \_ -> pure (unsafePartial (headOf (Just xs))))
  pure (either (const ("pattern failed, " <> show (length xs) <> " items")) show r)

-- An error raised by a foreign function (`rt_assert`) inside a frame that holds a record.
foreignFail :: Int -> Effect String
foreignFail n = do
  let rec = { n, label: "foreign" }
  r <- try (assert' ("assert " <> rec.label) (n < 0))
  pure (either (\e -> "assert: " <> message e) (const "ok") r)

countCaught :: Int -> Int -> Effect Int
countCaught 0 acc = pure acc
countCaught n acc = do
  r <- try (depth 3 (n : Nil))
  countCaught (n - 1) (either (const (acc + 1)) (const acc) r)

-- A self tail call: runs in constant stack, inside a `try` that a throw could leave.
spin :: Int -> Int -> Int
spin 0 acc = acc
spin n acc = spin (n - 1) (acc + 1)

-- Two functions that call each other through a record of closures.
type Steps = { ping :: Int -> Int, pong :: Int -> Int }

steps :: Steps
steps = { ping: \n -> if n == 0 then 0 else steps.pong (n - 1), pong: \n -> if n == 0 then 1 else steps.ping (n - 1) }

report :: forall a. Show a => String -> Either Error a -> Effect Unit
report label r = log (label <> ": " <> either (\e -> "caught " <> message e) show r)

main :: Effect Unit
main = do
  report "depth 4" =<< try (depth 4 (1 : 2 : Nil))
  report "depth 1" =<< try (depth 1 (7 : Nil))
  bumped <- bumpAll 3 (1 : 2 : 3 : 4 : Nil)
  log ("bump: " <> show (length bumped))
  bumpedOk <- bumpAll 9 (1 : 2 : Nil)
  log ("bump ok: " <> show bumpedOk)
  pf <- patternFail (4 : 5 : Nil)
  log pf
  pf2 <- patternFail Nil
  log pf2
  foreignFail 1 >>= log
  foreignFail (-1) >>= log
  caught <- countCaught 100000 0
  log ("caught in loop: " <> show caught)
  final <- try (depth 2 (Nil))
  report "final" final
  spun <- try (pure unit >>= \_ -> pure (spin 10000000 0))
  report "spin" spun
  paired <- try (pure unit >>= \_ -> pure (steps.ping 100000))
  report "steps" paired
  let obj = Object.fromFoldable [ Tuple "a" 1, Tuple "b" 2, Tuple "c" 3 ] :: Object Int
  report "object foldM" =<< try (Object.foldM (\acc _ v -> if v == 2 then throwException (error "fold hit") else pure (acc + v)) 0 obj)
  report "sortBy" =<< try (pure unit >>= \_ -> pure (Array.sortBy (\a b -> if a == 8 || b == 8 then unsafeThrow "cmp hit" else compare a b) ([5, 3, 8, 1, 9, 2] :: Array Int)))
  let re = unsafeRegex "(\\d+)" global
  report "replace'" =<< try (pure unit >>= \_ -> pure (Regex.replace' re (\m gs -> if m == "22" then unsafeThrow ("regex hit " <> m) else m <> show (Array.length gs)) "a1 b22 c333"))
  runAff_ (report "bracket") (bracket (pure (1 : 2 : Nil)) (\xs -> liftEffect (throwException (error ("release " <> show (length xs))))) (\xs -> pure (length xs)))
  assert' "done" true
  log "done"
