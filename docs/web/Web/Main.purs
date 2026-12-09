module Web.Main where

import Prelude

import Data.Either (hush)
import Data.Foldable (for_)
import Data.Maybe (Maybe(..), fromMaybe)
import Effect (Effect)
import Effect.Aff (Aff, Milliseconds(..), attempt, delay)
import Effect.Aff.Class (class MonadAff)
import Effect.Class (liftEffect)
import Foreign (unsafeToForeign)
import Halogen as H
import Halogen.Aff as HA
import Halogen.Subscription as HS
import Halogen.VDom.Driver (runUI)
import Pursc.HTTP.Api (call)
import Pursc.HTTP.Client (fetchText)
import Site.Content (homeEndpoint, pagesEndpoint)
import Site.Routes (Page, docSlug, routeOf)
import Site.View (Action(..), State, render)
import Web.Event.Event (EventType(..), preventDefault)
import Web.Event.EventTarget (addEventListener, eventListener)
import Web.HTML (window)
import Web.HTML.History (DocumentTitle(..), URL(..), pushState)
import Web.HTML.Window (history, scroll, toEventTarget)
import Web.UIEvent.MouseEvent as ME

foreign import copyText :: String -> Effect Unit

-- | The path below the document's base URL.
foreign import currentPath :: Effect String

main :: Effect Unit
main = do
  path <- currentPath
  HA.runHalogenAff (HA.awaitBody >>= runUI app (routeOf path))

app :: forall q m. MonadAff m => H.Component q (Maybe Page) Void m
app = H.mkComponent
  { initialState: \route ->
      { route
      , pages: []
      , home: Nothing
      , html: Nothing
      , activeTab: 0
      , copied: false
      , menuOpen: false
      , chaptersOpen: false
      }
  , render
  , eval: H.mkEval H.defaultEval { handleAction = handleAction, initialize = Just Init }
  }

handleAction :: forall m. MonadAff m => Action -> H.HalogenM State Action () Void m Unit
handleAction = case _ of
  Init -> do
    { emitter, listener } <- liftEffect HS.create
    void (H.subscribe emitter)
    liftEffect (onPopState listener)
    pages <- H.liftAff (fetchOr (call "." pagesEndpoint unit))
    home <- H.liftAff (fetchOr (call "." homeEndpoint unit))
    H.modify_ _ { pages = fromMaybe [] pages, home = home }
    H.gets _.route >>= loadRoute
  Navigate ev href ->
    unless (ME.ctrlKey ev || ME.metaKey ev || ME.shiftKey ev) do
      liftEffect do
        preventDefault (ME.toEvent ev)
        pushPath href
      showCurrent
  Popped -> showCurrent
  Copy text -> do
    liftEffect (copyText text)
    H.modify_ _ { copied = true }
    void $ H.fork do
      H.liftAff (delay (Milliseconds 1600.0))
      H.modify_ _ { copied = false }
  SelectTab i -> H.modify_ _ { activeTab = i }
  ToggleMenu -> H.modify_ \s -> s { menuOpen = not s.menuOpen }
  ToggleChapters -> H.modify_ \s -> s { chaptersOpen = not s.chaptersOpen }

showCurrent :: forall m. MonadAff m => H.HalogenM State Action () Void m Unit
showCurrent = liftEffect currentPath >>= loadRoute <<< routeOf

loadRoute :: forall m. MonadAff m => Maybe Page -> H.HalogenM State Action () Void m Unit
loadRoute route = do
  pages <- H.gets _.pages
  H.modify_ _ { route = route, html = Nothing, menuOpen = false, chaptersOpen = false }
  for_ (route >>= docSlug (map _.slug pages)) \slug -> do
    html <- H.liftAff (fetchOr (fetchText ("content/" <> slug <> ".html")))
    H.modify_ _ { html = html }

fetchOr :: forall a. Aff a -> Aff (Maybe a)
fetchOr = map hush <<< attempt

pushPath :: String -> Effect Unit
pushPath path = do
  w <- window
  h <- history w
  pushState (unsafeToForeign unit) (DocumentTitle "") (URL path) h
  scroll 0 0 w

onPopState :: HS.Listener Action -> Effect Unit
onPopState listener = do
  w <- window
  l <- eventListener \_ -> HS.notify listener Popped
  addEventListener (EventType "popstate") l false (toEventTarget w)
