-- | Shared by the native program in src/ and the browser app in web/.
module Greeting where

import Prelude

greeting :: Int -> String
greeting n = "Clicked " <> show n <> (if n == 1 then " time" else " times")
