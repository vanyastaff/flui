//! Settling frames as drawn with no painter and no device, for tests.

use flui_layer::ScenePublication;

use crate::EmbeddedFrame;

/// Settles `frame` as a painter that drew it does, and gives the scene and the damage it held.
pub fn draw(mut frame: EmbeddedFrame) -> ScenePublication {
    let publication = frame.take_publication();
    frame.drawn();
    publication
}

/// What the engine did for the frame `painter` drew last; `None` when it drew none.
#[cfg(feature = "wgpu-31")]
pub fn counters(painter: &crate::EmbeddedPainter) -> Option<flui_foundation::RasterCounters> {
    painter.counters()
}

/// Has the next frame `painter` draws leave something out, as one does whose glyphs found no room:
/// the painter then asks for the picture again.
#[cfg(feature = "wgpu-31")]
pub fn leave_something_out(painter: &mut crate::EmbeddedPainter) {
    painter.leave_something_out();
}

/// The texture `painter` keeps a binding of since it was last composited.
#[cfg(feature = "wgpu-31")]
pub fn bound_texture(painter: &crate::EmbeddedPainter) -> Option<&flui_engine::wgpu::TextureView> {
    painter.bound_texture()
}

/// When `painter` gives back the memory it keeps between frames; `None` once it did.
#[cfg(feature = "wgpu-31")]
pub fn idle_release_at(painter: &crate::EmbeddedPainter) -> Option<web_time::Instant> {
    painter.idle_release_at()
}

/// A painter whose engine ages what it keeps by `clock`.
///
/// # Errors
///
/// Those of [`EmbeddedPainter::try_new`](crate::EmbeddedPainter::try_new).
#[cfg(feature = "wgpu-31")]
pub fn painter_on_clock(
    link: crate::PaintLink,
    device: crate::HostDevice,
    format: crate::wgpu::TextureFormat,
    clock: &flui_foundation::ManualClock,
) -> Result<crate::EmbeddedPainter, crate::PaintError> {
    crate::EmbeddedPainter::on_clock(link, device, format, std::rc::Rc::new(clock.clone()))
}
