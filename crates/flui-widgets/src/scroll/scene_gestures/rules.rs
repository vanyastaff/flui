//! What a scene says about itself: which places of it may be looked at, and where a step leads.
//!
//! The gestures ([`SceneGestures`](super::SceneGestures)) know fingers, wheels, keys and time.
//! What they move is a place, and only the rules know what a place is: the matrix of an
//! [`InteractiveViewer`](crate::InteractiveViewer) is one.

use std::fmt;

use flui_foundation::geometry::{Offset, Size};

use super::input::ZoomIntent;
use super::stretch::SceneStretch;
use crate::Messages;

/// The rules of a scene. Every function is pure: the gestures ask before they claim an input,
/// and an answer they do not take changes nothing.
///
/// Rules that differ from the ones before them end a run under way, since its way was judged by
/// the old ones.
pub trait SceneRules: Clone + PartialEq + fmt::Debug + 'static {
    /// What is looked at.
    type Place: Copy + PartialEq + fmt::Debug + 'static;

    /// Where `step` leads from `from` in a view of `view`, as far as the bounds let. `None` where
    /// the step is refused as a whole or there is no such place.
    fn after(
        &self,
        from: Self::Place,
        step: SceneStep,
        view: Size<f64>,
    ) -> Option<AppliedStep<Self::Place>>;

    /// `place` with `stretch` over it: what is shown while a gesture pulls past the bounds.
    /// `None` where there is no such place, and the stretch is dropped.
    fn stretched(&self, place: Self::Place, stretch: SceneStretch) -> Option<Self::Place>;

    /// What a double tap does at `place`.
    fn double_tap(&self, place: Self::Place) -> DoubleTap;

    /// How large the scene is shown at `place`.
    fn reading(&self, place: Self::Place) -> SceneReading;

    /// `value` of a reading in words, for assistive technology, in the language of `messages`.
    fn words(&self, value: f64, messages: &Messages) -> String;
}

/// One step of a gesture, in points of the view.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the rules of a scene answer every step there is"
)]
pub enum SceneStep {
    /// The scene moves by this much. Each axis is taken as far as it goes.
    Pan(Offset<f64>),
    /// Fingers move, spread and turn about `focal`, where they are after the step. Taken as far
    /// as the scale goes, else refused as a whole.
    Pinch {
        /// The middle of the fingers after the step.
        focal: Offset<f64>,
        /// How far the middle has moved.
        pan: Offset<f64>,
        /// The natural logarithm of the factor.
        log_scale: f64,
        /// The turn in radians, clockwise.
        turn: f64,
    },
    /// A wheel scales about the pointer. What a bound stops is brought back inside it.
    Wheel {
        /// Where the pointer is.
        focal: Offset<f64>,
        /// The natural logarithm of the factor.
        log_scale: f64,
    },
    /// A key, a control, a double tap or an assistive action asks for one step nearer or further.
    Notch {
        /// What stays where it is.
        focal: Offset<f64>,
        /// Nearer or further.
        way: ZoomIntent,
    },
    /// The scene is shown at this [reading](SceneReading::value).
    Reading {
        /// What stays where it is.
        focal: Offset<f64>,
        /// The value to come to.
        value: f64,
    },
}

/// A step as the rules took it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppliedStep<P> {
    /// Where it led.
    pub place: P,
    /// How far the scene moved, per axis within what a [`SceneStep::Pan`] asked for. Zero for
    /// any other step.
    pub pan: Offset<f64>,
    /// The natural logarithm of the factor the scene was scaled by.
    pub log_scale: f64,
}

/// What a double tap does.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a double tap is a command or a size, and the rules pick one"
)]
pub enum DoubleTap {
    /// Performs the first command of the gestures' alternatives, about the tapped point.
    FirstCommand,
    /// Shows the scene at this reading, about the tapped point.
    Reading(f64),
}

/// How large a scene is shown, as assistive technology reads and sets it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneReading {
    /// The size, in the scene's own unit; outside the bounds while a gesture pulls past them.
    pub value: f64,
    /// The least and the greatest value.
    pub bounds: (f64, f64),
    /// How much one step adds.
    pub step: f64,
}
