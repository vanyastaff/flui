//! RenderOpacity - paints a single child at an alpha, in a box tree and in a sliver tree.

use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Render, RenderConfig, Through},
    traits::{PaintEffects, PaintOpacity},
};

/// A render object that paints its child at an alpha.
///
/// The opacity ranges from 0.0 (fully transparent) to 1.0 (fully opaque). It changes neither the
/// layout nor the hit test: at 0.0 the child is not painted, and it still takes up its space and
/// receives hits. It serves a box tree and a sliver tree alike.
///
/// Between the ends the child is painted into a layer of its own; at 1.0 there is none. For an
/// opacity that follows an animation, [`RenderAnimatedOpacity`](crate::RenderAnimatedOpacity)
/// changes that layer without an update of the view.
///
/// # Example
///
/// ```
/// use flui_objects::RenderOpacity;
///
/// let opacity = RenderOpacity::new(0.5); // 50% transparent
/// assert_eq!(opacity.opacity(), 0.5);
/// ```
#[derive(Debug, RenderConfig)]
pub struct RenderOpacity {
    #[affects(by = Fade::change)]
    fade: Fade,
}

/// How far a child is faded out, and whether assistive technology loses it with the last of it.
/// The two decide together what a change of either marks.
#[derive(Debug, Clone, Copy)]
struct Fade {
    opacity: PaintOpacity,
    always_include_semantics: bool,
}

impl Fade {
    fn is_painted(self) -> bool {
        !self.opacity.composite().is_hidden()
    }

    /// Whether the child is painted into an opacity layer.
    fn is_layered(self) -> bool {
        let composite = self.opacity.composite();
        !composite.is_identity() && !composite.is_hidden()
    }

    fn includes_semantics(self) -> bool {
        self.always_include_semantics || self.is_painted()
    }

    /// What going from `shown` to `next` marks: first the opacity goes there, then the flag.
    fn change(shown: &Self, next: &Self) -> RenderUpdateImpact {
        let faded = Self {
            opacity: next.opacity,
            ..*shown
        };
        let mut impact = RenderUpdateImpact::NONE;
        if shown.opacity != faded.opacity {
            // An alpha that stays between the ends lands only on the layer this node pushes, so
            // the frame rebuilds that layer and replays what the repaint boundary around it
            // retains.
            impact |= RenderUpdateImpact::COMPOSITED_LAYER_UPDATE;
        }
        // At 0 the subtree is not painted and at 1 it is painted without a layer. A step to or
        // from either changes what the frame holds, and there is no layer to patch on one side.
        if shown.is_layered() != faded.is_layered() || shown.is_painted() != faded.is_painted() {
            impact |= RenderUpdateImpact::PAINT;
        }
        if shown.includes_semantics() != faded.includes_semantics()
            || faded.includes_semantics() != next.includes_semantics()
        {
            impact |= RenderUpdateImpact::SEMANTICS;
        }
        impact
    }
}

impl RenderOpacity {
    /// A child painted at `opacity`, clamped to `0.0..=1.0`.
    #[must_use]
    pub fn new(opacity: f64) -> Self {
        Self {
            fade: Fade {
                opacity: PaintOpacity::new(opacity),
                always_include_semantics: false,
            },
        }
    }

    /// A child painted as it is (opacity 1.0).
    #[must_use]
    pub fn opaque() -> Self {
        Self::new(1.0)
    }

    /// A child that is not painted (opacity 0.0).
    #[must_use]
    pub fn transparent() -> Self {
        Self::new(0.0)
    }

    /// Whether the child's semantics are published at opacity `0.0` too.
    ///
    /// Off by default: a fully transparent child is hidden from assistive technology as it is
    /// from sight. A fade that should stay reachable while invisible sets it.
    #[must_use]
    pub fn with_always_include_semantics(mut self, include: bool) -> Self {
        self.fade.always_include_semantics = include;
        self
    }

    /// The opacity, in `0.0..=1.0`.
    #[must_use]
    pub fn opacity(&self) -> f64 {
        self.fade.opacity.alpha()
    }

    /// Whether the child's semantics are published at opacity `0.0` too.
    #[must_use]
    pub fn always_include_semantics(&self) -> bool {
        self.fade.always_include_semantics
    }
}

impl Default for RenderOpacity {
    fn default() -> Self {
        Self::opaque()
    }
}

impl Inspect for RenderOpacity {
    fn kind(&self) -> &'static str {
        "RenderOpacity"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("opacity", &self.opacity())
            .unit(Unit::Fraction)
            .default(&1.0_f64);
        out.field("always_include_semantics", &self.always_include_semantics())
            .default(&false);
    }
}

impl Render for RenderOpacity {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .effects(|shown| {
            let fade = shown.node.fade;
            if fade.is_layered() {
                PaintEffects::NONE.with_opacity(fade.opacity)
            } else {
                PaintEffects::NONE
            }
        })
        .skip_paint(|node| !node.fade.is_painted())
        .visits(|shown, _slot| shown.node.fade.includes_semantics());
}
