-- | logstat: summarize a web server access log, as an operator would run it on a day's log.
-- |
-- |   logstat [--json] [--top N] FILE
-- |   zcat access.log.gz | logstat -
-- |
-- | Each line is in the combined log format with the request time in seconds at the end:
-- |
-- |   203.0.113.9 - - [12/Dec/2026:19:30:15 +0000] "GET /api/items/42?full=1 HTTP/1.1" 200 512 "-" "curl/8.5.0" 0.0123
-- |
-- | Paths are grouped into routes (the query is dropped and numeric segments become `:id`), and for each route the
-- | report gives requests, server errors, bytes sent and the median and 99th percentile request time. The file is
-- | read line by line through `node:readline`, so memory stays flat however long the log is. `-` reads standard input.
module Main where

import Prelude

import Data.Argonaut.Core (Json, fromArray, fromNumber, fromObject, fromString, stringify)
import Data.Array as Array

import Data.Int as Int
import Data.Map (Map)
import Data.Map as Map
import Data.Maybe (Maybe(..), fromMaybe)
import Data.Number as Number
import Data.Number.Format (fixed, toStringWith)
import Data.Set (Set)
import Data.Set as Set
import Data.String (Pattern(..))
import Data.String as String
import Data.String.CodeUnits as CU
import Data.Tuple (Tuple(..))
import Effect (Effect)
import Effect.Console (log)
import Effect.Ref as Ref
import Foreign.Object as Object
import Node.EventEmitter (on_)
import Node.FS.Stream (createReadStream)
import Node.Process (argv, exit', stdin)
import Node.ReadLine (closeH, createInterface, lineH)
import Partial.Unsafe (unsafePartial)

type Options = { json :: Boolean, top :: Int, file :: String }

parseArgs :: Array String -> Maybe Options
parseArgs = go { json: false, top: 10, file: "" }
  where
  go o args = case Array.uncons args of
    Nothing -> if o.file == "" then Nothing else Just o
    Just { head: "--json", tail } -> go o { json = true } tail
    Just { head: "--top", tail } -> case Array.uncons tail of
      Just { head: n, tail: rest } | Just k <- Int.fromString n -> go o { top = k } rest
      _ -> Nothing
    Just { head: f, tail } | o.file == "" -> go o { file = f } tail
    _ -> Nothing

-- | One parsed log line.
type Entry = { ip :: String, method :: String, path :: String, status :: Int, bytes :: Int, seconds :: Number }

-- | Fields of the combined format, read left to right. A line that doesn't fit is counted as malformed.
parseLine :: String -> Maybe Entry
parseLine line = do
  sp <- String.indexOf (Pattern " ") line
  let ip = CU.take sp line
  q1 <- String.indexOf (Pattern "\"") line
  let afterQ = CU.drop (q1 + 1) line
  q2 <- String.indexOf (Pattern "\"") afterQ
  let request = CU.take q2 afterQ
  let rest = String.split (Pattern " ") (String.trim (CU.drop (q2 + 1) afterQ))
  { method, path } <- case String.split (Pattern " ") request of
    [ m, p, _ ] -> Just { method: m, path: p }
    _ -> Nothing
  status <- Array.index rest 0 >>= Int.fromString
  bytes <- Array.index rest 1 >>= \b -> if b == "-" then Just 0 else Int.fromString b
  seconds <- Array.last rest >>= Number.fromString
  pure { ip, method, path, status, bytes, seconds }

-- | `/api/items/42?full=1` -> `/api/items/:id`
route :: String -> String -> String
route method path =
  let
    noQuery = case String.indexOf (Pattern "?") path of
      Just i -> CU.take i path
      Nothing -> path
    segment s = if s /= "" && isNumeric s then ":id" else s
  in
    method <> " " <> String.joinWith "/" (map segment (String.split (Pattern "/") noQuery))

isNumeric :: String -> Boolean
isNumeric = Array.all (\c -> c >= '0' && c <= '9') <<< CU.toCharArray

-- | Request times go into 10% wide buckets from 0.1 ms up, so a percentile is off by at most 10% and a route keeps
-- | at most a couple of hundred counters, not every sample. Bucket b holds times up to `bounds !! b`. The bounds are
-- | built by repeated multiplication rather than `pow` and `log`, whose last digit differs between C's libm and V8,
-- | so the native and Node reports agree to the digit.
bounds :: Array Number
bounds = [ 0.0001 ] <> Array.scanl (\b _ -> b * 1.1) 0.0001 (Array.range 1 255) <> [ Number.infinity ]

bucket :: Number -> Int
bucket s = go 0 (Array.length bounds - 1)
  where
  -- The first bucket whose bound is at least s.
  go lo hi
    | lo >= hi = lo
    | otherwise =
        let mid = (lo + hi) / 2
        in if s <= unsafePartial (Array.unsafeIndex bounds mid) then go lo mid else go (mid + 1) hi

bucketSeconds :: Int -> Number
bucketSeconds b = unsafePartial (Array.unsafeIndex bounds b)

type RouteStats = { requests :: Int, errors :: Int, bytes :: Number, times :: Map Int Int }

type Stats =
  { lines :: Int
  , malformed :: Int
  , routes :: Map String RouteStats
  , statuses :: Map Int Int
  , ips :: Set String
  }

emptyStats :: Stats
emptyStats = { lines: 0, malformed: 0, routes: Map.empty, statuses: Map.empty, ips: Set.empty }

step :: String -> Stats -> Stats
step line s = case parseLine line of
  Nothing -> s { lines = s.lines + 1, malformed = s.malformed + 1 }
  Just e -> s
    { lines = s.lines + 1
    , routes = Map.alter (Just <<< add e <<< fromMaybe emptyRoute) (route e.method e.path) s.routes
    , statuses = Map.insertWith (+) e.status 1 s.statuses
    , ips = Set.insert e.ip s.ips
    }
  where
  emptyRoute = { requests: 0, errors: 0, bytes: 0.0, times: Map.empty }
  add e r =
    { requests: r.requests + 1
    , errors: if e.status >= 500 then r.errors + 1 else r.errors
    , bytes: r.bytes + Int.toNumber e.bytes
    , times: Map.insertWith (+) (bucket e.seconds) 1 r.times
    }

percentile :: Number -> RouteStats -> Number
percentile p r = go 0 (Map.toUnfoldable r.times :: Array (Tuple Int Int))
  where
  target = Int.ceil (p * Int.toNumber r.requests)
  go seen xs = case Array.uncons xs of
    Nothing -> 0.0
    Just { head: Tuple b n, tail } -> if seen + n >= target then bucketSeconds b else go (seen + n) tail

ms :: Number -> String
ms s = toStringWith (fixed 1) (s * 1000.0) <> " ms"

topRoutes :: Int -> Stats -> Array (Tuple String RouteStats)
topRoutes n s = Array.take n (Array.sortBy (\(Tuple a x) (Tuple b y) -> compare y.requests x.requests <> compare a b) (Map.toUnfoldable s.routes))

pad :: Int -> String -> String
pad n str = str <> CU.fromCharArray (Array.replicate (n - String.length str) ' ')

padLeft :: Int -> String -> String
padLeft n str = CU.fromCharArray (Array.replicate (n - String.length str) ' ') <> str

report :: Options -> Stats -> String
report o s = String.joinWith "\n" $
  [ show s.lines <> " lines, " <> show s.malformed <> " malformed, " <> show (Set.size s.ips) <> " client addresses"
  , ""
  , "status " <> String.joinWith "  " (map (\(Tuple k v) -> show k <> ": " <> show v) (Map.toUnfoldable s.statuses :: Array _))
  , ""
  , pad 36 "route" <> padLeft 9 "requests" <> padLeft 8 "5xx" <> padLeft 12 "MB sent" <> padLeft 11 "p50" <> padLeft 11 "p99"
  ]
    <> map row (topRoutes o.top s)
  where
  row (Tuple name r) =
    pad 36 name <> padLeft 9 (show r.requests) <> padLeft 8 (show r.errors)
      <> padLeft 12 (toStringWith (fixed 1) (r.bytes / 1.0e6))
      <> padLeft 11 (ms (percentile 0.5 r))
      <> padLeft 11 (ms (percentile 0.99 r))

toJson :: Options -> Stats -> Json
toJson o s = obj
  [ Tuple "lines" (fromInt s.lines)
  , Tuple "malformed" (fromInt s.malformed)
  , Tuple "clients" (fromInt (Set.size s.ips))
  , Tuple "statuses" (obj (map (\(Tuple k v) -> Tuple (show k) (fromInt v)) (Map.toUnfoldable s.statuses :: Array _)))
  , Tuple "routes" (fromArray (map routeJson (topRoutes o.top s)))
  ]
  where
  obj = fromObject <<< Object.fromFoldable
  fromInt = fromNumber <<< Int.toNumber
  routeJson (Tuple name r) = obj
    [ Tuple "route" (fromString name)
    , Tuple "requests" (fromInt r.requests)
    , Tuple "errors" (fromInt r.errors)
    , Tuple "bytes" (fromNumber r.bytes)
    , Tuple "p50" (fromNumber (percentile 0.5 r))
    , Tuple "p99" (fromNumber (percentile 0.99 r))
    ]

main :: Effect Unit
main = do
  args <- Array.drop 2 <$> argv
  case parseArgs args of
    Nothing -> do
      log "usage: logstat [--json] [--top N] FILE  (- reads standard input)"
      exit' 2
    Just o -> do
      stats <- Ref.new emptyStats
      input <- if o.file == "-" then pure stdin else createReadStream o.file
      rl <- createInterface input mempty
      rl # on_ lineH \line -> Ref.modify_ (step line) stats
      rl # on_ closeH do
        s <- Ref.read stats
        log (if o.json then stringify (toJson o s) else report o s)
