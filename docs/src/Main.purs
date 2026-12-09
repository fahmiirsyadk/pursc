module Main where

import Prelude

import Effect (Effect)
import Pursc.HTTP (serveReply)
import Pursc.HTTP.Routes (notFound)
import Pursc.HTTP.Static (spa)

main :: Effect Unit
main = serveReply 8080 (spa "dist" notFound)
