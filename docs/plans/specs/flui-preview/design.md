# flui-preview: design

- **Status:** proposed
- **Requirements:** [requirements.md](requirements.md). **Tasks:** [tasks.md](tasks.md)

## Shape

```
 #[flui::preview(matrix = M, size = (w, h))] fn card() -> impl IntoView     (application library)
        │  expands to `flui::__preview_entry!(...)`, a macro_rules of flui-app whose two
        │  definitions are chosen by any(flui_dev_reload, feature = "testing"), as
        │  `__adopter_entry!` is (crates/flui-view/src/reload.rs:202, :228)
        ▼
 PreviewEntry { path, name, group, build: fn() -> BoxedView, matrix: &'static PreviewMatrix, size }
        │  in the image's `flui_previews` section, with an empty sentinel as the adopter
        │  section has, so a library with no preview still links
        ▼
 flui_image_previews() -> &'static [PreviewEntry]          (a third export of the image)
        │  mapped by the hook with the image; images stay mapped until the process exits
        ▼
 PreviewHook (flui-preview package): wraps ImageReloadHook, keeps CodeVersion → table,
   and composes PreviewBoard, never the image's own entry
        │  the board reads the table of the version its runtime was composed or
        │  reassembled to (ADR-0394 §2), through the hook's `PreviewTables`
        ▼
 PreviewBoard: one Cell per (preview × matrix value)
   Cell = PlatformConvention ∘ MediaQuery(cell size, text scale, brightness, locales)
          ∘ Directionality ∘ wrapper ∘ cell root (Overlay, Router of one page) ∘ SizedBox(size)
          ∘ build()
        ├── window: `flui preview`, the reload of `flui run`, `--agent` as `flui run --agent`
        └── capture: `flui preview --capture`, one `Headless` tester per cell, rasterised
            through ADR-0400 §6's `Rasterize` seam, PNGs and `index.json`
```

## Options considered

1. **A scaffold application generated from a source scan, rendered by a web build.** Flutter at
   `flutter/flutter@3.50.2`: `flutter widget-preview start` scans `lib/` with the analyzer
   (`packages/flutter_tools/lib/src/widget_preview/preview_detector.dart#L287-L300`,
   `dependency_graph.dart#L60-L145`), generates a `previews()` function into a scaffold under
   `.widget_preview/` (`preview_code_generator.dart#L53-L116`, `project.dart#L437`), runs it on a
   web device only (`commands/widget_preview.dart#L612-L613`), and on an edit updates a dependency
   graph, regenerates and hot reloads (`#L508-L531`); a `pubspec` change restarts (`#L556-L560`).
   The annotation is marked unstable (`packages/flutter/lib/src/widget_previews/widget_previews.dart#L18`)
   and the architecture is open (flutter/flutter#159342). Its strengths: a preview needs no entry,
   and the scaffold is separate from the application. Its costs: the analyzer is a second front
   end that has to agree with the compiler, and the web renderer and text stack are not the
   desktop's or the device's.
2. **A renderer inside the IDE.** Compose renders previews in Android Studio through layoutlib, a
   second renderer; Live Edit patches a running app apart from it
   ([Android Developers, 2023](https://android-developers.googleblog.com/2023/07/deep-dive-into-live-edit-for-jetpack-compose-ui.html)).
   FLUI has no IDE to host one.
3. **The application's own build, reloaded in place.** Compose Hot Reload 1.0 (January 2026) runs
   the real desktop application and keeps the state that is still valid across an edit
   ([JetBrains](https://blog.jetbrains.com/kotlin/2026/01/the-journey-to-compose-hot-reload-1-0-0/));
   Xcode 16's previews link the target's own build into a preview process
   ([Apple, "Previews in Xcode"](https://developer.apple.com/documentation/swiftui/previews-in-xcode);
   its JIT linking has failed on some projects, [forum thread 764016](https://developer.apple.com/forums/thread/764016)).
4. **Chosen: option 3 on the image `flui run` already builds, its previews a table of the image,
   shown by a board that the preview's hook composes in place of the application.** ADR-0394
   builds the library as an image on each edit and adopts its elements with their `State` into the
   next. A preview table is one more table of that image:
   - discovery is the compiler's: no scan, no generated project; a bad platform name, size or text
     scale fails to compile, and a preview behind `#[cfg]` exists exactly when it is built;
   - the cells use FLUI's renderer and text stack on the host's GPU; what differs from the target
     platform is stated as a cost in the requirements;
   - an edit of a preview's body costs the image build and a reassemble with every cell's `State`
     kept; an edit that adds or removes a preview changes the crate's shape and is a restart
     (ADR-0393 §2), as an added item is in `flui run`;
   - a build without the development cfg has nothing of it.

   Rust is the lever: a section a macro fills gives an exact, typed registry, and a matrix is a
   `const` the compiler evaluates, shared by many previews as Flutter's `MultiPreview` subclasses
   are, with its errors at compile time instead of `transform()` at run time.

The gallery's stories (ADR-0409) are pages of an example that a test holds to the catalog; a
preview is the application author's. Both are `fn() -> BoxedView` with a name. FP2 builds the
board's cell so a gallery story can be shown by it later; the gallery is not changed here.

## The macro and the table

- `#[flui::preview]` takes a free function or a non-generic associated function with no
  parameter and returns `impl IntoView`; `matrix`, `size`, `name` and `group` are optional. A
  matrix is a `PreviewMatrix`, built by `const fn` builders: `platforms(&[TargetPlatform])`,
  `wrap(&[Wrapper])` (a name and a `fn(BoxedView) -> BoxedView`), `text_scale(&[f32])`,
  `directions(&[TextDirection])`, `brightness(&[Brightness])`, `locales(&[Locale])`. A builder
  panics in `const` evaluation on a non-finite or non-positive scale, so the error is a compile
  error. Without a matrix a preview has one cell: the host's convention, scale 1.0, left to right.
- `size` is two finite positive logical pixels, default `(400, 300)`; an unbounded size is not
  offered, since a cell and a PNG need one.
- The attribute expands to the function, unchanged, and `flui::__preview_entry!`. Under
  `any(flui_dev_reload, feature = "testing")` on Linux, macOS and Windows that macro writes the
  `static` entry into `flui_previews` (Windows: `.flui_pv$a`, `$m`, `$z`, as the adopter section's
  `.flui_ad$…`); otherwise it writes `const _: fn() -> _ = <path>;`, which uses the function so a
  release build has no `dead_code` warning and no code. The cfg is evaluated in flui-app alone,
  as ADR-0394 §1 does for the exports. A crate that forbids `unsafe_code` refuses the entry under
  the cfg, as it refuses adopters.
- `PreviewEntry` and `PreviewMatrix` are `#[non_exhaustive]` and built only through `const fn`
  constructors the macro calls. `__image_exports!` gains `flui_image_previews`; `flui::previews!()`
  writes the three exports for a library without `#[flui::main]`, whose entry reports that the
  library has no application.
- A table read with two entries of one path refuses both, as the adopter table refuses a name
  twice (ADR-0394 §2), and the board shows the refusal.

## The hook and the board

`packages/flui-preview`, an official package on `flui-sdk` (ADR-0088), added to ADR-0088's list,
`docs/crates.md` and `the_dylib_of_every_official_package_fits_a_windows_dll`.

- `PreviewHook` wraps `flui-hot-reload`'s `ImageReloadHook`: it forwards every call and keeps
  `PreviewTables`, a map from the `CodeVersion` of each image it mapped to that image's table,
  filled when the image is mapped. Its `run_entry` hands over an `Application` whose root is a
  `PreviewBoard` instead of running the image's entry, at the start and at every restart.
- The board's root reads the version its runtime was composed or reassembled to (ADR-0394 §2) and
  the table of that version from `PreviewTables`, so a frame between a mapping and its reassemble
  shows the old version's cells and never pairs one version's `build` with another's elements.
  FP3 adds the read of a runtime's version where views can reach it, if none exists.
- The board's filter, selected cell and scroll position live in `PreviewHook`, outside the
  runtime, so a restart composes a new board with them.
- A cell is a `StatelessView` whose `build` calls the preview's `build()`, as a parent calls a
  composition function: state belongs to the views the preview returns, and a preview that
  creates a signal in its body breaks ADR-0074's guard as any `build` would. Its key is the
  preview's path and the index of each matrix value. A cell can be reset by hand, which gives it a
  new key.
- A cell's stack is in the diagram. Its root is an `Overlay` and a `Router` of one page, so a
  dialog or menu (`PageHandle::push_popup`, ADR-0330) and `Router::of` resolve inside the cell,
  under the cell's convention, direction and media query. `MediaQuery` carries the cell's size,
  not the window's.
- A `build` panic is the runtime's error view in that cell (ADR-0287). A panic in another hook,
  in layout or in paint follows the runtime's rule for the frame, which drops it for every cell:
  the board then shows the failure and the cell that raised it, read from the window's log where
  that journal exists (#3519).

## The hosts

- **Window.** `flui preview` builds the image as `flui run` does and writes a launcher whose
  `main` passes `PreviewHook` to `flui::app::__entry::launch`. `--agent` serves its window as
  `flui run --agent` does.
- **Capture.** `flui preview --capture <dir>` builds the image and runs a launcher in capture mode:
  for each cell, a `Headless` tester over the cell view at the cell's size (separate hosts, as
  "Current forms" asks for presentations that settle apart), `settle`, or `freeze_at` for a cell
  whose animation repeats, then the layer tree rasterised through ADR-0400 §6's `Rasterize`
  (`flui-engine`'s `testing` feature), written as `<group>/<preview>/<values>.png`. The launcher in
  this mode links `flui-testing` and the engine's `testing` feature; it is a development binary
  the tool writes, not a dependency of `flui-cli`. `index.json` records each cell's matrix values,
  size, file, the adapter and whether it is the canonical one, and the failure of a cell that did
  not settle or panicked.

## What it does not change

`flui-hot-reload`'s image pipeline and the reload tiers are used through `PreviewHook`; the agent
protocol is used as it is. The new rule is the image's third export and its section, recorded by
the ADR of FP1.
