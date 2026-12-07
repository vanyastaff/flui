# flui-preview: design

- **Status:** proposed
- **Requirements:** [requirements.md](requirements.md). **Tasks:** [tasks.md](tasks.md)

## Shape

```
 #[flui::preview(...)] fn card() -> impl IntoView        (application library)
        │  expands, under cfg(flui_dev_reload) only, to
        ▼
 PreviewEntry { name, module, build: fn() -> BoxedView, matrix: &'static PreviewMatrix }
        │  in the image's `flui_previews` link section, beside its adopter table (ADR-0394 §2)
        ▼
 flui_image_previews() -> &'static [PreviewEntry]          (an export of the image)
        │  read by the preview launcher `flui preview` writes, after each image it loads
        ▼
 PreviewBoard (a view of the `flui-preview` package)
   one Cell per (preview × platform × wrapper × text scale × direction), each:
   PlatformConvention ∘ wrapper ∘ MediaQuery(text scale) ∘ Directionality ∘ Constrain(size) ∘ build()
        │
        ├── window host: a native window, the image reload of `flui run` (reassemble keeps State)
        └── headless host: `Headless` + `capture.rendered` per cell, PNGs and an index, then exit
```

## Options considered

1. **A scaffold application generated from a source scan, rendered by a web build.** Flutter's
   form at `flutter/flutter@3.50.2`: `flutter widget-preview start` scans `lib/` with the analyzer
   (`packages/flutter_tools/lib/src/widget_preview/preview_detector.dart#L287-L300`,
   `dependency_graph.dart#L60-L145`), generates a `previews()` function into a scaffold project
   under `.widget_preview/` (`preview_code_generator.dart#L53-L116`, `project.dart#L437`) and runs
   it on a web device only (`commands/widget_preview.dart#L612-L613`); an edit updates a
   dependency graph, regenerates and hot reloads (`#L508-L531`). The annotation is marked
   unstable (`packages/flutter/lib/src/widget_previews/widget_previews.dart#L18`), and the
   architecture is still open (flutter/flutter#159342). The preview is not the application's
   pipeline: a platform view, a native plugin or a shader that differs on the web differs in the
   preview, and the scan is a second compiler front end that has to agree with the real one.
2. **A renderer inside the IDE.** Compose's preview renders in Android Studio's JVM through
   layoutlib, apart from the device, and Live Edit is a separate feature that patches a running
   app ([Android Developers, 2023](https://android-developers.googleblog.com/2023/07/deep-dive-into-live-edit-for-jetpack-compose-ui.html)).
   Two renderers disagree for the same reason as option 1, and FLUI has no IDE of its own.
3. **The application's own build, linked into a preview host.** Xcode 16's previews build the
   target once and link the changed code into a preview process instead of building a separate
   preview product ([Apple, "Previews in Xcode"](https://developer.apple.com/documentation/swiftui/previews-in-xcode);
   its JIT linking is new and has failed on some projects, [forum thread 764016](https://developer.apple.com/forums/thread/764016)).
4. **Chosen: the image `flui run` already builds, its previews in a link section, shown by a board
   on FLUI's own pipeline, in a window or headless.** FLUI has option 3's mechanism already
   (ADR-0394): the library is a `cdylib` image linked against the one development dylib, staged
   on each edit, and its elements are adopted by the next image with their `State`. A preview is
   one more table of that image, so:
   - discovery is the compiler's: no scan, no generated project, a typo in an axis fails to
     compile, and a preview behind `#[cfg]` is found exactly when it is built;
   - the cells run the real pipeline (wgpu, the platform's text stack, the application's
     plugins) on the desktop host;
   - an edit costs the image's build plus a reassemble, the same as `flui run`, with each cell's
     `State` kept, where Flutter's preview restarts on a `pubspec` change and reloads otherwise;
   - nothing reaches a release build: the macro expands to nothing without `cfg(flui_dev_reload)`.

   Rust is the lever: a link section filled by a macro gives an exact, typed registry, and the
   matrix is a `const` the compiler checks, where Dart needs an analyzer pass and runtime checks.

## The macro

`#[flui::preview]` on a free function or an associated function with no parameter that returns
`impl IntoView`. Axes, each a list:

| Axis | Values | Default |
|--|--|--|
| `platforms` | `TargetPlatform` variants by name | the project's `[preview]` table in `flui.toml`, else the host's |
| `wrap` | paths of `fn(BoxedView) -> BoxedView` (a theme, a locale, a provider) | none |
| `text_scale` | `f32` literals, each finite and > 0 | `[1.0]` |
| `direction` | `Ltr`, `Rtl` | `[Ltr]` |
| `size` | `(width, height)` in logical pixels, or `unbounded` | `(400, 300)` |
| `name`, `group` | string literals | the function's path |

The expansion is a `static` `PreviewEntry` in the `flui_previews` section (`flui-view::reload`,
written as `__adopter_entry!` writes the adopter section, on Linux, macOS and Windows) and the
check that the function is a `fn() -> impl IntoView`. Outside `cfg(flui_dev_reload)` the item is
left as written and the attribute adds nothing. `#[flui::main]`'s `__image_exports!` gains
`flui_image_previews`, beside `flui_image_adopters`.

## The board

`packages/flui-preview` (an official package on `flui-sdk`, as `flui-hot-reload` is, ADR-0088)
holds `PreviewBoard`, a view over a `&'static [PreviewEntry]`:

- a cell is the preview's `build()` under the axes' views, each a widget FLUI already has
  (`PlatformConvention`, `MediaQuery` with the text scale, `Directionality`, a constraint box);
- a cell's key is `(preview path, axis values)`, so a reassemble keeps each cell's element and
  `State`, and a preview added or removed by an edit adds or removes only its cells;
- a cell's build panics into its own error view (the runtime's containment, ADR-0287), and the
  board shows the failure from the window's log (`log.journal`, #3519) under the cell;
- a filter by name and group, and a single-cell view that gives the cell the whole window.

## The hosts

- **Window.** `flui preview` writes a launcher as `flui run` does (ADR-0096 §3), whose entry
  mounts `PreviewBoard` over the image's `flui_image_previews()`; the reload hook re-reads the
  table after each image is loaded and the board rebuilds with it. `--agent` serves the window as
  `flui run --agent` does, so `flui mcp` reads and acts on cells.
- **Headless.** `flui preview --capture <dir>` builds the image, mounts the board in `Headless`
  with one presentation per cell sized to the cell, pumps until settled (ADR-0400), takes
  `capture.rendered` of each presentation and writes `<group>/<preview>/<axes>.png` and
  `index.json`, then exits with the number of cells that failed.

## What it does not change

The image pipeline, the reload tiers and the agent protocol are used as they are. The one
protocol addition is a read of the preview table (`preview.list`, named by ADR-0403), served by
the board's host.
