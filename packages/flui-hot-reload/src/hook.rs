//! The dlopen reload paths as development reload hooks (ADR-0094 §1).
//!
//! A host application installs one of these on its configuration, and
//! `flui-app` drives it through [`DevReloadHook`] without naming this crate:
//!
//! ```rust,ignore
//! use flui_hot_reload::WorkerReloadHook;
//!
//! let config = flui::app::AppConfig::new().dev_reload(WorkerReloadHook::new(worker_path));
//! ```
//!
//! - [`WorkerReloadHook`] — the host/worker split the former `flui create --hot-reload`
//!   wrote: reloads the worker `cdylib` when its artifact changes, and
//!   turns a worker's [`request_rebuild`](crate::request_rebuild) into a
//!   reassemble of every UI runtime.
//! - [`ScenePluginHook`] — `flui run --scene`: a scene plugin that draws
//!   whole frames instead of the widget tree.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use flui_sdk::view::dev_reload::{CodeVersion, DevReloadHook, ReloadEvent, ReloadWake};

use crate::{
    HotReloadDriver, Scene, WorkerPollOutcome, WorkerReloadDriver, timing, worker_artifact_stamp,
};

/// Reloads a host/worker application's worker `cdylib`.
///
/// - **Attached**, it watches the worker artifact on a background thread and
///   wakes the host when it changes, so an idle window still picks up an
///   edit; with the `app-plugin` feature it also receives the worker's
///   [`request_rebuild`](crate::request_rebuild) calls.
/// - **Polled**, it reloads a changed worker on the owner thread and reports
///   [`ReloadEvent::Loaded`] with the version its sidecar manifest names
///   ([`BuildManifest`](crate::BuildManifest)); a worker's rebuild request is
///   [`DevReloadHook::reassemble_requested`]. A reload whose
///   shared-type layout changed, or that failed, is logged loudly and keeps
///   the last good tree.
/// - **Detached** or dropped, it stops and joins the watcher and drops its
///   rebuild registration.
pub struct WorkerReloadHook {
    /// Made by the first `attach`, on the thread that runs the event loop:
    /// the worker's builds land in that thread's registry, which is where the
    /// host's views look them up.
    driver: Option<WorkerReloadDriver>,
    watch_path: PathBuf,
    watch_interval: Duration,
    /// A worker asked for a rebuild since the last poll.
    rebuild_requested: Arc<AtomicBool>,
    /// The watcher saw the artifact change since the last poll, which then
    /// reads it whatever the driver's poll interval says.
    artifact_changed: Arc<AtomicBool>,
    watcher: Option<ArtifactWatcher>,
    /// The first poll after `attach` reports the version already loaded: the
    /// host composed its application from that image, and the version tells
    /// its record which layout that is (ADR-0393 §3).
    report_loaded: bool,
    #[cfg(feature = "app-plugin")]
    registration: Option<crate::RebuildHookRegistration>,
}

impl std::fmt::Debug for WorkerReloadHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerReloadHook")
            .field("watch_path", &self.watch_path)
            .field("attached", &self.watcher.is_some())
            .finish_non_exhaustive()
    }
}

impl WorkerReloadHook {
    /// A hook for the worker dylib at `path` (or the path its sidecar
    /// manifest names, as [`WorkerReloadDriver`] resolves it). Nothing is
    /// loaded yet: the worker is loaded when the host attaches the hook, on
    /// the thread that runs the event loop, and on a later poll if it
    /// appears then.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let watch_path = path.into();
        Self {
            driver: None,
            watch_path,
            watch_interval: timing::WATCHER_POLL,
            rebuild_requested: Arc::new(AtomicBool::new(false)),
            artifact_changed: Arc::new(AtomicBool::new(false)),
            watcher: None,
            report_loaded: false,
            #[cfg(feature = "app-plugin")]
            registration: None,
        }
    }
}

impl DevReloadHook for WorkerReloadHook {
    fn attach(&mut self, wake: ReloadWake) {
        self.detach();
        #[cfg(feature = "app-plugin")]
        {
            let requested = Arc::clone(&self.rebuild_requested);
            let rebuild_wake = wake.clone();
            self.registration = Some(crate::register_request_rebuild(move || {
                requested.store(true, Ordering::Release);
                rebuild_wake.wake();
            }));
        }
        // The worker's builds register in the registry of the thread that
        // loads it, so the load waits for the loop's thread, here.
        let watch_path = &self.watch_path;
        self.driver
            .get_or_insert_with(|| WorkerReloadDriver::new(watch_path));
        // The driver last read the artifact when it loaded, maybe long before
        // when it outlived an earlier loop: the first poll after attach reads
        // it again, so a rebuild between the two, which the watcher's baseline
        // below already holds, is not missed.
        self.artifact_changed.store(true, Ordering::Release);
        self.report_loaded = true;
        self.watcher = ArtifactWatcher::spawn(
            &self.watch_path,
            self.watch_interval,
            Arc::clone(&self.artifact_changed),
            wake,
            ArtifactWatch::WORKER,
        );
    }

    fn detach(&mut self) {
        // Joins the thread (bounded by one watch interval), so nothing
        // touches the artifact path once this returns.
        drop(self.watcher.take());
        #[cfg(feature = "app-plugin")]
        drop(self.registration.take());
    }

    fn poll(&mut self) -> ReloadEvent {
        let changed = self.artifact_changed.swap(false, Ordering::AcqRel);
        // A host polls only after `attach`, which makes the driver; a poll
        // before it has nothing loaded to report on.
        let outcome = match &mut self.driver {
            Some(driver) if changed => driver.poll_now(),
            Some(driver) => driver.poll(),
            None => WorkerPollOutcome::NoChange,
        };
        let version = self
            .driver
            .as_ref()
            .and_then(WorkerReloadDriver::loaded_version);
        let first = std::mem::take(&mut self.report_loaded);
        match (event_for(outcome, version), version) {
            (ReloadEvent::Unchanged, Some(version)) if first => ReloadEvent::Loaded(version),
            (event, _) => event,
        }
    }

    fn reassemble_requested(&mut self) -> bool {
        self.rebuild_requested.swap(false, Ordering::AcqRel)
    }
}

impl Drop for WorkerReloadHook {
    fn drop(&mut self) {
        self.detach();
    }
}

/// The event a worker poll reports, logging the outcomes that need the
/// developer's attention: `version` is the one the driver read for the image
/// it has loaded now. Replacement may withdraw the old worker registration
/// before a new image is admitted; previously admitted images and retained tree
/// values keep ADR-0111's lifetime, which is distinct from a live build
/// registration.
fn event_for(outcome: WorkerPollOutcome, version: Option<CodeVersion>) -> ReloadEvent {
    match outcome {
        WorkerPollOutcome::Reloaded { reload_count } => {
            if let Some(version) = version {
                tracing::info!(
                    reload_count,
                    revision = version.revision.get(),
                    "hot reload: worker reloaded"
                );
                return ReloadEvent::Loaded(version);
            }
            tracing::warn!(
                reload_count,
                "hot reload: the worker reloaded, but no `.flui_worker_plugin` manifest beside it \
                 names its version, so the host cannot tell a body edit from a layout change and \
                 reassembles nothing; start the app with `flui run`"
            );
        }
        WorkerPollOutcome::Degraded {
            old_fingerprint,
            new_fingerprint,
        } => {
            tracing::error!(
                old_fingerprint,
                new_fingerprint,
                "hot reload: the worker's shared-type layout changed, so the new build \
                 functions cannot be called against this host's state. Restart the host to \
                 adopt them (hot restart is not wired yet). The current frame keeps rendering \
                 the last good tree."
            );
        }
        WorkerPollOutcome::ReloadFailed => {
            tracing::warn!(
                "hot reload: the worker dylib changed but reload failed (locked or missing \
                 symbols); fix the build and save again"
            );
        }
        WorkerPollOutcome::NoChange => {}
    }
    ReloadEvent::Unchanged
}

/// What an [`ArtifactWatcher`] watches: how it stamps the path, and the name its log lines give it.
#[derive(Clone, Copy)]
pub(crate) struct ArtifactWatch {
    pub(crate) stamp: fn(&Path) -> (PathBuf, Option<std::time::SystemTime>),
    pub(crate) what: &'static str,
}

impl ArtifactWatch {
    /// A worker library, by the stamp of the file its manifest names.
    const WORKER: Self = Self {
        stamp: worker_artifact_stamp,
        what: "worker",
    };
}

/// Polls a build artifact's stamp (a worker library, an image's manifest) off the owner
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
                    std::thread::sleep(interval);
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
        // Signal first, then join: the thread sleeps one interval at a time,
        // so the join is bounded by it.
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take()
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

impl DevReloadHook for ScenePluginHook {
    fn attach(&mut self, _wake: ReloadWake) {}

    fn poll(&mut self) -> ReloadEvent {
        ReloadEvent::Unchanged
    }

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
