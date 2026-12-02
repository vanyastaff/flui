# flui-hot-reload

**`dlopen`-based hot-reload host for FLUI scenes** — iterate on desktop UI
without restarting the process.

`flui-hot-reload` loads scene plugins (cdylibs) at runtime via a
`HotReloadDriver`, watches for rebuilds, and swaps the plugin in place while
the host window and GPU context stay alive. See `examples/scene_render.rs` (the
desktop host) with the workspace's `examples/desktop_scene/` plugin. `flui run`
builds a development launcher that installs `ImageReloadHook` and reloads an
application's library as images (ADR-0394).

Part of the [FLUI](https://github.com/vanyastaff/flui) workspace — pre-release,
consumed by path (not published to crates.io).

## How it works

```text
host process (flui-app window + wgpu context)
    │ dlopen / dlclose on rebuild
    ▼
scene plugin (cdylib): exposes the scene entry points
    │ versioned ABI handshake guards mismatched host/plugin builds
    ▼
render pipeline continues with the fresh scene
```

Android hot-reload uses the same plugin contract: `flui run --scene` rebuilds the scene crate
with `cargo ndk` and pushes it to the device ([`docs/hot-reload.md`](../../docs/hot-reload.md)).

## Installing in a host

`flui-app` does not depend on this crate. A host installs one of its
`DevReloadHook`s (ADR-0311) on its configuration, and the runner drives it.
The hooks sit behind the `host-hook` feature, which only a host's development
build turns on (an application adds this package itself, ADR-0311 §6, or runs
under the launcher `flui run` builds); a scene plugin or worker crate leaves it
off. The desktop and iOS runners drive `WorkerReloadHook`, which only a project
of the former `flui create --hot-reload` installs; every
native runner (Windows, macOS, Linux, iOS and Android) asks `ScenePluginHook`
for each window's frame, and the Android runner drives only that hook
(ADR-0391):

```rust,ignore
use flui_hot_reload::{ScenePluginHook, WorkerReloadHook};

// A host/worker project of the former `flui create --hot-reload`:
let config = AppConfig::new().dev_reload(WorkerReloadHook::new(worker_path));

// A scene plugin on the desktop or iOS:
let config = AppConfig::new().dev_reload(ScenePluginHook::new(scene_path));

// Android `flui run --scene`:
let path = ScenePluginHook::device_library_path(app.internal_data_path().as_deref());
let config = AppConfig::new().dev_reload(ScenePluginHook::new(path));
```

## Documentation

Every public item is documented (`#![deny(missing_docs)]`); build locally with
`cargo doc -p flui-hot-reload --open`.

## License

MIT OR Apache-2.0, per the workspace license.
