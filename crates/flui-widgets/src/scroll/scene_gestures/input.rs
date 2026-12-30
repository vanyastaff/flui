//! What the gestures of a scene are configured with, and the intents they answer.

#[cfg(doc)]
use crate::GestureAlternatives;
use crate::Intent;
#[cfg(doc)]
use crate::InteractiveViewer;

/// Constrains which axis (or axes) [`InteractiveViewer`] pans along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PanAxis {
    /// Panning is allowed only along the horizontal axis.
    Horizontal,
    /// Panning is allowed only along the vertical axis.
    Vertical,
    /// Panning is allowed along the horizontal and vertical axes, but never
    /// diagonally. The drag's dominant axis (established on the first
    /// non-zero movement of the gesture) locks for the rest of the gesture.
    Aligned,
    /// Panning is allowed freely in any direction.
    #[default]
    Free,
}

/// Zoom the enclosing [`InteractiveViewer`] one step: by a factor of two,
/// about the viewport's centre, or, when the viewer's double tap performs
/// it, about the tapped point.
///
/// The viewer answers it for everything inside it: the commands of its
/// [`GestureAlternatives`] name it, and its zoom keys and assistive
/// increment and decrement perform it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "a zoom goes in or out")]
pub enum ZoomIntent {
    /// Zoom in: the scene grows.
    In,
    /// Zoom out: the scene shrinks.
    Out,
}

impl Intent for ZoomIntent {}

/// Pan the enclosing [`InteractiveViewer`] one step toward a side, showing
/// what lies that way: the single-pointer path of a pan, for the viewer's
/// [`GestureAlternatives`] controls.
///
/// A step is the framework's wheel line (53 logical pixels), at most four
/// fifths of the viewport, within the boundary; it goes through the nested
/// scroll channel like the pan it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "the four directions of a plane")]
pub enum PanIntent {
    /// Show what lies to the left.
    Left,
    /// Show what lies to the right.
    Right,
    /// Show what lies above.
    Up,
    /// Show what lies below.
    Down,
}

impl Intent for PanIntent {}

/// When the wheel is allowed to drive scroll-to-scale.
///
/// The desktop contract "wheel scrolls, ctrl+wheel zooms" is only
/// composable when the viewer restricts itself to the chord. Under
/// [`CtrlWheel`], a plain tick pans the viewer through the nested scroll
/// channel, or reaches the enclosing scrollable when the viewer cannot move.
/// [`AnyWheel`] zooms on every vertical tick and is the default.
///
/// [`CtrlWheel`]: WheelScaleGate::CtrlWheel
/// [`AnyWheel`]: WheelScaleGate::AnyWheel
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum WheelScaleGate {
    /// Every vertical wheel tick zooms.
    #[default]
    AnyWheel,
    /// Only ctrl+wheel zooms; a plain tick pans.
    CtrlWheel,
}
