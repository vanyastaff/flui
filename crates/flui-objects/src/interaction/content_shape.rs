//! `RenderContentShape`: a wrapper whose hit area is a shape
//! instead of its bounding box, without clipping what it paints.
//!
//! SwiftUI's `contentShape` is the prior art: the shape, not the content, is
//! what pointers hit. Inside the shape the object takes the hit even where its
//! child paints nothing; outside it the position falls through to what is
//! below, and the child is not tested.
//!
//! A clip (`RenderClipOval` …) also hit-tests by its shape, but it clips paint
//! and opens a layer to do so. This object changes hit-testing only: layout,
//! paint and semantics geometry are the child's.

use flui_foundation::geometry::{Point, RRect, Rect, Size};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::{paint::Path, styling::BorderRadius};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};

/// The shape a [`RenderContentShape`] hit-tests by, in its local coordinates.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HitShape {
    /// The whole box (a plain rectangle).
    Rect,
    /// The box with these corner radii.
    RoundedRect(BorderRadius),
    /// The ellipse inscribed in the box — a circle for a square box.
    Oval,
    /// An arbitrary path in local coordinates, filled by its fill rule. It is
    /// not scaled to the box; parts outside the box are not hittable.
    Path(Path),
}

impl HitShape {
    /// Whether `point` lies in this shape laid over a box of `size` at the
    /// origin.
    #[must_use]
    pub fn contains(&self, size: Size, point: Point<f64>) -> bool {
        let bounds = Rect::from_origin_size(Point::ZERO, size);
        if !bounds.contains(point) {
            return false;
        }
        match self {
            Self::Rect => true,
            Self::RoundedRect(radius) => RRect::from_rect_and_corners(
                bounds,
                radius.top_left,
                radius.top_right,
                radius.bottom_right,
                radius.bottom_left,
            )
            .contains(point),
            Self::Oval => {
                RRect::from_rect_elliptical(bounds, bounds.width() * 0.5, bounds.height() * 0.5)
                    .contains(point)
            }
            Self::Path(path) => path.contains(point),
        }
    }
}

/// A render object that hit-tests by a [`HitShape`] rather than its bounds.
#[derive(Debug, RenderConfig)]
pub struct RenderContentShape {
    #[affects(none)]
    shape: HitShape,
}

impl RenderContentShape {
    /// A child hit by `shape`.
    #[must_use]
    pub const fn new(shape: HitShape) -> Self {
        Self { shape }
    }
}

impl flui_foundation::inspect::Inspect for RenderContentShape {
    fn kind(&self) -> &'static str {
        "RenderContentShape"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        use flui_foundation::inspect::{Unit, Value};
        // The variant is the shape's identity; a rounded rectangle adds its four corner radii.
        // An arbitrary path is only named: its outline has no typed value.
        out.value(
            "shape",
            Value::Variant {
                ty: "HitShape",
                name: match &self.shape {
                    HitShape::Rect => "Rect",
                    HitShape::RoundedRect(_) => "RoundedRect",
                    HitShape::Oval => "Oval",
                    HitShape::Path(_) => "Path",
                },
            },
        );
        if let HitShape::RoundedRect(radius) = &self.shape {
            for (name, corner) in [
                ("radius_top_left", radius.top_left),
                ("radius_top_right", radius.top_right),
                ("radius_bottom_right", radius.bottom_right),
                ("radius_bottom_left", radius.bottom_left),
            ] {
                out.field(name, &Size::new(corner.x, corner.y))
                    .unit(Unit::LogicalPx);
            }
        }
    }
}

impl Render for RenderContentShape {
    type Children = Through;

    // Inside the shape the node takes the hit even where the child paints nothing.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_shape(|shown, at| {
            shown
                .node
                .shape
                .contains(shown.size, Point::new(at.dx, at.dy))
        });
}
