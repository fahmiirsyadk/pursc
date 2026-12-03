module Records where

import Prelude
import Effect (Effect)
import Effect.Console (log)

type P = { x :: Int, y :: Int, vx :: Int, vy :: Int, hits :: Int }

step :: P -> P
step p =
  let nx = p.x + p.vx
      ny = p.y + p.vy
      bx = nx < 0 || nx > 1000
      by = ny < 0 || ny > 1000
  in p { x = nx, y = ny
       , vx = if bx then negate p.vx else p.vx
       , vy = if by then negate p.vy else p.vy
       , hits = if bx || by then p.hits + 1 else p.hits }

loop :: Int -> P -> P
loop 0 p = p
loop n p = loop (n - 1) (step p)

main :: Effect Unit
main = do
  let p = loop 20000000 { x: 1, y: 2, vx: 3, vy: 7, hits: 0 }
  log (show p.x <> " " <> show p.y <> " " <> show p.hits)
