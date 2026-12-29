//! The host half of the scene hook (ADR-0311 §3): the factory an application installs with
//! [`AppConfig::dev_scene`], and the hook each event loop builds with it, which may draw a
//! window's frame in place of the widget tree (ADR-0391).

use std::{fmt, sync::Arc};

#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use flui_foundation::panic::FirstPanic;
use flui_view::dev_reload::DevSceneHook;

#[cfg(not(target_arch = "wasm32"))]
use super::{Lent, hook_slot::HookSlot};
#[cfg(not(target_arch = "wasm32"))]
use crate::app::{AppConfig, runner::raster_host::RasterSlot, ui_runtime::UiRuntime};

type Factory = dyn Fn() -> Box<dyn DevSceneHook> + Send + Sync;

/// What builds an application's scene hook, once per event loop on its owner thread. The factory
/// crosses threads inside the configuration, and the hook never does.
#[derive(Clone)]
pub(crate) struct DevSceneFactory(
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "the web runner drives no scene hook")
    )]
    Arc<Factory>,
);

impl DevSceneFactory {
    pub(crate) fn new<H: DevSceneHook>(make: impl Fn() -> H + Send + Sync + 'static) -> Self {
        Self(Arc::new(move || Box::new(make())))
    }
}

impl fmt::Debug for DevSceneFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DevSceneFactory").finish_non_exhaustive()
    }
}

/// The loop's scene hook, if the configuration it started with installs one, which may draw a
/// presentation's frame itself, in place of the widget tree (ADR-0391). Clones are the same
/// hook, one for each window's frame driver; it is destroyed with the last, as the loop ends.
///
/// Each runner asks [`own_frame`](Self::own_frame) at the start of every
/// presentation's frame on the owner thread, after the owner-inbox drain and
/// before its dirty gate, and on a [`PluginFrame`] runs
/// [`PluginFrame::finish`] instead of the widget pipeline.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
pub(crate) struct ScenePlugin(Option<Rc<HookSlot<dyn DevSceneHook>>>);

#[cfg(not(target_arch = "wasm32"))]
impl ScenePlugin {
    /// Build the hook `config` installs. Called once, on the owner thread, as a loop starts and
    /// before its first window.
    pub(crate) fn build(config: &AppConfig) -> Self {
        Self(
            config
                .dev_scene
                .as_ref()
                .map(|factory| Rc::new(HookSlot::build(|| (factory.0)()))),
        )
    }

    /// Let the hook's scene plugin own `ui_runtime`'s frame in `raster`'s
    /// window, drawn at the window's physical size. Run inside the runtime's
    /// entry, after its owner-inbox drain and before the frame's gate.
    ///
    /// `Some` when the plugin's scene was shown: the caller runs no widget
    /// frame this wake and hands the answer to [`PluginFrame::finish`]. `None`
    /// with no hook installed (one `Option` check), while no frame runs (its
    /// window cannot be seen, or is given none, so nothing is drawn), and when
    /// the hook drew nothing, refused the
    /// scene or panicked: the widget frame runs as without a hook.
    pub(crate) fn own_frame(
        &self,
        ui_runtime: &UiRuntime,
        raster: &RasterSlot,
    ) -> Option<PluginFrame> {
        let hook = self.0.as_ref()?;
        if !ui_runtime.scheduler().frames_run() {
            return None;
        }
        let (width, height) = raster.size;
        let rendered = hook.lend("scene_frame", |hook| {
            let mut render = |scene: &flui_layer::Scene, reset_fonts: bool| {
                let font_reset = if reset_fonts {
                    flui_engine::executor::FontReset::Reset
                } else {
                    flui_engine::executor::FontReset::Keep
                };
                raster.render_immediate(scene, font_reset)
            };
            // SAFETY: `render` lends the scene to the raster executor's
            // `render_immediate`, which traverses it synchronously and keeps no
            // reference past the call. It ignores AnnotatedRegion payloads;
            // cached images are concrete Arc<Vec<u8>> data, and first font
            // admission copies source bytes into the host registry's
            // Arc<[u8]>. Recorded GPU commands retain no plugin trait objects.
            // This callback retains no image-dependent payload, including
            // when rendering unwinds.
            #[expect(unsafe_code, reason = "`scene_frame` is an `unsafe fn`")]
            unsafe {
                hook.scene_frame(f64::from(width), f64::from(height), &mut render)
            }
        });
        matches!(rendered, Lent::Returned(true)).then_some(PluginFrame(()))
    }
}

/// Warn about a scene plugin `flui run --scene` pushed that nothing will load, for want of a
/// scene hook. `internal_data_path` is the application's internal files directory, where the
/// plugin is pushed (`/data/local/tmp` without one).
#[cfg(target_os = "android")]
pub(crate) fn warn_of_an_unloaded_plugin(
    config: &AppConfig,
    internal_data_path: Option<&std::path::Path>,
) {
    // `flui_hot_reload::ScenePluginHook::LIBRARY_NAME`; this crate does not name the reload tool.
    const SCENE_LIBRARY: &str = "libflui_scene.so";
    if config.dev_scene.is_some() {
        return;
    }
    let pushed = internal_data_path
        .unwrap_or_else(|| std::path::Path::new("/data/local/tmp"))
        .join(SCENE_LIBRARY);
    if pushed.exists() {
        tracing::warn!(
            path = %pushed.display(),
            "a scene plugin is on the device, but no DevSceneHook is installed on the AppConfig, so \
             it will not be loaded; install `flui_hot_reload::ScenePluginHook` with \
             `AppConfig::dev_scene`"
        );
    }
}

/// A presentation's frame the scene plugin drew: what the frame accepted
/// beside its visual pass is still owed.
#[cfg(not(target_arch = "wasm32"))]
#[must_use = "a frame the scene plugin drew still owes the runtime its background work"]
pub(crate) struct PluginFrame(());

#[cfg(not(target_arch = "wasm32"))]
impl PluginFrame {
    /// After the runtime's entry, in place of the widget frame: the runtime's
    /// background pump consumes the frame request and serves the work no
    /// visual pass is needed for (owner commands, async tasks, due input
    /// deadlines), so a request made while the plugin draws asks for the next
    /// frame instead of finding the latch still set, and a due deadline does
    /// not wake the loop again for a frame that never serves it. Then the
    /// window reports what the lent render left of a panic. A panic of either
    /// leaves the other to run and resumes once both have.
    pub(crate) fn finish(self, ui_runtime: &mut UiRuntime, raster: &RasterSlot) {
        // The frame is spent here, once.
        let Self(()) = self;
        let mut caught = FirstPanic::new();
        let _served = caught.contain(|| ui_runtime.pump_background());
        let _reported = caught.contain(|| raster.report_frame_panic(ui_runtime));
        caught.resume();
    }
}
