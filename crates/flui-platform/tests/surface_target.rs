//! The window stays on its owner thread; its surface target crosses
//! (ADR-0254 §5).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::DataTransferId;
use flui_foundation::geometry::Bounds;
use flui_platform::haptics::PlatformHaptics;
use flui_platform::testing::NoNativeSurface;
use flui_platform::text::store::TextStoreStatus;
use flui_platform::transfer::data::{
    DragTransport, DropConclusion, DropFeedback, RepresentationIndex, TransferError,
    TransferLimits, TransferRequest,
};
use flui_platform::transfer::drag::{DragError, OsDragRequest, OsDragStart, PlatformDragSource};
use flui_platform::{
    HapticFeedback, PlatformSystemChrome, PlatformSystemNavigation, PlatformTextInput,
    PlatformWindow, SurfaceTarget, SystemBar, SystemNavigationState, SystemUiOverlayStyle,
    Unsupported, UnsupportedReason,
};
use raw_window_handle::{HandleError, HasDisplayHandle, HasWindowHandle};
use static_assertions::{assert_impl_all, assert_not_impl_any};

// No window, nor any pointer to one, is `Send` or `Sync` (ADR-0254 §5).
assert_not_impl_any!(dyn PlatformWindow: Send, Sync);
assert_not_impl_any!(Rc<dyn PlatformWindow>: Send, Sync);
assert_not_impl_any!(Arc<dyn PlatformWindow>: Send, Sync);
assert_not_impl_any!(&'static dyn PlatformWindow: Send, Sync);

// Window-scoped capability traits and the platform drag transport are
// owner-thread contracts (ADR-0323 §4, ADR-0327 §1): none requires `Send` or
// `Sync`.
assert_not_impl_any!(dyn PlatformTextInput: Send, Sync);
assert_not_impl_any!(dyn PlatformHaptics: Send, Sync);
assert_not_impl_any!(dyn PlatformSystemChrome: Send, Sync);
assert_not_impl_any!(dyn PlatformSystemNavigation: Send, Sync);
assert_not_impl_any!(dyn PlatformDragSource: Send, Sync);
assert_not_impl_any!(dyn DragTransport: Send, Sync);

// `a_surface_target_is_send_sync_and_unavailable_after_close`, the const
// half: the target is what a renderer may own on any thread.
assert_impl_all!(
    Arc<dyn SurfaceTarget>: HasWindowHandle, HasDisplayHandle, Send, Sync
);

// An error goes up through `?` to a caller on any thread, whatever the command it was about holds.
assert_impl_all!(flui_platform::CommandRefusal: std::error::Error, Send, Sync);

struct OwnerLocalCapability {
    calls: Rc<Cell<u32>>,
}

impl PlatformTextInput for OwnerLocalCapability {
    fn set_ime_allowed(&self, _: bool) {
        self.calls.set(self.calls.get() + 1);
    }

    fn set_ime_cursor_area(&self, _: Bounds<f64>) {
        self.calls.set(self.calls.get() + 1);
    }

    fn discard_composition(&self) {
        self.calls.set(self.calls.get() + 1);
    }

    fn set_field_status(&self, _: TextStoreStatus) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl PlatformHaptics for OwnerLocalCapability {
    fn perform(&self, _: HapticFeedback) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl PlatformSystemChrome for OwnerLocalCapability {
    fn set_overlay_style(&self, _: SystemBar, _: Option<SystemUiOverlayStyle>) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl PlatformSystemNavigation for OwnerLocalCapability {
    fn set_state(&self, _: &SystemNavigationState) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl PlatformDragSource for OwnerLocalCapability {
    fn start_timing(&self) -> OsDragStart {
        self.calls.set(self.calls.get() + 1);
        OsDragStart::OnLeavingWindow
    }

    fn start(&self, _: OsDragRequest) -> Result<(), DragError> {
        self.calls.set(self.calls.get() + 1);
        Err(DragError::Unsupported(Unsupported::new(
            UnsupportedReason::NotOnThisPlatform,
        )))
    }
}

impl DragTransport for OwnerLocalCapability {
    fn request(
        &self,
        id: DataTransferId,
        _: RepresentationIndex,
        _: TransferLimits,
    ) -> TransferRequest {
        self.calls.set(self.calls.get() + 1);
        TransferRequest::ready(Err(TransferError::StaleOffer(id)))
    }

    fn update_drop_feedback(&self, _: DataTransferId, _: DropFeedback) {
        self.calls.set(self.calls.get() + 1);
    }

    fn conclude_drop(&self, _: DataTransferId, _: DropConclusion) {
        self.calls.set(self.calls.get() + 1);
    }
}

#[test]
fn owner_local_window_capabilities_need_no_thread_bounds() {
    let calls = Rc::new(Cell::new(0));
    let capability = Rc::new(OwnerLocalCapability {
        calls: Rc::clone(&calls),
    });
    let text: Rc<dyn PlatformTextInput> = capability.clone();
    let haptics: Rc<dyn PlatformHaptics> = capability.clone();
    let chrome: Rc<dyn PlatformSystemChrome> = capability.clone();
    let nav: Rc<dyn PlatformSystemNavigation> = capability.clone();
    let drag: Rc<dyn PlatformDragSource> = capability.clone();
    let transport: Rc<dyn DragTransport> = capability;

    text.set_ime_allowed(true);
    haptics.perform(HapticFeedback::SelectionClick);
    chrome.set_overlay_style(SystemBar::Status, Some(SystemUiOverlayStyle::Dark));
    nav.set_state(&SystemNavigationState::new(true, Some("/".to_owned())));
    assert_eq!(drag.start_timing(), OsDragStart::OnLeavingWindow);
    transport.conclude_drop(DataTransferId::new(1), DropConclusion::Taken);
    assert_eq!(calls.get(), 6);
}

#[test]
fn a_window_with_no_native_surface_hands_out_no_handle() {
    let target: Arc<dyn SurfaceTarget> = Arc::new(NoNativeSurface);
    assert!(matches!(
        target.window_handle(),
        Err(HandleError::Unavailable)
    ));
    assert!(matches!(
        target.display_handle(),
        Err(HandleError::Unavailable)
    ));
    target.pre_present_notify(None, flui_platform::SwapChainStatistics::None);
}
