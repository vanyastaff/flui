[← Architecture](architecture.md) · [Back to README](../README.md) · [Crates](crates.md)

# Hot Reload

FLUI targets **hot reload** (state preserved, `build()` re-run). The operational two-layer model below is the dev-time/build side; the runtime hook is [ADR-0311](adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md). New code reaches a one-crate application as an image the element tree adopts ([ADR-0394](adr/ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md)), which retires the dlopen worker path below once the desktops and the iOS Simulator load images (§7); the code patcher Subsecond was rejected ([ADR-0094](adr/ADR-0094-hot-reload-through-subsecond.md)). The plugin boundary's invariants are in [`packages/flui-hot-reload/ARCHITECTURE.md`](../packages/flui-hot-reload/ARCHITECTURE.md).

## Target vs today

| Capability | FLUI today | FLUI target |
|------------|------------|-------------|
| Hot reload (state kept) | Yes — `flui run` worker dylib swap (`perform_reassemble`) | Images of a one-crate application (row below); the worker path is deleted once the desktops and the iOS Simulator load them ([ADR-0394](adr/ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) §7) |
| Restart (state lost, window kept) | On Linux, macOS and Windows, for a one-crate application: a shape edit of its library restarts it in the process. A worker project's types-crate edit replaces the host process | The loop retires the application and runs the entry again in the same window, and `flui run` chooses that tier from the shape of the edit ([ADR-0393](adr/ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)) |
| Reload of a one-crate project | On Linux, macOS and Windows: `flui run` reloads the library of an application whose `#[flui::main]` sits in it as images. Elsewhere `State` survives only in the three-crate project below | An application image the element tree adopts ([ADR-0394](adr/ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md)) |
| Scene plugin reload | Yes | Keep for GPU demos |

**Critical insight:** state must live in the **host binary** (Element tree), not in the reloadable `.so`.

## Getting a hot-reload project

```bash
flui create my-app --hot-reload
cd my-app
flui run
```

`--hot-reload` emits the three-crate workspace the protocol requires
(`my-app-types` + `my-app-logic` + `my-app-host`) and a `[hot_reload]` section
in `flui.toml`. Edit `my-app-logic/src/lib.rs` and save: `flui run` rebuilds the
worker, the host reloads it in-process, and `State` is preserved; a worker the
host has not reloaded within 10 s, by its agent's `reload` event, restarts the
host (ADR-0393 §5). Edit
`my-app-types/src/` and the CLI restarts the host instead (the shared type
layout changed — bump `TYPE_FINGERPRINT`). Each of the three crates depends on
`flui` and, beside it, on the official package `flui-hot-reload`: the facade
has no reload feature (ADR-0311 §6).

### Staging: why the worker path changes on every rebuild

`flui run` does not hand the host the raw `target/<profile>/lib<worker>.dylib`.
It stages each build at a **content-addressed** path,
`{stem}-hot-{fnv1a-hash}{ext}` (e.g. `libcounter_logic-hot-3f9a1c04.dylib`), and
writes that path and the build's version into a `.flui_worker_plugin` sidecar
manifest (JSON, `flui_hot_reload::BuildManifest`) next to the
canonical output. The host's `WorkerReloadDriver` resolves the sidecar first
(`resolve_worker_path`), so it loads the staged copy.

The hash is over the built bytes, which is what makes an in-process reload
actually reload: **macOS's dyld is a deferred-unmap runtime**, so re-opening the
*same* path can serve the retained, stale image. A name that changes with the
content guarantees a different path. An identical rebuild reuses the existing
staged file untouched — never rewriting a library the host may still have
mapped — and superseded versions are pruned best-effort. The same scheme also
avoids the Windows lock on the canonical output (the host loads the copy, so the
next `cargo build` can overwrite the original). The pattern follows
[`hot-lib-reloader`](https://github.com/rksm/hot-lib-reloader-rs)'s
`{lib_name}-hot-{load_counter}` shadow files.

On macOS each staged dylib is also ad-hoc signed (`codesign --sign -`)
best-effort. This is defensive, not load-bearing: cargo already linker-signs
dylibs and the host runs un-hardened under `cargo run`, but the sign keeps a
future hardened-runtime / library-validation host from refusing the copy. A
missing or failing `codesign` is a warning, never a failed reload.

### One cargo invocation: why worker and host are built together

`flui run` builds the worker and the host in **a single** `cargo build -p worker
-p host`. This is a correctness requirement, not a convenience. Cargo unifies a
dependency's features **per invocation**, and Rust's `TypeId` is only stable
within one compiled instance of a crate. Building the worker on its own (or into
an isolated `--target-dir`) can resolve `flui-widgets` with a different feature
set than the host does, producing two instances of it — and therefore two
different `TypeId::of::<T>()` values for the same type. The worker then fails
every `TypeId`-keyed lookup against host state: the inherited-view map that
`GestureArenaScope::of` reads in `GestureDetector::init_state` misses, and the
first frame panics with *"gesture consumers must be mounted beneath
GestureArenaScope"*. Building both packages together makes cargo unify the graph
once, so both binaries link one instance and the `TypeId`s agree. The reload path
rebuilds both for the same reason (the host is unchanged and is not relinked).

### A release build links the logic crate

Reload is a development build only. The generated host has two features:
`linked`, its default, links the logic crate (`crate-type = ["cdylib", "rlib"]`)
and calls its build function directly, so `flui build --release` and
`cargo build --release` load no library, install no hook and need no library
beside the binary; `reload` turns on `flui-hot-reload/host-hook` and installs
`WorkerReloadHook`. `flui run` builds and runs the host with
`--no-default-features --features <host>/reload`, the feature that `flui.toml`
names in `[hot_reload] reload_feature`, so the running host links no copy of the
logic crate and is not relinked when it changes. It runs from a copy of its
executable staged under `flui-run/` beside it, so a build that relinks
it, on an edit to the types crate, runs beside it. CI's `size` job holds the
release size of the generated host (`hot_reload_host_release_bytes`).

### How the host drives the reload

`flui-app` names no reload crate. The host installs the worker driver on its
configuration, and the runner drives it through the `DevReloadHook` trait
(`flui::view::dev_reload`, [ADR-0311](adr/ADR-0311-development-reload-is-a-hook-the-application-installs.md)):

```rust,ignore
use flui_hot_reload::WorkerReloadHook;

let config = AppConfig::new().dev_reload(WorkerReloadHook::new(worker_path));
Application::new().config(config).run(root)?;
```

The loop attaches the hook once, before the first window, and detaches it when
it ends. Every UI runtime polls it at its frame boundary, on the owner thread.
Each staged worker build carries the version `flui run` minted for it, in the
`.flui_worker_plugin` manifest (`flui_hot_reload::BuildManifest`), and the loop
keeps one record of versions per loop (ADR-0393 §3): a new version reassembles
every UI runtime once, keeping `State`, and an idle window reassembles to the
latest version when it next draws. A worker's `request_rebuild` reassembles
each UI runtime once too, without a version. A worker loaded without a manifest
(not started through `flui run`) has no version and is not reassembled. A hook
that panics is dropped and the app keeps running without reload.
A scene plugin's host installs `flui_hot_reload::ScenePluginHook` the same
way. Every native runner (Windows, macOS, Linux, iOS and Android) asks the hook
for each window's frame before the widget pipeline, at the window's physical
size; when the plugin draws, its scene is shown in place of the widget tree for
that frame (ADR-0391). A window whose frames are off is not drawn, and on the
Wayland desktop host, whose raster executor turns on its own thread, the hook
is not asked ([gaps](gaps.md#a-scene-plugin-draws-nothing-on-the-wayland-desktop-host)).
The Android runner calls only `scene_frame`, so a worker hook does nothing
there, and it warns when a scene plugin is on the device but no hook is
installed.

### The host watches the artifact, not the clock

The poll runs at a frame boundary, which is enough while the app is
animating but wrong when it is idle: an idle event loop produces no frames, and
an unfocused or occluded window receives no AppKit display pass at all, so an
edit would not be noticed until something unrelated produced a frame (a click on
the window, in the observed failure). `WorkerReloadHook` therefore runs a small
**background watcher thread** from `attach` that polls the
worker artifact's `(path, mtime)` stamp — the same identity the driver resolves
through the sidecar — and calls the host's `wake` on a change. `wake` requests a
frame; that frame's poll then performs the actual owner-thread
`dlopen`, exactly as before. The woken poll reads the artifact even when a frame
polled moments before, inside the driver's poll interval: an idle host draws no
later frame to pick the rebuild up. Both the watcher and the frame-boundary poll
read every 50 ms, since a reload waits for
the next read. The first poll after `attach` reads the artifact too, so a rebuild
that landed between making the hook and attaching it is not missed, and an
artifact that failed to load is opened again once its stamp changes, or after a
second.

This is still layer 2: the watcher watches the **artifact**, never `src/` (layer
1, the CLI, owns source watching and the rebuild), and it adds no second
`notify`-based file watcher — it is the driver's own mtime/identity check, run
where it can wake a sleeping loop rather than only at a frame nothing is
producing.

`examples/hot_reload_counter/` is the hand-written equivalent of that workspace.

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
| `ProcessRestart` | `flui run` (default) | watch `src/` → `cargo build` beside the running app → kill + respawn once it succeeds | — | restarted |
| `PluginDylib` | `FLUI_SCENE_PLUGIN=…` + host loop | manual / `cargo watch` | `HotReloadDriver::poll()` | kept alive |
| `BuildAndDeploy` | `flui run --scene` (Android) | watch scene `src/` → ndk build → `adb push` | host polls mtime on device | kept alive |
| `None` | `flui run --release`, WASM | — | — | — |

The environment variables `flui run` sets live in `flui_hot_reload::env`; the
source debounce is `flui run`'s (`crates/flui-cli/src/watch.rs`).

## Host / Plugin Split

Following the standard Rust hot-reload pattern (host owns persistent state, worker is reloadable):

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
| **`flui-hot-reload`** | Runtime half, linked by the app: `DynLib`, `ScenePlugin`, `HotReloadDriver`, the worker/host ABI, and `WorkerReloadHook`/`ScenePluginHook`, the `DevReloadHook`s a host installs with `AppConfig::dev_reload` |
| **`flui-cli`** | Dev-machine half: the `SourceWatcher` (`src/watch.rs`), the build pipeline (`src/build/`, once `flui-build`), `flui run`, `flui run --scene` |

Do **not** add a second file-watcher implementation. Extend `flui-cli`'s `watch::SourceWatcher`. The env-var names the CLI sets (`FLUI_HOT_RELOAD`, `FLUI_WORKER_PLUGIN`) are duplicated from `flui_hot_reload::env` and pinned by a test in `commands/run.rs`.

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

The hook checks the library for an update each frame; when it changes, the host reloads it without restarting and draws the new plugin's scene in place of the widget tree. Until a plugin is loaded, the window shows a view that says what to build.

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

iOS runs the same host/worker path as desktop and Android (`run_app` → `bootstrap_ios`): it loads the worker, starts the artifact watcher, and reassembles on change. This is usable in the **Simulator** (and a dev-signed build); a production App Store build has no mutable dylib to load, so `AppConfig`'s worker field is `None` and the capability is inert. Verified end-to-end on an iOS-Simulator: a worker edit re-stages the dylib and the UI runtime reassembles with state preserved.

One iOS-specific requirement is structural rather than a platform limit. A worker `cdylib` statically links its own `flui-painting` while never linking `flui-engine`. iOS exposes no system font to a fontdb scan, so a worker that shaped on host fonts alone would have no face. Every `FontCollection` holds the embedded `Roboto-Regular` with `bundled-fonts`, and the plugin's pipeline shapes on a bundled-only collection (ADR-0092 §10 step 3b), so every image linking the shaper renders text without the engine and without a host scan.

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
- **Dev-only:** hot-reload is not shipped in release builds: the generated host links the logic crate unless it is built with its `reload` feature (see "A release build links the logic crate").
- **Statics start over:** each worker build links its own copy of every `static` and `thread_local!` the worker crate declares, so each reload starts them over. `flui run` warns once for each `static` item and each one a `thread_local!` or `lazy_static!` declares. The warning reads the sources, not the build: a static another macro expands to is not seen, and one under `#[cfg(test)]` or in a file no `mod` reaches is named too (ADR-0394 §5).

## See Also

- [`packages/flui-hot-reload`](../packages/flui-hot-reload/src/lib.rs) — API and module docs
- [`packages/flui-hot-reload/examples/scene_render.rs`](../packages/flui-hot-reload/examples/scene_render.rs) — reference host integration
- [`examples/desktop_scene`](../examples/desktop_scene/) — reference plugin crate
- [Architecture](architecture.md) — workspace tiers (hot-reload sits in pkg, an official package under packages/ on `flui-sdk` alone per ADR-0088 and ADR-0311 §6)
