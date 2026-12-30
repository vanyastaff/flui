//! What [`InteractiveViewer`] tells of an interaction: the details its callbacks receive.

#[cfg(doc)]
use super::InteractiveViewer;
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_interaction::gesture::{GestureEndReason, Velocity};
use flui_view::prelude::*;

/// Details passed to `on_interaction_start`. See the module docs for why this
/// is FLUI's own shape rather than a `ScaleStartDetails` port.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionStartDetails {
    /// The interaction's focal point, in the coordinates of the widget that
    /// contains `InteractiveViewer`.
    pub focal_point: Offset<f64>,
    /// The interaction's focal point, in the coordinates of
    /// `InteractiveViewer` itself (viewport-local).
    pub local_focal_point: Offset<f64>,
}

/// Details passed to `on_interaction_update`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionUpdateDetails {
    /// The interaction's current focal point, in the coordinates of the
    /// widget that contains `InteractiveViewer`.
    pub focal_point: Offset<f64>,
    /// The interaction's current focal point, in `InteractiveViewer`'s own
    /// (viewport-local) coordinates.
    pub local_focal_point: Offset<f64>,
    /// The multiplicative scale change applied by this update. `1.0` for a
    /// pure pan update (no scale change).
    pub scale: f64,
    /// The translation this update asked for, in viewport pixels, after the
    /// pan axis; zero for a pure wheel-scale update and while panning is
    /// disabled. What the boundary admitted is the controller's change.
    pub focal_point_delta: Offset<f64>,
}

/// Details passed to `on_interaction_end`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionEndDetails {
    /// Normal completion or an interrupted pointer gesture.
    pub reason: GestureEndReason,
    /// The gesture's release velocity. [`Velocity::ZERO`] for a discrete
    /// wheel-scale interaction (there is no release to measure).
    pub velocity: Velocity,
    /// Measured scale change in scale units per second. Zero for cancellation
    /// and a discrete wheel step, which supply no scale release history.
    pub scale_velocity: f64,
}

pub(super) type StartCallback = Rc<dyn Fn(&mut EventContext<'_>, InteractionStartDetails)>;
pub(super) type UpdateCallback = Rc<dyn Fn(&mut EventContext<'_>, InteractionUpdateDetails)>;
pub(super) type EndCallback = Rc<dyn Fn(&mut EventContext<'_>, InteractionEndDetails)>;
