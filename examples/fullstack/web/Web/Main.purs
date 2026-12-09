module Web.Main where

import Prelude

import Api (click, tally)
import Effect (Effect)
import Effect.Aff.Class (class MonadAff)
import Halogen as H
import Halogen.Aff as HA
import Halogen.HTML as HH
import Halogen.HTML.Events as HE
import Halogen.HTML.Properties as HP
import Halogen.VDom.Driver (runUI)
import Pursc.HTTP.Api (call)

main :: Effect Unit
main = HA.runHalogenAff (HA.awaitBody >>= runUI counter unit)

data Action = Click

counter :: forall q i o m. MonadAff m => H.Component q i o m
counter = H.mkComponent
  { initialState: const (tally 0)
  , render
  , eval: H.mkEval H.defaultEval { handleAction = \Click -> H.put =<< H.liftAff <<< call "" click =<< H.gets _.count }
  }
  where
  render { greeting } =
    HH.main [ HP.class_ (HH.ClassName "grid min-h-screen place-items-center bg-slate-900") ]
      [ HH.button
          [ HP.class_ (HH.ClassName "rounded-xl bg-indigo-500 px-6 py-3 text-xl font-semibold text-white hover:bg-indigo-400")
          , HE.onClick \_ -> Click
          ]
          [ HH.text greeting ]
      ]
