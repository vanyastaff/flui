//! Settling frames as drawn with no painter and no device, for tests.

use flui_layer::ScenePublication;
use flui_runtime::sink::SubmitVerdict;

use crate::EmbeddedFrame;

/// Settles `frame` as a painter that drew it does, and gives the scene and the damage it held.
pub fn draw(mut frame: EmbeddedFrame) -> ScenePublication {
    let publication = frame.take_publication();
    frame.settle(SubmitVerdict::Presented, |settlement| settlement);
    publication
}

/// What the engine did for the frame `painter` drew last; `None` when it drew none.
#[cfg(feature = "wgpu-31")]
pub fn counters(painter: &crate::EmbeddedPainter) -> Option<flui_foundation::RasterCounters> {
    painter.counters()
}

/// Has `painter` ask its interface for the picture again, as it does when the picture lacks glyphs
/// that found no room and have it now.
#[cfg(feature = "wgpu-31")]
pub fn owe_picture(painter: &crate::EmbeddedPainter) {
    painter.owe_picture();
}
