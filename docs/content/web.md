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
    dev:                    # run beside pursc serve
      - tailwindcss -i web/index.css -o dist/index.css --watch
    build:                  # run after pursc build --web
      - esbuild output/pursc-web.js --bundle --minify --outfile=dist/index.js
      - tailwindcss -i web/index.css -o dist/index.css --minify
```

- **`main`** is the module whose `main` starts the app.
- **`public`** is served as-is in development and copied into `out` by a build.
- **`dev` and `build`** are your commands, run from `node_modules/.bin`.
- **`api`** names the native program that answers requests the dev server has no file for.

## Development

`pursc serve` recompiles on save and reloads the page. With `api` set, each rebuild also restarts the run main and forwards requests that match no file to it, so the page and its API share one origin.

## Serving the build

`Pursc.HTTP.Static` serves the built app from the same binary as the API. `spa` falls back to `index.html` for page requests, so client routes load the app.

```purescript
main = serveReply 8080 (spa "dist" (dispatch api notFound))
```

For smaller bundles, swap the esbuild line for `purs-backend-es bundle-app --main Web.Main --minify --to dist/index.js`.
