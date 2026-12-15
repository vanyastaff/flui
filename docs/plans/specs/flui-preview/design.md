# flui-preview: design

- **Status:** proposed; read in two rounds (three design lenses, then a judge), whose findings this
  text answers
- **Requirements:** [requirements.md](requirements.md). **Tasks:** [tasks.md](tasks.md)

## Shape

```
 #[flui::preview(matrix = M, size = (w, h))] fn card() -> impl IntoView     (application library)
        │  expands to `flui::__preview_entry!(...)`, a macro_rules of flui-app whose two
        │  definitions are chosen by any(flui_dev_reload, feature = "testing"), as
        │  `__adopter_entry!` is (crates/flui-view/src/reload.rs:202, :228)
        ▼
 PreviewEntry (#[repr(C)], Option fields, NONE)  in the image's `flui_previews` section,
        │  with the NONE sentinel the adopter section has, so a library with no preview links
        ▼
 flui_image_previews() -> &'static [PreviewEntry]          (a third export of the image)
        │  resolved by flui-hot-reload's MappedImage with the entry and the adopters
        ▼
 ImageReloadHook::composing(compose)   (flui-hot-reload): at the start and at each restart it
        │  maps the image and calls the launcher's `compose` instead of the image's entry;
        │  its `PreviewSource` answers the table of the version last composed or reassembled
        ▼
 the launcher's compose (written by `flui preview`): Application::new(PreviewBoard::new(source)).run()
        ▼
 PreviewBoard (packages/flui-preview, on flui-sdk): a board Router of one page; per cell
   RepaintBoundary ∘ SizedBox(size) ∘ PlatformConvention ∘ MediaQuery(cell size, text scale,
   brightness) ∘ Directionality ∘ Overlay ∘ wrapper ∘ build()
        ├── window: `flui preview`, the reload of `flui run`, `--agent` as `flui run --agent`
        └── capture: `flui preview --capture`, one `Headless` tester per cell, rasterised
            through ADR-0400 §6's `Rasterize` seam (`Settled::screenshot`), PNGs and `index.json`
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
   shown by a board the launcher composes in place of the application.** ADR-0394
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

- `#[flui::preview]` takes a free function with no parameter and no generics that returns
  `impl IntoView`; on an associated function it is a compile error (an attribute there cannot
  emit a `static` that names `Self`). `matrix`, `size`, `name` and `group` are optional.
- A matrix is a `PreviewMatrix`, built by `const fn` builders: `platforms(&[TargetPlatform])`,
  `wrap(&[Wrapper])` (a name and a `fn(BoxedView) -> BoxedView`), `text_scale(&[f32])`,
  `directions(&[TextDirection])`, `brightness(&[Brightness])`. A builder panics in `const`
  evaluation on a non-finite or non-positive scale, so the error is a compile error. A locale is
  not an axis: `Locale` is parsed at run time and a component reads it from `Localizations`, so a
  wrapper gives it. Without a matrix a preview has one cell: the host's convention
  (`PlatformConvention::of` above the board), scale 1.0, left to right.
- `size` is `PreviewSize::new(w, h)`, two finite positive logical pixels checked in `const`,
  default `(400, 300)`; an unbounded size is not offered, since a cell and a PNG need one.
- The attribute expands to the function, unchanged, and `flui::__preview_entry!`. Under
  `any(flui_dev_reload, feature = "testing")` on Linux, macOS and Windows that macro writes the
  `static` entry into `flui_previews` (Windows: `.flui_pv$a`, `$m`, `$z`, as the adopter section's
  `.flui_ad$…`); otherwise it writes
  `const _: () = { let _ = <path>; let _ = &<matrix>; let _ = PreviewSize::new(w, h); };`, which
  uses the function and the matrix, so a release build has no `dead_code` warning and no preview
  code, and still checks the size and the scales. The cfg is evaluated in flui-app alone, as
  ADR-0394 §1 does for the exports. A crate that forbids `unsafe_code` refuses the entry under the
  cfg, as it refuses adopters.
- `PreviewEntry` is `#[repr(C)]` with `Option` fields and a `NONE`, as `AdopterEntry` is
  (`crates/flui-view/src/dev_reload/adopter_table.rs`), so the sentinel and a linker's zero
  padding read as no entry. It lives in `flui-view::dev_reload` beside `AdopterEntry`, with
  `PreviewMatrix`, `Wrapper`, `PreviewSize` and `PreviewSource`; all are `#[non_exhaustive]` and
  built through `const fn` constructors.
- `__image_exports!` gains `flui_image_previews`. `flui::previews!()` writes the three exports for
  a library without `#[flui::main]`, under `cfg(flui_dev_image)`, which only the image's root
  crate is given, so a path dependency that also writes it adds no second symbol.
- A table with two entries of one path refuses both, as the adopter table refuses a name twice
  (ADR-0394 §2), and the board shows the refusal in place of their cells.

## The hook

`flui-hot-reload` changes, and the ADR of FP1 records it:

- `MappedImage` resolves `flui_image_previews` beside `flui_image_entry` and
  `flui_image_adopters`; an image without it has an empty table.
- `ImageReloadHook::composing(compose: fn())` makes a hook whose `run_entry` maps the image and
  calls `compose` instead of the image's entry, at the start and at every restart. `compose` is
  the launcher's, so `Application::run` is called by the launcher's code, the one hand-over there
  is (`crates/flui-app/src/app/launch.rs`).
- `ImageReloadHook::preview_source()` returns a `PreviewSource`, a cheap handle that answers the
  table of the version the runtime was last composed or reassembled to: the hook records that
  version where the loop tells it, in `run_entry` and in `image_code(version)`, which the loop
  calls at each reassemble (`crates/flui-view/src/dev_reload.rs:392`). A frame between a mapping
  and its reassemble reads the old version's table, so one version's `build` never meets another's
  elements (ADR-0394 §2).
- The board's filter, selection and scroll position are kept by the hook beside the version, so a
  restart composes a new board with them.

## The board

`packages/flui-preview`, an official package on `flui-sdk` (ADR-0088), added to ADR-0088's list,
`docs/crates.md` and `the_dylib_of_every_official_package_fits_a_windows_dll`. It names
`PreviewSource` from `flui-view` through the SDK and no other package.

- The board is a Router of one page that holds a grid of cells; the window's URL owner is the
  board's, and a cell holds no Router of its own.
- A cell is a `StatelessView` whose `build` calls the preview's `build()`, as a parent calls a
  composition function: state belongs to the views the preview returns, and a preview that
  creates a signal in its body breaks ADR-0074's guard as any `build` would. Its key is the
  preview's path and the index of each matrix value. A cell can be reset by hand, which gives it a
  new key.
- A cell's stack is in the diagram. `SizedBox` is above the cell's `Overlay`, so a dialog or menu
  a cell opens (`PageHandle::push_popup`, ADR-0330) is laid out within the cell, under its
  convention, direction and media query, and `MediaQuery` carries the cell's size, not the
  window's. `Router::<R>::of` for the application's own route type `R` finds no router in a cell,
  as it finds none in any subtree without one: a component that needs it gets it from a wrapper.
- Each cell is behind a `RepaintBoundary`. A reassemble marks every element dirty
  (`crates/flui-view/src/owner/mark_every_element.rs`), so every cell builds once; layout and
  paint reach only the cells whose output changed.
- A `build` panic is the runtime's error view in that cell (ADR-0287). A panic in another hook, in
  layout or in paint follows the runtime's rule for the frame, which drops it for the whole board;
  the window keeps its last frame, and the failure is reported as for any application.

## The hosts

- **Window.** `flui preview` builds the image as `flui run` does and writes a launcher whose
  `main` passes `ImageReloadHook::composing(compose)` to `flui::app::__entry::launch`, and whose
  `compose` runs `Application::new(PreviewBoard::new(source))`. `--agent` serves its window as
  `flui run --agent` does.
- **Capture.** `flui preview --capture <dir>` builds the image and runs the launcher in capture
  mode: for each cell, a `Headless` tester over the cell view at the cell's size (separate hosts,
  as "Current forms" asks for presentations that settle apart), `settle`, or `freeze_at` for a
  cell whose animation repeats, then the layer tree rasterised through ADR-0400 §6's `Rasterize`
  and written as `<group>/<preview>/<values>.png`. That seam is not on `main` yet
  (`docs/gaps.md`, ADR-0400 §6), so FP4 waits for the testing-platform task that builds it. The
  launcher in this mode links `flui-testing` and the engine's `testing` feature, and the
  development dylib is built with them; it is a binary the tool writes, not a dependency of
  `flui-cli`. `index.json` records each cell's matrix values, size, file, the adapter and whether
  it is the canonical one, and the failure of a cell that did not settle or panicked.

## What it changes outside the package

`flui-view::dev_reload` (the entry, the matrix and the source), `flui-app`'s `__image_exports!`
and `__preview_entry!`, `flui-macros` (the attribute), and `flui-hot-reload`'s `MappedImage` and
`ImageReloadHook`, recorded by the ADR of FP1. The reload tiers and the agent protocol are used
as they are.
