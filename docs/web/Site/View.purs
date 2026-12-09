module Site.View
  ( Action(..)
  , State
  , render
  ) where

import Prelude

import Data.Array (find)
import Data.Int (odd)
import Data.FunctorWithIndex (mapWithIndex)
import Data.Maybe (Maybe(..), maybe)
import Data.String.CodeUnits as SCU
import Data.Tuple (Tuple(..))
import Foreign.Object as Object
import Halogen.HTML as HH
import Halogen.HTML.Core (AttrName(..), ElemName(..), Namespace(..), PropName(..))
import Halogen.HTML.Elements (elementNS)
import Halogen.HTML.Events as HE
import Halogen.HTML.Properties as HP
import Site.Content (Band, Card, Column, Home, Item, Link, Missing, NavPage, Shot, Site)
import Site.Routes (Page(..), docSlug, hrefOf)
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
  , Tuple "history" "M3 12a9 9 0 109-9 9.75 9.75 0 00-6.74 2.74L3 8M3 3v5h5M12 7v5l4 2"
  , Tuple "star" "M12 2l3.1 6.3 6.9 1-5 4.9 1.2 6.8-6.2-3.2-6.2 3.2L7 14.2 2 9.3l6.9-1z"
  , Tuple "download" "M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4M7 10l5 5 5-5M12 15V3"
  , Tuple "book" "M4 19.5V5a2 2 0 012-2h14v16H6.5a2.5 2.5 0 000 5H20v-5"
  , Tuple "play" "M6 3l14 9-14 9z"
  , Tuple "upload" "M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4M17 8l-5-5-5 5M12 3v12"
  , Tuple "scale" "M12 3v18M7 21h10M5 7h14M5 7l-3 7a3 3 0 006 0zM19 7l-3 7a3 3 0 006 0z"
  , Tuple "monitor" "M3 4h18v12H3zM8 20h8M12 16v4"
  , Tuple "layers" "M12 2L2 7l10 5 10-5zM2 17l10 5 10-5M2 12l10 5 10-5"
  ]

klass :: forall r i. String -> HP.IProp (class :: String | r) i
klass = HP.class_ <<< HH.ClassName

svgNs :: Namespace
svgNs = Namespace "http://www.w3.org/2000/svg"

icon :: forall w. String -> HTML w
icon name = maybe (HH.text "") draw (Object.lookup name icons)
  where
  draw d = elementNS svgNs (ElemName "svg")
    (map (\(Tuple k v) -> HP.attr (AttrName k) v)
      [ Tuple "class" "icon", Tuple "viewBox" "0 0 24 24", Tuple "fill" "none", Tuple "stroke" "currentColor"
      , Tuple "stroke-width" "1.75", Tuple "stroke-linecap" "round", Tuple "stroke-linejoin" "round", Tuple "aria-hidden" "true" ])
    [ elementNS svgNs (ElemName "path") [ HP.attr (AttrName "d") d ] [] ]

-- | A link: routed in the page when it is relative (starts with .), else a plain link.
anchor :: forall w. String -> String -> Array (HTML w) -> HTML w
anchor style href = HH.a ([ klass style, HP.href href ] <> if SCU.take 1 href == "." then [ HE.onClick \ev -> Navigate ev href ] else [])

linkTo :: forall w. String -> Link -> HTML w
linkTo style l = anchor style l.url [ icon l.icon, HH.text l.label ]

-- | A link that leads on, with a trailing arrow.
onward :: forall w. String -> Link -> HTML w
onward style l = anchor style l.url [ icon l.icon, HH.text l.label, icon "arrow" ]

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
  , HH.button [ klass "button", HE.onClick \_ -> Copy c ] [ icon "copy", HH.text "Copy" ]
  ]

brand :: forall w. String -> HTML w
brand name = anchor "brand" (hrefOf Home) [ icon "zap", HH.span [ klass "wordmark" ] [ HH.text name, HH.span [ klass "stop" ] [ HH.text "." ] ] ]

hero :: forall w. Home -> HTML w
hero { release, hero: h } = HH.section [ klass "band hero" ]
  [ HH.div [ klass "grid gap-4" ]
      [ onward "more" release
      , HH.h1 [ klass "headline" ] [ HH.text h.title ]
      , HH.p [ klass "max-w-[36rem] text-lg text-ink-soft" ] [ HH.text h.lede ]
      ]
  , HH.div [ klass "grid gap-4" ]
      [ HH.div [ klass "flex flex-wrap gap-2.5" ] [ linkTo "button button-strong" h.download, linkTo "button" h.guide ]
      , HH.div [ klass "grid gap-2" ] [ HH.span [ klass "label flex items-center gap-1.5" ] [ icon "terminal", HH.text h.terminal ], command h.install ]
      , HH.ul [ klass "flex flex-wrap gap-x-5 gap-y-1 text-sm text-ink-soft" ] (map (\f -> HH.li_ [ linkTo "fact" f ]) h.facts)
      ]
  ]

cardTitle :: forall w. Card -> HTML w
cardTitle c = HH.span [ klass "flex items-center gap-2" ] [ icon c.icon, HH.text c.title ]

band :: forall w. Int -> Band -> HTML w
band i b = HH.article [ klass ("band feature" <> if odd i then " feature-flip" else "") ]
  [ HH.div [ klass "grid content-start gap-2" ]
      [ HH.h2 [ klass "text-xl" ] [ cardTitle b.card ]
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
newsItem n = HH.li_ [ HH.strong_ [ HH.text (n.lead <> ":") ], HH.text (" " <> n.text) ]

landing :: forall w. Home -> Array (HTML w)
landing h =
  [ hero h
  , HH.section [ klass "band" ] [ shot h.showcase ]
  ]
    <> mapWithIndex band h.bands
    <> [ HH.section [ klass "band" ] [ label h.more, HH.dl [ klass "cells" ] (map card h.cards) ]
       , HH.section [ klass "band" ]
           [ HH.div [ klass "head" ]
               [ HH.h2 [ klass "label flex items-center gap-1.5" ] [ icon "history", HH.text h.news.title ]
               , onward "more" h.news.changelog
               ]
           , HH.div [ klass "prose" ] [ HH.p_ [ HH.text h.news.summary ], HH.ul_ (map newsItem h.news.items) ]
           ]
       ]

pageHead :: forall w. String -> String -> String -> HTML w
pageHead i title lede = HH.div [ klass "page-head" ]
  [ HH.h1_ [ icon i, HH.text title ]
  , HH.p [ klass "lede" ] [ HH.text lede ]
  ]

chapter :: forall w. String -> NavPage -> HTML w
chapter slug p = HH.li_ [ anchor (if p.slug == slug then "on" else "") (hrefOf (DocPage p.slug)) [ icon p.icon, HH.span_ [ HH.text p.title ] ] ]

guide :: forall w. Site -> Array NavPage -> NavPage -> Maybe String -> Array (HTML w)
guide site pages p html =
  [ HH.div [ klass "band docs" ]
      [ HH.nav [ klass "index" ]
          [ HH.span [ klass "label" ] [ HH.text (maybe "" _.label (find (\l -> l.url == hrefOf Docs) site.nav)) ]
          , HH.ol_ (map (chapter p.slug) pages)
          ]
      , HH.article [ klass "min-w-0" ]
          ([ pageHead p.icon p.title p.summary ] <> maybe [] (\h -> [ HH.div [ klass "prose mt-6", HP.prop (PropName "innerHTML") h ] [] ]) html)
      ]
  ]

notFound :: forall w. Missing -> Array (HTML w)
notFound m =
  [ HH.div [ klass "band grid justify-items-start gap-6" ]
      [ pageHead "alert" m.title m.lede, linkTo "button" m.back ]
  ]

-- | The guide page a route shows, if the route names one the site has.
pageAt :: Array NavPage -> Maybe Page -> Maybe NavPage
pageAt pages route = route >>= docSlug (map _.slug pages) >>= \slug -> find (\p -> p.slug == slug) pages

body :: forall w. State -> Home -> Array (HTML w)
body st h = case st.route of
  Just Home -> landing h
  _ -> maybe (notFound h.site.missing) (\p -> guide h.site st.pages p st.html) (pageAt st.pages st.route)

section :: Maybe Page -> String
section = case _ of
  Just Home -> hrefOf Home
  Just _ -> hrefOf Docs
  Nothing -> ""

tab :: forall w. Maybe Page -> Link -> HTML w
tab route l = anchor (if l.url == section route then "on" else "") l.url [ HH.text l.label ]

header :: forall w. Maybe Page -> Site -> HTML w
header route site = HH.header [ klass "column sheet topbar" ]
  [ brand site.brand
  , HH.nav [ klass "tabs" ] (map (tab route) site.nav)
  , HH.div [ klass "ml-auto flex gap-2" ] [ linkTo "button max-sm:hidden" site.star, linkTo "button button-strong" site.download ]
  ]

column :: forall w. Column -> HTML w
column c = HH.nav_ [ label c.label, HH.ul_ (map (\l -> HH.li_ [ linkTo "" l ]) c.links) ]

footer :: forall w. Site -> HTML w
footer site = HH.footer [ klass "footer sheet" ]
  [ HH.div [ klass "footer-body" ]
      ([ HH.div [ klass "about" ]
           [ brand site.brand
           , HH.p_ [ HH.text site.about ]
           , HH.p [ klass "version" ] [ HH.text site.version ]
           ]
       ] <> map column site.columns)
  , HH.p [ klass "fine" ] [ HH.text site.fine ]
  ]

render :: forall w. State -> HTML w
render st = HH.div_ $ flip (maybe []) st.home \h ->
  [ HH.div [ klass "rails" ] []
  , header st.route h.site
  , HH.main [ klass "column sheet" ] (body st h)
  , footer h.site
  ]
