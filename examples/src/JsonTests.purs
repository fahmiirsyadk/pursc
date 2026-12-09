module JsonTests where

import Prelude

import Data.Either (Either(..), either)
import Data.Foldable (traverse_)
import Data.Maybe (Maybe(..))
import Effect (Effect)
import Effect.Console (log)
import Pursc.HTTP.Json (JsonCodec, array, boolean, field, int, json, maybe, number, object, string)

type User = { name :: String, age :: Int, score :: Number, admin :: Boolean, tags :: Array String, email :: Maybe String, friends :: Array Friend }

type Friend = { name :: String, since :: Int }

friend :: JsonCodec Friend
friend = object ado
  name <- field "name" _.name string
  since <- field "since" _.since int
  in { name, since }

user :: JsonCodec User
user = object ado
  name <- field "name" _.name string
  age <- field "age" _.age int
  score <- field "score" _.score number
  admin <- field "admin" _.admin boolean
  tags <- field "tags" _.tags (array string)
  email <- field "email" _.email (maybe string)
  friends <- field "friends" _.friends (array friend)
  in { name, age, score, admin, tags, email, friends }

main :: Effect Unit
main = do
  let
    codec = json user
    ada = codec.encode { name: "Ada \"L\"", age: 36, score: 9.5, admin: true, tags: [ "math", "\x1F600" ], email: Nothing, friends: [ { name: "Charles", since: 1833 } ] }
  log ada
  log (show (map codec.encode (codec.decode ada) == Right ada))
  traverse_ (log <<< either ("error: " <> _) codec.encode <<< codec.decode)
    [ """{"name":"Bo","age":3,"score":1,"admin":false,"tags":[],"email":"bo@x.io","friends":[],"extra":1}"""
    , """{"name":"Bo","age":3.5,"score":1,"admin":false,"tags":[],"friends":[]}"""
    , """{"name":"Bo","age":3,"score":1,"admin":false,"tags":["a",2],"friends":[]}"""
    , """{"name":"Bo","age":3,"score":1,"admin":false,"tags":[],"friends":[{"name":"Cy"}]}"""
    , "[1,2]"
    , """{"name":"""
    ]
  log (show ((json (array (maybe int))).decode "[1,null,3]"))
