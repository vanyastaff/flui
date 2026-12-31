//! The host-side window: a [`PlatformWindow`] plus what only a composition
//! root may reach.
//!
//! [`PlatformWindow`] is the per-window contract the framework programs
//! against, and it names no AccessKit type (ADR-0082 §1). The accessibility
//! bridge speaks AccessKit, so it is reached through this subtrait instead:
//! [`Platform::open_window`](crate::Platform::open_window),
//! [`WindowOpen::Ready`](crate::WindowOpen::Ready) and
//! [`PendingWindow`](crate::PendingWindow) hand the runner an
//! `Rc<dyn HostWindow>`, the runner reads [`HostWindow::accessibility`] once
//! and passes the window on as an `Rc<dyn PlatformWindow>` (an upcast).
//!
//! Every backend fixes its bridge when it builds the window, so reading it
//! once at open time sees the same bridge a later read would.
//!
//! The downcast to a host's own window is here too, not on the open
//! [`PlatformWindow`] (ADR-0151 §8): [`Any`] is a supertrait of
//! [`HostWindow`], so a `&dyn HostWindow` upcasts to `&dyn Any`. The OS
//! extensions (`WindowsWindowExt`, `MacOSWindowExt`) are implemented for
//! `dyn HostWindow` over that upcast and answer `None` for another host's
//! window.
//!
//! The window's text-store host (ADR-0135) is owner-thread state, so it is
//! not read here directly: [`HostWindow::text_store_host`] takes an
//! `OwnerThreadToken` that only this crate mints, on the thread that owns
//! the window (through [`OwnerPlatform`](crate::OwnerPlatform) and the
//! text sizing capture).

use std::any::Any;
use std::rc::Rc;

use flui_platform::PlatformWindow;
use flui_platform::text::store::TextStoreHost;
use flui_semantics::platform::PlatformAccessibility;

mod sealed {
    use std::marker::PhantomData;

    /// Proof that a call runs on the platform's owner thread: minted inside
    /// this crate where that thread is proven, by
    /// [`OwnerPlatform`](crate::OwnerPlatform) (which only that thread can
    /// hold) for a window's text-store host and for the host's drag
    /// transport, data store and session-end release, and itself neither
    /// `Send` nor `Sync`. Public in a private module, so no other crate can
    /// name or build one, and a method that takes it cannot be called
    /// outside this crate.
    ///
    /// It proves the owner thread, not the window's thread: a backend
    /// whose windows belong to the thread that created them (Win32) checks
    /// that itself before it hands out a host.
    #[derive(Debug)]
    pub struct OwnerThreadToken(PhantomData<*const ()>);

    impl OwnerThreadToken {
        pub(crate) const fn new() -> Self {
            Self(PhantomData)
        }
    }

    /// The seal of [`HostWindow`](super::HostWindow): public in a private
    /// module, so no other crate can implement it.
    #[diagnostic::on_unimplemented(
        message = "`{Self}` cannot implement `HostWindow`: the trait is sealed",
        label = "not a window of a host in `flui-native`",
        note = "only the windows the core host builds implement `HostWindow` (inside `flui-native`, a new window adds `impl CoreHostWindow for` it); a test double implements `PlatformWindow`, which stays open (ADR-0151 §5)"
    )]
    pub trait Sealed {
        /// What the window delivers to the handler it was opened with.
        fn delivery(&self) -> &crate::owner::window_delivery::WindowDelivery;
    }

    /// A window a host in this crate builds; each implements it beside its
    /// `HostWindow`. The seal reaches them through one generic
    /// implementation rather than one per window, so the compiler's account
    /// of a refused outside `impl HostWindow` names the same implementations
    /// on every target and feature set. It is `'static`, which the
    /// [`Any`](std::any::Any) supertrait of `HostWindow` asks of every window.
    pub trait CoreHostWindow: 'static {
        /// What the window delivers to the handler it was opened with.
        fn window_delivery(&self) -> &crate::owner::window_delivery::WindowDelivery;
    }

    #[diagnostic::do_not_recommend]
    impl<W: CoreHostWindow> Sealed for W {
        fn delivery(&self) -> &crate::owner::window_delivery::WindowDelivery {
            self.window_delivery()
        }
    }
}

pub(crate) use sealed::{CoreHostWindow, OwnerThreadToken};

/// What `window` delivers to the handler it was opened with.
pub(crate) fn delivery_of(
    window: &dyn HostWindow,
) -> &crate::owner::window_delivery::WindowDelivery {
    sealed::Sealed::delivery(window)
}

/// A window as a backend hands it to the composition root.
///
/// Implemented by every backend window next to its [`PlatformWindow`] impl,
/// and sealed (ADR-0151 §5): a private supertrait keeps every implementation
/// in this crate, so an outside `impl HostWindow` does not compile
/// (`trybuild_ui::ui_tests` pins the error). A test double handed to the
/// framework implements [`PlatformWindow`], which stays open.
///
/// [`Any`] is a supertrait, so a `&dyn HostWindow` upcasts to `&dyn Any` and
/// downcasts to its host's own type, which the crate's OS extensions
/// (`WindowsWindowExt`, `MacOSWindowExt`) downcast to: a window of another
/// host is not that type, and they answer `None` for it (ADR-0151 §8). The
/// downcast is the host's, not the window contract's: the framework programs
/// against [`PlatformWindow`], which offers none. The native hosts' window
/// types are not public, so outside this crate only the headless host's
/// window can be named and downcast to (`HeadlessHostWindow`, its test
/// controls). Upcast the window itself, never its `Rc`, which is `Any` too:
///
/// ```rust
/// # use std::any::Any;
/// # use std::rc::Rc;
/// # use flui_native::HostWindow;
/// fn host_own<W: HostWindow>(window: &Rc<dyn HostWindow>) -> Option<&W> {
///     let window: &dyn Any = &**window;
///     window.downcast_ref::<W>()
/// }
/// ```
pub trait HostWindow: Any + sealed::Sealed + PlatformWindow {
    /// Acquire this presentation's native numeric converter on the owner lane.
    /// Pending acquisition owns a completion wake obligation; no frame path waits.
    /// The hidden token is minted by `capture_text_sizing`, which takes the owner.
    /// Every window answers what its table's text position answers.
    ///
    /// # Errors
    /// Refuses a closed presentation, wrong owner or failed native capture.
    fn capture_text_sizing(
        &self,
        owner: OwnerThreadToken,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError>;

    /// This window's accessibility bridge: the one its table's accessibility
    /// position made for it, which on a platform with no accessibility
    /// integration is never active (`Absent`). `None` only from a window that
    /// has no bridge at all; a composition root that gets `None` never
    /// enables semantics assembly.
    fn accessibility(&self) -> Option<Rc<dyn PlatformAccessibility>>;

    /// This window's text-store host (ADR-0135), for a backend whose input
    /// methods pull from the focused field's store; `None` for a push-model
    /// backend (it offers [`PlatformWindow::text_input`]) or one with no
    /// input-method integration. Every window answers what its table's text
    /// position answers.
    ///
    /// The token proves the platform's owner thread; an implementation whose
    /// windows are bound to their creating thread checks that the caller is
    /// on it, and answers `None` otherwise.
    ///
    /// Callable only inside this crate, because only this crate, on the
    /// owner thread (through [`OwnerPlatform`](crate::OwnerPlatform)),
    /// can build the token. Outside it, the token's type is not exported
    /// beside this trait (`tests/ui/owner_thread_token_is_private.rs`), nor conjured by
    /// `Default` (`tests/ui/owner_thread_token_has_no_default.rs`); `tests/compiler_guards.rs`
    /// pins both diagnostics beside a valid owner-capability caller.
    fn text_store_host(&self, owner: OwnerThreadToken) -> Option<Rc<dyn TextStoreHost>>;

    /// What the window system does with this window's last frame while it
    /// keeps the window off the screen: kept and shown again on uncovering
    /// by AppKit's compositor; discarded or never drawn on every other host
    /// (X11 without a compositing manager keeps no image, a suspended Wayland
    /// toplevel's frames are held, and Win32, mobile and the Web tell no
    /// covering). Every host names its own.
    fn occluded_surface(&self) -> flui_platform::OccludedSurface;

    /// Shows `color` where the window's frames do not reach, which would show the system's colour:
    /// beside the frame of one orientation while a phone turns to the other, in what a window grew
    /// by before its frame came, under a native view that has painted nothing. The composition root
    /// passes the colour the frames clear to (ADR-0469 §1), each new one once. A window with a
    /// material shows that instead, but under a native view. A phone's system bars take the icons
    /// that are seen on the colour, until the content asks for others (ADR-0232).
    ///
    /// It does nothing where the host has no such place, or fills it itself.
    fn set_uncovered_color(&self, _color: flui_painting::styling::OpaqueColor) {}
}
