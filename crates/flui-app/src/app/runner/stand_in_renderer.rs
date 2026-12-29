//! The test kit's renderer: the backend a headless run's raster executor is
//! placed on, since the headless platform has no surface a GPU could present
//! into. Every window is a slot on it, as every window is a slot on the one
//! GPU context of a real run (ADR-0305).

use std::sync::Arc;
use std::time::Duration;

use flui_engine::{
    Error as EngineError, FrameLatency, PendingSurface, Result as EngineResult,
    executor::{PresentOutcome, RasterBackend, SlotConfig, SlotId, SlotTarget},
};
use flui_foundation::geometry::DeviceSize;
use flui_foundation::memory::MemoryPressureLevel;
use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::{FrameStamp, PopupId};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_platform::{DisplayColor, WindowId};

/// The adapter the stand-in's device reports until a test names another.
const STAND_IN_ADAPTER: &str = "stand-in renderer";

/// The renderer that stands in for the GPU in one window of a headless run,
/// as the test sees it: what the window presented, and the faults the test
/// injects.
///
/// It presents every frame it is handed. The windows of a run share one
/// device, as they share one GPU context: after
/// [`lose_device`](Self::lose_device) every window fails its frames as a
/// lost device does, until the executor rebuilds it.
#[derive(Clone)]
pub struct StandInRenderer {
    shared: Arc<CrossThreadMutex<Shared>>,
    window: WindowId,
}

#[derive(Default)]
struct Shared {
    device: Device,
    /// The window the next attached slot draws, set before its attach.
    expected: Option<WindowId>,
    /// The popup of which window the next attached slot draws, in place of a window.
    expected_popup: Option<(WindowId, PopupId)>,
    windows: Vec<Window>,
    popups: Vec<Popup>,
}

#[derive(Default)]
struct Device {
    lost: bool,
    failing_rebuilds: u32,
    rebuild_attempts: u32,
    /// Devices probed for a retry and adopted in place of a given-up one.
    adoptions: u32,
    /// How many of the next frames, of any window, panic.
    panics_ahead: u32,
    /// How many of the next resizes, of any window, panic.
    panic_resizes: u32,
    /// Whether the next slot's attach is refused.
    refuse_attach: bool,
    /// Whether a rebuilt device drops every window's surface.
    drop_surfaces: bool,
    /// How many of the next new surfaces, of any window, are refused.
    refused_restores: u32,
    /// The largest side a slot can be sized to.
    max_side: Option<i32>,
    /// The adapter the device reports, once a test named one.
    adapter: Option<String>,
    /// The explicit memory budget the host configured on the backend.
    memory_budget: Option<u64>,
}

/// A popup of a window, whose slot draws the page.
struct Popup {
    window: WindowId,
    id: PopupId,
    /// `None` once detached.
    slot: Option<SlotId>,
    presented: u64,
}

struct Window {
    id: WindowId,
    slot: Option<SlotId>,
    presented: u64,
    /// The size the slot was last configured at.
    size: Option<DeviceSize>,
    released: bool,
}

impl Device {
    /// Whether the device can configure a surface at `size`.
    fn fits(&self, size: DeviceSize) -> EngineResult<()> {
        if self
            .max_side
            .is_some_and(|max| size.width > max || size.height > max)
        {
            return Err(EngineError::InvalidTargetSize {
                width: size.width.unsigned_abs(),
                height: size.height.unsigned_abs(),
            });
        }
        Ok(())
    }

    /// The device's report while it renders: an adapter of unknown kind that
    /// lowered nothing, named [`STAND_IN_ADAPTER`] until a test names another
    /// ([`StandInRenderer::name_adapter`]). A report names a backend, and the
    /// stand-in names Vulkan, the headless Linux host's first.
    fn report(&self) -> Option<flui_engine::device::DeviceReport> {
        if self.lost {
            return None;
        }
        Some(flui_engine::testing::device_report(
            flui_engine::GpuBackend::Vulkan,
            self.adapter.as_deref().unwrap_or(STAND_IN_ADAPTER),
            flui_engine::device::AdapterKind::Unknown,
            Vec::new(),
        ))
    }
}

impl Shared {
    fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().rev().find(|window| window.id == id)
    }

    fn slot(&mut self, slot: SlotId) -> Option<&mut Window> {
        self.windows
            .iter_mut()
            .rev()
            .find(|window| window.slot == Some(slot))
    }

    fn popup(&mut self, slot: SlotId) -> Option<&mut Popup> {
        let mut popups = self.popups.iter_mut();
        popups.find(|popup| popup.slot == Some(slot))
    }
}

impl StandInRenderer {
    /// Frames this window presented.
    #[must_use]
    pub fn frames_presented(&self) -> u64 {
        self.shared
            .lock()
            .window(self.window)
            .map_or(0, |window| window.presented)
    }

    /// Lose the run's device: every window's frames fail until a rebuild.
    pub fn lose_device(&self) {
        self.shared.lock().device.lost = true;
    }

    /// Name the adapter the run's device reports from now on: the executor
    /// reads the report again once the device is lost or replaced, as a
    /// rebuild that answers on another adapter.
    pub fn name_adapter(&self, adapter: &str) {
        self.shared.lock().device.adapter = Some(adapter.to_owned());
    }

    /// The explicit memory budget configured on the run's raster backend, if
    /// any.
    #[must_use]
    pub fn memory_budget(&self) -> Option<u64> {
        self.shared.lock().device.memory_budget
    }

    /// Fail the next `attempts` rebuilds of the device.
    pub fn fail_recoveries(&self, attempts: u32) {
        self.shared.lock().device.failing_rebuilds = attempts;
    }

    /// Make the next `frames` frames, of any window of the run, panic in the
    /// renderer, as a driver or wgpu's error handler can.
    pub fn panic_in_next_frames(&self, frames: u32) {
        self.shared.lock().device.panics_ahead = frames;
    }

    /// Make the next `resizes` resizes, of any window of the run, panic in the
    /// renderer, as a driver reconfiguring a surface can.
    pub fn panic_in_next_resizes(&self, resizes: u32) {
        self.shared.lock().device.panic_resizes = resizes;
    }

    /// Refuse the next window's slot, as a GPU that cannot present to that
    /// window's surface does.
    pub fn refuse_next_window(&self) {
        self.shared.lock().device.refuse_attach = true;
    }

    /// Refuse sizes whose width or height passes `side` pixels, as a
    /// device's texture limit does.
    pub fn limit_size(&self, side: i32) {
        self.shared.lock().device.max_side = Some(side);
    }

    /// Make every rebuild of the device drop each window's surface, so each
    /// window asks for a new one, as a rebuilt device that cannot present to
    /// the old surfaces does.
    pub fn drop_surfaces_on_rebuild(&self) {
        self.shared.lock().device.drop_surfaces = true;
    }

    /// Refuse the next `restores` new surfaces windows ask for, as a GPU that
    /// cannot present to a window for a while does.
    pub fn refuse_next_restores(&self, restores: u32) {
        self.shared.lock().device.refused_restores = restores;
    }

    /// Rebuilds of the run's device attempted so far.
    #[must_use]
    pub fn recovery_attempts(&self) -> u32 {
        self.shared.lock().device.rebuild_attempts
    }

    /// Devices the run adopted so far, each probed for the application's
    /// retry of a given-up device (ADR-0305 §8).
    #[must_use]
    pub fn device_adoptions(&self) -> u32 {
        self.shared.lock().device.adoptions
    }

    /// Frames the surface of `popup`, one of this window's, presented; `None` where it has no slot
    /// (none yet, or no more).
    #[must_use]
    pub fn popup_frames_presented(&self, popup: PopupId) -> Option<u64> {
        let shared = self.shared.lock();
        let mut popups = shared.popups.iter().rev();
        let shown = popups.find(|shown| (shown.window, shown.id) == (self.window, popup))?;
        shown.slot.map(|_| shown.presented)
    }

    /// Whether this window's slot was detached.
    #[must_use]
    pub fn is_released(&self) -> bool {
        self.shared
            .lock()
            .window(self.window)
            .is_some_and(|window| window.released)
    }
}

impl std::fmt::Debug for StandInRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shared = self.shared.lock();
        let window = shared.window(self.window);
        f.debug_struct("StandInRenderer")
            .field("presented", &window.map_or(0, |window| window.presented))
            .field("lost", &shared.device.lost)
            .field("released", &window.is_some_and(|window| window.released))
            .finish_non_exhaustive()
    }
}

/// The stand-in of one run: its device, and each window it drew.
#[derive(Clone, Default)]
pub(crate) struct StandInRenderers {
    shared: Arc<CrossThreadMutex<Shared>>,
}

impl StandInRenderers {
    /// The backend the run's executor is placed on.
    pub(super) fn backend(&self) -> StandInBackend {
        StandInBackend {
            shared: Arc::clone(&self.shared),
            requested: None,
        }
    }

    /// Name the window the next attached slot draws.
    pub(super) fn expect_window(&self, window: WindowId) {
        self.shared.lock().expected = Some(window);
    }

    /// Name the popup the next attached slot draws, by the slot of its window.
    pub(super) fn expect_popup(&self, window: SlotId, popup: PopupId) {
        let mut shared = self.shared.lock();
        let of = shared.slot(window).map(|window| window.id);
        shared.expected_popup = of.map(|window| (window, popup));
    }

    /// The stand-in of `window`, once a slot drew it.
    pub(crate) fn of(&self, window: WindowId) -> Option<StandInRenderer> {
        self.shared.lock().window(window)?;
        Some(StandInRenderer {
            shared: Arc::clone(&self.shared),
            window,
        })
    }
}

/// The stand-in as the raster executor owns it.
pub(super) struct StandInBackend {
    shared: Arc<CrossThreadMutex<Shared>>,
    /// The device request the executor waits for: answered at once, and
    /// installed by the turn that started it.
    requested: Option<flui_engine::device::DeviceRequestId>,
}

impl StandInBackend {
    /// A present into `slot`: counted, or the fault the test asked for.
    fn present(&mut self, slot: SlotId) -> EngineResult<PresentOutcome> {
        let mut shared = self.shared.lock();
        if shared.device.lost {
            return Err(EngineError::DeviceLost);
        }
        if shared.device.panics_ahead > 0 {
            shared.device.panics_ahead -= 1;
            drop(shared);
            // A fault the test asked for, not a broken invariant.
            std::panic::panic_any("injected panic in a stand-in frame");
        }
        if let Some(popup) = shared.popup(slot) {
            popup.presented = popup.presented.saturating_add(1);
            return Ok(PresentOutcome::Presented);
        }
        let window = shared
            .slot(slot)
            .expect("BUG: the executor renders only an attached slot");
        window.presented = window
            .presented
            .checked_add(1)
            .expect("BUG: a stand-in window presented u64::MAX frames");
        Ok(PresentOutcome::Presented)
    }
}

impl RasterBackend for StandInBackend {
    fn attach(
        &mut self,
        slot: SlotId,
        _target: SlotTarget,
        _config: SlotConfig,
    ) -> EngineResult<()> {
        let mut shared = self.shared.lock();
        if let Some((window, id)) = shared.expected_popup.take() {
            shared.popups.push(Popup {
                window,
                id,
                slot: Some(slot),
                presented: 0,
            });
            return Ok(());
        }
        let id = shared
            .expected
            .take()
            .expect("BUG: the raster host names the window before it attaches its slot");
        if std::mem::take(&mut shared.device.refuse_attach) {
            return Err(EngineError::IncompatibleSurface);
        }
        shared.windows.push(Window {
            id,
            slot: Some(slot),
            presented: 0,
            size: None,
            released: false,
        });
        Ok(())
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> EngineResult<()> {
        let mut shared = self.shared.lock();
        if shared.device.panic_resizes > 0 {
            shared.device.panic_resizes -= 1;
            drop(shared);
            // A fault the test asked for, not a broken invariant.
            std::panic::panic_any("injected panic in a stand-in resize");
        }
        shared.device.fits(size)?;
        if let Some(window) = shared.slot(slot) {
            window.size = Some(size);
        }
        Ok(())
    }

    fn release(&mut self, _slot: SlotId) {}

    /// Configured at the slot's size, as a GPU context's restore is: a size
    /// past the device's limit keeps the surface, unconfigured.
    fn restore(&mut self, slot: SlotId, _surface: PendingSurface) -> EngineResult<()> {
        let shared = &mut *self.shared.lock();
        if shared.device.refused_restores > 0 {
            shared.device.refused_restores -= 1;
            return Err(EngineError::IncompatibleSurface);
        }
        let size = shared.slot(slot).and_then(|window| window.size);
        match size {
            Some(size) => shared.device.fits(size),
            None => Ok(()),
        }
    }

    fn set_display_color(&mut self, _slot: SlotId, _color: DisplayColor) -> EngineResult<()> {
        Ok(())
    }

    fn set_subpixels(&mut self, _slot: SlotId, _order: Option<flui_platform::SubpixelOrder>) {}

    fn set_frame_latency(&mut self, _slot: SlotId, _latency: FrameLatency) {}

    fn set_swap_mode(&mut self, _slot: SlotId, _mode: flui_engine::SwapMode) {}

    fn set_debug_overlays(
        &mut self,
        _slot: SlotId,
        _overlays: flui_foundation::DebugOverlays,
    ) -> EngineResult<()> {
        Err(EngineError::Unsupported {
            feature: "debug overlays",
        })
    }

    fn apply_textures(&mut self, _slot: SlotId, _updates: TextureUpdates) -> EngineResult<()> {
        Ok(())
    }

    fn render(
        &mut self,
        slot: SlotId,
        _frame: FrameStamp,
        _scene: &Scene,
        _damage: DamageRegion,
        _at: flui_layer::TrackTime,
    ) -> EngineResult<PresentOutcome> {
        self.present(slot)
    }

    /// A lent scene counts as a presented frame, as the stand-in draws none.
    fn render_immediate(
        &mut self,
        slot: SlotId,
        _scene: &Scene,
        _font_reset: flui_engine::executor::FontReset,
    ) -> EngineResult<PresentOutcome> {
        self.present(slot)
    }
    fn detach(&mut self, slot: SlotId) {
        let mut shared = self.shared.lock();
        if let Some(popup) = shared.popup(slot) {
            popup.slot = None;
        }
        if let Some(window) = shared.slot(slot) {
            window.released = true;
            window.slot = None;
        }
    }

    fn kept_textures(&self, _slot: SlotId) -> TextureUpdates {
        // The stand-in draws no texture.
        TextureUpdates::default()
    }

    fn set_memory_budget(&mut self, budget: Option<u64>) {
        self.shared.lock().device.memory_budget = budget;
    }

    fn reclaim(&mut self, _level: MemoryPressureLevel) {}

    fn reclaim_transient(&mut self) {}

    fn is_device_lost(&self) -> bool {
        self.shared.lock().device.lost
    }

    fn device_report(&self) -> Option<flui_engine::device::DeviceReport> {
        self.shared.lock().device.report()
    }

    fn lose_device(&mut self) {
        self.shared.lock().device.lost = true;
    }

    fn request_device(
        &mut self,
        request_id: flui_engine::device::DeviceRequestId,
        _waker: flui_engine::device::DeviceWaker,
    ) -> EngineResult<()> {
        self.requested = Some(request_id);
        Ok(())
    }

    /// A window whose configured size passes the device's limit is refused
    /// at that size and keeps its surface, as a GPU context's rebuild does;
    /// with [`StandInRenderer::drop_surfaces_on_rebuild`] every surface is
    /// dropped instead.
    fn install_requested_device(
        &mut self,
        request_id: flui_engine::device::DeviceRequestId,
    ) -> Option<EngineResult<Vec<(SlotId, EngineError)>>> {
        if self.requested.take() != Some(request_id) {
            return Some(Err(EngineError::DeviceRequestRefused {
                cause: flui_engine::DeviceRequestRefusal::NoRequestWaiting,
            }));
        }
        let shared = &mut *self.shared.lock();
        let device = &mut shared.device;
        device.rebuild_attempts = device.rebuild_attempts.saturating_add(1);
        if device.failing_rebuilds > 0 {
            device.failing_rebuilds -= 1;
            return Some(Err(EngineError::DeviceLost));
        }
        device.lost = false;
        let device = &shared.device;
        Some(Ok(shared
            .windows
            .iter()
            .filter_map(|window| {
                let slot = window.slot?;
                if device.drop_surfaces {
                    return Some((slot, EngineError::SurfaceLost));
                }
                let refusal = window.size.and_then(|size| device.fits(size).err())?;
                Some((slot, refusal))
            })
            .collect::<Vec<(SlotId, EngineError)>>()))
    }

    /// The probed device takes the lost one's place; every window's surface
    /// goes with the old instance, which the executor tells each window.
    fn adopt_device(
        &mut self,
        device: flui_engine::device::GpuDevice,
    ) -> Vec<(SlotId, EngineError)> {
        drop(device);
        let shared = &mut *self.shared.lock();
        shared.device.lost = false;
        shared.device.adoptions = shared.device.adoptions.saturating_add(1);
        let device = &shared.device;
        shared
            .windows
            .iter()
            .filter_map(|window| {
                let slot = window.slot?;
                let refusal = window.size.and_then(|size| device.fits(size).err())?;
                Some((slot, refusal))
            })
            .collect::<Vec<(SlotId, EngineError)>>()
    }

    fn device_request_refusal(&self) -> Option<flui_engine::DeviceRequestRefusal> {
        None
    }

    /// The headless window waits on no frame: nothing to tell.
    fn frame_not_presented(&mut self, _slot: SlotId, _settled: flui_platform::SettledFrames) {}

    fn tick_has_room(&mut self, _slot: SlotId, _interval: Duration) -> bool {
        true
    }

    fn tick_not_presented(&mut self, _slot: SlotId) {}

    fn take_gpu_time(&mut self, _slot: SlotId) -> Option<flui_foundation::GpuFrameTime> {
        None
    }
}
