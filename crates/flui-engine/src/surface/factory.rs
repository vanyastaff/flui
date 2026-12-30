//! The owner's factory of window surfaces over the GPU context's one instance
//! (ADR-0305 §2).
//!
//! The instance is made on the host's [`DisplayConnection`] and keeps it for
//! its whole life: wgpu reads the instance's display at every surface it
//! creates, with `expect`, so a display taken from a window would panic on
//! the next window's surface once the first window had closed. The factory
//! holds the same connection and compares a target's display with it before
//! wgpu sees the target.
//!
//! The factory is owner-local: it is built on an [`Rc`], so code that makes a
//! surface on a window from the raster thread does not compile. That is where the
//! Apple and Android targets answer `Unavailable`. The surface it makes is `Send`
//! and travels to the executor in a `RasterCommand::Attach` or `Restore`, with the
//! layers of a window composed of them, whose surfaces the slot makes
//! (`surface::layers`, ADR-0500).

use std::{fmt, rc::Rc, sync::Arc};

use flui_platform::{DisplayConnection, SurfaceTarget};

use crate::{
    error::{Error, Result},
    surface::layers::{HeldSurface, LayeredChains},
    surface::lease::{SurfaceLease, probe_target},
    surface::target::WindowTarget,
};

/// `target` as the surface lease holds it, after the checks every surface
/// passes before wgpu sees it: the target answers its handles, and its
/// display is `display`.
///
/// # Errors
/// [`Error::SurfaceTargetUnavailable`] for a target whose handles do
/// not answer; [`Error::SurfaceOnForeignDisplay`] for one on another
/// display, or any target when `display` answers none.
pub(crate) fn checked_target(
    display: &dyn DisplayConnection,
    target: &Arc<dyn SurfaceTarget>,
) -> Result<Arc<dyn WindowTarget>> {
    // `Arc<dyn SurfaceTarget>` cannot upcast to `Arc<dyn WindowTarget>`: the
    // platform's trait cannot name this crate's as a supertrait.
    let leased: Arc<dyn WindowTarget> = Arc::new(Arc::clone(target));
    probe_target(&leased)?;
    let theirs = target
        .display_handle()
        .map_err(Error::surface_target_unavailable)?
        .as_raw();
    match display.display_handle() {
        Ok(ours) if ours.as_raw() == theirs => Ok(leased),
        Ok(_) | Err(_) => Err(Error::SurfaceOnForeignDisplay),
    }
}

/// What the factory shares between its clones.
struct FactoryParts {
    instance: wgpu::Instance,
    display: Arc<dyn DisplayConnection>,
}

/// Makes window surfaces over the GPU context's instance, on the owner thread
/// (ADR-0305 §2).
///
/// From [`GpuContext::bootstrap`](crate::GpuContext::bootstrap). Not `Send`
/// and not `Sync`: its parts sit behind an [`Rc`].
#[derive(Clone)]
pub struct SurfaceFactory {
    parts: Rc<FactoryParts>,
}

static_assertions::assert_not_impl_any!(SurfaceFactory: Send, Sync);

impl fmt::Debug for SurfaceFactory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SurfaceFactory")
            .finish_non_exhaustive()
    }
}

impl SurfaceFactory {
    /// Whether `other` is a clone of this factory, so its surfaces are made
    /// on the same instance: what a test of an owner that replaces its
    /// factory checks.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn is_clone_of(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.parts, &other.parts)
    }

    pub(crate) fn new(instance: wgpu::Instance, display: Arc<dyn DisplayConnection>) -> Self {
        Self {
            parts: Rc::new(FactoryParts { instance, display }),
        }
    }

    /// A surface over `target`, not yet configured: it gets its size in the
    /// slot it is attached to.
    ///
    /// # Errors
    /// - [`Error::SurfaceTargetUnavailable`]: the target's handles do
    ///   not answer (a closed window, a suspended Android surface).
    /// - [`Error::SurfaceOnForeignDisplay`]: the target is on another
    ///   display than the context's, or the context has no display.
    /// - [`Error::SurfaceCreation`]: wgpu refused the surface.
    pub fn create(&self, target: Arc<dyn SurfaceTarget>) -> Result<PendingSurface> {
        let leased = checked_target(&*self.parts.display, &target)?;
        let surface = self
            .parts
            .instance
            .create_surface(Arc::clone(&leased))
            .map_err(Error::surface_creation)?;
        Ok(PendingSurface::new(
            leased,
            target,
            (surface, &self.parts.instance),
            self.parts.display.waits_for_room(),
        ))
    }
}

/// A window's surface, made by the [`SurfaceFactory`] and not configured yet:
/// it travels to the raster executor in a slot's
/// [`RasterCommand::Attach`](crate::executor::RasterCommand::Attach) or
/// [`RasterCommand::Restore`](crate::executor::RasterCommand::Restore).
pub struct PendingSurface {
    /// The surface and the target it needs (ADR-0063): the surface drops first.
    pub(crate) lease: SurfaceLease<HeldSurface>,
    /// The same target, which the slot tells before each present.
    pub(crate) target: Arc<dyn SurfaceTarget>,
    /// What the surfaces on the window's layers are made on.
    pub(crate) instance: wgpu::Instance,
}

static_assertions::assert_impl_all!(PendingSurface: Send);

impl fmt::Debug for PendingSurface {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingSurface")
            .finish_non_exhaustive()
    }
}

impl PendingSurface {
    pub(crate) fn new(
        leased: Arc<dyn WindowTarget>,
        target: Arc<dyn SurfaceTarget>,
        (surface, instance): (wgpu::Surface<'static>, &wgpu::Instance),
        host_waits: bool,
    ) -> Self {
        let held = HeldSurface::on_window(surface);
        Self {
            lease: SurfaceLease::from_parts(leased, held, target.frame_pacing(), host_waits),
            target,
            instance: instance.clone(),
        }
    }

    /// The layers of the window, where its swap chains go on layers: asked on the
    /// thread that presents, once the layers of the surface before are dropped.
    pub(crate) fn layers(&self, adapter: &wgpu::Adapter) -> Option<LayeredChains> {
        LayeredChains::of(&self.target, &self.instance, adapter)
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::c_ulong, sync::Arc};

    use flui_platform::{DisplayConnection, SurfaceTarget, SwapChainStatistics};
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
        RawWindowHandle, WindowHandle, XcbDisplayHandle, XlibDisplayHandle, XlibWindowHandle,
    };

    use super::{SurfaceFactory, checked_target};
    use crate::error::Error;

    /// A display handle without a connection pointer, told apart by kind and
    /// screen, so no handle here has a pointee whose validity matters (and
    /// the doubles stay `Send + Sync`, which a raw handle is not).
    #[derive(Debug, Clone, Copy)]
    enum Handle {
        Xlib(i32),
        Xcb(i32),
    }

    impl Handle {
        fn borrowed(self) -> DisplayHandle<'static> {
            let raw = match self {
                Self::Xlib(screen) => RawDisplayHandle::Xlib(XlibDisplayHandle::new(None, screen)),
                Self::Xcb(screen) => RawDisplayHandle::Xcb(XcbDisplayHandle::new(None, screen)),
            };
            // SAFETY: neither handle carries a pointer, so there is no
            // pointee for `borrow_raw`'s contract to protect.
            #[expect(unsafe_code, reason = "test double: a handle without a pointer")]
            unsafe {
                DisplayHandle::borrow_raw(raw)
            }
        }
    }

    /// A display connection, and whether its host waits for the room of a swap
    /// chain.
    struct Display(Option<Handle>, bool);

    impl HasDisplayHandle for Display {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            self.0
                .map(Handle::borrowed)
                .ok_or(HandleError::NotSupported)
        }
    }

    impl DisplayConnection for Display {
        fn waits_for_room(&self) -> bool {
            self.1
        }
    }

    /// A window on `display`; `None` for a window whose handle is gone.
    struct Window {
        display: Handle,
        window: Option<c_ulong>,
    }

    impl HasWindowHandle for Window {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let id = self.window.ok_or(HandleError::Unavailable)?;
            let raw = RawWindowHandle::Xlib(XlibWindowHandle::new(id));
            // SAFETY: an Xlib window handle is an integer id, not a pointer.
            #[expect(unsafe_code, reason = "test double: a handle without a pointer")]
            let handle = unsafe { WindowHandle::borrow_raw(raw) };
            Ok(handle)
        }
    }

    impl HasDisplayHandle for Window {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(self.display.borrowed())
        }
    }

    impl SurfaceTarget for Window {
        fn pre_present_notify(
            &self,
            _frame: Option<flui_foundation::FrameStamp>,
            _statistics: SwapChainStatistics,
        ) {
        }

        fn keep_past_close(&self) {}
    }

    fn window(display: Handle, window: Option<c_ulong>) -> Arc<dyn SurfaceTarget> {
        Arc::new(Window { display, window })
    }

    /// A target on another display than the factory's, or any target of a
    /// factory without a display, is refused with a typed error before wgpu
    /// sees it; a closed window answers that its handle is unavailable. The
    /// factory's instance has no backend, so a target that reached wgpu
    /// would fail with `SurfaceCreation` instead.
    ///
    /// Red-check: drop the display comparison from `checked_target` and the
    /// rows of another screen and window system fail with `SurfaceCreation`.
    /// ```diff
    /// src/surface/factory.rs
    /// -    match display.display_handle() {
    /// -        Ok(ours) if ours.as_raw() == theirs => Ok(leased),
    /// -        Ok(_) | Err(_) => Err(Error::SurfaceOnForeignDisplay),
    /// -    }
    /// +    match display.display_handle() {
    /// +        Ok(_) => Ok(leased),
    /// +        Err(_) => Err(Error::SurfaceOnForeignDisplay),
    /// +    }
    /// ```
    #[test]
    fn a_surface_on_a_foreign_display_is_refused_before_wgpu_sees_it() {
        let ours = Handle::Xlib(0);
        let xcb = Handle::Xcb(0);
        let cases = [
            (
                "another screen",
                Some(ours),
                window(Handle::Xlib(1), Some(7)),
                "foreign",
            ),
            (
                "another window system",
                Some(ours),
                window(xcb, Some(7)),
                "foreign",
            ),
            ("a headless host", None, window(ours, Some(7)), "foreign"),
            (
                "a closed window",
                Some(ours),
                window(ours, None),
                "unavailable",
            ),
        ];
        for (name, display, target, expected) in cases {
            let display: Arc<dyn DisplayConnection> = Arc::new(Display(display, false));
            let factory = SurfaceFactory::new(
                wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::empty(),
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                }),
                display,
            );
            let found = match factory.create(target) {
                Err(Error::SurfaceOnForeignDisplay) => "foreign",
                Err(Error::SurfaceTargetUnavailable {
                    source: HandleError::Unavailable,
                }) => "unavailable",
                other => panic!("{name}: answered {other:?}"),
            };
            assert_eq!(found, expected, "{name}");
        }
        assert!(
            checked_target(&Display(Some(ours), false), &window(ours, Some(7))).is_ok(),
            "a window on the factory's display passes the checks"
        );
    }

    /// One party waits for a chain's room: where the display's host does, its
    /// instance makes chains that do not, and every surface made for it asks for
    /// the chain's signal to hand over (ADR-0495); elsewhere the chain waits as a
    /// frame takes its texture.
    ///
    /// Red-check: make the instance wait whatever the host says, and each present
    /// of a Win32 window needs room twice.
    /// ```diff
    /// src/device/recipe.rs
    /// -    let latency_waitable_object = if host_waits {
    /// +    let latency_waitable_object = if false {
    /// ```
    #[cfg(feature = "testing")]
    #[test]
    fn a_chains_room_is_waited_for_by_its_host_or_by_the_chain() {
        use crate::device::recipe::dx12_options;
        use wgpu::Dx12UseFrameLatencyWaitableObject::{DontWait, Wait};

        let ours = Handle::Xlib(0);
        for (host_waits, chain) in [(true, DontWait), (false, Wait)] {
            let display: Arc<dyn DisplayConnection> = Arc::new(Display(Some(ours), host_waits));
            assert_eq!(
                dx12_options(display.waits_for_room()).latency_waitable_object,
                chain
            );
            let surface = crate::testing::noop_surface_factory(display)
                .create(window(ours, Some(7)))
                .expect("a no-op surface");
            assert_eq!(surface.lease.host_waits(), host_waits);
        }
    }
}
