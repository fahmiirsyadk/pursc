module Server where

import Prelude

import Effect (Effect)
import Pursc.HTTP (Request, Response, serve)

data Tree = E | T Tree Int Tree

ins :: Int -> Tree -> Tree
ins x E = T E x E
ins x t@(T l y r)
  | x < y = T (ins x l) y r
  | x > y = T l y (ins x r)
  | otherwise = t

build :: Int -> Tree -> Tree
build 0 acc = acc
build n acc = build (n - 1) (ins ((n * 7919) `mod` 10007) acc)

size :: Tree -> Int
size E = 0
size (T l _ r) = 1 + size l + size r

body :: String -> String
body "/work" = "{\"size\":" <> show (size (build 2000 E)) <> "}"
body _ = "Hello, World!"

handle :: Request -> Effect Response
handle req = pure { status: 200, headers: [ { name: "Content-Type", value: "text/plain" } ], body: body req.path }

main :: Effect Unit
main = serve 8080 handle
