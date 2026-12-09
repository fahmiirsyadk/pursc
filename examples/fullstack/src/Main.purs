-- | The API, in front of the web app's files: from dist/ after `pursc build --web`, or from the binary itself after
-- | `pursc build --release --embed dist`. Requests are spread over worker processes, so keep state in a database
-- | (`pursc-pg`, `pursc-sqlite`), not in memory.
module Main where

import Prelude

import Api (click, tally)
import Effect (Effect)
import Pursc.HTTP (serveReply)
import Pursc.HTTP.Routes (dispatch, handle, notFound)
import Pursc.HTTP.Static (spa)

main :: Effect Unit
main = serveReply 8080 (spa "dist" (dispatch [ handle click (pure <<< tally <<< add 1) ] notFound))
