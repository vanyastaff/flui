//! Item effects: how a lazy sliver shows each item by its place in the viewport (ADR-0544 §5).
//!
//! The four lazy slivers that show their items one after another (`RenderSliverList`,
//! `RenderSliverVariedExtentList`, `RenderSliverFixedExtentList`, `RenderSliverGrid`) hold an
//! [`ItemEffects`] and show the items they placed through it, as the last thing their layout does
//! with those items. An effect writes the placement every reader of the item answers from, so paint,
//! a press and a screen reader's rectangle lie in one place, and it moves nothing else.

use std::any::Any;
use std::fmt::Debug;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, Matrix4, Offset};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::{
    GrowthDirection, SliverConstraints, SliverGeometry, grid_child_paint_offset,
};
use flui_rendering::context::SliverLayoutContext;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;

use super::placement::{Placed, PlacementTrack};

use crate::dynamic_type::same_concrete_type;
use crate::shown::PartsBuilder;

/// How a lazy list or grid shows an item by its place in the viewport: a transform and an opacity,
/// from how far through the viewport the item is.
///
/// It changes what is seen and pressed and nothing of the layout: the scroll extent and the
/// neighbours stay. A stuck header and an item kept built outside the window are not asked.
///
/// ```
/// use std::any::Any;
/// use flui_foundation::geometry::Matrix4;
/// use flui_objects::{ItemAppearance, ItemEffect, ItemProgress};
///
/// /// Items shrink and fade over the last fifth of the way out.
/// #[derive(Debug, PartialEq)]
/// struct Recede {
///     least: f64,
/// }
///
/// impl ItemEffect for Recede {
///     fn appearance(&self, progress: ItemProgress) -> ItemAppearance {
///         let from_an_edge = progress.trailing.min(1.0 - progress.leading);
///         let shown = (from_an_edge / 0.2).clamp(0.0, 1.0);
///         let scale = self.least + (1.0 - self.least) * shown;
///         ItemAppearance::default()
///             .with_transform(Matrix4::scaling(scale, scale, 1.0))
///             .with_opacity(shown as f32)
///     }
///
///     fn should_relayout(&self, old: &dyn ItemEffect) -> bool {
///         (old as &dyn Any).downcast_ref::<Self>() != Some(self)
///     }
/// }
/// ```
///
/// # Cost
///
/// It runs in layout for each item the sliver placed, those in the cache area around the viewport
/// included, whenever the sliver scrolls; no item is built or, under a repaint boundary, painted for
/// it. A shift or a scale is a matrix. An opacity between 0 and 1 is a compositing group, one for a
/// run of neighbours at the same opacity. A tilt with a perspective row is an offscreen for its item
/// (ADR-0437 §2).
pub trait ItemEffect: Any + Debug {
    /// How an item at `progress` is shown.
    fn appearance(&self, progress: ItemProgress) -> ItemAppearance;

    /// Whether this effect shows an item otherwise than `old`, an effect of the same type, does. An
    /// effect of another type always lays the sliver out again.
    fn should_relayout(&self, old: &dyn ItemEffect) -> bool;
}

/// Where an item stands along its viewport's scroll axis: 0 is the edge the axis starts at and 1 the
/// one it ends at, so an item comes in with `leading` at 1 and has left with `trailing` at 0.
///
/// It is read from the layout, before any effect: one that shrinks an item does not feed itself. An
/// item in the cache area lies outside 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ItemProgress {
    /// Where the item begins.
    pub leading: f64,
    /// Where the item ends.
    pub trailing: f64,
}

impl ItemProgress {
    /// An item from `leading` to `trailing`.
    #[must_use]
    pub const fn new(leading: f64, trailing: f64) -> Self {
        Self { leading, trailing }
    }

    /// The progress of an item `extent` long that begins at `main` in the content of a sliver laid
    /// out under `constraints`; `None` in a viewport of no extent, or an unbounded one, where an item
    /// has none.
    fn of(constraints: &SliverConstraints, main: f64, extent: f64) -> Option<Self> {
        let viewport = constraints.viewport_main_axis_extent;
        // Past the paint extent left to the sliver lies the end of the viewport, whatever stands
        // before the sliver.
        let begins =
            viewport - constraints.remaining_paint_extent + main - constraints.scroll_offset;
        let leading = begins / viewport;
        let trailing = (begins + extent) / viewport;
        if viewport <= 0.0 || !(leading.is_finite() && trailing.is_finite()) {
            return None;
        }
        // Content that grows against the axis is measured from the axis' end.
        Some(match constraints.growth_direction {
            GrowthDirection::Forward => Self::new(leading, trailing),
            GrowthDirection::Reverse => Self::new(1.0 - trailing, 1.0 - leading),
        })
    }
}

/// How an [`ItemEffect`] shows an item. The default shows it as it is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ItemAppearance {
    /// A map of the item's plane about the item's centre, applied where the item is laid out. One
    /// that holds a value that is not finite leaves the item out: neither painted, hit nor
    /// published.
    pub transform: Option<Matrix4>,
    /// The item's opacity, held to 0 to 1; one that is not a number is 1. An item at 0 is not
    /// painted, and is still hit and published.
    pub opacity: Option<f32>,
}

impl ItemAppearance {
    /// The same appearance under `transform`.
    #[must_use]
    pub const fn with_transform(mut self, transform: Matrix4) -> Self {
        self.transform = Some(transform);
        self
    }

    /// The same appearance at `opacity`.
    #[must_use]
    pub const fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(opacity);
        self
    }

    /// The opacity an item is shown at.
    fn shown_opacity(&self) -> f64 {
        match self.opacity {
            Some(opacity) if !opacity.is_nan() => f64::from(opacity.clamp(0.0, 1.0)),
            _ => 1.0,
        }
    }
}

/// The layout an effect shows items over.
pub(super) struct ItemsLaidOut<'a> {
    pub(super) constraints: &'a SliverConstraints,
    pub(super) geometry: &'a SliverGeometry,
    /// How far an item reaches across the scroll axis.
    pub(super) item_cross_extent: f64,
    /// What slides the items to their places, where the sliver animates them.
    pub(super) placement: Option<&'a PlacementTrack>,
}

/// The effect a lazy sliver shows its items through, if it has one.
#[derive(Clone, Debug, Default)]
pub(super) struct ItemEffects(Option<Rc<dyn ItemEffect>>);

impl ItemEffects {
    /// Replaces the effect with `effect`.
    pub(super) fn set(&mut self, effect: Option<&Rc<dyn ItemEffect>>) -> RenderUpdateImpact {
        let is_same = match (&self.0, effect) {
            (None, None) => true,
            (Some(held), Some(effect)) => {
                Rc::ptr_eq(held, effect)
                    || (same_concrete_type(&**effect, &**held) && !effect.should_relayout(&**held))
            }
            _ => false,
        };
        self.0 = effect.cloned();
        if is_same {
            RenderUpdateImpact::NONE
        } else {
            RenderUpdateImpact::LAYOUT
        }
    }

    /// Shows `item`, which the layout has positioned.
    pub(super) fn show(
        &self,
        item: &Placed,
        items: &ItemsLaidOut<'_>,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        pass: &mut PartsBuilder,
    ) {
        let appearance = self.0.as_ref().and_then(|effect| {
            let progress = ItemProgress::of(items.constraints, item.main, item.extent)?;
            Some(effect.appearance(progress))
        });
        let Some(appearance) = appearance else {
            pass.show(item.slot, None);
            return;
        };
        if let Some(transform) = appearance.transform {
            let (offset, transform) = items.under(item, transform);
            if ctx.place_child_under(item.slot, offset, transform).is_err() {
                // The item has no place, so nothing of it is shown.
                return;
            }
        }
        pass.show_faded(item.slot, appearance.shown_opacity());
    }
}

impl ItemsLaidOut<'_> {
    /// Where `item` lies, and `transform` taken about its centre.
    fn under(&self, item: &Placed, transform: Matrix4) -> (Offset, Matrix4) {
        let (main, cross) = self.placement.map_or((item.main, item.cross), |placement| {
            placement.shown_at(item)
        });
        let offset =
            grid_child_paint_offset(self.constraints, self.geometry, main, item.extent, cross);
        let (x, y) = match self.constraints.axis() {
            Axis::Horizontal => (item.extent / 2.0, self.item_cross_extent / 2.0),
            Axis::Vertical => (self.item_cross_extent / 2.0, item.extent / 2.0),
        };
        let about_centre =
            Matrix4::translation(x, y, 0.0) * transform * Matrix4::translation(-x, -y, 0.0);
        (offset, about_centre)
    }
}
