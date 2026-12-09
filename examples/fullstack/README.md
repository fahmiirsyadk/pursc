# fullstack

The `web` example's counter, counting through a typed API. `src/Api.purs` defines `POST /api/click` once: `src/Main.purs` serves it with `Pursc.HTTP.Routes.handle`, and the page in `web/` calls it with `Pursc.HTTP.Api.call`, so changing the endpoint breaks whichever side disagrees at compile time.

```bash
pursc init --example fullstack my-app && cd my-app
npm install
pursc serve                            # page on :8000; the API is rebuilt, restarted and proxied (web.api)
pursc build --web                      # dist/
pursc build --release --embed dist     # bin/Main serves the API and dist/ from one file
```
