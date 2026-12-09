-- | The site's words, read from JSON files under content/ and decoded with `Pursc.HTTP.Json`.
module Site.Content where

import Prelude

import Effect.Aff (Aff)
import Pursc.HTTP.Api (Endpoint, noBody)
import Pursc.HTTP.Json (JsonCodec, array, field, json, object, string)
import Pursc.HTTP.Path (lit, (</>))

type NavPage = { slug :: String, title :: String, icon :: String, summary :: String }
type Link = { icon :: String, label :: String, url :: String }
type Snippet = { label :: String, title :: String, lang :: String, code :: String, caption :: String }
type Spec = { value :: String, label :: String }
type Point = { step :: String, title :: String, body :: String, detail :: String }
type HowItWorks = { label :: String, points :: Array Point }
type Feature = { icon :: String, title :: String, body :: String, snippet :: Snippet }
type Card = { icon :: String, title :: String, body :: String }
type Release = { version :: String, summary :: String, link :: Link }
type Hero = { title :: String, lede :: String, download :: Link, guide :: Link, install :: String, specs :: Array Spec, tabs :: Array Snippet }
type Column = { label :: String, links :: Array Link }
type Missing = { title :: String, lede :: String, back :: Link }
type Site = { brand :: String, version :: String, nav :: Array Link, download :: Link, about :: String, columns :: Array Column, fine :: String, missing :: Missing }
type Home = { site :: Site, hero :: Hero, how :: HowItWorks, features :: Array Feature, stackLabel :: String, stack :: Array Card, release :: Release }

navPage :: JsonCodec NavPage
navPage = object ado
  slug <- field "slug" _.slug string
  title <- field "title" _.title string
  icon <- field "icon" _.icon string
  summary <- field "summary" _.summary string
  in { slug, title, icon, summary }

link :: JsonCodec Link
link = object ado
  icon <- field "icon" _.icon string
  label <- field "label" _.label string
  url <- field "url" _.url string
  in { icon, label, url }

snippet :: JsonCodec Snippet
snippet = object ado
  label <- field "label" _.label string
  title <- field "title" _.title string
  lang <- field "lang" _.lang string
  code <- field "code" _.code string
  caption <- field "caption" _.caption string
  in { label, title, lang, code, caption }

spec :: JsonCodec Spec
spec = object ado
  value <- field "value" _.value string
  label <- field "label" _.label string
  in { value, label }

point :: JsonCodec Point
point = object ado
  step <- field "step" _.step string
  title <- field "title" _.title string
  body <- field "body" _.body string
  detail <- field "detail" _.detail string
  in { step, title, body, detail }

howItWorks :: JsonCodec HowItWorks
howItWorks = object ado
  label <- field "label" _.label string
  points <- field "points" _.points (array point)
  in { label, points }

feature :: JsonCodec Feature
feature = object ado
  icon <- field "icon" _.icon string
  title <- field "title" _.title string
  body <- field "body" _.body string
  sn <- field "snippet" _.snippet snippet
  in { icon, title, body, snippet: sn }

card :: JsonCodec Card
card = object ado
  icon <- field "icon" _.icon string
  title <- field "title" _.title string
  body <- field "body" _.body string
  in { icon, title, body }

release :: JsonCodec Release
release = object ado
  version <- field "version" _.version string
  summary <- field "summary" _.summary string
  lnk <- field "link" _.link link
  in { version, summary, link: lnk }

hero :: JsonCodec Hero
hero = object ado
  title <- field "title" _.title string
  lede <- field "lede" _.lede string
  download <- field "download" _.download link
  guide <- field "guide" _.guide link
  install <- field "install" _.install string
  specs <- field "specs" _.specs (array spec)
  tabs <- field "tabs" _.tabs (array snippet)
  in { title, lede, download, guide, install, specs, tabs }

column :: JsonCodec Column
column = object ado
  label <- field "label" _.label string
  links <- field "links" _.links (array link)
  in { label, links }

missing :: JsonCodec Missing
missing = object ado
  title <- field "title" _.title string
  lede <- field "lede" _.lede string
  back <- field "back" _.back link
  in { title, lede, back }

site :: JsonCodec Site
site = object ado
  brand <- field "brand" _.brand string
  version <- field "version" _.version string
  nav <- field "nav" _.nav (array link)
  download <- field "download" _.download link
  about <- field "about" _.about string
  columns <- field "columns" _.columns (array column)
  fine <- field "fine" _.fine string
  m <- field "missing" _.missing missing
  in { brand, version, nav, download, about, columns, fine, missing: m }

home :: JsonCodec Home
home = object ado
  s <- field "site" _.site site
  h <- field "hero" _.hero hero
  hw <- field "how" _.how howItWorks
  features <- field "features" _.features (array feature)
  stackLabel <- field "stackLabel" _.stackLabel string
  stack <- field "stack" _.stack (array card)
  r <- field "release" _.release release
  in { site: s, hero: h, how: hw, features, stackLabel, stack, release: r }

-- | A JSON file under content/, served as a static file.
content :: forall a. String -> JsonCodec a -> Endpoint (Unit -> Aff a) Unit a
content file codec = { method: "GET", path: lit "content" </> lit file, request: noBody, response: json codec }

pagesEndpoint :: Endpoint (Unit -> Aff (Array NavPage)) Unit (Array NavPage)
pagesEndpoint = content "pages.json" (array navPage)

homeEndpoint :: Endpoint (Unit -> Aff Home) Unit Home
homeEndpoint = content "home.json" home
