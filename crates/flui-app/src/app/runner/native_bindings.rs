//! Installed native ownership retained independently of the app's TLS slot.

use std::{cell::RefCell, rc::Rc};

use flui_foundation::PresentationAddress;
use flui_runtime::ui_runtime::UiRuntime;

use crate::app::window_registry::{PreparedWindowRegistration, RegistryError, WindowRegistry};
use flui_runtime::owner_turn::{CloseRequestRouter, PreparedCloseRequest};

use super::frame_driver::{FrameDriverLease, FrameDrivers, PreparedFrame};
use super::native_retirement::NativeRetirement;

#[derive(Clone)]
pub(in crate::app) struct NativeBindings(Rc<NativeState>);

struct NativeState {
    text_sizing: RefCell<Vec<Rc<super::native_text_sizing::NativeTextSizing>>>,
    windows: RefCell<WindowRegistry>,
    drivers: RefCell<FrameDrivers>,
    /// Resizes that arrived while their driver was leased, one per presentation.
    pending_resizes: RefCell<
        Vec<(
            PresentationAddress,
            flui_foundation::geometry::WindowMetrics,
        )>,
    >,
    close_requests: Rc<CloseRequestRouter>,
    retirement: NativeRetirement,
}

pub(super) struct PreparedNativeWindow {
    pub(super) text_sizing: Option<Rc<super::native_text_sizing::NativeTextSizing>>,
    pub(super) registration: PreparedWindowRegistration,
    pub(super) frame: Option<PreparedFrame>,
    pub(super) close: Option<PreparedCloseRequest>,
}

impl Drop for PreparedNativeWindow {
    fn drop(&mut self) {
        // Withdraw both owners before invoking either destructor. Each resource
        // retires outside publication guards, even when its sibling panics.
        let frame = self.frame.take();
        let close = self.close.take();
        let sizing = self.text_sizing.take();
        if let Some(sizing) = &sizing {
            sizing.fence();
        }
        // Each drop runs contained so every resource retires and the first
        // failure is kept.
        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| drop(frame));
        first.contain(|| drop(close));
        first.contain(|| drop(sizing));
        first.resume();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum NativeInstallError {
    #[error(transparent)]
    Window(#[from] RegistryError),
    #[error("the runtime already has a frame driver")]
    FrameAlreadyInstalled,
    #[error("the presentation already has a close handler registration")]
    CloseAlreadyInstalled,
}

impl NativeBindings {
    /// Reserve every native membership before the first write. Refusal returns
    /// the complete proposal after all registry guards have been released.
    pub(super) fn publish(
        &self,
        address: PresentationAddress,
        mut prepared: PreparedNativeWindow,
    ) -> Result<(), (NativeInstallError, PreparedNativeWindow)> {
        let result = (|| {
            self.0
                .text_sizing
                .borrow_mut()
                .reserve(usize::from(prepared.text_sizing.is_some()));
            let mut windows = self.0.windows.borrow_mut();
            let mut drivers = self.0.drivers.borrow_mut();
            windows.reserve_registration(&prepared.registration)?;
            if let Some(frame) = &prepared.frame {
                debug_assert_eq!(frame.address(), address);
                drivers
                    .reserve_prepared(frame)
                    .map_err(|_| NativeInstallError::FrameAlreadyInstalled)?;
            }
            let close = prepared
                .close
                .as_ref()
                .map(|entry| {
                    self.0
                        .close_requests
                        .publication(entry)
                        .ok_or(NativeInstallError::CloseAlreadyInstalled)
                })
                .transpose()?;
            Ok((windows, drivers, close))
        })();
        let (mut windows, mut drivers, close) = match result {
            Ok(guards) => guards,
            Err(error) => return Err((error, prepared)),
        };
        windows.publish_registration(&prepared.registration, address);
        if let Some(sizing) = prepared.text_sizing.take() {
            self.0.text_sizing.borrow_mut().push(sizing);
        }
        if let Some(frame) = prepared.frame.take() {
            drivers.publish_prepared(frame);
        }
        if let (Some(permit), Some(entry)) = (close, prepared.close.take()) {
            permit.publish(entry);
        }
        Ok(())
    }
    pub(in crate::app) fn new() -> Self {
        let retirement = NativeRetirement::default();
        Self(Rc::new(NativeState {
            text_sizing: RefCell::new(Vec::new()),
            windows: RefCell::new(WindowRegistry::new()),
            drivers: RefCell::new(FrameDrivers::new(retirement.clone())),
            pending_resizes: RefCell::new(Vec::new()),
            close_requests: Rc::new(CloseRequestRouter::new()),
            retirement,
        }))
    }

    pub(in crate::app) fn retirement(&self) -> NativeRetirement {
        self.0.retirement.clone()
    }

    pub(in crate::app) fn close_requests(&self) -> Rc<CloseRequestRouter> {
        Rc::clone(&self.0.close_requests)
    }

    pub(in crate::app) fn contains_address(&self, address: PresentationAddress) -> bool {
        self.0.windows.borrow().contains_address(address)
    }

    /// The presentation the window `id` shows ([`WindowRegistry::resolve`]).
    #[cfg(all(
        feature = "testing",
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(super) fn address_of(&self, id: flui_platform::WindowId) -> Option<PresentationAddress> {
        self.0.windows.borrow().resolve(id)
    }

    /// The presentation registered first ([`WindowRegistry::first_address`]).
    pub(super) fn first_address(&self) -> Option<PresentationAddress> {
        self.0.windows.borrow().first_address()
    }

    /// Where what the operating system opened for `target` goes
    /// ([`WindowRegistry::open_target`]).
    pub(super) fn open_target(
        &self,
        target: flui_platform::OpenTarget,
        main: Option<PresentationAddress>,
    ) -> crate::app::window_registry::OpenDestination {
        self.0.windows.borrow().open_target(target, main)
    }

    /// Lease the presentation's driver, first applying a resize that arrived
    /// while it was out.
    fn checkout(&self, address: PresentationAddress) -> Option<FrameDriverLease> {
        let mut lease = self.0.drivers.borrow().checkout_presentation(address)?;
        let deferred = self
            .0
            .pending_resizes
            .borrow()
            .iter()
            .find(|resize| resize.0 == address)
            .copied();
        if let Some(deferred @ (_, metrics)) = deferred {
            lease.resize(metrics);
            // Taken once it has applied: a resize that panics is tried again at
            // the next checkout, and a newer one deferred meanwhile stays.
            self.0
                .pending_resizes
                .borrow_mut()
                .retain(|resize| *resize != deferred);
        }
        Some(lease)
    }

    pub(super) fn frame_address(&self, address: PresentationAddress, runtime: &mut UiRuntime) {
        // Some window systems give a window nobody sees a frame all the same
        // (Win32, X11): it asks for the turn that serves the runtime, so one
        // pace bounds the runtime wherever it runs (ADR-0507).
        if !runtime.runs_frames() {
            super::host::ask_owner_turn();
            return;
        }
        if let Some(mut lease) = self.checkout(address) {
            lease.wake(runtime);
        }
    }

    /// The turn without a frame of a runtime that runs none
    /// (`serve_unseen_runtimes`): the wake of the driver of one of its windows,
    /// which settles what its earlier frames and the closes left, or the
    /// runtime's own work alone while no driver is there to run it.
    pub(super) fn background(&self, id: flui_foundation::UiRuntimeId, runtime: &mut UiRuntime) {
        let address = self.0.drivers.borrow().address_of_runtime(id);
        match address.and_then(|address| self.checkout(address)) {
            Some(mut lease) => lease.wake(runtime),
            None => runtime.pump_background(),
        }
    }

    pub(super) fn installed(&self, address: PresentationAddress) {
        if let Some(mut lease) = self.checkout(address) {
            lease.installed();
        }
    }

    /// Resize the presentation's surface. A driver that is out on a frame
    /// takes the resize when it is next checked out, so its surface is never
    /// left at the old size; a later resize replaces one still waiting.
    pub(super) fn resize(
        &self,
        address: PresentationAddress,
        metrics: flui_foundation::geometry::WindowMetrics,
    ) {
        if let Some(mut lease) = self.checkout(address) {
            lease.resize(metrics);
            return;
        }
        let mut pending = self.0.pending_resizes.borrow_mut();
        pending.retain(|resize| resize.0 != address);
        pending.push((address, metrics));
    }

    pub(super) fn fence_presentation(&self, address: PresentationAddress) {
        let sizing = self
            .0
            .text_sizing
            .borrow()
            .iter()
            .find(|entry| entry.address() == address)
            .cloned();
        if let Some(sizing) = sizing {
            sizing.fence();
        }
        self.0.drivers.borrow().fence_presentation(address);
    }

    pub(super) fn retire_presentation(&self, address: PresentationAddress) {
        let sizing = {
            let mut entries = self.0.text_sizing.borrow_mut();
            entries
                .iter()
                .position(|entry| entry.address() == address)
                .map(|index| entries.remove(index))
        };
        if let Some(sizing) = sizing {
            sizing.fence();
            self.0.retirement.text_sizing(sizing);
        }
        self.0.windows.borrow_mut().remove_presentation(address);
        self.0
            .pending_resizes
            .borrow_mut()
            .retain(|resize| resize.0 != address);
        self.0.drivers.borrow_mut().retire_presentation(address);
        self.0
            .retirement
            .close_handlers(self.0.close_requests.take(address));
    }

    pub(super) fn retire_all(&self) -> usize {
        let sizing = std::mem::take(&mut *self.0.text_sizing.borrow_mut());
        for sizing in sizing {
            sizing.fence();
            self.0.retirement.text_sizing(sizing);
        }
        let removed = self.0.windows.borrow_mut().clear();
        self.0.drivers.borrow_mut().retire_all();
        self.0
            .retirement
            .close_handlers(self.0.close_requests.take_all());
        removed
    }

    pub(super) fn sweep_retired(&self) {
        self.0.drivers.borrow_mut().sweep_retired();
    }

    pub(in crate::app) fn text_sizing_deadline(&self) -> Option<web_time::Instant> {
        self.0
            .text_sizing
            .borrow()
            .iter()
            .filter_map(|entry| entry.deadline())
            .min()
    }

    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(in crate::app) fn frame_deadline(
        &self,
        logical: &flui_runtime::owner::OwnerHost,
    ) -> Option<web_time::Instant> {
        self.0.drivers.borrow().next_wake(logical)
    }

    pub(super) fn refresh_text_sizing(
        &self,
        logical: &flui_runtime::owner::OwnerHost,
        effects: &dyn flui_runtime::owner::OwnerEffects,
        completion_wake: bool,
    ) {
        let entries = self.0.text_sizing.borrow().clone();
        for entry in entries {
            if let Ok(dispatcher) = logical.presentation_dispatcher(entry.address()) {
                entry.refresh(&dispatcher, effects, completion_wake, || {
                    self.contains_address(entry.address())
                });
            }
        }
    }

    /// Before a frame: `NativeTextSizing::refresh_stale` of each window that has one.
    pub(super) fn refresh_stale_text_sizing(
        &self,
        logical: &flui_runtime::owner::OwnerHost,
        effects: &dyn flui_runtime::owner::OwnerEffects,
    ) {
        if self.0.text_sizing.borrow().is_empty() {
            return;
        }
        let entries = self.0.text_sizing.borrow().clone();
        for entry in entries {
            if let Ok(dispatcher) = logical.presentation_dispatcher(entry.address()) {
                entry.refresh_stale(&dispatcher, effects, || {
                    self.contains_address(entry.address())
                });
            }
        }
    }

    pub(super) fn resolve_text_sizing(
        &self,
        frontier: flui_runtime::owner::TextSizingFrontier,
        effects: &dyn flui_runtime::owner::OwnerEffects,
    ) -> Option<flui_runtime::owner::TextSizingFrontier> {
        let entry = self
            .0
            .text_sizing
            .borrow()
            .iter()
            .find(|entry| entry.address() == frontier.address())
            .cloned();
        match entry {
            Some(entry) => {
                entry.resolve(frontier, effects, || self.contains_address(entry.address()))
            }
            None => Some(frontier),
        }
    }
}

impl Drop for NativeState {
    fn drop(&mut self) {
        for sizing in self.text_sizing.get_mut().drain(..) {
            sizing.fence();
            self.retirement.text_sizing(sizing);
        }
        self.windows.get_mut().clear();
        self.drivers.get_mut().retire_all();
        self.retirement
            .close_handlers(self.close_requests.take_all());
        let mut failure = flui_foundation::panic::FirstPanic::new();
        self.retirement.drain(&mut failure);
        failure.resume();
    }
}
