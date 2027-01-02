//! `RenderFittedBox`: one child at its own size, scaled to the box.

use flui_foundation::geometry::{Matrix4, Offset, PRECISION_ERROR_TOLERANCE, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LaidOutNode, LayoutContext, One, Presented, Render,
    RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;
use crate::proxy::clip::behavior_change;
use crate::shown::{clip_to_box, seen_otherwise};

/// A render object that lays its child out without bounds and shows it scaled to the box, by a
/// [`BoxFit`] and an [`Alignment`].
///
/// The box takes the child's size as far as its bounds allow, keeping the ratio of its sides. A
/// child without an area takes the least room and is not shown. Where the fit crops the child,
/// the [`clip_behavior`](Self::clip_behavior) cuts what is left out: under [`Clip::None`] it is
/// shown beyond the box.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderFittedBox {
    // The size of the box depends on it, and whether the child is cropped.
    #[affects(layout)]
    fit: BoxFit,
    #[affects(by = seen_otherwise)]
    alignment: Alignment,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderFittedBox {
    /// A box that fits its child by `fit`.
    #[must_use]
    pub const fn new(fit: BoxFit, alignment: Alignment, clip_behavior: Clip) -> Self {
        Self {
            fit,
            alignment,
            clip_behavior,
        }
    }

    /// How the child is scaled.
    #[must_use]
    pub const fn fit(&self) -> BoxFit {
        self.fit
    }

    /// Where the scaled child lies in the box, and which part of one that is cropped is shown.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// How a child that the fit crops is cut; [`Clip::None`] cuts nothing.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The same box with another fit.
    #[must_use]
    pub const fn with_fit(mut self, fit: BoxFit) -> Self {
        self.fit = fit;
        self
    }

    /// The same box with another alignment.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// The same box with another way to cut what the fit crops.
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }
}

impl Default for RenderFittedBox {
    /// The whole child as large as it fits, at the centre, with nothing cut.
    fn default() -> Self {
        Self::new(BoxFit::Contain, Alignment::CENTER, Clip::None)
    }
}

/// The part of the child that the fit shows, moved and scaled to where it shows it: one matrix
/// for a child that is cropped and for one that is not.
fn fitted(laid_out_node: &LaidOutNode<'_, RenderFittedBox>) -> Option<Presented> {
    let RenderFittedBox { fit, alignment, .. } = *laid_out_node.node;
    let size = laid_out_node.size;
    let child = laid_out_node.child_rect()?.size();
    if child.is_empty() || size.is_empty() {
        return None;
    }
    let sizes = fit.apply(child, size);
    let (source, destination) = (sizes.source, sizes.destination);
    let scale = |shown: f64, of: f64| if of > 0.0 { shown / of } else { 1.0 };
    let to = aligned_offset(alignment, size, destination);
    let from = aligned_offset(alignment, child, source);
    Some(Presented::through(
        Matrix4::translation(to.dx, to.dy, 0.0)
            * Matrix4::scaling(
                scale(destination.width, source.width),
                scale(destination.height, source.height),
                1.0,
            )
            * Matrix4::translation(-from.dx, -from.dy, 0.0),
    ))
}

/// Whether the fit leaves a part of the child out by more than a rounding error, or may: a
/// covering fit of a child with the ratio of the box shows a part a rounding error short of all.
fn crops(laid_out_node: &LaidOutNode<'_, RenderFittedBox>) -> bool {
    !laid_out_node.is_sound()
        || laid_out_node.child_rect().is_some_and(|child| {
            let child = child.size();
            let source = laid_out_node
                .node
                .fit
                .apply(child, laid_out_node.size)
                .source;
            !child.is_empty()
                && !laid_out_node.size.is_empty()
                && (child.width - source.width > PRECISION_ERROR_TOLERANCE
                    || child.height - source.height > PRECISION_ERROR_TOLERANCE)
        })
}

impl Inspect for RenderFittedBox {
    fn kind(&self) -> &'static str {
        "RenderFittedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("fit", &self.fit);
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderFittedBox {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.present(fitted).clip(|laid_out_node| {
        clip_to_box(
            laid_out_node.size,
            laid_out_node.node.clip_behavior,
            crops(laid_out_node),
        )
    });
}

impl BoxLayout for RenderFittedBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let child = child.layout(Room::OPEN)?;
        let own = child.size();
        child.place(Offset::ZERO);
        Ok(if own.is_empty() {
            room.clamp(Size::ZERO)
        } else if self.fit == BoxFit::ScaleDown {
            room.clamp(room.loosen().clamp_keeping_ratio(own))
        } else {
            room.clamp_keeping_ratio(own)
        })
    }
}
