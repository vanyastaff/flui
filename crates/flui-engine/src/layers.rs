//! The walk from a scene's layers to the painter: the layer visitor, the
//! command and state traits it dispatches through, the dispatcher that
//! implements them over `FramePainter`, and the offscreen and compositing
//! helpers that render a layer to a texture.

mod command_renderer;
pub(crate) mod compositor;
pub(crate) mod dispatcher;
mod image_filter;
pub(crate) mod offscreen;
mod render;
pub(crate) mod routing;
mod state_stack;
pub(crate) mod walk;
