//! [`RenderBlendGroup`]: composites its child as one group, with a blend mode.

use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::BlendMode;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
use flui_rendering::traits::{PaintEffects, PaintOpacity};

/// A render object that draws its child into a group of its own and composites the group once, with
/// one [`BlendMode`] and one alpha.
///
/// Inside the group the parts of the child blend with each other and not with what is behind the
/// group, under every mode, [`BlendMode::SrcOver`] at alpha 1 included. The group blends with the
/// target it is drawn in: the surface, or the nearest group around it that has a target of its own,
/// such as a parent at half opacity (ADR-0447 §3).
///
/// Under a mode that changes the backdrop where the group is transparent ([`BlendMode::Clear`],
/// [`BlendMode::SrcIn`], [`BlendMode::DstIn`] and others) the group reaches the whole clip in force
/// around this node, not the child's box, at alpha 0 as well.
///
/// The group is a paint effect: another mode or alpha is a layer update, without a paint of the
/// child, unless it hides the group, shows it again, or steps between those modes and the others.
/// Layout and hit testing are the child's. A
/// hidden child is still hit and is not published to assistive technology.
///
/// ```
/// use flui_objects::RenderBlendGroup;
/// use flui_painting::paint::BlendMode;
///
/// let shade = RenderBlendGroup::new(BlendMode::Multiply).with_opacity(0.5);
/// assert_eq!((shade.blend_mode(), shade.opacity()), (BlendMode::Multiply, 0.5));
/// ```
#[derive(Debug, RenderConfig)]
pub struct RenderBlendGroup {
    #[affects(by = recomposite)]
    group: PaintOpacity,
}

/// What a change of the composite marks. A hidden group is not painted, so there is no layer to
/// patch on that side of the change.
fn recomposite(shown: &PaintOpacity, next: &PaintOpacity) -> RenderUpdateImpact {
    if shown == next {
        return RenderUpdateImpact::NONE;
    }
    match (shown.composite().is_hidden(), next.composite().is_hidden()) {
        (true, true) => RenderUpdateImpact::NONE,
        (false, false) => RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
        _ => RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
    }
}

/// The isolated group of an alpha and a mode.
fn group(opacity: f64, blend_mode: BlendMode) -> PaintOpacity {
    PaintOpacity::new(opacity).with_blend(blend_mode).isolated()
}

impl RenderBlendGroup {
    /// Composites the child with `blend_mode`, at alpha 1.
    #[must_use]
    pub fn new(blend_mode: BlendMode) -> Self {
        Self {
            group: group(1.0, blend_mode),
        }
    }

    /// The alpha the group is composited at, held in `0.0..=1.0`. One that is not a number is 0.
    #[must_use]
    pub fn with_opacity(mut self, opacity: f64) -> Self {
        self.group = group(opacity, self.blend_mode());
        self
    }

    /// The mode the group is composited with.
    #[inline]
    #[must_use]
    pub fn blend_mode(&self) -> BlendMode {
        self.group.composite().blend()
    }

    /// The alpha the group is composited at.
    #[inline]
    #[must_use]
    pub fn opacity(&self) -> f64 {
        self.group.alpha()
    }

    fn is_hidden(&self) -> bool {
        self.group.composite().is_hidden()
    }
}

impl Inspect for RenderBlendGroup {
    fn kind(&self) -> &'static str {
        "RenderBlendGroup"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("blend_mode", &self.blend_mode());
        out.field("opacity", &self.opacity())
            .unit(Unit::Fraction)
            .default(&1.0_f64);
    }
}

impl Render for RenderBlendGroup {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .effects(|shown| PaintEffects::NONE.with_opacity(shown.node.group))
        .skip_paint(Self::is_hidden)
        .visits(|shown, _slot| !shown.node.is_hidden());
}
