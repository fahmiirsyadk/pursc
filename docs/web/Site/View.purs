module Site.View
  ( Action(..)
  , State
  , render
  ) where

import Prelude

import Data.Array (find, null)
import Data.FunctorWithIndex (mapWithIndex)
import Data.Maybe (Maybe(..), fromMaybe, maybe)
import Data.String.CodeUnits as SCU
import Data.Tuple (Tuple(..))
import Foreign.Object as Object
import Halogen.HTML as HH
import Halogen.HTML.Core (AttrName(..), ElemName(..), Namespace(..), PropName(..))
import Halogen.HTML.Elements (elementNS)
import Halogen.HTML.Events as HE
import Halogen.HTML.Properties as HP
import Site.Content (Band, Card, Home, Item, Link, NavPage, Shot)
import Site.Routes (Page(..), hrefOf)
import Web.UIEvent.MouseEvent (MouseEvent)

data Action = Init | Navigate MouseEvent String | Popped | Copy String

type State =
  { route :: Maybe Page
  , pages :: Array NavPage
  , home :: Maybe Home
  , html :: Maybe String
  }

type HTML w = HH.HTML w Action

-- | Icon paths on a 24-unit grid, drawn with a 1.75 stroke.
icons :: Object.Object String
icons = Object.fromFoldable
  [ Tuple "zap" "M13 2L3 14h9l-1 8 10-12h-9l1-8z"
  , Tuple "server" "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01"
  , Tuple "code" "M16 18l6-6-6-6M8 6l-6 6 6 6"
  , Tuple "lines" "M4 6h16M4 12h10M4 18h13"
  , Tuple "box" "M21 16V8l-9-5-9 5v8l9 5 9-5zM3.3 7.3L12 12l8.7-4.7M12 22V12"
  , Tuple "globe" "M12 2a10 10 0 100 20 10 10 0 000-20zM2 12h20M12 2a15 15 0 010 20M12 2a15 15 0 000 20"
  , Tuple "folder" "M3 7a2 2 0 012-2h4l2 2h8a2 2 0 012 2v8a2 2 0 01-2 2H5a2 2 0 01-2-2z"
  , Tuple "database" "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"
  , Tuple "disk" "M5 3h11l3 3v15H5zM8 3v5h7V3M8 14h8v7H8z"
  , Tuple "lock" "M5 11h14v10H5zM8 11V7a4 4 0 018 0v4"
  , Tuple "braces" "M8 3H7a2 2 0 00-2 2v5a2 2 0 01-2 2 2 2 0 012 2v5a2 2 0 002 2h1M16 3h1a2 2 0 012 2v5a2 2 0 002 2 2 2 0 00-2 2v5a2 2 0 01-2 2h-1"
  , Tuple "cpu" "M6 6h12v12H6zM9 9h6v6H9zM9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"
  , Tuple "plug" "M9 2v6M15 2v6M6 8h12v4a6 6 0 01-12 0zM12 18v4"
  , Tuple "alert" "M12 3L2 21h20zM12 10v5M12 18h.01"
  , Tuple "refresh" "M20 11a8 8 0 00-14.9-3M4 4v4h4M4 13a8 8 0 0014.9 3M20 20v-4h-4"
  , Tuple "copy" "M9 9h11v11H9zM5 15H4V4h11v1"
  , Tuple "package" "M21 8l-9-5-9 5 9 5 9-5zM3 8v8l9 5 9-5V8M12 13v8"
  , Tuple "spark" "M12 3v4M12 17v4M3 12h4M17 12h4M6 6l2.5 2.5M15.5 15.5L18 18M6 18l2.5-2.5M15.5 8.5L18 6"
  , Tuple "arrow" "M5 12h14M13 6l6 6-6 6"
  , Tuple "terminal" "M4 17l6-5-6-5M12 19h8"
  ]

klass :: forall r i. String -> HP.IProp (class :: String | r) i
klass = HP.class_ <<< HH.ClassName

svgNs :: Namespace
svgNs = Namespace "http://www.w3.org/2000/svg"

icon :: forall w. String -> HTML w
icon name = elementNS svgNs (ElemName "svg")
  (map (\(Tuple k v) -> HP.attr (AttrName k) v)
    [ Tuple "class" "h-[1.1em] w-[1.1em] shrink-0", Tuple "viewBox" "0 0 24 24", Tuple "fill" "none", Tuple "stroke" "currentColor"
    , Tuple "stroke-width" "1.75", Tuple "stroke-linecap" "round", Tuple "stroke-linejoin" "round", Tuple "aria-hidden" "true" ])
  [ elementNS svgNs (ElemName "path") [ HP.attr (AttrName "d") (fromMaybe "" (Object.lookup name icons)) ] [] ]

-- | A link: routed in the page when it starts with /, else a plain link.
anchor :: forall w. String -> String -> Array (HTML w) -> HTML w
anchor style href = HH.a ([ klass style, HP.href href ] <> if isLocal then [ HE.onClick \ev -> Navigate ev href ] else [])
  where
  isLocal = SCU.take 1 href == "/"

textLink :: forall w. String -> Link -> HTML w
textLink style l = anchor style l.url [ HH.text l.label ]

label :: forall w. String -> HTML w
label t = HH.span [ klass "label" ] [ HH.text t ]

shot :: forall w. Shot -> HTML w
shot s = HH.figure [ klass "grid gap-3" ]
  [ HH.pre [ klass "frame" ] [ HH.code_ [ HH.text s.code ] ]
  , HH.figcaption [ klass "text-sm text-ink-soft" ] [ HH.text s.caption ]
  ]

command :: forall w. String -> HTML w
command c = HH.div [ klass "command" ]
  [ HH.code_ [ HH.span [ klass "select-none text-ink-faint mr-2.5" ] [ HH.text "$" ], HH.text c ]
  , HH.button [ klass "button text-xs", HE.onClick \_ -> Copy c ] [ icon "copy", HH.text "Copy" ]
  ]

hero :: forall w. Home -> HTML w
hero { release, hero: h } = HH.section [ klass "hero" ]
  [ HH.div [ klass "grid gap-4" ]
      [ textLink "pill" release
      , HH.h1 [ klass "headline" ] [ HH.text h.title ]
      , HH.p [ klass "max-w-[36rem] text-lg text-ink-soft" ] [ HH.text h.lede ]
      ]
  , HH.div [ klass "grid gap-4" ]
      [ HH.div [ klass "flex flex-wrap gap-2.5" ]
          [ anchor "button button-strong" h.download.url [ icon "arrow", HH.text h.download.label ]
          , anchor "button" h.guide.url [ icon "lines", HH.text h.guide.label ]
          ]
      , HH.div [ klass "grid gap-2" ] [ HH.span [ klass "label flex items-center gap-1.5" ] [ icon "terminal", HH.text h.terminal ], command h.install ]
      , HH.ul [ klass "flex flex-wrap gap-x-5 gap-y-1 text-sm text-ink-soft" ]
          (map (\f -> HH.li_ [ if f.url == "" then HH.text f.label else textLink "hover:text-ink-strong" f ]) h.facts)
      ]
  ]

cardTitle :: forall w. Card -> HTML w
cardTitle c = HH.span [ klass "flex items-center gap-2" ] [ icon c.icon, HH.text c.title ]

band :: forall w. Int -> Band -> HTML w
band i b = HH.article [ klass ("feature" <> if i `mod` 2 == 1 then " feature-flip" else "") ]
  [ HH.div [ klass "grid content-start gap-2" ]
      [ HH.h2 [ klass "text-xl font-semibold text-ink-strong" ] [ cardTitle b.card ]
      , HH.p [ klass "text-ink-soft" ] [ HH.text b.card.body ]
      ]
  , shot b.shot
  ]

card :: forall w. Card -> HTML w
card c = HH.div [ klass "cell" ]
  [ HH.dt [ klass "font-semibold text-ink-strong" ] [ cardTitle c ]
  , HH.dd [ klass "mt-1.5 text-sm text-ink-soft" ] [ HH.text c.body ]
  ]

newsItem :: forall w. Item -> HTML w
newsItem n = HH.li_ [ HH.strong [ klass "text-ink-strong" ] [ HH.text (n.lead <> ":") ], HH.text (" " <> n.text) ]

landing :: forall w. Home -> HTML w
landing h = HH.div [ klass "wide" ]
  [ hero h
  , shot h.showcase
  , HH.section [ klass "features" ] (mapWithIndex band h.bands)
  , HH.section [ klass "section" ] [ label h.more, HH.dl [ klass "cells" ] (map card h.cards) ]
  , HH.section [ klass "section" ]
      [ HH.div [ klass "head" ] [ HH.span [ klass "label m-0 flex items-center gap-1.5" ] [ icon "spark", HH.text h.news.title ], textLink "flex items-center gap-1 text-sm" h.news.changelog ]
      , HH.p_ [ HH.text h.news.summary ]
      , HH.ul [ klass "mt-3 grid list-disc gap-2 pl-5" ] (map newsItem h.news.items)
      ]
  ]

navItem :: forall w. Page -> NavPage -> HTML w
navItem current p = HH.li_ [ anchor (if current == DocPage p.slug then "nav nav-on" else "nav") (hrefOf (DocPage p.slug)) [ HH.text p.title ] ]

docs :: forall w. Page -> Array NavPage -> HTML w -> HTML w
docs current pages article = HH.div [ klass "wide docs" ]
  [ HH.nav [ klass "text-sm" ] [ label "Guide", HH.ul_ (map (navItem current) pages) ]
  , HH.article [ klass "min-w-0 max-w-[44rem] pb-20" ] [ article ]
  ]

docsIndex :: forall w. Array NavPage -> HTML w
docsIndex pages = HH.div_ [ HH.h1 [ klass "headline text-4xl" ] [ HH.text "Guide" ], HH.ul [ klass "mt-8 grid gap-1" ] (map (navItem Docs) pages) ]

notFound :: forall w. HTML w
notFound = HH.div [ klass "wide py-16" ] [ HH.h1 [ klass "headline text-4xl" ] [ HH.text "Page not found" ], HH.p [ klass "mt-4" ] [ anchor "underline" (hrefOf Home) [ HH.text "Back to the start" ] ] ]

nothing :: forall w. HTML w
nothing = HH.div_ []

body :: forall w. State -> HTML w
body st = case st.route of
  Just Home -> maybe nothing landing st.home
  Just Docs -> docs Docs st.pages (docsIndex st.pages)
  Just (DocPage slug)
    | null st.pages -> nothing
    | find (\p -> p.slug == slug) st.pages == Nothing -> notFound
    | otherwise -> docs (DocPage slug) st.pages (maybe nothing (\html -> HH.div [ klass "doc", HP.prop (PropName "innerHTML") html ] []) st.html)
  Nothing -> notFound

repo :: String
repo = "https://github.com/fahmiirsyadk/pursc"

header :: forall w. HTML w
header = HH.header [ klass "topbar" ]
  [ HH.div [ klass "wide flex items-center justify-between gap-6 py-3 text-sm" ]
      [ HH.nav [ klass "flex items-center gap-5 text-ink-soft" ]
          [ anchor "flex items-center gap-2 font-bold text-ink-strong" (hrefOf Home) [ icon "zap", HH.text "pursc" ]
          , anchor "hover:text-ink-strong" (hrefOf Docs) [ HH.text "Guide" ]
          , anchor "hover:text-ink-strong" (repo <> "/blob/main/CHANGELOG.md") [ HH.text "Changelog" ]
          ]
      , HH.div [ klass "flex gap-2" ]
          [ anchor "button max-sm:hidden" repo [ icon "spark", HH.text "Star" ]
          , anchor "button button-strong" (repo <> "/releases/latest") [ icon "arrow", HH.text "Download" ]
          ]
      ]
  ]

render :: forall w. State -> HTML w
render st = HH.div [ klass "min-h-screen" ] [ header, HH.main_ [ body st ], HH.footer [ klass "wide py-12 text-sm text-ink-faint" ] [] ]
