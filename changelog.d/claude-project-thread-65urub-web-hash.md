### Changed

- `flui build web` puts the code the page loads (`app.js`, `app_bg.wasm`, `flui.js`, `flui.css` and the module's snippets) under `pkg/<hash>/`, named by the hash of its content, and removes the bundles of earlier builds. A server can cache everything under `pkg/` for good and revalidate only `index.html`, so a deployment never serves a new page with an old module. A project's page template keeps its `{{flui_module}}` and `{{flui_stylesheet}}` placeholders, which now name the bundle.
