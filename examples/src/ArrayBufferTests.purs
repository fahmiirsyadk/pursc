module ArrayBufferTests where

import Prelude

import Data.ArrayBuffer.ArrayBuffer as AB
import Data.ArrayBuffer.DataView as DV
import Data.ArrayBuffer.Typed as T
import Data.ArrayBuffer.Types (Float64Array, Int32Array, Uint8Array)
import Data.Maybe (Maybe(..), maybe)
import Data.Foldable (for_)
import Data.UInt as UInt
import Effect (Effect)
import Effect.Console (log)

showMaybe :: forall a. Show a => Maybe a -> String
showMaybe = maybe "Nothing" (\x -> "Just " <> show x)

main :: Effect Unit
main = do
  buf <- AB.empty 8
  log ("byteLength " <> show (AB.byteLength buf))
  log ("slice " <> show (AB.byteLength (AB.slice 2 (-2) buf)))
  let dv = DV.whole buf
  _ <- DV.setInt16be dv 0 (-2)
  _ <- DV.setInt16le dv 2 0x1234
  _ <- DV.setUint32be dv 4 (UInt.fromNumber 3000000000.0)
  i8 <- DV.getInt8 dv 0
  i16le <- DV.getInt16le dv 2
  i16be <- DV.getInt16be dv 0
  u32be <- DV.getUint32be dv 4
  u32le <- DV.getUint32le dv 4
  oob <- DV.getInt32le dv 6
  log (showMaybe i8 <> " " <> showMaybe i16le <> " " <> showMaybe i16be <> " " <> showMaybe u32be <> " " <> showMaybe u32le <> " " <> showMaybe oob)
  _ <- DV.setFloat64le dv 0 1.5
  f64le <- DV.getFloat64le dv 0
  log ("float64 " <> showMaybe f64le <> " offset " <> show (DV.byteOffset dv) <> " length " <> show (DV.byteLength dv))
  pv <- DV.part buf 4 4
  log ("part " <> show (DV.byteLength pv))
  bytes <- (T.whole buf :: Effect Uint8Array)
  raw <- T.toArray bytes
  log ("bytes " <> show (map UInt.toInt raw))
  log ("length " <> show (T.length bytes))
  _ <- T.set bytes (Just 6) (map UInt.fromInt [7, 8])
  at6 <- T.at bytes 6
  at99 <- T.at bytes 99
  log ("at 6 " <> showMaybe (map UInt.toInt at6) <> " at 99 " <> showMaybe (map UInt.toInt at99))
  ints <- (T.fromArray [1, -2, 2147483647, -2147483648] :: Effect Int32Array)
  intsOut <- T.toArray ints
  log ("int32 " <> show intsOut <> " " <> show (T.length ints) <> " " <> show (T.byteLength ints))
  subOut <- T.toArray (T.subArray 1 3 ints)
  log ("subarray " <> show subOut <> " offset " <> show (T.byteOffset (T.subArray 1 3 ints)))
  floats <- (T.fromArray [1.5, -0.25, 1.0e300] :: Effect Float64Array)
  floatsOut <- T.toArray floats
  log ("float64 " <> show floatsOut)
  let fb = T.buffer floats
  log ("buffer " <> show (AB.byteLength fb))
  for_ [0, 2] \i -> do
    x <- T.at floats i
    log ("at " <> show i <> " " <> showMaybe x)
