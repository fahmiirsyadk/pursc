module Site.View
  ( Action(..)
  , State
  , render
  ) where

import Prelude

import Data.Array (find, findIndex, index)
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
import Site.Content (Card, Column, Feature, Hero, Home, HowItWorks, Link, Missing, NavPage, Point, Release, Site, Snippet, Spec)
import Site.Highlight (highlight)
import Site.Routes (Page(..), docSlug, hrefOf)
import Web.UIEvent.MouseEvent (MouseEvent)

data Action
  = Init
  | Navigate MouseEvent String
  | Popped
  | Copy String
  | SelectTab Int
  | ToggleMenu
  | ToggleChapters

type State =
  { route :: Maybe Page
  , pages :: Array NavPage
  , home :: Maybe Home
  , html :: Maybe String
  , activeTab :: Int
  , copied :: Boolean
  , menuOpen :: Boolean
  , chaptersOpen :: Boolean
  }

type HTML w = HH.HTML w Action

-- | Icon paths on a 24-unit grid, drawn with a 1.75 stroke.
icons :: Object.Object String
icons = Object.fromFoldable
  [ Tuple "server" "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01"
  , Tuple "code" "M16 18l6-6-6-6M8 6l-6 6 6 6"
  , Tuple "box" "M21 16V8l-9-5-9 5v8l9 5 9-5zM3.3 7.3L12 12l8.7-4.7M12 22V12"
  , Tuple "globe" "M12 2a10 10 0 100 20 10 10 0 000-20zM2 12h20M12 2a15 15 0 010 20M12 2a15 15 0 000 20"
  , Tuple "database" "M4 6c0-1.7 3.6-3 8-3s8 1.3 8 3-3.6 3-8 3-8-1.3-8-3zM4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"
  , Tuple "lock" "M5 11h14v10H5zM8 11V7a4 4 0 018 0v4"
  , Tuple "braces" "M8 3H7a2 2 0 00-2 2v5a2 2 0 01-2 2 2 2 0 012 2v5a2 2 0 002 2h1M16 3h1a2 2 0 012 2v5a2 2 0 002 2 2 2 0 00-2 2v5a2 2 0 01-2 2h-1"
  , Tuple "plug" "M9 2v6M15 2v6M6 8h12v4a6 6 0 01-12 0zM12 18v4"
  , Tuple "alert" "M12 3L2 21h20zM12 10v5M12 18h.01"
  , Tuple "copy" "M9 9h11v11H9zM5 15H4V4h11v1"
  , Tuple "package" "M21 8l-9-5-9 5 9 5 9-5zM3 8v8l9 5 9-5V8M12 13v8"
  , Tuple "arrow" "M5 12h14M13 6l6 6-6 6"
  , Tuple "arrowLeft" "M19 12H5M11 18l-6-6 6-6"
  , Tuple "terminal" "M4 17l6-5-6-5M12 19h8"
  , Tuple "history" "M3 12a9 9 0 109-9 9.75 9.75 0 00-6.74 2.74L3 8M3 3v5h5M12 7v5l4 2"
  , Tuple "download" "M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4M7 10l5 5 5-5M12 15V3"
  , Tuple "book" "M4 19.5V5a2 2 0 012-2h14v16H6.5a2.5 2.5 0 000 5H20v-5"
  , Tuple "play" "M6 3l14 9-14 9z"
  , Tuple "scale" "M12 3v18M7 21h10M5 7h14M5 7l-3 7a3 3 0 006 0zM19 7l-3 7a3 3 0 006 0z"
  , Tuple "monitor" "M3 4h18v12H3zM8 20h8M12 16v4"
  , Tuple "layers" "M12 2L2 7l10 5 10-5zM2 17l10 5 10-5M2 12l10 5 10-5"
  , Tuple "menu" "M4 7h16M4 12h16M4 17h16"
  , Tuple "close" "M6 6l12 12M18 6L6 18"
  , Tuple "check" "M5 13l4 4L19 7"
  , Tuple "chevron" "M6 9l6 6 6-6"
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
linkTo style l = anchor style l.url [ icon l.icon, HH.span_ [ HH.text l.label ] ]

brand :: forall w. Site -> HTML w
brand s = anchor "brand" (hrefOf Home)
  [ HH.span [ klass "wordmark" ] [ HH.text s.brand ]
  ]

installBar :: forall w. Boolean -> String -> HTML w
installBar copied cmd = HH.div [ klass "command" ]
  [ HH.code_
      [ HH.span [ klass "hl-prompt mr-2" ] [ HH.text "$" ]
      , HH.text cmd
      ]
  , HH.button
      [ klass ("btn-metal h-8 shrink-0 px-2.5 text-xs" <> if copied then " text-brass" else "")
      , HP.attr (AttrName "type") "button"
      , HE.onClick \_ -> Copy cmd
      ]
      [ icon (if copied then "check" else "copy")
      , HH.span_ [ HH.text (if copied then "Copied" else "Copy") ]
      ]
  ]

specPlaque :: forall w. Spec -> HTML w
specPlaque s = HH.div [ klass "spec-chip" ]
  [ HH.dt [ klass "spec-val" ] [ HH.text s.value ]
  , HH.dd [ klass "spec-lbl" ] [ HH.text s.label ]
  ]

highlightedCode :: forall w. String -> String -> HTML w
highlightedCode lang code =
  HH.pre [ klass "code-pre" ]
    [ HH.code
        [ klass ("language-" <> lang)
        , HP.prop (PropName "innerHTML") (highlight lang code)
        ]
        []
    ]

snippetFrame :: forall w. Snippet -> HTML w
snippetFrame s = HH.figure [ klass "grid gap-2.5 min-w-0" ]
  [ HH.div [ klass "code-frame" ]
      [ HH.div [ klass "code-bar" ]
          [ HH.span [ klass "code-title" ] [ HH.text s.title ]
          , HH.span [ klass "code-lang ml-auto" ] [ HH.text s.lang ]
          ]
      , highlightedCode s.lang s.code
      ]
  , HH.figcaption [ klass "text-xs leading-relaxed text-ink-soft" ] [ HH.text s.caption ]
  ]

heroConsole :: forall w. Int -> Array Snippet -> HTML w
heroConsole activeIdx tabs =
  let
    active = case index tabs activeIdx of
      Just s -> Just s
      Nothing -> index tabs 0
    tabBtn i t =
      HH.button
        [ klass ("console-tab" <> if i == activeIdx then " on" else "")
        , HP.attr (AttrName "type") "button"
        , HE.onClick \_ -> SelectTab i
        ]
        [ HH.text t.label ]
  in
    HH.div [ klass "panel p-3 sm:p-4 min-w-0 w-full" ]
      [ HH.div [ klass "code-frame" ]
          [ HH.div [ klass "code-bar flex-wrap gap-2" ]
              [ HH.span [ klass "code-title truncate" ] [ HH.text (maybe "" _.title active) ]
              , HH.div [ klass "console-tabs ml-auto" ] (mapWithIndex tabBtn tabs)
              ]
          , maybe (HH.text "") (\s -> highlightedCode s.lang s.code) active
          ]
      , maybe (HH.text "") (\s -> HH.p [ klass "mt-3 px-1 text-xs leading-relaxed text-ink-soft" ] [ HH.text s.caption ]) active
      ]

heroSection :: forall w. Boolean -> Int -> Hero -> HTML w
heroSection copied activeTab h = HH.section [ klass "grid gap-6 min-w-0" ]
  [ HH.div [ klass "hero-grid" ]
      [ HH.div [ klass "grid content-start gap-4 min-w-0" ]
          [ HH.h1 [ klass "headline" ] [ HH.text h.title ]
          , HH.p [ klass "max-w-[36rem] text-base sm:text-lg leading-relaxed text-ink-soft" ] [ HH.text h.lede ]
          , HH.div [ klass "flex flex-wrap items-center gap-3 pt-1" ]
              [ linkTo "btn-primary" h.download
              , linkTo "btn-metal" h.guide
              ]
          ]
      , HH.div [ klass "grid content-end gap-4 min-w-0" ]
          [ HH.div [ klass "grid gap-2 min-w-0" ]
              [ HH.span [ klass "etched-label flex items-center gap-1.5" ] [ icon "terminal", HH.text "Install CLI" ]
              , installBar copied h.install
              ]
          , HH.dl [ klass "specs-grid" ] (map specPlaque h.specs)
          ]
      ]
  , heroConsole activeTab h.tabs
  ]

featureCard :: forall w. Feature -> HTML w
featureCard f = HH.article [ klass "panel p-5 sm:p-6 grid items-start gap-5 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.85fr)] lg:gap-7 min-w-0" ]
  [ HH.div [ klass "grid gap-2.5" ]
      [ HH.div [ klass "flex items-start gap-2.5" ]
          [ HH.span [ klass "icon-well mt-0.5" ] [ icon f.icon ]
          , HH.h2 [ klass "text-lg sm:text-xl text-ink-strong" ] [ HH.text f.title ]
          ]
      , HH.p [ klass "text-sm sm:text-base leading-relaxed text-ink-soft" ] [ HH.text f.body ]
      ]
  , snippetFrame f.snippet
  ]

stackCard :: forall w. Card -> HTML w
stackCard c = HH.div [ klass "stack-card" ]
  [ HH.div [ klass "flex items-center gap-2.5" ]
      [ HH.span [ klass "icon-well" ] [ icon c.icon ]
      , HH.dt [ klass "text-base font-semibold text-ink-strong" ] [ HH.text c.title ]
      ]
  , HH.dd [ klass "mt-2.5 text-sm leading-relaxed text-ink-soft" ] [ HH.text c.body ]
  ]

releaseStrip :: forall w. Release -> HTML w
releaseStrip r = HH.section [ klass "panel p-4 sm:p-5 flex flex-col sm:flex-row sm:items-center justify-between gap-4" ]
  [ HH.div [ klass "flex flex-col sm:flex-row sm:items-center gap-2.5 sm:gap-4 min-w-0" ]
      [ HH.span [ klass "font-mono text-xs font-semibold text-brass self-start sm:self-auto shrink-0" ] [ HH.text r.version ]
      , HH.p [ klass "text-sm text-ink" ] [ HH.text r.summary ]
      ]
  , anchor "btn-metal self-start sm:self-auto shrink-0" r.link.url
      [ icon r.link.icon
      , HH.span_ [ HH.text r.link.label ]
      , icon "arrow"
      ]
  ]

howPoint :: forall w. Int -> Point -> HTML w
howPoint idx p =
  let
    stepCol = case idx of
      0 -> "text-[#f0ca7d]"
      2 -> "text-[#88d4c5]"
      _ -> "text-[#eae6dc]"
  in
    HH.div [ klass "emboss-cell" ]
      [ HH.dt [ klass ("font-mono text-xs font-semibold tracking-[0.04em] uppercase " <> stepCol) ] [ HH.text p.step ]
      , HH.dd [ klass "mt-2 grid gap-1.5" ]
          [ HH.span [ klass "text-base font-semibold text-[#f3efe6]" ] [ HH.text p.title ]
          , HH.p [ klass "text-sm leading-relaxed text-[#ccc7bc]" ] [ HH.text p.body ]
          , HH.span [ klass "mt-1 font-mono text-xs text-[#9e9a90]" ] [ HH.text p.detail ]
          ]
      ]

howSection :: forall w. HowItWorks -> HTML w
howSection h = HH.section [ klass "grid gap-4 min-w-0" ]
  [ HH.h2 [ klass "etched-label text-[#c8c3b8]" ] [ HH.text h.label ]
  , HH.dl [ klass "emboss-grid" ] (mapWithIndex howPoint h.points)
  ]

landing :: forall w. Boolean -> Int -> Home -> Array (HTML w)
landing copied activeTab h =
  [ heroSection copied activeTab h.hero
  , HH.div [ klass "groove" ] []
  , howSection h.how
  , HH.section [ klass "grid gap-5" ] (map featureCard h.features)
  , HH.section [ klass "grid gap-4" ]
      [ HH.h2 [ klass "etched-label" ] [ HH.text h.stackLabel ]
      , HH.dl [ klass "grid gap-4 sm:grid-cols-2 lg:grid-cols-3" ] (map stackCard h.stack)
      ]
  , releaseStrip h.release
  ]

pageHead :: forall w. String -> String -> String -> HTML w
pageHead i title lede = HH.div [ klass "page-head" ]
  [ HH.h1_ [ HH.span [ klass "text-brass shrink-0" ] [ icon i ], HH.span_ [ HH.text title ] ]
  , HH.p [ klass "lede" ] [ HH.text lede ]
  ]

chapter :: forall w. String -> NavPage -> HTML w
chapter slug p = HH.li_
  [ anchor (if p.slug == slug then "on" else "") (hrefOf (DocPage p.slug))
      [ icon p.icon, HH.span_ [ HH.text p.title ] ]
  ]

chapterPager :: forall w. Array NavPage -> NavPage -> HTML w
chapterPager pages current =
  let
    idx = findIndex (\x -> x.slug == current.slug) pages
    prevPage = idx >>= \i -> if i > 0 then index pages (i - 1) else Nothing
    nextPage = idx >>= \i -> index pages (i + 1)
  in
    case prevPage, nextPage of
      Nothing, Nothing -> HH.text ""
      _, _ -> HH.nav [ klass "chapter-pager" ]
        [ maybe (HH.span_ []) (\p -> anchor "btn-metal" (hrefOf (DocPage p.slug)) [ icon "arrowLeft", HH.span_ [ HH.text p.title ] ]) prevPage
        , maybe (HH.span_ []) (\p -> anchor "btn-metal ml-auto" (hrefOf (DocPage p.slug)) [ HH.span_ [ HH.text p.title ], icon "arrow" ]) nextPage
        ]

guide :: forall w. Boolean -> Array NavPage -> NavPage -> Maybe String -> Array (HTML w)
guide chaptersOpen pages p html =
  [ HH.div [ klass "docs-grid" ]
      [ HH.aside [ klass "docs-sidebar" ]
          [ HH.button
              [ klass "chapter-toggle lg:hidden"
              , HP.attr (AttrName "type") "button"
              , HP.attr (AttrName "aria-expanded") (if chaptersOpen then "true" else "false")
              , HE.onClick \_ -> ToggleChapters
              ]
              [ HH.span [ klass "flex items-center gap-2 min-w-0" ]
                  [ icon "book"
                  , HH.span [ klass "truncate" ] [ HH.text ("Guide · " <> p.title) ]
                  ]
              , icon (if chaptersOpen then "close" else "chevron")
              ]
          , HH.nav [ klass ("panel p-3.5 docs-index" <> if chaptersOpen then " open" else "") ]
              [ HH.span [ klass "etched-label mb-2.5 px-2" ] [ HH.text "Chapters" ]
              , HH.ol_ (map (chapter p.slug) pages)
              ]
          ]
      , HH.article [ klass "panel p-5 sm:p-8 min-w-0" ]
          ( [ pageHead p.icon p.title p.summary ]
              <> maybe [] (\h -> [ HH.div [ klass "prose mt-6", HP.prop (PropName "innerHTML") h ] [] ]) html
              <> [ chapterPager pages p ]
          )
      ]
  ]

notFound :: forall w. Missing -> Array (HTML w)
notFound m =
  [ HH.div [ klass "panel p-6 sm:p-8 grid justify-items-start gap-6" ]
      [ pageHead "alert" m.title m.lede, linkTo "btn-metal" m.back ]
  ]

-- | The guide page a route shows, if the route names one the site has.
pageAt :: Array NavPage -> Maybe Page -> Maybe NavPage
pageAt pages route = route >>= docSlug (map _.slug pages) >>= \slug -> find (\p -> p.slug == slug) pages

body :: forall w. State -> Home -> Array (HTML w)
body st h = case st.route of
  Just Home -> landing st.copied st.activeTab h
  _ -> maybe (notFound h.site.missing) (\p -> guide st.chaptersOpen st.pages p st.html) (pageAt st.pages st.route)

section :: Maybe Page -> String
section = case _ of
  Just Home -> hrefOf Home
  Just _ -> hrefOf Docs
  Nothing -> ""

tab :: forall w. Maybe Page -> Link -> HTML w
tab route l = anchor (if l.url == section route then "on" else "") l.url [ HH.text l.label ]

header :: forall w. Boolean -> Maybe Page -> Site -> HTML w
header menuOpen route s = HH.header [ klass "topbar" ]
  [ HH.div [ klass "site-container flex h-[var(--header)] items-center gap-4" ]
      [ brand s
      , HH.nav [ klass "seg-nav hidden md:flex" ] (map (tab route) s.nav)
      , HH.div [ klass "ml-auto flex items-center gap-2" ]
          [ linkTo "btn-primary h-9 px-3 text-xs sm:text-sm" s.download
          , HH.button
              [ klass "btn-metal md:hidden h-9 w-9 p-0 justify-center"
              , HP.attr (AttrName "type") "button"
              , HP.attr (AttrName "aria-label") "Toggle navigation"
              , HP.attr (AttrName "aria-expanded") (if menuOpen then "true" else "false")
              , HE.onClick \_ -> ToggleMenu
              ]
              [ icon (if menuOpen then "close" else "menu") ]
          ]
      ]
  , if menuOpen then
      HH.div [ klass "mobile-drawer md:hidden" ]
        [ HH.nav [ klass "site-container py-3 grid gap-1.5" ]
            (map (\l -> anchor ("mobile-link" <> if l.url == section route then " on" else "") l.url [ icon l.icon, HH.span_ [ HH.text l.label ] ]) s.nav)
        ]
    else
      HH.text ""
  ]

column :: forall w. Column -> HTML w
column c = HH.nav_
  [ HH.span [ klass "etched-label mb-3" ] [ HH.text c.label ]
  , HH.ul_ (map (\l -> HH.li_ [ linkTo "" l ]) c.links)
  ]

footer :: forall w. Site -> HTML w
footer s = HH.footer [ klass "site-footer" ]
  [ HH.div [ klass "site-container py-10 grid gap-8 md:grid-cols-[minmax(0,1.6fr)_repeat(2,minmax(0,1fr))]" ]
      ( [ HH.div [ klass "grid content-start gap-3" ]
            [ brand s
            , HH.p [ klass "max-w-[26rem] text-sm leading-relaxed text-ink-soft" ] [ HH.text s.about ]
            ]
        ] <> map column s.columns
      )
  , HH.div [ klass "groove" ] []
  , HH.div [ klass "site-container py-5 text-xs text-ink-faint" ] [ HH.text s.fine ]
  ]

render :: forall w. State -> HTML w
render st = HH.div [ klass "min-h-dvh flex flex-col" ] $ flip (maybe []) st.home \h ->
  [ header st.menuOpen st.route h.site
  , HH.main [ klass "site-container flex-1 py-8 sm:py-12 grid gap-8 sm:gap-10 content-start" ] (body st h)
  , footer h.site
  ]
