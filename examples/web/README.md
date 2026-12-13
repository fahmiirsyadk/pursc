# web

A Halogen counter styled with Tailwind, sharing `src/Greeting.purs` between the native program in `src/` and the browser app in `web/`.

```bash
pursc init --example web my-app && cd my-app
npm install          # esbuild and the Tailwind CLI, run by web.dev and web.build in spago.yaml
pursc serve          # http://127.0.0.1:8000, rebuilt and reloaded on save
pursc build --web    # bundles into dist/ with content-hashed names (web.hash)
pursc run            # the native side
```
