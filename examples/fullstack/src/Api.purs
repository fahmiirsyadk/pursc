-- | The API, typed once for the server in src/Main.purs and the browser app in web/: change an endpoint and
-- | both sides stop compiling until they agree.
module Api where

import Prelude

import Effect.Aff (Aff)
import Pursc.HTTP.Api (Endpoint)
import Pursc.HTTP.Json (JsonCodec, field, int, json, object, string)
import Pursc.HTTP.Path (lit, (</>))

type Tally = { count :: Int, greeting :: String }

tally :: Int -> Tally
tally count = { count, greeting: "Clicked " <> show count <> (if count == 1 then " time" else " times") }

tallyJson :: JsonCodec Tally
tallyJson = object ado
  count <- field "count" _.count int
  greeting <- field "greeting" _.greeting string
  in { count, greeting }

-- | The tally after one more click.
click :: Endpoint (Int -> Aff Tally) Int Tally
click = { method: "POST", path: lit "api" </> lit "click", request: json int, response: json tallyJson }
