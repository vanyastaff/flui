//! The gestures of a scene: every way to pan, zoom and turn something that is looked at through a
//! view, apart from what that something is.
//!
//! [`SceneGestures`] hears a finger, two of them, a trackpad, a wheel, the keys and assistive
//! actions; it owns what goes on in time, the inertia, the rubber band and the snap-back; and it
//! is a leaf of the nested scroll channel (ADR-0209). Where a step leads is asked of the scene's
//! [`SceneRules`], and where the scene is looked at from lives in its [`SceneController`]. The
//! module of [`InteractiveViewer`](crate::InteractiveViewer) says how each input behaves.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::AnimationController;
use flui_foundation::geometry::Offset;
use flui_interaction::focus::FocusNode;
use flui_interaction::gesture::{GestureEndReason, Velocity};
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, View};

use crate::GestureAlternatives;

mod alternatives;
mod controller;
mod input;
mod leaf;
mod mounted;
mod readings;
mod reveal;
mod rules;
mod run;
mod semantics;
mod state;
mod stretch;
mod zoom;

pub use controller::{SceneController, SceneRoute};
pub use input::{PanAxis, PanIntent, WheelScaleGate, ZoomIntent};
pub use rules::{AppliedStep, DoubleTap, SceneReading, SceneRules, SceneStep};
#[cfg(test)]
pub(crate) use state::zoom_keys;
pub use stretch::SceneStretch;

use mounted::MountedScene;
use reveal::SceneReveal;
use run::SceneRun;
use state::SceneGesturesState;

/// An arrow key's pan: the framework's wheel line, at most
/// [`PAGE_FRACTION`] of the view.
const KEY_STEP: f64 = 53.0;
/// An assistive page scroll moves this fraction of the view.
const PAGE_FRACTION: f64 = 0.8;

/// Which inputs move the scene, and how far a wheel does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneInput {
    pub(crate) pan_enabled: bool,
    pub(crate) scale_enabled: bool,
    pub(crate) rotation_enabled: bool,
    pub(crate) double_tap_zoom: bool,
    pub(crate) wheel_scale_gate: WheelScaleGate,
    pub(crate) pan_axis: PanAxis,
    /// The divisor of a wheel's way before it is the logarithm of a factor.
    pub(crate) scale_factor: f64,
}

impl Default for SceneInput {
    /// A pan, a pinch, a wheel and a double tap move the scene; two fingers do not turn it.
    fn default() -> Self {
        Self {
            pan_enabled: true,
            scale_enabled: true,
            rotation_enabled: false,
            double_tap_zoom: true,
            wheel_scale_gate: WheelScaleGate::default(),
            pan_axis: PanAxis::Free,
            scale_factor: 200.0,
        }
    }
}

impl SceneInput {
    /// Whether a pan moves the scene.
    #[must_use]
    pub const fn pan_enabled(mut self, enabled: bool) -> Self {
        self.pan_enabled = enabled;
        self
    }

    /// Which axes a pan goes along.
    #[must_use]
    pub const fn pan_axis(mut self, axis: PanAxis) -> Self {
        self.pan_axis = axis;
        self
    }

    /// Whether a pinch and a wheel scale the scene.
    #[must_use]
    pub const fn scale_enabled(mut self, enabled: bool) -> Self {
        self.scale_enabled = enabled;
        self
    }

    /// Whether two fingers turn the scene.
    #[must_use]
    pub const fn rotation_enabled(mut self, enabled: bool) -> Self {
        self.rotation_enabled = enabled;
        self
    }

    /// Whether a double tap comes nearer. It holds a tap on the scene until the time for a second
    /// one has passed.
    #[must_use]
    pub const fn double_tap_zoom(mut self, enabled: bool) -> Self {
        self.double_tap_zoom = enabled;
        self
    }

    /// Which wheel scales the scene; the others pan it.
    #[must_use]
    pub const fn wheel_scale_gate(mut self, gate: WheelScaleGate) -> Self {
        self.wheel_scale_gate = gate;
        self
    }

    /// Whether a run that started under `other` would go the same way under this one.
    fn moves_as(&self, other: &Self) -> bool {
        self.pan_enabled == other.pan_enabled
            && self.pan_axis == other.pan_axis
            && self.rotation_enabled == other.rotation_enabled
    }
}

/// What a contact, a trackpad or a wheel did to the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SceneEvent<P> {
    /// An interaction begins.
    Started {
        /// The focal point in the coordinates of the parent.
        focal_point: Offset<f64>,
        /// The focal point in the view.
        local_focal_point: Offset<f64>,
    },
    /// Contacts or a trackpad moved.
    Updated {
        /// The focal point in the coordinates of the parent.
        focal_point: Offset<f64>,
        /// The focal point in the view.
        local_focal_point: Offset<f64>,
        /// The pan that was asked for, whatever of it the bounds let.
        pan: Offset<f64>,
        /// The place before.
        from: P,
        /// The place after.
        to: P,
    },
    /// A wheel turned.
    Wheeled {
        /// Where the pointer is, in the view.
        focal_point: Offset<f64>,
        /// The factor that was asked for, whatever of it the bounds let.
        factor: f64,
    },
    /// It ended.
    Ended {
        /// Whether it was completed or cancelled.
        reason: GestureEndReason,
        /// The velocity of the focal point.
        velocity: Velocity,
        /// The change of the scale per second.
        scale_velocity: f64,
    },
}

/// Hears each [`SceneEvent`].
pub(crate) type OnSceneEvent<P> = Rc<dyn Fn(&mut EventContext<'_>, SceneEvent<P>)>;

/// Lets a scene be panned, zoomed and turned; see the module.
#[derive(Clone)]
pub struct SceneGestures<R: SceneRules> {
    /// Names the gestures' clock and focus node in the inspector.
    pub(crate) name: &'static str,
    pub(crate) controller: SceneController<R::Place>,
    pub(crate) rules: R,
    pub(crate) input: SceneInput,
    pub(crate) alternatives: GestureAlternatives,
    pub(crate) on_event: Option<OnSceneEvent<R::Place>>,
    /// What is shown. It follows [`SceneController::animation`], since a gesture builds nothing.
    pub(crate) scene: BoxedView,
    /// What lies over it, whose presses are its own.
    pub(crate) over: Option<BoxedView>,
}

impl<R: SceneRules> SceneGestures<R> {
    /// Moves the place `controller` holds within `rules`, over `scene`, which is what is looked
    /// at. `scene` follows [`SceneController::animation`]: a gesture builds nothing.
    ///
    /// `alternatives` are the ways to come nearer with one finger, a key and a control
    /// (ADR-0216). `name` names the clock and the focus node in the inspector.
    #[must_use]
    pub fn new(
        name: &'static str,
        controller: SceneController<R::Place>,
        rules: R,
        alternatives: GestureAlternatives,
        scene: impl IntoView,
    ) -> Self {
        Self {
            name,
            controller,
            rules,
            input: SceneInput::default(),
            alternatives,
            over: None,
            on_event: None,
            scene: scene.into_view().boxed(),
        }
    }

    /// Which inputs move the scene.
    #[must_use]
    pub const fn input(mut self, input: SceneInput) -> Self {
        self.input = input;
        self
    }

    /// Lays `over` over the scene: what stands on it and is pressed for itself, as the markers of
    /// a map. A tap there is told at once, where one on the scene waits for the second of a
    /// double tap. A pan, a pinch and a wheel over it move the scene, and it follows
    /// [`SceneController::animation`] as the scene does. Where it takes no press, the scene does.
    #[must_use]
    pub fn over(mut self, over: impl IntoView) -> Self {
        self.over = Some(over.into_view().boxed());
        self
    }
}

impl<R: SceneRules> std::fmt::Debug for SceneGestures<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneGestures")
            .field("name", &self.name)
            .field("controller", &self.controller)
            .field("rules", &self.rules)
            .field("input", &self.input)
            .field("alternatives", &self.alternatives)
            .finish_non_exhaustive()
    }
}

impl<R: SceneRules> View for SceneGestures<R> {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

impl<R: SceneRules> StatefulView for SceneGestures<R> {
    type State = SceneGesturesState<R>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let controller = AnimationController::builder(Duration::from_millis(1))
            .debug_label(format!("{}.fling", self.name))
            .behavior(flui_animation::AnimationBehavior::Preserve)
            .unbounded()
            .build_on(None);
        let core = Rc::new(MountedScene::new(
            self,
            SceneRun::new(controller.controller().clone()),
        ));
        core.follow(&self.controller);
        let keys = FocusNode::with_debug_label(self.name);
        let cancelled = Rc::downgrade(&core);
        let key_cancel = keys.register_on_key_cancel(Rc::new(
            move |press: &flui_platform::input::keyboard::KeyEvent| {
                if let Some(core) = cancelled.upgrade() {
                    core.leaf.key_released(press.code);
                }
            },
        ));
        SceneGesturesState {
            reveal: Rc::new(SceneReveal {
                core: Rc::clone(&core),
                parent: RefCell::new(None),
            }),
            core,
            keys,
            _key_cancel: key_cancel,
            writer: ctx.writer_source(),
            controller,
            clock: None,
            wheel_preferences: None,
        }
    }
}
