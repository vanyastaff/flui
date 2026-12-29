//! Settling frames as drawn with no painter and no device, for tests.

use flui_layer::ScenePublication;

use crate::EmbeddedFrame;

/// Settles `frame` as a painter that drew it does, and gives the scene and the damage it held.
pub fn draw(frame: EmbeddedFrame) -> ScenePublication {
    frame.settle_drawn()
}
