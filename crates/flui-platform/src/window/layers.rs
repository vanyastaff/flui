//! The layers a window is composed of, for a presenter that makes each swap
//! chain on a layer of its own (ADR-0500).

/// The layers of one window, one swap chain to a layer.
///
/// A swap chain made anew, at another size say, shows nothing until its first
/// present, and a window that shows it meanwhile is empty for a composition. So a
/// presenter makes it on a layer the window does not show, draws the window's
/// frame there, and only then has the window show that layer.
///
/// Made and used on the thread that presents
/// ([`SurfaceTarget::layers`](crate::SurfaceTarget::layers)), which the renderer
/// that holds it may have been moved to, hence `Send`. The window shows no layer
/// once this is dropped.
pub trait SurfaceLayers: Send {
    /// What the swap chain of a new layer is made on. The window does not show it
    /// yet, and it goes with the last holder of the answer. `None` where the window
    /// system refuses.
    fn add(&mut self) -> Option<LayerSurface>;

    /// The window shows `layer`, one [`add`](Self::add) gave, and no longer the one
    /// before, in one step. Called once the first present of its swap chain is
    /// made and drawn. A layer the window system refuses to show leaves the one
    /// before, and `false` is answered.
    fn show(&mut self, layer: &LayerSurface) -> bool;
}

/// What a swap chain is made on for a layer to show it: a `DirectComposition`
/// surface handle on Windows. No value exists elsewhere.
///
/// The swap chain does not keep it: whoever makes the chain holds this for as
/// long as the chain lives.
#[derive(Debug)]
pub struct LayerSurface(
    #[cfg(windows)] std::os::windows::io::OwnedHandle,
    #[cfg(not(windows))] std::convert::Infallible,
);

#[cfg(windows)]
impl LayerSurface {
    /// The surface that `DCompositionCreateSurfaceHandle` gave `handle` for.
    ///
    /// # Safety
    ///
    /// `handle` must be of a `DirectComposition` surface, one that call gave or a
    /// duplicate of it: a renderer makes a swap chain on it through a call that
    /// need not check.
    #[must_use]
    #[expect(
        unsafe_code,
        reason = "the handle reaches DXGI unchecked; the caller vouches for its kind"
    )]
    pub const unsafe fn from_composition(handle: std::os::windows::io::OwnedHandle) -> Self {
        Self(handle)
    }
}

#[cfg(windows)]
impl std::os::windows::io::AsHandle for LayerSurface {
    fn as_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
        self.0.as_handle()
    }
}
