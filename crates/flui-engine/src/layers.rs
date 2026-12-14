//! The walk from a scene's layers to the painter: the layer visitor, the
//! dispatcher that records each layer and draw command into `FramePainter`,
//! the match that routes a `DrawCommand` to its dispatcher method, and the
//! offscreen and compositing helpers that render a layer to a texture.

pub(crate) mod compositor;
pub(crate) mod dispatcher;
mod image_filter;
pub(crate) mod offscreen;
pub(crate) mod routing;
pub(crate) mod walk;
