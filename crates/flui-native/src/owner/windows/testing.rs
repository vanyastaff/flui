//! A Win32 host of the owner's own for tests: the window hooks a test gives
//! it (none by default), sources that report nothing and a drag position that
//! takes no drags ([`QuietHost`]), and the windows of a loop that opens none
//! ([`NoWindows`]). The loop's tests run over it without the host table; two
//! of its instances are two hosts.

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};

use flui_foundation::geometry::Point;
use flui_foundation::{DataTransferId, PopupId};
use flui_platform::transfer::drag::{DragError, OsDragRequest, OsDragStart, PlatformDragSource};
use flui_platform::transfer::{
    DragTransport, DropConclusion, DropFeedback, NullDragTransport, RepresentationIndex,
    TransferLimits, TransferRequest,
};
use flui_platform::{DisplayId, DisplaySnapshot, SystemPreferences};

use super::broadcast::Subscriber;
use super::control::{
    OwnerLifecycle, OwnerMessages, OwnerObjects, OwnerPost, OwnerPreferences, OwnerSeeds,
    OwnerWindow,
};
use super::{
    ClassWindows, CreatedWindow, HostDisplays, HostDrag, WindowBridges, WindowChrome, WindowClass,
    WindowHooks, WindowInputs, WindowRef, WindowTexts, WindowsHost,
};
use crate::error::PlatformError;
use crate::host::{Absent, Accessibility, WindowAccessibility, position};
use crate::owner::OpenWindows;
use crate::owner::app_delivery::AppDelivery;
use crate::owner::notices::testing::NoNotices;
use crate::owner::notices::{NoticeChannel, StaleOnWake};
use crate::owner::sources::SystemPreferenceSource;
use flui_platform::text::store::TextStoreHost;

/// The hooks of a test host's window class, in the order the class's
/// procedure offers them a message.
pub(crate) trait ClassHooks: 'static {
    /// The hooks, made once per owner thread as the class is.
    fn hooks() -> WindowHooks;
}

/// A window class with no hooks: every message goes to `DefWindowProcW`.
pub(crate) struct NoHooks;

impl ClassHooks for NoHooks {
    fn hooks() -> WindowHooks {
        Rc::new([])
    }
}

/// A Win32 host whose window class has the hooks of `C` (none by default),
/// whose sources report nothing and whose drag position takes no drags.
pub(crate) struct QuietHost<C = NoHooks>(PhantomData<fn() -> C>);

impl<C: ClassHooks> WindowsHost for QuietHost<C> {
    /// A test process's arguments are its harness's: nothing launched it.
    fn launch_arguments() -> Vec<std::ffi::OsString> {
        Vec::new()
    }

    fn window_class() -> WindowClass {
        WindowClass {
            hooks: C::hooks(),
            input: Rc::new(NoInputs),
            text: Rc::new(NoTexts),
            chrome: Rc::new(NoChrome),
            accessibility: Rc::new(NoBridges),
            haptics: Rc::new(()),
            modal_loops: Rc::default(),
            held_paints: Rc::default(),
        }
    }

    fn preferences(_: &OwnerSeeds<'_>) -> Result<Rc<dyn OwnerPreferences>, PlatformError> {
        Ok(Rc::new(NoPreferences))
    }

    fn notices(_: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
        Rc::new(NoNotices)
    }

    fn lifecycle(_: &OwnerSeeds<'_>) -> Rc<dyn OwnerLifecycle> {
        Rc::new(NoLifecycle)
    }

    fn broadcast_subscribers(_: &OwnerObjects<'_>) -> Vec<Rc<dyn Subscriber>> {
        Vec::new()
    }

    fn displays() -> Arc<dyn HostDisplays> {
        Arc::new(NoDisplays)
    }

    fn drag() -> Rc<dyn HostDrag> {
        Rc::new(NoDrag)
    }
}

/// No window, for a loop a test builds without opening one.
#[derive(Debug)]
pub(crate) struct NoWindows;

impl OpenWindows for NoWindows {
    fn is_empty(&self) -> bool {
        true
    }
}

impl ClassWindows for NoWindows {
    fn redraw_for_deadline(&self) {}

    fn paint_invalid(&self) {}

    fn release(&self) {}

    #[cfg(feature = "single-instance")]
    fn shows_any(&self) -> bool {
        false
    }

    #[cfg(feature = "single-instance")]
    fn activate_forwarded(&self) {}
}

/// An input that holds no window.
pub(crate) struct NoInputs;

impl WindowInputs for NoInputs {
    fn hovered(&self, _window: WindowRef) -> Option<bool> {
        None
    }

    fn press_kind(
        &self,
        _window: WindowRef,
        _press: flui_platform::input::pointer::PressId,
    ) -> Option<flui_platform::input::pointer::PointerKind> {
        None
    }

    fn has_open_press(&self, _window: WindowRef) -> Option<bool> {
        None
    }

    fn pen_in_range(
        &self,
        _window: WindowRef,
        _device: Option<flui_platform::input::pointer::DeviceId>,
    ) -> Option<u64> {
        None
    }

    fn popup_opened(&self, _: WindowRef, _: PopupId, _: HWND, _: Point<i32>) {}

    fn popup_closed(&self, _: WindowRef, _: HWND) {}

    fn popup_message(
        &self,
        _: WindowRef,
        _: HWND,
        _: u32,
        _: WPARAM,
        _: LPARAM,
    ) -> Option<LRESULT> {
        None
    }
}

/// System preferences that are never read and never change.
pub(crate) struct NoPreferences;

impl SystemPreferenceSource for NoPreferences {
    fn sample(&self) -> Result<SystemPreferences, PlatformError> {
        Ok(SystemPreferences::default())
    }

    /// Nothing changes, so nothing waits for a delivery.
    fn delivered(&self, _: &SystemPreferences) {}
}

impl Subscriber for NoPreferences {
    fn message(&self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        None
    }
}

impl OwnerPreferences for NoPreferences {
    fn retry_deadline(&self) -> Option<web_time::Instant> {
        None
    }

    fn saves_energy(&self) -> bool {
        false
    }

    fn broadcasts(&self) -> Rc<dyn Subscriber> {
        Rc::new(Self)
    }

    fn mouse_gestures(
        &self,
        _: u32,
    ) -> Result<flui_platform::GesturePreferences, flui_platform::PreferenceQueryError> {
        Err(flui_platform::Unsupported::new(flui_platform::UnsupportedReason::NotRegistered).into())
    }
}

/// A lifecycle that hears no broadcast and holds no session end.
pub(crate) struct NoLifecycle;

impl Subscriber for NoLifecycle {
    fn message(&self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        None
    }
}

impl OwnerLifecycle for NoLifecycle {
    fn release_session_end(&self) {}
}

/// Displays the source holds none of.
pub(crate) struct NoDisplays;

impl StaleOnWake for NoDisplays {
    fn mark_stale(&self) {}
}

impl HostDisplays for NoDisplays {
    fn snapshot(&self) -> Result<DisplaySnapshot, PlatformError> {
        Ok(DisplaySnapshot::empty())
    }

    fn invalidate(&self) {}

    fn published(&self) -> DisplaySnapshot {
        DisplaySnapshot::empty()
    }

    fn display_of_window(&self, _: HWND) -> Option<DisplayId> {
        None
    }

    fn nearest_monitor(&self, _: HWND) -> Option<std::num::NonZeroIsize> {
        None
    }

    fn sample_count(&self) -> usize {
        0
    }
}

/// A transport that takes and starts no drags, and leaves the owner window's
/// messages to the rest.
pub(crate) struct NoDrag;

impl OwnerMessages for NoDrag {
    fn attach(&self, _owner: OwnerPost) {}

    fn message(&self, _owner: &OwnerWindow, _message: u32) -> Option<LRESULT> {
        None
    }

    fn destroyed(&self) {}
}

impl DragTransport for NoDrag {
    fn request(
        &self,
        id: DataTransferId,
        representation: RepresentationIndex,
        limits: TransferLimits,
    ) -> TransferRequest {
        NullDragTransport.request(id, representation, limits)
    }

    fn update_drop_feedback(&self, _id: DataTransferId, _feedback: DropFeedback) {}

    fn conclude_drop(&self, _id: DataTransferId, _conclusion: DropConclusion) {}
}

impl PlatformDragSource for NoDrag {
    fn start_timing(&self) -> OsDragStart {
        OsDragStart::OnLeavingWindow
    }

    fn start(&self, _request: OsDragRequest) -> Result<(), DragError> {
        Err(
            flui_platform::Unsupported::new(flui_platform::UnsupportedReason::NotOnThisPlatform)
                .into(),
        )
    }
}

impl HostDrag for NoDrag {
    fn drag_source(self: Rc<Self>, _window: WindowRef) -> Rc<dyn PlatformDragSource> {
        self
    }

    fn register_target(
        self: Rc<Self>,
        _window: &CreatedWindow,
    ) -> Option<Box<dyn super::DropTarget>> {
        None
    }
}

/// A text input that holds no window.
pub(crate) struct NoTexts;

impl WindowTexts for NoTexts {
    fn store_host(&self, _window: WindowRef) -> Option<Rc<dyn TextStoreHost>> {
        None
    }
}

/// A window hook that holds no window.
pub(crate) struct NoChrome;

impl WindowChrome for NoChrome {
    fn regions_answer_the_hit_test(&self, _window: WindowRef) -> Option<bool> {
        None
    }
}

/// A window as the class's hooks are told of it, under an identity of its
/// own and with no native window behind it: for a hook that keeps only what
/// names the window.
pub(crate) fn created_window() -> CreatedWindow {
    CreatedWindow {
        hwnd: HWND::default(),
        identity: super::WindowIdentity::mint_from(super::WindowIdentity::source()),
        client_size: (0, 0),
        scale: super::WindowScale::unscaled(),
        delivery: Rc::new(crate::owner::window_delivery::WindowDelivery::new(
            flui_platform::testing::RecordingWindowHandler::new(),
            flui_platform::input::capabilities::InputCapabilities::UNAVAILABLE,
        )),
        app_hooks: Rc::new(std::cell::RefCell::new(super::AppHooks::new(
            Rc::new(AppDelivery::new()),
            std::sync::Weak::new(),
        ))),
        preferences: Rc::new(NoPreferences),
        hooks: Rc::new([]),
        apartment: super::com_apartment::ComApartment::enter()
            .expect("the test thread enters its COM apartment"),
        drag: Rc::new(NoDrag),
    }
}

/// Bridges no assistive technology reaches.
pub(crate) struct NoBridges;

impl WindowBridges for NoBridges {
    fn open(&self, window: WindowRef) -> Rc<dyn WindowAccessibility> {
        <Absent<position::Accessibility> as Accessibility<WindowRef>>::for_window(&window)
    }
}
