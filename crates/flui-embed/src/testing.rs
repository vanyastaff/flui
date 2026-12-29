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
