module StringTests where

import Prelude

import Data.Char (toCharCode)
import Data.Enum (fromEnum, toEnum)
import Data.Maybe (Maybe(..), fromMaybe)
import Data.String.CodePoints as CP
import Data.String.CodeUnits as CU
import Data.String.Common (joinWith, replace, replaceAll, split, toLower, toUpper, trim)
import Data.String.Pattern (Pattern(..), Replacement(..))
import Data.String.Unsafe as Unsafe
import Effect (Effect)
import Effect.Console (log)

c :: Int -> Char
c n = fromMaybe '?' (toEnum n)

u :: Int -> String
u n = CU.singleton (c n)

showUncons :: Maybe { head :: Char, tail :: String } -> String
showUncons = case _ of
  Nothing -> "Nothing"
  Just r -> "Just " <> show r.head <> " " <> show r.tail

showCp :: Maybe CP.CodePoint -> String
showCp = case _ of
  Nothing -> "Nothing"
  Just cp -> "Just " <> show (CP.singleton cp)

showMaybe :: forall a. Show a => Maybe a -> String
showMaybe = case _ of
  Nothing -> "Nothing"
  Just x -> "Just " <> show x

main :: Effect Unit
main = do
  let s = ("héllo wörld " <> u 55357 <> u 56832 <> " " <> u 55296 <> "x" <> u 56320 <> " end")
  log $ show s
  log $ show (CU.length s)
  log $ show (CU.length (u 55357 <> u 56832))
  log $ show (CU.charAt 1 s)
  log $ showMaybe (CU.charAt 99 s)
  log $ showMaybe (CU.toChar "a")
  log $ showMaybe (CU.toChar "ab")
  log $ show (CU.toCharArray ("a" <> u 55296))
  log $ show (CU.fromCharArray [ 'x', 'y', (c 55297) ])
  log $ show (CU.singleton '\n')
  log $ show (CU.indexOf (Pattern "wö") s)
  log $ show (CU.indexOf (Pattern "") s)
  log $ show (CU.indexOf (Pattern "zz") s)
  log $ show (CU.lastIndexOf (Pattern "l") s)
  log $ show (CU.lastIndexOf (Pattern "") "ab")
  log $ show (CU.take 4 s)
  log $ show (CU.take (-3) s)
  log $ show (CU.drop 20 s)
  log $ show (CU.drop (-1) "abc")
  log $ show (CU.slice 2 (-3) s)
  log $ show (CU.slice 5 2 s)
  log $ show (CU.countPrefix (_ == 'h') "hhhab")
  log $ show (CU.splitAt 3 "abcdef").before
  log $ show (CU.splitAt 3 "abcdef").after
  log $ show (CU.splitAt (-5) "ab").before
  log $ showUncons (CU.uncons "ax")
  log $ showCp (CP.codePointAt 1 ("a" <> u 55357 <> u 56832 <> "b"))
  log $ showCp (CP.codePointAt 2 ("a" <> u 55357 <> u 56832 <> "b"))
  log $ showCp (CP.codePointAt 9 "ab")
  log $ show (CP.singleton (CP.codePointFromChar 'A'))
  log $ show (CP.take 2 ("a" <> u 55357 <> u 56832 <> "bc"))
  log $ show (CP.countPrefix (_ < CP.codePointFromChar 'd') ("ab" <> u 55357 <> u 56832 <> "c"))
  log $ show ((\r -> CP.singleton r.head) <$> CP.uncons (u 55357 <> u 56832 <> "z"))
  log $ show (Unsafe.charAt 0 "q")
  log $ show (toLower "ÀBÇ ΣΑΣ İ")
  log $ show (toUpper ("straße ÿ " <> u 55296 <> "a"))
  log $ show (trim ("  \t x y " <> u 65279 <> "\n"))
  log $ show (split (Pattern ",") "a,,b,")
  log $ show (split (Pattern "") "xyz")
  log $ show (split (Pattern "ab") "")
  log $ show (replace (Pattern "o") (Replacement "[$&$`$'$$$1]") "foo boo")
  log $ show (replaceAll (Pattern "") (Replacement "-") "abc")
  log $ show (replaceAll (Pattern ".") (Replacement "x") "a.b.c")
  log $ show (joinWith ", " [ "a", (u 55296), "" ])
  log $ show ("ab" <> (u 55296) <> (u 55357 <> u 56832) <> "z")
  log $ show (compare ("a" <> u 65535) ("a" <> u 55357 <> u 56832))
  log $ show (compare (u 255) (u 256))
  log $ show (compare "" "a")
  log $ show ("abc" == "ab" <> "c")
  log $ show ('a' < 'b')
  log $ show ('x' == 'x')
  log $ show (toCharCode 'A')
  log $ show (fromEnum (c 127))
  log $ show (toEnum 66 :: Maybe Char)
  log $ show [(c 0), '\n', (c 7), (c 127), '\'', '\\', (c 233), (c 55296)]
  log $ show (u 0 <> u 7 <> "\n\t\"\\" <> u 127 <> "1" <> u 128 <> "2")
  log $ show [ "tab\there", (u 1 <> u 2) ]
  log $ show (CU.length (CU.fromCharArray (CU.toCharArray "héllo")))
  log $ show (CU.length (CU.drop 1 ("é" <> "ü")))
  log $ show (CU.indexOf (Pattern "ü") ("é" <> "ü"))
  log $ show (CU.length (CU.fromCharArray (CU.toCharArray s)))
  log $ show (CU.fromCharArray (CU.toCharArray s) == s)
  log $ show (CU.take 2 (CU.drop 1 "éaab") == "aa")
