-- | The API, typed once for the server in src/Main.purs and the browser app in web/: change an endpoint and
-- | both sides stop compiling until they agree.
module Api where

import Prelude

import Data.Either (note)
import Data.Int as Int
import Effect.Aff (Aff)
import Pursc.HTTP.Api (Codec, Endpoint)
import Pursc.HTTP.Path (lit, (</>))

int :: Codec Int
int = { encode: show, decode: note "expected an integer" <<< Int.fromString }

-- | The count after one more click.
click :: Endpoint (Int -> Aff Int) Int Int
click = { method: "POST", path: lit "api" </> lit "click", request: int, response: int }
