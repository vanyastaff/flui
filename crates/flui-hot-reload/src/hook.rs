//! The scene plugin as a development scene hook (ADR-0311 §3), and the artifact watcher of
//! [`ImageReloadHook`](crate::ImageReloadHook).
//!
//! A host application installs what builds a [`ScenePluginHook`], and `flui-app` drives
//! it through [`DevSceneHook`] without naming this crate:
//!
//! ```rust,ignore
//! use flui_hot_reload::ScenePluginHook;
//!
//! let config = flui::app::AppConfig::new().dev_scene(move || ScenePluginHook::new(&scene_path));
//! ```
//!
//! `flui run --scene` pushes a scene plugin that draws whole frames instead of the widget tree.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use flui_sdk::view::dev_reload::{DevSceneHook, ReloadWake};

use crate::{HotReloadDriver, Scene};

/// What an [`ArtifactWatcher`] watches: how it stamps the path, and the name its log lines give it.
#[derive(Clone, Copy)]
pub(crate) struct ArtifactWatch {
    pub(crate) stamp: fn(&Path) -> (PathBuf, Option<std::time::SystemTime>),
    pub(crate) what: &'static str,
}

/// Polls a build artifact's stamp (an image's manifest) off the owner
/// thread and wakes the host when it changes. It does no loading: the `dlopen`/`dlclose` cycle
/// stays on the owner thread, inside the hook's poll. It watches the **artifact**, not `src/`:
/// the CLI watches sources and owns the rebuild (the two-layer rule in `docs/hot-reload.md`).
pub(crate) struct ArtifactWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl ArtifactWatcher {
    pub(crate) fn spawn(
        path: &Path,
        interval: Duration,
        changed: Arc<AtomicBool>,
        wake: ReloadWake,
        watch: ArtifactWatch,
    ) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let thread_path = path.to_path_buf();
        // Read on the caller's thread, before `attach` returns: a rebuild that
        // lands while the thread is still starting differs from this stamp
        // and wakes the host, instead of becoming the thread's baseline.
        let mut last = (watch.stamp)(&thread_path);
        let spawned = std::thread::Builder::new()
            .name("flui-reload-watch".to_string())
            .spawn(move || {
                while !stop_thread.load(Ordering::Acquire) {
                    // Its end wakes it; a wake of anything else only looks early.
                    std::thread::park_timeout(interval);
                    if stop_thread.load(Ordering::Acquire) {
                        break;
                    }
                    let now = (watch.stamp)(&thread_path);
                    if now != last {
                        tracing::debug!(
                            path = %now.0.display(),
                            what = watch.what,
                            "hot reload: the watched artifact changed; waking owner"
                        );
                        last = now;
                        // Recorded before the wake, so the poll it brings
                        // reads the artifact.
                        changed.store(true, Ordering::Release);
                        wake.wake();
                    }
                }
            });
        match spawned {
            Ok(handle) => {
                tracing::info!(path = %path.display(), what = watch.what, "hot reload: watcher started");
                Some(Self {
                    stop,
                    handle: Some(handle),
                })
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "hot reload: could not start the artifact watcher; an idle window picks up \
                     an edit at its next frame"
                );
                None
            }
        }
    }
}

impl Drop for ArtifactWatcher {
    fn drop(&mut self) {
        // Signal first, then wake the thread out of its interval, then join: the end
        // of a run does not wait out the interval.
        self.stop.store(true, Ordering::Release);
        let handle = self.handle.take();
        if let Some(handle) = &handle {
            handle.thread().unpark();
        }
        if let Some(handle) = handle
            && let Err(payload) = handle.join()
        {
            // The thread's `tracing` events are user code. A panic in one
            // ended the watching early. Its payload is destroyed contained
            // before the log line, which is user code too, runs.
            let text = flui_sdk::foundation::panic::payload_text(payload.as_ref())
                .unwrap_or("a payload that is not text")
                .to_owned();
            flui_sdk::foundation::panic::discard_payload(payload);
            tracing::warn!(
                panic = text,
                "hot reload: the artifact watcher had stopped on a panic; edits were picked up \
                 only at frame boundaries"
            );
        }
    }
}

/// Lets a scene plugin draw whole frames on every native host (`flui run
/// --scene` pushes one to an Android device).
///
/// Each frame it checks the plugin library for an update, reloading it on
/// the owner thread, and, while a plugin is loaded, has it build the frame's
/// scene, which the host renders in place of the widget tree. It never
/// reports a version: a scene plugin replaces frames, not code the widget tree
/// runs.
pub struct ScenePluginHook {
    driver: HotReloadDriver,
    pending_font_reset: bool,
}

impl std::fmt::Debug for ScenePluginHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScenePluginHook")
            .field("lib_path", &self.driver.lib_path())
            .field("loaded", &self.driver.is_loaded())
            .finish_non_exhaustive()
    }
}

impl ScenePluginHook {
    /// The plugin's file name, which `flui run --scene` pushes.
    pub const LIBRARY_NAME: &'static str = "libflui_scene.so";

    /// A hook for the scene plugin library at `path`; loaded now if it
    /// exists, and when it appears otherwise.
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            driver: HotReloadDriver::new(path),
            pending_font_reset: true,
        }
    }

    fn observe_image_update(&mut self, updated: bool) {
        self.pending_font_reset |= updated;
    }

    /// Runs `render` over `scene` with the pending font reset, which a
    /// successful render clears. An associated function over the one field it
    /// changes, so it runs while the scene borrows the driver.
    fn render_loaded_scene(
        pending_font_reset: &mut bool,
        scene: &Scene,
        render: &mut dyn FnMut(&Scene, bool) -> bool,
    ) -> bool {
        let rendered = render(scene, *pending_font_reset);
        if rendered {
            *pending_font_reset = false;
        }
        rendered
    }

    /// Where `flui run --scene` puts the plugin on a device: the app's
    /// internal files directory (`AndroidApp::internal_data_path`), or
    /// `/data/local/tmp` when the app has none.
    pub fn device_library_path(internal_data_path: Option<&Path>) -> PathBuf {
        internal_data_path
            .unwrap_or_else(|| Path::new("/data/local/tmp"))
            .join(Self::LIBRARY_NAME)
    }
}

impl DevSceneHook for ScenePluginHook {
    #[expect(
        unsafe_code,
        reason = "implements the plugin payload lifetime contract"
    )]
    unsafe fn scene_frame(
        &mut self,
        width: f64,
        height: f64,
        render: &mut dyn FnMut(&Scene, bool) -> bool,
    ) -> bool {
        let updated = self.driver.poll();
        self.observe_image_update(updated);

        // SAFETY: `build_scene`'s one obligation is that no clone of a scene
        // payload outlives the image, and this method's caller guarantees
        // that `render` retains none. The scene itself borrows the driver and
        // is dropped before this method returns.
        #[expect(unsafe_code, reason = "`build_scene` is an `unsafe fn`")]
        let built = unsafe { self.driver.build_scene(width, height) };
        let Some(scene) = built else {
            return false;
        };
        let rendered = Self::render_loaded_scene(&mut self.pending_font_reset, &scene, render);
        drop(scene);
        rendered
    }
}

#[cfg(test)]
mod tests;
