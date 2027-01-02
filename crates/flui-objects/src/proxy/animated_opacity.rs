//! [`RenderAnimatedOpacity`]: fades its child by the value of an animation.

use std::rc::Rc;
use std::sync::Arc;

use flui_animation::Animation;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::MotionTrack;
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Reading, Render, RenderConfig, Through, Tracked},
    traits::{PaintEffects, PaintOpacity},
};

/// A render object that shows its child at the opacity an animation says, in a box tree and in a
/// sliver tree alike.
///
/// A new opacity between nothing and opaque reaches the frame as an update of the layer the node
/// pushes, and the child is not painted again. One at which that layer or the child appears or
/// goes takes a paint. At zero the child is laid out and hit, and neither painted nor told to
/// assistive technology, unless
/// [`with_always_include_semantics`](Self::with_always_include_semantics) says so. The layer lies
/// in the retained capture of the repaint boundary around the node, which stays an ordinary node
/// (`flui-rendering/ARCHITECTURE.md`, "A composited-layer update patches the enclosing capture; no
/// node is promoted to a boundary").
///
/// The whole motion can be stated at once with [`with_track`](Self::with_track) (ADR-0439 §2): the
/// raster side then draws it with no frame from this tree, and semantics read the opacity it rests
/// at. Once the track has settled the node states the animation's value alone again, so a child
/// faded out leaves the painted subtree.
///
/// An opacity that is not finite is not taken. One that does not move is
/// [`RenderOpacity`](super::RenderOpacity)'s.
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedOpacity {
    #[affects(by = change)]
    opacity: Tracked<f64, Arc<MotionTrack>>,
    #[affects(semantics)]
    always_include_semantics: bool,
}

/// How a reading of the opacity is painted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpacityPaint {
    Nothing,
    /// The child as it is.
    Opaque,
    /// The child in a layer of its own.
    Layered,
}

impl OpacityPaint {
    fn of(reading: Reading<'_, f64, Arc<MotionTrack>>) -> Self {
        let composite = PaintOpacity::new(*reading.value).composite();
        // A track that rests at nothing still shows the child on its way there.
        if reading.track.is_some() {
            Self::Layered
        } else if composite.is_hidden() {
            Self::Nothing
        } else if composite.is_identity() {
            Self::Opaque
        } else {
            Self::Layered
        }
    }
}

fn change(
    shown: Reading<'_, f64, Arc<MotionTrack>>,
    next: Reading<'_, f64, Arc<MotionTrack>>,
) -> RenderUpdateImpact {
    let opacity_paint = OpacityPaint::of(shown);
    let mut impact = if opacity_paint != OpacityPaint::of(next) {
        RenderUpdateImpact::PAINT
    } else if opacity_paint == OpacityPaint::Layered {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    } else {
        RenderUpdateImpact::NONE
    };
    if (*shown.value > 0.0) != (*next.value > 0.0) {
        impact |= RenderUpdateImpact::SEMANTICS;
    }
    impact
}

impl RenderAnimatedOpacity {
    /// Fades by the value of `opacity`; zero until the node is mounted, and while no finite one
    /// was read.
    #[must_use]
    pub fn new(opacity: Rc<dyn Animation<f64>>) -> Self {
        Self {
            opacity: Tracked::new(opacity),
            always_include_semantics: false,
        }
    }

    /// The whole motion of the opacity, drawn in place of the animation's value until it settles:
    /// a widget that lowers a run to a track holds its animation at the run's target.
    #[must_use]
    pub fn with_track(mut self, track: Option<MotionTrack>) -> Self {
        self.opacity = self.opacity.with_track(track.map(Arc::new));
        self
    }

    /// Whether the child is told to assistive technology at zero opacity too.
    #[must_use]
    pub const fn with_always_include_semantics(mut self, include: bool) -> Self {
        self.always_include_semantics = include;
        self
    }

    /// The opacity the animation states, in `0.0..=1.0`: where a drawn track rests.
    #[must_use]
    pub fn opacity(&self) -> f64 {
        PaintOpacity::new(*self.opacity.value()).alpha()
    }

    /// Whether the child is told to assistive technology at zero opacity too.
    #[must_use]
    pub const fn always_include_semantics(&self) -> bool {
        self.always_include_semantics
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&MotionTrack> {
        self.opacity.track().map(Arc::as_ref)
    }
}

impl Inspect for RenderAnimatedOpacity {
    fn kind(&self) -> &'static str {
        "RenderAnimatedOpacity"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("opacity", &self.opacity())
            .unit(Unit::Fraction)
            .default(&1.0_f64);
        out.field("always_include_semantics", &self.always_include_semantics)
            .default(&false);
    }
}

impl Render for RenderAnimatedOpacity {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .effects(|shown| {
            let opacity = shown.node.opacity.reading();
            if let Some(track) = opacity.track {
                let mut effects = PaintEffects::NONE;
                effects.fade = Some(Arc::clone(track));
                return effects;
            }
            match OpacityPaint::of(opacity) {
                OpacityPaint::Layered => {
                    PaintEffects::NONE.with_opacity(PaintOpacity::new(*opacity.value))
                }
                OpacityPaint::Nothing | OpacityPaint::Opaque => PaintEffects::NONE,
            }
        })
        .skip_paint(|node| OpacityPaint::of(node.opacity.reading()) == OpacityPaint::Nothing)
        .visits(|shown, _slot| {
            shown.node.always_include_semantics || *shown.node.opacity.value() > 0.0
        });
}
