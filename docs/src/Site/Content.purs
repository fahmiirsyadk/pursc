-- | The site's words, read from JSON files under content/ and decoded with `Pursc.HTTP.Json`.
module Site.Content where

import Prelude

import Effect.Aff (Aff)
import Pursc.HTTP.Api (Endpoint, noBody)
import Pursc.HTTP.Json (JsonCodec, array, field, json, object, string)
import Pursc.HTTP.Path (lit, (</>))

type NavPage = { slug :: String, title :: String, icon :: String, summary :: String }
type Link = { icon :: String, label :: String, url :: String }
type Shot = { code :: String, caption :: String }
type Card = { icon :: String, title :: String, body :: String }
type Band = { card :: Card, shot :: Shot }
type Item = { lead :: String, text :: String }
type News = { title :: String, summary :: String, items :: Array Item, changelog :: Link }
type Hero = { title :: String, lede :: String, download :: Link, guide :: Link, terminal :: String, install :: String, facts :: Array Link }
type Column = { label :: String, links :: Array Link }
type Missing = { title :: String, lede :: String, back :: Link }
type Site = { brand :: String, nav :: Array Link, star :: Link, download :: Link, about :: String, version :: String, columns :: Array Column, fine :: String, missing :: Missing }
type Home = { site :: Site, release :: Link, hero :: Hero, showcase :: Shot, bands :: Array Band, more :: String, cards :: Array Card, news :: News }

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

shot :: JsonCodec Shot
shot = object ado
  code <- field "code" _.code string
  caption <- field "caption" _.caption string
  in { code, caption }

card :: JsonCodec Card
card = object ado
  icon <- field "icon" _.icon string
  title <- field "title" _.title string
  body <- field "body" _.body string
  in { icon, title, body }

band :: JsonCodec Band
band = object ado
  c <- field "card" _.card card
  s <- field "shot" _.shot shot
  in { card: c, shot: s }

item :: JsonCodec Item
item = object ado
  lead <- field "lead" _.lead string
  text <- field "text" _.text string
  in { lead, text }

news :: JsonCodec News
news = object ado
  title <- field "title" _.title string
  summary <- field "summary" _.summary string
  items <- field "items" _.items (array item)
  changelog <- field "changelog" _.changelog link
  in { title, summary, items, changelog }

hero :: JsonCodec Hero
hero = object ado
  title <- field "title" _.title string
  lede <- field "lede" _.lede string
  download <- field "download" _.download link
  guide <- field "guide" _.guide link
  terminal <- field "terminal" _.terminal string
  install <- field "install" _.install string
  facts <- field "facts" _.facts (array link)
  in { title, lede, download, guide, terminal, install, facts }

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
  nav <- field "nav" _.nav (array link)
  star <- field "star" _.star link
  download <- field "download" _.download link
  about <- field "about" _.about string
  version <- field "version" _.version string
  columns <- field "columns" _.columns (array column)
  fine <- field "fine" _.fine string
  m <- field "missing" _.missing missing
  in { brand, nav, star, download, about, version, columns, fine, missing: m }

home :: JsonCodec Home
home = object ado
  s <- field "site" _.site site
  release <- field "release" _.release link
  h <- field "hero" _.hero hero
  showcase <- field "showcase" _.showcase shot
  bands <- field "bands" _.bands (array band)
  more <- field "more" _.more string
  cards <- field "cards" _.cards (array card)
  n <- field "news" _.news news
  in { site: s, release, hero: h, showcase, bands, more, cards, news: n }

-- | A JSON file under content/, served as a static file.
content :: forall a. String -> JsonCodec a -> Endpoint (Unit -> Aff a) Unit a
content file codec = { method: "GET", path: lit "content" </> lit file, request: noBody, response: json codec }

pagesEndpoint :: Endpoint (Unit -> Aff (Array NavPage)) Unit (Array NavPage)
pagesEndpoint = content "pages.json" (array navPage)

homeEndpoint :: Endpoint (Unit -> Aff Home) Unit Home
homeEndpoint = content "home.json" home
