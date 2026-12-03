module Util
  ( List(..)
  , (:)
  , Maybe(..)
  , range
  , foldr
  , foldl
  , sum
  , length
  , filter
  , find
  , fromMaybe
  , joinWith
  , for_
  ) where

import Prelude

data List a = Nil | Cons a (List a)

infixr 6 Cons as :

derive instance eqList :: Eq a => Eq (List a)
derive instance ordList :: Ord a => Ord (List a)

instance functorList :: Functor List where
  map _ Nil = Nil
  map f (x : xs) = f x : map f xs

instance semigroupList :: Semigroup (List a) where
  append Nil ys = ys
  append (x : xs) ys = x : (xs <> ys)

instance showList :: Show a => Show (List a) where
  show xs = "(" <> foldr (\x acc -> show x <> " : " <> acc) "Nil" xs <> ")"

data Maybe a = Nothing | Just a

derive instance eqMaybe :: Eq a => Eq (Maybe a)
derive instance ordMaybe :: Ord a => Ord (Maybe a)
derive instance functorMaybe :: Functor Maybe

instance showMaybe :: Show a => Show (Maybe a) where
  show Nothing = "Nothing"
  show (Just x) = "(Just " <> show x <> ")"

range :: Int -> Int -> List Int
range a b = if a > b then Nil else a : range (a + 1) b

foldr :: forall a b. (a -> b -> b) -> b -> List a -> b
foldr _ z Nil = z
foldr f z (x : xs) = f x (foldr f z xs)

foldl :: forall a b. (b -> a -> b) -> b -> List a -> b
foldl _ z Nil = z
foldl f z (x : xs) = foldl f (f z x) xs

sum :: List Int -> Int
sum = foldr (+) 0

length :: forall a. List a -> Int
length = foldl (\n _ -> n + 1) 0

filter :: forall a. (a -> Boolean) -> List a -> List a
filter _ Nil = Nil
filter p (x : xs)
  | p x = x : filter p xs
  | otherwise = filter p xs

find :: forall a. (a -> Boolean) -> List a -> Maybe a
find _ Nil = Nothing
find p (x : xs) = if p x then Just x else find p xs

fromMaybe :: forall a. a -> Maybe a -> a
fromMaybe d Nothing = d
fromMaybe _ (Just x) = x

joinWith :: String -> List String -> String
joinWith _ Nil = ""
joinWith _ (x : Nil) = x
joinWith sep (x : xs) = x <> sep <> joinWith sep xs

for_ :: forall m a. Applicative m => List a -> (a -> m Unit) -> m Unit
for_ Nil _ = pure unit
for_ (x : xs) f = f x *> for_ xs f
