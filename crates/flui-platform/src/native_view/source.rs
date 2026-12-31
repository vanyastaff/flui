//! Who makes a native view, and what the view says and hears once it is mounted.

use std::any::Any;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Point, Size};

use super::{FocusSide, NativeViewMessage};
use crate::Unsupported;

/// Why a native view is not in its window.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NativeViewError {
    /// The window, the device or the source's own system has no such view.
    #[error(transparent)]
    Unsupported(#[from] Unsupported),
    /// The system refused it, in its own words.
    #[error("the system made no view: {0}")]
    Platform(String),
    /// The code of its source panicked.
    #[error("the source of the view panicked")]
    Panicked,
}

type Mount = dyn Fn(NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError>;

/// What makes a view of the system: a web page's, a map's, a player's (ADR-0577 §5).
///
/// A capability crate or the application writes one, and neither sees a host: it fills the
/// [`NativeContainer`] it is given. It is called on the owner thread, once for each view mounted
/// from it, with no state of FLUI borrowed. Clones are the same source.
///
/// ```
/// use flui_platform::native_view::{MountedNativeView, NativeViewError, NativeViewSource};
///
/// struct Clock;
/// impl MountedNativeView for Clock {}
///
/// let clock = NativeViewSource::new(|mounting| {
///     // `mounting.container.get::<T>()` is the host's own parent for the view.
///     mounting.events.ready();
///     Ok(Box::new(Clock))
/// });
/// assert_eq!(clock, clock.clone());
/// ```
#[derive(Clone)]
pub struct NativeViewSource(Rc<Mount>);

impl NativeViewSource {
    /// The source that makes its view by `mount`.
    #[must_use]
    pub fn new(
        mount: impl Fn(NativeViewMounting) -> Result<Box<dyn MountedNativeView>, NativeViewError>
        + 'static,
    ) -> Self {
        Self(Rc::new(mount))
    }

    /// Has it make a view, for a host to call.
    ///
    /// # Errors
    /// What the source answers where it makes none.
    pub fn mount(
        &self,
        mounting: NativeViewMounting,
    ) -> Result<Box<dyn MountedNativeView>, NativeViewError> {
        (self.0)(mounting)
    }
}

impl fmt::Debug for NativeViewSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeViewSource").finish_non_exhaustive()
    }
}

/// Two are equal where one is a clone of the other.
impl PartialEq for NativeViewSource {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// What a source has to put its view into the window.
#[derive(Debug)]
#[non_exhaustive]
pub struct NativeViewMounting {
    /// Where the view goes. It fills this.
    pub container: NativeContainer,
    /// The container's size, in logical pixels. It is never empty.
    pub size: Size<f64>,
    /// Device pixels to a logical one.
    pub scale: f64,
    /// What the view tells the window.
    pub events: NativeViewEvents,
}

impl NativeViewMounting {
    /// A mounting into `container`, for a host to hand to [`NativeViewSource::mount`].
    #[must_use]
    pub const fn new(
        container: NativeContainer,
        size: Size<f64>,
        scale: f64,
        events: NativeViewEvents,
    ) -> Self {
        Self {
            container,
            size,
            scale,
            events,
        }
    }
}

/// A view the source put into a window. Dropping it takes the view down and lets go of all it
/// holds; its container goes after it.
///
/// Every method is called on the owner thread with no state of FLUI borrowed. One that panics takes
/// the view down.
pub trait MountedNativeView: 'static {
    /// The container has another size, in logical pixels, and `scale` device pixels to each. A
    /// view that fills its container by the system's own layout has nothing to do.
    fn resized(&mut self, _size: Size<f64>, _scale: f64) {}

    /// The frame on the screen has the view's top left corner at `origin` of the window's content,
    /// in logical pixels: told once it is placed, at each frame that moves it, and on Windows after
    /// the window itself moved. The host moves what the view shows. A view with something to do
    /// opens the system's windows beside itself (a menu, an input method's list) and cannot ask
    /// the system where it is.
    fn moved(&mut self, _origin: Point<f64>) {}

    /// The keyboard comes to the view, from this side of it.
    fn focus(&mut self, _from: FocusSide) {}

    /// The keyboard went back to the window's own content, whose call this is. A view that was
    /// not there yet when the keyboard came is not to take it any more.
    fn unfocus(&mut self) {}

    /// What the user does over the view, or began in it, on a system that finds FLUI's window there
    /// and not the view (Windows). The system gets the answer; `None` leaves it to the system's own
    /// handling, and the turn of a wheel to the page.
    fn message(&mut self, _message: &NativeViewMessage) -> Option<isize> {
        None
    }
}

/// The host's own parent for a native view, moved, sized, cut and hidden by the host.
///
/// It has an opaque backing in the window's colour, which shows until the view has painted. What it
/// is natively is the host's:
///
/// | Host | [`get`](Self::get) answers |
/// |---|---|
/// | the Web | `web_sys::HtmlElement`, which holds the view's element |
/// | macOS | `objc2::rc::Retained<objc2_app_kit::NSView>`, whose `subviews` the view is one of; it counts from its top left. Tab leaves it past the first and the last of what accepts the keyboard in it, unless the source gives those neighbours of its own |
/// | iOS | `objc2::rc::Retained<objc2_ui_kit::UIView>`, whose `subviews` the view is one of. The source tells that Tab leaves it ([`NativeViewEvents::leaves`]) |
/// | Windows | `(HWND, IDCompositionDevice, IDCompositionVisual)` of the `windows` crate: the view goes on the visual, which counts in logical pixels, so one that draws device pixels scales it by `1.0 / scale`. The host commits the device after each call of the source; what changes between is the source's to commit, and so is a device of its own whose visual it adds, once that is added. FLUI's window is the parent of whatever window the view has for the keyboard, and the source tells when that gets it ([`NativeViewEvents::focused`]) |
/// | headless | nothing |
#[derive(Clone)]
pub struct NativeContainer(Rc<dyn Any>);

impl NativeContainer {
    /// A container that is `native` on its host.
    #[must_use]
    pub fn new(native: impl Any) -> Self {
        Self(Rc::new(native))
    }

    /// The container as `T`, the host's own type; `None` on another host, or for another version
    /// of the crate `T` is of.
    #[must_use]
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

impl fmt::Debug for NativeContainer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeContainer").finish_non_exhaustive()
    }
}

/// What a mounted view says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeViewReport {
    /// It has something to show.
    Ready,
    /// It went down by itself: a web page's process died, say.
    Failed(NativeViewError),
    /// The user brought the keyboard to it.
    Focused,
    /// The user took the keyboard from it, for the window's own content.
    Unfocused,
    /// The user leaves it by the keyboard, past this side.
    Leaves(FocusSide),
}

/// How a mounted view tells the window of itself, from any thread and at any time: it says nothing
/// more once the view is unmounted.
#[derive(Clone)]
pub struct NativeViewEvents(Arc<dyn Fn(NativeViewReport) + Send + Sync>);

impl NativeViewEvents {
    /// Events heard by `hear`, on whatever thread the view tells them. A host brings them to the
    /// owner thread.
    #[must_use]
    pub fn new(hear: impl Fn(NativeViewReport) + Send + Sync + 'static) -> Self {
        Self(Arc::new(hear))
    }

    /// The view has something to show: the frame leaves a hole for it from now on, in place of the
    /// widget's placeholder.
    pub fn ready(&self) {
        (self.0)(NativeViewReport::Ready);
    }

    /// The view went down by itself. The placeholder is shown again.
    pub fn failed(&self, error: NativeViewError) {
        (self.0)(NativeViewReport::Failed(error));
    }

    /// The user brought the keyboard to the view, by a press on it. FLUI's own text input ends.
    pub fn focused(&self) {
        (self.0)(NativeViewReport::Focused);
    }

    /// The user took the keyboard from the view for the window's own content, by a press beside
    /// it. Nothing is to be said of a keyboard the window took back or that went to another
    /// program.
    pub fn unfocused(&self) {
        (self.0)(NativeViewReport::Unfocused);
    }

    /// The user leaves the view by the keyboard past `side`, and the page's traversal goes on from
    /// there.
    pub fn leaves(&self, side: FocusSide) {
        (self.0)(NativeViewReport::Leaves(side));
    }
}

impl fmt::Debug for NativeViewEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeViewEvents").finish_non_exhaustive()
    }
}
