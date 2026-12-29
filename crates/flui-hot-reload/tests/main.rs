//! flui-hot-reload's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).

#[path = "fixture.rs"]
mod fixture;

#[path = "scene_ownership.rs"]
mod scene_ownership;

#[cfg(feature = "app-plugin")]
#[path = "plugin_pipeline_text.rs"]
mod plugin_pipeline_text;

#[cfg(feature = "app-plugin")]
#[path = "plugin_pipeline_layout.rs"]
mod plugin_pipeline_layout;

#[cfg(feature = "app-plugin")]
#[path = "plugin_pipeline_paint_panic.rs"]
mod plugin_pipeline_paint_panic;

#[cfg(feature = "app-plugin")]
#[path = "plugin_pipeline_removal.rs"]
mod plugin_pipeline_removal;

#[path = "refused_entries.rs"]
mod refused_entries;

#[cfg(feature = "host-hook")]
#[path = "image_hook.rs"]
mod image_hook;
