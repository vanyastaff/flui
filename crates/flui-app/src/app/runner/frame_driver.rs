//! Installed frame resources, addressed by their originating surface.
//!
//! Native callbacks carry only a binding. A driver is leased out before any
//! frame work, and its return does not depend on the app's TLS still existing.

use flui_foundation::panic::catch;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
#[cfg(any(all(test, not(target_os = "android")), target_arch = "wasm32"))]
use std::rc::Weak;

use super::native_retirement::NativeRetirement;
use flui_foundation::PresentationAddress;
use flui_runtime::ui_runtime::UiRuntime;

/// The immutable presentation incarnation that installed a frame driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct FrameBinding(PresentationAddress);

impl FrameBinding {
    pub(super) fn address(self) -> PresentationAddress {
        self.0
    }
}

/// A weak readiness authority for owner-local async renderer completions.
#[cfg(any(all(test, not(target_os = "android")), target_arch = "wasm32"))]
#[derive(Clone)]
pub(super) struct FrameLiveness(Weak<FrameRecord>);

#[cfg(any(all(test, not(target_os = "android")), target_arch = "wasm32"))]
impl FrameLiveness {
    pub(super) fn is_live(&self) -> bool {
        self.0.upgrade().is_some_and(|record| {
            record.admission.get() == FrameAdmission::Open
                && matches!(
                    *record.state.borrow(),
                    DriverState::Ready(_) | DriverState::Leased
                )
        })
    }
}

pub(super) enum FrameDriver {
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    Desktop(super::desktop::DesktopFrameDriver),
    #[cfg(target_os = "android")]
    Android(super::android::AndroidFrameDriver),
    #[cfg(target_os = "ios")]
    Ios(super::ios::IosFrameDriver),
    #[cfg(target_arch = "wasm32")]
    Web(super::web::WebFrameDriver),
    /// Private failure seam: uses the product pump and a scripted sink.
    #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
    Test(TestFrameDriver),
    /// Deadline/retirement seam without constructing a GPU renderer.
    #[cfg(all(
        test,
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    TestDeadlines(std::rc::Rc<super::desktop::DesktopWakeDeadlines>),
    /// Frame seam over a raster host's slot, as the desktop driver draws.
    #[cfg(all(
        test,
        feature = "testing",
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    TestRaster(super::raster_host::RasterSlot),
}

#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
type TestResize = Box<dyn FnMut(flui_foundation::geometry::WindowMetrics)>;

#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
pub(super) struct TestFrameDriver {
    pub(super) sink: flui_runtime::testing::ScriptedSink,
    pub(super) installed: Option<Box<dyn FnOnce()>>,
    pub(super) prelude: Option<Box<dyn FnMut()>>,
    pub(super) resize: Option<TestResize>,
}

impl FrameDriver {
    fn installed(&mut self, record: &Rc<FrameRecord>) {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = record;
        match self {
            #[cfg(all(
                test,
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestDeadlines(_) => {}
            #[cfg(all(
                test,
                feature = "testing",
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestRaster(_) => {}
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::Desktop(_) => super::desktop::DesktopFrameDriver::installed(),
            #[cfg(target_os = "android")]
            Self::Android(_) => {}
            #[cfg(target_os = "ios")]
            Self::Ios(_) => super::ios::IosFrameDriver::installed(),
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.installed(FrameLiveness(Rc::downgrade(record))),
            #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
            Self::Test(driver) => {
                if let Some(installed) = driver.installed.take() {
                    installed();
                }
            }
        }
    }
    fn resize(&mut self, metrics: flui_foundation::geometry::WindowMetrics) {
        match self {
            #[cfg(all(
                test,
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestDeadlines(_) => {}
            #[cfg(all(
                test,
                feature = "testing",
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestRaster(_) => {}
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::Desktop(driver) => driver.resize(metrics),
            #[cfg(target_os = "android")]
            Self::Android(driver) => driver.resize(metrics),
            #[cfg(target_os = "ios")]
            Self::Ios(driver) => driver.resize(metrics),
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.resize(metrics),
            #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
            Self::Test(driver) => {
                if let Some(resize) = driver.resize.as_mut() {
                    resize(metrics);
                }
            }
        }
    }

    fn wake(&mut self, runtime: &mut UiRuntime, record: &Rc<FrameRecord>) {
        // The turn's settle comes before its frame: a close the guard has
        // now let through is queued for the window, which closes after the
        // frame, outside this runtime's lease. A host busy elsewhere leaves
        // the settle owed for the next turn, so no released close is lost.
        // What each settled close asks is `settled_steps`'s.
        if let Some(queues) = window_commands()
            && let settled = runtime.settle_close_guards()
            // Most wakes settle nothing, and read no loop state.
            && !settled.is_empty()
        {
            use flui_runtime::owner_turn::SettledStep;

            let session_end = super::host::APP_RUNTIME.with(|slot| {
                slot.try_borrow()
                    .map_or_default(|state| Rc::clone(&state.session_end))
            });
            // Only the desktop runner's application asks for a quit.
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            let ingress = super::host::APP_RUNTIME.with(|slot| {
                slot.try_borrow()
                    .ok()
                    .and_then(|state| state.application.main_ingress.clone())
            });
            for step in flui_runtime::owner_turn::settled_steps(settled, runtime.id(), &session_end)
            {
                match step {
                    SettledStep::Close(address) => queues.close_due(address),
                    SettledStep::UnsavedWork(address, held) => queues.unsaved_work(address, held),
                    #[cfg(all(
                        not(target_os = "android"),
                        not(target_os = "ios"),
                        not(target_arch = "wasm32")
                    ))]
                    SettledStep::QuitConsented(address) => {
                        if let Some(ingress) = &ingress {
                            ingress.quit_consented(address);
                        }
                    }
                    #[cfg(all(
                        not(target_os = "android"),
                        not(target_os = "ios"),
                        not(target_arch = "wasm32")
                    ))]
                    SettledStep::QuitDeclined(address) => {
                        if let Some(ingress) = &ingress {
                            ingress.quit_declined(address);
                        }
                    }
                    #[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
                    SettledStep::QuitConsented(_) | SettledStep::QuitDeclined(_) => {}
                    // A step added later asks nothing of this host.
                    _ => {}
                }
            }
        }
        // What the registry's finished writes resolved wakes here too, each
        // waker contained and reported against this frame's presentation.
        for waker in settle_flush_registry() {
            if let Err(payload) = catch(|| waker.wake()) {
                runtime.report_contained_panic(
                    record.binding.0,
                    payload.payload(),
                    payload.location(),
                );
                drop(payload);
            }
        }
        match self {
            #[cfg(all(
                test,
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestDeadlines(deadlines) => {
                // A pump that presented nothing: the arm the desktop driver makes.
                deadlines.defer_after_no_present(
                    runtime,
                    record.binding.0.presentation_id,
                    crate::app::runner::run_now(),
                );
            }
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::Desktop(driver) => driver.wake(runtime, record.binding.0.presentation_id),
            #[cfg(all(
                test,
                feature = "testing",
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            Self::TestRaster(slot) => {
                // What the raster thread finished settles first, then the
                // frame draws through the slot, as the desktop driver's wake.
                let (_settled, mut caught) = slot.settle(runtime);
                runtime.mark_primary_needs_full_repaint();
                let _ran =
                    caught.contain(|| slot.pump(runtime, crate::app::runner::run_now(), None));
                caught.resume();
            }
            #[cfg(target_os = "android")]
            Self::Android(driver) => driver.wake(runtime, record.binding.0.presentation_id),
            #[cfg(target_os = "ios")]
            Self::Ios(driver) => driver.wake(runtime, record.binding.0.presentation_id),
            #[cfg(target_arch = "wasm32")]
            Self::Web(driver) => driver.wake(runtime, FrameLiveness(Rc::downgrade(record))),
            #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
            Self::Test(driver) => {
                if let Some(prelude) = driver.prelude.as_mut() {
                    prelude();
                }
                if !runtime.runs_frames() {
                    runtime.pump_background();
                    return;
                }
                let now = crate::app::runner::run_now();
                let _ = runtime.pump(&mut flui_runtime::pump::SampledClock(now), &mut driver.sink);
            }
        }
    }
}

enum DriverState {
    Ready(Box<FrameDriver>),
    Leased,
    Retiring,
    Retired,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameAdmission {
    Prepared,
    Open,
    Closing,
}

struct FrameRecord {
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    deadlines: Option<std::rc::Rc<super::desktop::DesktopWakeDeadlines>>,
    binding: FrameBinding,
    state: RefCell<DriverState>,
    /// Closing forbids new publication while earlier admitted frames finish.
    admission: Cell<FrameAdmission>,
}

/// Owns a complete driver before logical/native publication. Its weak async
/// authority stays inactive until the native registry commits this record.
pub(super) struct PreparedFrame(Rc<FrameRecord>);

impl PreparedFrame {
    pub(super) fn new(
        address: PresentationAddress,
        driver: FrameDriver,
    ) -> (Self, FrameRegistration) {
        #[cfg(all(
            not(target_os = "android"),
            not(target_os = "ios"),
            not(target_arch = "wasm32")
        ))]
        let deadlines = match &driver {
            FrameDriver::Desktop(driver) => Some(Rc::clone(&driver.deadlines)),
            #[cfg(test)]
            FrameDriver::TestDeadlines(deadlines) => Some(Rc::clone(deadlines)),
            #[cfg(test)]
            FrameDriver::Test(_) => None,
            #[cfg(all(test, feature = "testing"))]
            FrameDriver::TestRaster(_) => None,
        };
        let binding = FrameBinding(address);
        let record = Rc::new(FrameRecord {
            #[cfg(all(
                not(target_os = "android"),
                not(target_os = "ios"),
                not(target_arch = "wasm32")
            ))]
            deadlines,
            binding,
            state: RefCell::new(DriverState::Ready(Box::new(driver))),
            admission: Cell::new(FrameAdmission::Prepared),
        });
        let registration = FrameRegistration {
            binding,
            #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
            liveness: FrameLiveness(Rc::downgrade(&record)),
        };
        (Self(record), registration)
    }

    pub(super) fn address(&self) -> PresentationAddress {
        self.0.binding.0
    }
}

/// Native resource storage, separate from logical runtime membership.
pub(in crate::app) struct FrameDrivers {
    records: Vec<Rc<FrameRecord>>,
    retirement: NativeRetirement,
}

pub(super) struct FrameRegistration {
    pub(super) binding: FrameBinding,
    #[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
    pub(super) liveness: FrameLiveness,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum FrameInstallError {
    #[error("the UI runtime already has an installed frame driver")]
    AlreadyInstalled,
}

impl FrameDrivers {
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) fn next_wake(
        &self,
        logical: &flui_runtime::owner::OwnerHost,
    ) -> Option<web_time::Instant> {
        self.records
            .iter()
            .filter(|record| record.admission.get() == FrameAdmission::Open)
            .filter_map(|record| {
                // Frames that are only withheld stay asked for at these
                // deadlines (a device to build again, a present to retry):
                // that request is the way back to them (ADR-0507), and is made
                // once for each, as the runtime answers for its window.
                let enabled = logical
                    .runtime_status(record.binding.0.ui_runtime_id)
                    .is_ok_and(|status| status.frames_enabled);
                // The presentation's own current period: a window moved to a
                // display with another refresh rate, or none, is not paced by
                // the display it left.
                let period = logical
                    .presentation_frame_interval(record.binding.0)
                    .unwrap_or(flui_runtime::ui_runtime::DEFAULT_REFRESH_PERIOD);
                let at = record.deadlines.as_ref()?.next_wake(enabled, period)?;
                (logical
                    .frame_due_for(record.binding.0.ui_runtime_id, at)
                    .ok())
                .flatten()
            })
            .min()
    }
    pub(in crate::app) fn new(retirement: NativeRetirement) -> Self {
        Self {
            records: Vec::new(),
            retirement,
        }
    }
    pub(super) fn reserve_prepared(
        &mut self,
        frame: &PreparedFrame,
    ) -> Result<(), FrameInstallError> {
        if self
            .records
            .iter()
            .any(|record| record.binding.0.ui_runtime_id == frame.address().ui_runtime_id)
        {
            return Err(FrameInstallError::AlreadyInstalled);
        }
        self.records.reserve(1);
        Ok(())
    }

    /// Called only after reservation, while the same driver-store borrow is held.
    pub(super) fn publish_prepared(&mut self, frame: PreparedFrame) {
        frame.0.admission.set(FrameAdmission::Open);
        self.records.push(frame.0);
    }

    /// The first presentation of runtime `id` whose driver is here to lease.
    pub(super) fn address_of_runtime(
        &self,
        id: flui_foundation::UiRuntimeId,
    ) -> Option<PresentationAddress> {
        self.records
            .iter()
            .find(|record| {
                record.binding.0.ui_runtime_id == id
                    && matches!(*record.state.borrow(), DriverState::Ready(_))
            })
            .map(|record| record.binding.0)
    }

    pub(super) fn checkout_presentation(
        &self,
        address: PresentationAddress,
    ) -> Option<FrameDriverLease> {
        let record = self
            .records
            .iter()
            .find(|record| record.binding.0 == address)?;
        let driver = {
            let mut state = record.state.borrow_mut();
            if !matches!(*state, DriverState::Ready(_)) {
                return None;
            }
            let DriverState::Ready(driver) = std::mem::replace(&mut *state, DriverState::Leased)
            else {
                unreachable!("BUG: checked ready driver changed without releasing its borrow");
            };
            driver
        };
        Some(FrameDriverLease {
            record: Rc::clone(record),
            retirement: self.retirement.clone(),
            driver: Some(driver),
        })
    }

    pub(super) fn retire_presentation(&mut self, address: PresentationAddress) {
        for record in &self.records {
            if record.binding.0 == address {
                self.retire_record(record);
            }
        }
    }

    pub(super) fn fence_presentation(&self, address: PresentationAddress) {
        for record in &self.records {
            if record.binding.0 == address {
                record.admission.set(FrameAdmission::Closing);
            }
        }
    }

    pub(super) fn retire_all(&mut self) {
        for record in &self.records {
            self.retire_record(record);
        }
    }

    fn retire_record(&self, record: &FrameRecord) {
        let driver = {
            let mut state = record.state.borrow_mut();
            match std::mem::replace(&mut *state, DriverState::Retired) {
                DriverState::Ready(driver) => Some(driver),
                DriverState::Leased | DriverState::Retiring => {
                    *state = DriverState::Retiring;
                    None
                }
                DriverState::Retired => None,
            }
        };
        if let Some(driver) = driver {
            self.retirement.frame(driver);
        }
    }

    /// Retired records own only metadata; outgoing resources live in retirement.
    pub(super) fn sweep_retired(&mut self) {
        self.records
            .retain(|record| !matches!(*record.state.borrow(), DriverState::Retired));
    }
}

pub(super) struct FrameDriverLease {
    record: Rc<FrameRecord>,
    retirement: NativeRetirement,
    driver: Option<Box<FrameDriver>>,
}

impl FrameDriverLease {
    pub(super) fn installed(&mut self) {
        self.driver
            .as_mut()
            .expect("BUG: active frame lease owns its driver")
            .installed(&self.record);
    }
    pub(super) fn resize(&mut self, metrics: flui_foundation::geometry::WindowMetrics) {
        self.driver
            .as_mut()
            .expect("BUG: active frame lease owns its driver")
            .resize(metrics);
    }
    pub(super) fn wake(&mut self, runtime: &mut UiRuntime) {
        self.driver
            .as_mut()
            .expect("BUG: active frame lease owns its driver")
            .wake(runtime, &self.record);
    }
}

impl Drop for FrameDriverLease {
    fn drop(&mut self) {
        let Some(driver) = self.driver.take() else {
            return;
        };
        let mut driver = Some(driver);
        {
            let mut state = self.record.state.borrow_mut();
            if matches!(*state, DriverState::Leased) {
                *state = DriverState::Ready(
                    driver
                        .take()
                        .expect("BUG: returning frame lease owns its driver"),
                );
            } else if matches!(*state, DriverState::Retiring) {
                *state = DriverState::Retired;
            }
        }
        if let Some(driver) = driver {
            self.retirement.frame(driver);
        }
    }
}

/// Settle the host's flush registry: the wakers its finished writes resolved.
fn settle_flush_registry() -> Vec<std::task::Waker> {
    super::host::APP_RUNTIME
        .with(|slot| {
            slot.try_borrow().ok().and_then(|state| {
                state
                    .application
                    .flush_host
                    .as_ref()
                    .map(flui_view::__runtime::FlushHost::settle)
            })
        })
        .unwrap_or_default()
}

/// The host's window queues, unless the host is borrowed elsewhere.
fn window_commands() -> Option<Rc<crate::app::window_control::WindowCommandQueues>> {
    super::host::APP_RUNTIME.with(|slot| {
        slot.try_borrow()
            .ok()
            .map(|state| Rc::clone(&state.window_commands))
    })
}

#[cfg(all(test, not(target_os = "android"), not(target_arch = "wasm32")))]
#[path = "frame_driver/tests.rs"]
mod tests;
