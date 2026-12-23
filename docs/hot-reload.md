[← Architecture](architecture.md) · [Back to README](../README.md) · [Crates](crates.md)

# Hot Reload

FLUI targets **hot reload** (state preserved, `build()` re-run). The runtime hook is
[ADR-0311](adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md); new code reaches
an application as an image the element tree adopts
([ADR-0394](adr/ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md)), and
`flui run` chooses how each edit applies from its shape
([ADR-0393](adr/ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)).
The code patcher Subsecond was rejected
([ADR-0094](adr/ADR-0094-hot-reload-through-subsecond.md)). Scene plugins reload by `dlopen`
beside it; the plugin boundary's invariants are in
[`packages/flui-hot-reload/ARCHITECTURE.md`](../packages/flui-hot-reload/ARCHITECTURE.md).

## Target vs today

| Capability | FLUI today | FLUI target |
|------------|------------|-------------|
| Reload with `State` kept | On Linux, macOS and Windows: `flui run` reloads the library of an application whose `#[flui::main]` sits in it as images | The same on the iOS Simulator (ADR-0394 §6); on Android and the web, see [gaps](gaps.md#no-widget-hot-reload-on-android-and-the-web) |
| Restart (state lost, window kept) | On Linux, macOS and Windows: an edit that changes the library's shape restarts the application in the process | The loop retires the application and runs the entry again in the same window (ADR-0393) |
| Process restart | Every other edit, every other desktop application, and `flui run` on Android | none |
| Scene plugin reload | Yes | Keep for GPU demos |

**Critical insight:** state must live in the process that keeps running (the element tree), not in
the code that is replaced.

## Getting a hot-reload project

```bash
flui create my-app
cd my-app
flui run
```

`flui create` writes an application whose `#[flui::main]` function sits in its library, and nothing
in the project exists for reload. `flui run` on a desktop builds the development dylib, which holds
every crate but the application's, and a launcher once, then an image of the library, and starts the
launcher on it. Edit `src/lib.rs` and save:

- an edit of bodies builds a new image, and the running application adopts its elements into the
  new code with their `State` kept (a reassemble);
- an edit that changes a layout the running code depends on restarts the application in the same
  process and window, with `State` reset;
- an edit of the manifest, the lock file, the build script, a `.cargo` configuration or a crate
  outside the library's sources builds the dylib again and replaces the process.

The image of a library edit runs the library's compile that cargo ran for the first image again,
without cargo's check of the rest of the graph; a package with a build script and a project that
names a rustc wrapper of its own build every image through cargo, and `FLUI_RUN_IMAGES=0` turns
images off, so every edit replaces the process. The run reports
each outcome, and names the views a reassemble left on the old code with a restart offered (`R`).
What a reassemble cannot carry (a closure a kept value captured, a trait object of the old code, a
generic view type no parent hands a view) is in ADR-0394's Consequences.

### What a reload cannot keep

A restart retires the application, which drops every `State`, and runs the `#[flui::main]`
function again in the same process (ADR-0393 §4). The book's
[first window](../book/src/tutorial/first-app.md#what-a-reload-keeps) shows the first two cases
with compiled examples:

- **Process-global state set in the entry.** Every dependency outside the reloadable crates (the
  library and the workspace members it depends on by path, whose statics start over with each
  image) is in the development dylib, which stays mapped for the whole run, so a global the first
  run set there is still set when the entry runs again. A call that refuses a second set, such as
  a `TcpListener::bind(…).expect(…)` whose listener outlives the application, panics in the
  entry: the restart reports "its entry panicked", and `flui run` replaces the process for that
  edit and for each later one that restarts. The launcher installs FLUI's log subscriber before
  the first image's entry runs (`launch` in `flui-app`'s `__entry`), so an entry's
  `tracing_subscriber::fmt().init()` panics on the first run, and the launcher exits with no
  application; `try_init` keeps FLUI's subscriber. A resource a `State` holds is dropped before
  the entry runs again.
- **Futures.** The body of an `async fn`, an `async` block or an `async` closure is in the shape
  (ADR-0393 §2), since its future's layout is what it holds across an `.await`: an edit of it
  restarts, so a future a `State` holds unboxed never meets code that lays it out differently
  (ADR-0394 §3). A future already running keeps the code of the image that made it until a
  restart, and the run names the changed bodies it calls when it was written where the run
  follows calls (ADR-0394 §4).
- **The author's build.** The dylib, the launcher and every image build in `flui-dev/target`
  under the project's target directory, for the host triple, with `--cfg flui_dev_reload` after
  the author's rustflags, so they share no artifact with the author's `cargo build`, and no edit
  rebuilds its `debug` directory. A run that reloads by process restart (`FLUI_RUN_IMAGES=0`, a
  library without `#[flui::main]` or that no crate can link, a dylib that cannot be built, a host
  other than Linux, macOS or Windows) runs `cargo build` beside the app on each edit instead.

A release build has none of this: `flui build --release` and `cargo build --release` link the
library into the binary, with no dylib, launcher or image.

### Staging: why each image has a path of its own

`flui run` does not map the image cargo wrote. It stages each build under its content, in a
directory of the run's own, and names it in the build manifest beside it
(`flui_hot_reload::BuildManifest`) with the version its edit was placed at. The launcher starts from
copies of the launcher and the dylib staged together.

A path that changes with the content is what makes an in-process reload actually reload: **macOS's
dyld is a deferred-unmap runtime**, so re-opening the *same* path can serve the retained, stale
image. An identical rebuild reuses the staged file untouched, never rewriting a library the process
may still have mapped, and a process never unmaps an image (ADR-0111), so only a process restart
lets the copies of the images before go. The same scheme avoids the Windows lock on cargo's output:
the process loads the copy, so the next build can overwrite the original.

### Projects of the former worker template

A project the removed `flui create --hot-reload` wrote (host, worker and types crates, and a
`[hot_reload]` section in `flui.toml`) no longer builds: `flui-hot-reload` has no worker hook for
its host to install, and a `flui` command that reads `flui.toml` refuses one that holds `[hot_reload]`
(ADR-0394 §7). Move such a project to one crate, as `flui create` writes one:

1. Delete the `[hot_reload]` section of `flui.toml`.
2. Move the worker crate's views and the types crate into the host crate.
3. In place of the worker's `hot_reload_worker!`, put `#[flui::main]` on a `run` function in the
   crate's `src/lib.rs`, and call it from `src/main.rs`.

`flui run` then reloads that library as images.

## Two-Layer Model (build orchestration)

```text
┌─────────────────────────────────────────────────────────────────────┐
│  Layer 1 — Build orchestration (dev-time)                           │
│  SourceWatcher  →  cargo build / ndk build  →  artifact on disk     │
│  Crate: flui-cli (`watch.rs`, `build/`)                             │
└───────────────────────────────┬─────────────────────────────────────┘
                                │ .so / .dll / binary updated
┌───────────────────────────────▼─────────────────────────────────────┐
│  Layer 2 — Artifact reload (runtime, native only)                   │
│  HotReloadDriver  →  mtime poll  →  dlopen reload  →  new Scene     │
│  Crate: flui-hot-reload (always on non-wasm targets)                │
└─────────────────────────────────────────────────────────────────────┘
```

| Layer | Trigger | Action | State preserved |
|-------|---------|--------|-----------------|
| 1 | Source file change (`notify`) | Rebuild artifact | N/A (build step) |
| 2 | Artifact mtime change | `unload` → `dlopen` → `build_scene()` | No (the plugin builds its widget tree from scratch) |

**Rule:** layer 1 never reloads code directly. It only produces a new artifact. Layer 2 never watches `src/` — it only watches the plugin path on disk.

## Reload Strategies

Changes reach the running app in one of these ways:

| Strategy | Command / setup | Layer 1 | Layer 2 | Host process |
|----------|-----------------|---------|---------|--------------|
| `Image` | `flui run` on a desktop, the library holding `#[flui::main]` | watch the package → the image's compile → stage it, name it in the manifest | the launcher maps the image, reassembles or restarts in the process | kept alive |
| `ProcessRestart` | `flui run` otherwise, and an edit no image carries | watch `src/` → `cargo build` beside the running app → kill + respawn once it succeeds | none | restarted |
| `PluginDylib` | `FLUI_SCENE_PLUGIN=…` + host loop | manual / `cargo watch` | `HotReloadDriver::poll()` | kept alive |
| `BuildAndDeploy` | `flui run --scene` (Android) | watch scene `src/` → ndk build → `adb push` | host polls mtime on device | kept alive |
| `None` | `flui run --release`, WASM | — | — | — |

The environment variables `flui run` sets live in `flui_hot_reload::env`; the
source debounce is `flui run`'s (`crates/flui-cli/src/watch.rs`).

## Host / Plugin Split

A scene plugin follows the standard Rust hot-reload pattern (the host owns persistent state, the
plugin is reloadable):

```text
┌──────────────── Host (binary) ─────────────────┐
│  Window, GPU renderer, event loop              │
│  HotReloadDriver::poll() each frame            │
│  ScenePlugin::load / unload / build_scene      │
└────────────────────┬───────────────────────────┘
                     │ FFI (extern "C")
┌────────────────────▼───────────────────────────┐
│  Plugin (cdylib)                               │
│  scene_plugin!(fn)  or  app_plugin!(Widget)    │
│  flui_scene_build / flui_app_build             │
└────────────────────────────────────────────────┘
```

### Scene plugin (low-level)

Build a `Scene` directly — best for GPU demos and custom painters.

```rust
// examples/desktop_scene/src/lib.rs
fn my_scene(width: f32, height: f32) -> Scene { /* ... */ }
scene_plugin!(my_scene);
```

### App plugin (high-level, `app-plugin` feature)

Runs Build → Layout → Paint inside the `.so` via `PluginPipeline`. A reload builds the plugin's widget tree from scratch and keeps no `State`.

## Crate Map

| Crate | Responsibility |
|-------|----------------|
| **`flui-hot-reload`** | Runtime half, linked by the app: `DynLib`, `ScenePlugin`, `HotReloadDriver`, and the `DevReloadHook`s a host installs with `AppConfig::dev_reload`: `ImageReloadHook`, which the development launcher installs, and `ScenePluginHook` |
| **`flui-cli`** | Dev-machine half: the `SourceWatcher` (`src/watch.rs`), the build pipeline (`src/build/`, once `flui-build`), `flui run`, `flui run --scene` |

Do **not** add a second file-watcher implementation. Extend `flui-cli`'s `watch::SourceWatcher`. The env-var name the CLI sets (`FLUI_HOT_RELOAD`) is duplicated from `flui_hot_reload::env` and pinned by a test in `commands/run.rs`.

## Desktop Plugin Workflow

Terminal 1 — build plugin on change:

```bash
cargo watch -w examples/desktop_scene -x "build -p flui-desktop-scene"
```

Terminal 2 — run the host, a FLUI application that installs `ScenePluginHook` through `AppConfig::dev_reload`:

```bash
# Loads target/debug/libflui_scene.so (.dylib on macOS, flui_scene.dll on
# Windows); FLUI_SCENE_PLUGIN names another path.
cargo run -p flui-hot-reload --features host-hook --example scene_render
```

The hook checks the library for an update each frame; when it changes, the host reloads it without restarting and draws the new plugin's scene in place of the widget tree. Until a plugin is loaded, the window shows a view that says what to build. A desktop application with this hook draws its windows on the thread that runs its widgets, also where they are otherwise drawn on a thread of their own (Wayland and Windows): the plugin lends its scene for one call.

> **Windows note:** stop the host before rebuilding if the linker cannot overwrite a locked DLL. On Unix, `RTLD_LOCAL` avoids symbol collisions across reloads.

## Android Scene Workflow

```bash
flui run --scene --scene-crate <scene-crate> --package com.example.app --target arm64-v8a
```

1. CLI watches scene crate `src/` (layer 1).
2. On change: `cargo ndk build` + `adb push` to device.
3. Android host polls plugin mtime (layer 2) and reloads in-process.

## WASM / Web

WASM has no `dlopen`. `flui run --device browser:<browser>` serves the wasm32 build and reloads the open page on every rebuild (`r` rebuilds by hand); nothing reloads at runtime.

## iOS

`flui run` on the iOS Simulator builds, installs and launches the application once: an edit does not reach it until the Simulator loads images (ADR-0394 §6, a row of [`platform-parity.md`](platform-parity.md)). The iOS runner polls a `DevReloadHook` the application installs as every native runner does (`run_app` → `bootstrap_ios`), so a scene plugin's hook draws there; a production App Store build has no mutable library to load.

One iOS-specific requirement is structural rather than a platform limit. A plugin `cdylib` statically links its own `flui-painting` while never linking `flui-engine`. iOS exposes no system font to a fontdb scan, so a plugin that shaped on host fonts alone would have no face. Every `FontCollection` holds the embedded `Roboto-Regular` with `bundled-fonts`, and the plugin's pipeline shapes on a bundled-only collection (ADR-0416 §3), so every image linking the shaper renders text without the engine and without a host scan.

## Integrating Into a Custom Host

Minimal frame-loop integration:

```rust
use flui_hot_reload::{HotReloadDriver, env};

let plugin_path = std::env::var(env::SCENE_PLUGIN).ok();
let mut driver = plugin_path.map(|p| HotReloadDriver::new(p));

// each frame:
if let Some(ref mut d) = driver {
    d.poll();
    // SAFETY: the renderer keeps no clone of a scene payload past this frame;
    // the scene itself borrows the driver, so `poll` cannot unload it first.
    match unsafe { d.build_scene(width, height) } {
        Some(scene) => renderer.render_scene(&scene)?,
        None => renderer.render_scene(&fallback_scene(width, height))?,
    }
}
```

A `flui-app` application writes no such loop: it installs `ScenePluginHook` with `AppConfig::dev_reload`, and every native runner draws the plugin's scene in its windows (ADR-0391).

## Design Constraints

- **Immediate-mode friendly:** scene plugins rebuild each frame path — code changes show up on next reload without stale retained state.
- **Sanctioned `dyn` boundary:** `flui_hot_reload::DynLib` is the only approved dynamic loading surface.
- **No WASM layer 2:** `HotReloadDriver` is `#[cfg(not(target_arch = "wasm32"))]`.
- **Dev-only:** an image exists only under `flui run`: a release build links the library into the binary, and a scene plugin is loaded only by a host that installs its hook.
- **Statics start over:** each image links its own copy of every `static` and `thread_local!` the reloadable crate declares, so each reload starts them over. `flui run` warns once for each `static` item and each one a `thread_local!` or `lazy_static!` declares. The warning reads the sources, not the build: a static another macro expands to is not seen, and one under `#[cfg(test)]` or in a file no `mod` reaches is named too (ADR-0394 §5).

## See Also

- [`packages/flui-hot-reload`](../packages/flui-hot-reload/src/lib.rs) — API and module docs
- [`packages/flui-hot-reload/examples/scene_render.rs`](../packages/flui-hot-reload/examples/scene_render.rs) — reference host integration
- [`examples/desktop_scene`](../examples/desktop_scene/) — reference plugin crate
- [Architecture](architecture.md) — workspace tiers (hot-reload sits in pkg, an official package under packages/ on `flui-sdk` alone per ADR-0088 and ADR-0311 §6)
