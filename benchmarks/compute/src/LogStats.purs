module LogStats where

import Prelude
import Data.Array (index)
import Data.Foldable (foldl, for_)
import Data.Map as Map
import Data.Maybe (Maybe(..))
import Data.String (Pattern(..), split)
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Aff (launchAff_)
import Effect.Class (liftEffect)
import Effect.Console (log)
import Pursc.IO as IO

type Acc = { total :: Int, counts :: Map.Map String Int }

step :: Acc -> String -> Acc
step acc line =
  if line == "" then acc
  else
    let cols = split (Pattern " ") line
    in case index cols 1, index cols 2 of
      Just route, Just status ->
        let key = route <> " " <> status
        in { total: acc.total + 1, counts: Map.insertWith (+) key 1 acc.counts }
      _, _ -> acc

main :: Effect Unit
main = launchAff_ do
  text <- IO.readFile "benchmarks/compute/tmp/access.log"
  let lines = split (Pattern "\n") text
  let res = foldl step { total: 0, counts: Map.empty } lines
  liftEffect do
    log ("total " <> show res.total)
    let entries :: Array (Tuple String Int)
        entries = Map.toUnfoldable res.counts
    for_ entries \(Tuple k v) -> log (k <> " " <> show v)
