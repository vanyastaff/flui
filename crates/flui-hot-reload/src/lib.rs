//! # FLUI Hot-Reload
//!
//! Hot-reload support for FLUI scene and widget plugins via dynamic library loading.
//!
//! ## Development-only
//!
//! **Do not ship an application that reaches this crate at runtime.** The
//! boundary contracts are enforced as far as a dlopen design allows, and the
//! remaining exposure is documented rather than hidden:
//!
//! * Layout agreement for the `repr(Rust)` payloads is established by an
//!   ABI-token handshake ([`abi_token`]): every plugin macro exports
//!   `flui_*_abi_token`, and each loader refuses a library whose token
//!   (compiler identity + crate version + payload size/align) differs from
//!   the host's. Same-token builds from one worktree are the only supported
//!   configuration.
//! * Scene memory is allocated, dropped, and deallocated inside the plugin
//!   image: [`PluginScene`] holds the returned `Box<Scene>` pointer in place
//!   behind `Deref<Target = Scene>` and hands it back to `flui_*_drop` on
//!   `Drop`, so both `Scene`'s internal heap buffers and its outer box are
//!   freed by the plugin's own allocator and drop glue.
//! * An application's images (ADR-0394) remain mapped until process exit (ADR-0111): escaped
//!   host-tree views, callbacks and state can retain image-owned code,
//!   vtables or storage, so each distinct image retains memory and can keep
//!   Windows staged files locked until the process exits.
//! * What remains, and why this stays a dev-loop tool: a returned scene
//!   can hold `Arc<dyn Any>` (`AnnotatedRegionLayer`) and `Arc<dyn Fn>`
//!   (`InlineSpan::on_tap` inside a display list) whose vtables live in the
//!   plugin image. The [`PluginScene`] borrows its plugin, so the scene itself
//!   cannot outlive the image, but a clone of one of those payloads can:
//!   [`ScenePlugin::build_scene`] stays `unsafe` for exactly this, and the
//!   token handshake is a strong tripwire, not a proof of layout equality.
//!
//! ## Two-Layer Architecture
//!
//! ```text
//! Layer 1 — Build orchestration (dev-time, lives in the `flui` CLI)
//!   flui run's watcher  →  cargo build  →  new .so/.dll on disk
//!
//! Layer 2 — Artifact reload (runtime, always on native targets)
//!   HotReloadDriver  →  mtime poll  →  unload/load DynLib  →  new Scene
//!        ↑ used by scene_render, Android host, custom runners
//! ```
//!
//! [`env`](mod@env) names the environment variables `flui run` sets for the application.
//!
//! ## Plugin vs Host
//!
//! - **Plugin side** (`scene_plugin!` / `app_plugin!`): `extern "C"` FFI entry points.
//! - **Host side** ([`ScenePlugin`], [`crate::HotReloadDriver`]): load, poll, reload.
//!
//! ## How It Works
//!
//! The plugin builds a real [`Scene`] using normal FLUI APIs.
//! The macro wraps it with `extern "C"` functions that pass an opaque pointer
//! (`Box::into_raw`) across the FFI boundary. [`PluginScene`] borrows that
//! allocation in place and returns it to the plugin's `flui_*_drop` on `Drop`,
//! after the load-time ABI-token handshake has established that both sides
//! agree on the layout. No serialization, no `#[repr(C)]` types needed.
//!
//! ## Cross-Platform
//!
//! [`DynLib`] is a cross-platform abstraction over:
//! - Unix: `dlopen` / `dlsym` / `dlclose`
//! - Windows: `LoadLibraryW` / `GetProcAddress` / `FreeLibrary`
//!
//! ## Plugin Side (cdylib crate)
//!
//! ```rust,ignore
//! use flui_hot_reload::{Scene, scene_plugin};
//!
//! fn my_scene(_width: f64, _height: f64) -> Scene {
//!     Scene::default()
//! }
//!
//! scene_plugin!(my_scene);
//! ```
//!
//! ## Host Side
//!
//! ```rust,ignore
//! use flui_hot_reload::ScenePlugin;
//! use std::path::Path;
//!
//! if let Ok(plugin) = ScenePlugin::load(Path::new("/path/to/libflui_scene.so")) {
//!     // SAFETY: the renderer keeps no clone of a scene payload past this
//!     // frame (see `ScenePlugin::build_scene`). `None` means "skip this
//!     // frame" (a contained panic, an app_plugin! wrong-thread refusal) —
//!     // never a caller error.
//!     if let Some(scene) = unsafe { plugin.build_scene(1080.0, 2400.0) } {
//!         renderer.render_scene(&scene);
//!     }
//!
//!     // Check for updates later
//!     if plugin.has_update() {
//!         plugin.unload();
//!         // reload...
//!     }
//! }
//! ```
//!
//! ## Installing in a host
//!
//! A `flui-app` host does not drive these types itself: it installs a
//! development hook (ADR-0311) on its configuration, and the runner
//! drives it. With the `host-hook` feature, `ImageReloadHook` loads the
//! images `flui run` builds of an application's code (ADR-0394), which the
//! development launcher installs, and `ScenePluginHook` lets a scene plugin
//! draw a window's frames on every native host. An application that installs
//! one adds this package as a dependency of its own (the facade names no
//! official package, ADR-0311 §6).
//!
//! ```rust,ignore
//! use flui_hot_reload::ScenePluginHook;
//!
//! let config = flui::app::AppConfig::new().dev_scene(move || ScenePluginHook::new(&scene_path));
//! ```

// Every public item is documented; keep it that way.
#![deny(missing_docs)]
#![warn(rust_2018_idioms, clippy::all, clippy::pedantic)]
// After the `warn(clippy::all)` above, which would otherwise turn the lint back on in tests.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
    )
)]
// The crate-level `warn(clippy::pedantic)` above re-enables the pedantic
// lints the workspace allows; these five are re-suppressed. `allow`, not
// `expect`: which of them fire depends on the enabled features and target
// (the wasm32 subset), so no expectation holds
// in every configuration `cargo hack --each-feature` and the facade combos
// compile.
#![allow(
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    reason = "feature- and target-dependent after the crate-level pedantic re-enable"
)]

pub mod env;

#[cfg(not(target_arch = "wasm32"))]
mod timing;

#[cfg(not(target_arch = "wasm32"))]
mod manifest;

mod abi;

#[cfg(not(target_arch = "wasm32"))]
mod load_error;
pub use abi::abi_token;
#[cfg(not(target_arch = "wasm32"))]
pub use load_error::LoadError;

/// Canonical scene payload shared by plugin factories and the host ABI.
pub use flui_sdk::hooks::Scene;

// Re-exported so `app_plugin!`'s generated `flui_app_build` can log its
// wrong-thread refusal via `$crate::__private_tracing::error!` instead of a
// bare `::tracing::error!` — the macro expands INTO the consumer crate (a
// plugin cdylib), which has no reason to otherwise depend on `tracing`
// directly. Not part of the public API; `#[doc(hidden)]` only, never named
// outside this crate's own macros.
#[doc(hidden)]
pub use tracing as __private_tracing;

// Re-exported so `app_plugin!`'s generated `flui_app_build` can build the
// plugin image's own text context through `$crate` — the plugin cdylib names
// no rendering crate itself. `#[doc(hidden)]`, never named outside this
// crate's own macros.
#[cfg(feature = "app-plugin")]
#[doc(hidden)]
pub mod __private_text {
    pub use flui_sdk::hooks::TextContextHandle;
}

mod plugin;

#[cfg(feature = "app-plugin")]
pub use flui_sdk::hooks::{PluginFrameError, PluginPipeline};

/// Draws `app_plugin!`'s frame at the size the host passed across the ABI.
///
/// A frame that produced no scene still hands the host a valid scene, an
/// empty one, and its reason with each `source` is written where the
/// plugin's platform shows it: the host's tracing subscriber does not reach a
/// `dlopen`ed image, so this writes to logcat on Android and to stderr
/// elsewhere. Each render object whose paint panicked in the frame, which the
/// scene shows as a filled box (ADR-0478), is written there too, once per
/// failure streak, as is the first destructor of what the frame removed that panicked.
/// `#[doc(hidden)]`, never named outside this crate's own
/// macros.
#[cfg(feature = "app-plugin")]
#[doc(hidden)]
pub fn __private_draw_frame(pipeline: &mut PluginPipeline, width: f64, height: f64) -> Scene {
    let scene = pipeline
        .draw_frame(flui_sdk::geometry::Size::new(width, height))
        .unwrap_or_else(|error| {
            report_frame(&error);
            Scene::default()
        });
    let taken = pipeline.take_paint_panics();
    for panic in &taken.panics {
        entry::report(&format!(
            "PluginPipeline: render object {} ({:?}) panicked during {}: {}",
            panic.render_object,
            panic.render_id,
            panic.site,
            panic.payload_text.as_deref().unwrap_or("<no text>"),
        ));
    }
    if taken.unreported > 0 {
        entry::report(&format!(
            "PluginPipeline: {} more render objects panicked during paint",
            taken.unreported
        ));
    }
    if let Some(panic) = pipeline.take_destructor_panic() {
        entry::report(&format!(
            "PluginPipeline: the destructor of a removed {} panicked: {}",
            panic.destroyed,
            panic.payload_text.as_deref().unwrap_or("<no text>"),
        ));
        if panic.unreported > 0 {
            entry::report(&format!(
                "PluginPipeline: {} more destructors panicked",
                panic.unreported
            ));
        }
    }
    scene
}

#[cfg(feature = "app-plugin")]
fn report_frame(error: &PluginFrameError) {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    entry::report(&format!("PluginPipeline: {message}"));
}

mod entry;

// Called by every plugin macro's generated entry through `$crate`.
// `#[doc(hidden)]`, never named outside this crate's own macros.
#[doc(hidden)]
pub use entry::contain as __private_contain_entry;

// Dynamic library loading is not available on wasm32
#[cfg(not(target_arch = "wasm32"))]
mod dynlib;

#[cfg(not(target_arch = "wasm32"))]
mod driver;

#[cfg(not(target_arch = "wasm32"))]
mod host;

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "host-hook")))]
mod hook;

// The images an application's code is built as (ADR-0394), loaded by `ImageReloadHook`.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "host-hook")))]
pub mod image;

#[cfg(not(target_arch = "wasm32"))]
pub use driver::HotReloadDriver;
#[cfg(not(target_arch = "wasm32"))]
pub use dynlib::DynLib;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "host-hook")))]
pub use hook::ScenePluginHook;
#[cfg(not(target_arch = "wasm32"))]
pub use host::{PluginKind, PluginScene, ScenePlugin};
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "host-hook")))]
pub use image::ImageReloadHook;
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::BuildManifest;
