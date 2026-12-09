module BigIntTests where

import Prelude hiding (not)

import Data.Maybe (Maybe, fromMaybe, maybe)
import Effect (Effect)
import Effect.Console (log)
import JS.BigInt (BigInt, and, asIntN, asUintN, binary, fromInt, fromNumber, fromString, fromStringAs, hexadecimal, not, or, pow, shl, shr, toInt, toNumber, toString, toStringAs, xor)

parse :: String -> BigInt
parse = fromMaybe zero <<< fromString

showMaybe :: Maybe BigInt -> String
showMaybe = maybe "Nothing" (\n -> "Just " <> toString n)

main :: Effect Unit
main = do
  let a = parse "123456789012345678901234567890"
      b = parse "-98765432109876543210"
      c = fromInt 7
  log (toString (a + b))
  log (toString (a * b))
  log (toString (a - b))
  log (toString (b `div` c))
  log (toString (b `mod` c))
  log (toString (a `div` parse "-1000000007"))
  log (toString (a `mod` parse "-1000000007"))
  log (toString (pow (fromInt 2) (fromInt 100)))
  log (toString (shl (fromInt 1) (fromInt 70)))
  log (toString (shr b (fromInt 10)))
  log (toString (shl b (fromInt (-3))))
  log (toString (and a b))
  log (toString (or a b))
  log (toString (xor a b))
  log (toString (not b))
  log (toStringAs hexadecimal a)
  log (toStringAs binary (fromInt 10))
  log (show (compare a b))
  log (show (a == b))
  log (show (a > b))
  log (show (toInt (fromInt 42)))
  log (show (toNumber a))
  log (showMaybe (fromNumber 1.5))
  log (showMaybe (fromNumber 1.0e21))
  log (showMaybe (fromNumber 42.0))
  log (showMaybe (fromStringAs hexadecimal "ff"))
  log (showMaybe (fromStringAs hexadecimal "-ff"))
  log (showMaybe (fromStringAs hexadecimal "zz"))
  log (toString (asIntN 8 (fromInt 255)))
  log (toString (asUintN 8 (fromInt (-1))))
  log (toString (asIntN 70 (pow (fromInt 2) (fromInt 69))))
  log (showMaybe (fromString "  0x1f  "))
  log (showMaybe (fromString "1e3"))
  log (showMaybe (fromString ""))
