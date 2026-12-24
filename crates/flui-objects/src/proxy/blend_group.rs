//! [`RenderBlendGroup`]: composites its child as one group, with a blend mode.

use flui_foundation::Single;
use flui_foundation::geometry::Size;
use flui_painting::paint::BlendMode;
use flui_rendering::{
    RenderUpdateImpact,
    parent_data::BoxParentData,
    traits::{PaintEffects, PaintOpacity, RenderBox},
};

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
#[derive(Debug, Clone)]
pub struct RenderBlendGroup {
    group: PaintOpacity,
    has_child: bool,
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
            has_child: false,
        }
    }

    /// Builder: the alpha the group is composited at, held in `0.0..=1.0`. One that is not a number
    /// is 0.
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

    /// Replaces the mode.
    pub fn set_blend_mode(&mut self, blend_mode: BlendMode) -> RenderUpdateImpact {
        self.replace(group(self.opacity(), blend_mode))
    }

    /// Replaces the alpha.
    pub fn set_opacity(&mut self, opacity: f64) -> RenderUpdateImpact {
        self.replace(group(opacity, self.blend_mode()))
    }

    /// A hidden group is not painted, so there is no layer to patch on that side of the change.
    fn replace(&mut self, group: PaintOpacity) -> RenderUpdateImpact {
        if self.group == group {
            return RenderUpdateImpact::NONE;
        }
        let was_hidden = self.is_hidden();
        self.group = group;
        match (was_hidden, self.is_hidden()) {
            (true, true) => RenderUpdateImpact::NONE,
            (false, false) => RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
            _ => RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
        }
    }

    fn is_hidden(&self) -> bool {
        self.group.composite().is_hidden()
    }
}

impl flui_foundation::inspect::Inspect for RenderBlendGroup {
    fn kind(&self) -> &'static str {
        "RenderBlendGroup"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("blend_mode", &self.blend_mode());
        out.field("opacity", &self.opacity())
            .unit(flui_foundation::inspect::Unit::Fraction)
            .default(&1.0_f64);
    }
}

impl RenderBox for RenderBlendGroup {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        !self.is_hidden()
    }

    /// A node with no child states no group: one under a mode that changes the backdrop where it is
    /// transparent would change the clip in force with nothing in it.
    fn paint_effects(&self, _size: Size) -> PaintEffects {
        if self.has_child {
            PaintEffects::NONE.with_opacity(self.group)
        } else {
            PaintEffects::NONE
        }
    }

    fn skip_paint(&self) -> bool {
        self.is_hidden()
    }
}
