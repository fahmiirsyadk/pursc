A project ships a browser app from `web/`, sharing the modules in `src/` with the native side. pursc compiles the PureScript and serves it; bundling and CSS stay with the tools you already use.

## Setup

```bash
pursc init --example web my-app && cd my-app && npm install
pursc serve                # dev server: unbundled ES modules, incremental rebuilds, live reload
pursc build --web          # output/pursc-web.js, then your web.build commands
```

## Manifest

```yaml
package:
  web:
    main: Web.Main          # module whose main starts the app
    dependencies: [halogen] # browser-only packages
    public: web/public      # served by pursc serve, copied into out
    out: dist
    api: 127.0.0.1:8080     # forwards API requests to the run main
    bundled: false          # true: the page loads out's index.js, built by a watcher
    dev:                    # run beside pursc serve
      - tailwindcss -i web/index.css -o dist/index.css --watch
    build:                  # run after pursc build --web
      - esbuild output/pursc-web.js --bundle --minify --outfile=dist/index.js
      - tailwindcss -i web/index.css -o dist/index.css --minify
    hash: true              # content-hashed names for what the pages load
```

- **`main`** is the module whose `main` starts the app.
- **`public`** is served as-is in development and copied into `out` by a build.
- **`dev` and `build`** are your commands, run from `node_modules/.bin`.
- **`bundled`** says the page loads `out`'s own `index.js`. Without it, `pursc serve` answers `/index.js` with the unbundled modules, which is the faster loop but only resolves relative imports; with it, a watcher such as `esbuild --watch` bundles the app, so a bare `import { marked } from "marked"` works in the browser as it does in a build.
- **`api`** names the native program that answers requests the dev server has no file for.
- **`hash`** renames built files after the `build` commands run. See [Hashed assets](#hashed-assets).

## Hashed assets

With `hash: true`, `pursc build --web` renames each file in `out` that a page or stylesheet references to `name-<hash>.ext` and rewrites the references. The hash comes from the file's content, so a file keeps its name until its content changes.

- **What it follows:** in HTML, the `src`, `href`, `srcset`, `poster` and `content` attributes (so `og:image` is covered too), plus `url(...)` and `@import` in stylesheets and in `<style>` blocks. Fonts and images referenced from CSS are hashed before the CSS, so a new font also gives the stylesheet a new name.
- **What it leaves alone:** HTML pages, files that nothing references (such as `robots.txt`), names that are already hashed (such as esbuild chunks), absolute URLs, and references inside scripts.
- **Fonts and images** that you keep in `public` (for example font files copied from `node_modules/@fontsource/*/files`) get hashed like the bundle, as long as a stylesheet or page points at them.
- **Serving:** `Pursc.HTTP.Static` sends hashed names with `Cache-Control: public, max-age=31536000, immutable` and everything else with `no-cache`. A CDN or nginx can apply the same split by matching `-[0-9a-f]{8}\.`.
- **Cleanup:** each build removes copies left by earlier builds, and the build prints every rename.

## Checks before bundling

`build` commands run in order, and the build stops at the first one that fails. A check therefore goes first, for example a script that rejects a public URL containing credentials:

```yaml
    build:
      - node scripts/check-env.mjs
      - esbuild output/pursc-web.js --bundle --minify --outfile=dist/index.js
```

To bake a value in at build time, pass it to the bundler, for example with esbuild's `--define:process.env.PLATFORM_URL=\"$PLATFORM_URL\"`, and read it through a one-line foreign import.

## Development

`pursc serve` recompiles on save and reloads the page. With `api` set, each rebuild also restarts the run main and forwards requests that match no file to it, so the page and its API share one origin.

With `bundled: true`, a `dev` entry such as

```yaml
    dev:
      - esbuild output/pursc-web.js --bundle --outfile=dist/index.js --watch
```

keeps `dist/index.js` current, and the dev server serves that file as `/index.js`, so npm packages resolve in development exactly as they do in a build. Use `--watch=forever`, not `--watch`: pursc gives its watchers no terminal, and esbuild stops a watching process once stdin closes.

- **Stylesheet changes don't reload the page.** When only `.css` files change (a Tailwind watcher writing `dist/index.css`, say), the page swaps in the new stylesheets and keeps its state: open menus, form input, the scroll position and component state all survive.
- **A PureScript change reloads the page.** pursc has no hot module replacement for components, so their state starts over.

## Animations and JavaScript libraries

A library such as GSAP, or the browser's own Web Animations API, is reached through a foreign import. A good pattern is to have the import start the work and return an action that stops it. The component runs the import in `initialize` and the stop action in `finalize`, so nothing keeps running after the component is removed.

```javascript
// web/Web/Spin.js
export const spin = el => () => {
  const a = el.animate([{ transform: "rotate(0)" }, { transform: "rotate(1turn)" }], { duration: 1000, iterations: Infinity });
  return () => a.cancel();
};
```

```purescript
-- web/Web/Spin.purs (needs web-html and foldable-traversable)
foreign import spin :: HTMLElement -> Effect (Effect Unit)

data Action = Initialize | Finalize

component :: forall q i o m. MonadEffect m => H.Component q i o m
component = H.mkComponent
  { initialState: \_ -> { stop: Nothing }
  , render: \_ -> HH.div [ HP.ref (H.RefLabel "box") ] [ HH.text "spinning" ]
  , eval: H.mkEval H.defaultEval
      { initialize = Just Initialize
      , finalize = Just Finalize
      , handleAction = case _ of
          Initialize -> H.getHTMLElementRef (H.RefLabel "box") >>= traverse_ \el -> do
            stop <- H.liftEffect (spin el)
            H.modify_ _ { stop = Just stop }
          Finalize -> H.gets _.stop >>= traverse_ H.liftEffect
      }
  }
```

GSAP works the same way. Build the timelines inside `gsap.context(() => ..., el)` or `gsap.matchMedia()`, and return `() => ctx.revert()` as the stop action. A `gsap.ticker` callback is removed in that same stop action.

## Not covered yet

- **Prerendering and server rendering:** pages are rendered in the browser, so `index.html` is an empty shell until the script runs.
- **Hot module replacement:** as described above, PureScript changes reload the page.
- **References inside scripts:** an asset that only a script mentions, such as `new URL("/img/x.png")`, is not hashed. Reference it from CSS or HTML, or import it through the bundler.

## Serving the build

`Pursc.HTTP.Static` serves the built app from the same binary as the API. `spa` falls back to `index.html` for page requests, so client routes load the app.

```purescript
main = serveReply 8080 (spa "dist" (dispatch api notFound))
```

For smaller bundles, swap the esbuild line for `purs-backend-es bundle-app --main Web.Main --minify --to dist/index.js`.
