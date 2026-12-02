//! A render object that keeps a result past its input on purpose, for a test that holds a tree
//! to its recomputation (ADR-0406 §3): what its knob drives plants one of this layer's defects
//! that a reassemble repairs, so a recomputation that does not name it at its seam is the defect
//! of the recomputation.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_semantics::SemanticsConfiguration;

use crate::context::{BoxIntrinsicsContext, BoxLayoutContext, PaintContext};
use crate::parent_data::BoxParentData;
use crate::traits::RenderBox;

/// A leaf box that reads a knob the test turns without marking itself: no layout or paint
/// follows until something marks the box for another reason, a reassemble among them.
///
/// What the knob drives says which seam the stale result reaches. [`sized`](Self::sized) lays
/// the box out at the knob's width, which parts `Layout` (a render object that changed its size
/// without a layout mark); [`intrinsic`](Self::intrinsic) answers the knob as its intrinsic
/// width, which a parent that sizes it by its intrinsics memoizes, and parts `Layout` too (a
/// layout cache that outlived its input); [`colored`](Self::colored) paints it in the knob's
/// colour, which parts `Paint` (one that changed what it paints without a paint mark);
/// [`labeled`](Self::labeled) announces it by the knob's label, which parts `Semantics` (one
/// that changed what it tells assistive technology without a semantics mark). Its description
/// writes no field, so the knob never reaches `Configuration`, where the element that owns the
/// box configured nothing.
#[derive(Clone)]
pub struct RenderUnmarked {
    knob: Knob,
}

/// What a [`RenderUnmarked`] reads.
#[derive(Clone)]
enum Knob {
    /// The width it is laid out at, in logical pixels.
    Width(Rc<Cell<f64>>),
    /// Its minimum and maximum intrinsic width, in logical pixels.
    IntrinsicWidth(Rc<Cell<f64>>),
    /// The colour it paints itself in.
    Color(Rc<Cell<Color>>),
    /// The label it is announced by.
    Label(Rc<Cell<&'static str>>),
}

impl RenderUnmarked {
    /// The side every box takes where its knob does not drive it, in logical pixels.
    pub const SIDE: f64 = 10.0;

    /// A box laid out at `width` by [`SIDE`](Self::SIDE), painted in black.
    #[must_use]
    pub fn sized(width: Rc<Cell<f64>>) -> Self {
        Self {
            knob: Knob::Width(width),
        }
    }

    /// A box whose minimum and maximum intrinsic width is `width`, laid out as narrow as its
    /// constraints let it be and [`SIDE`](Self::SIDE) tall, painted in black: its
    /// width is what a parent that sizes it by its intrinsics gives it.
    #[must_use]
    pub fn intrinsic(width: Rc<Cell<f64>>) -> Self {
        Self {
            knob: Knob::IntrinsicWidth(width),
        }
    }

    /// A box [`SIDE`](Self::SIDE) square, painted in `color`.
    #[must_use]
    pub fn colored(color: Rc<Cell<Color>>) -> Self {
        Self {
            knob: Knob::Color(color),
        }
    }

    /// A box [`SIDE`](Self::SIDE) square, painted in black and announced by `label`.
    #[must_use]
    pub fn labeled(label: Rc<Cell<&'static str>>) -> Self {
        Self {
            knob: Knob::Label(label),
        }
    }
}

impl RenderUnmarked {
    /// The width the box answers as its intrinsic width: the knob's where it drives the width.
    fn intrinsic_width(&self) -> f64 {
        match &self.knob {
            Knob::Width(width) | Knob::IntrinsicWidth(width) => width.get(),
            Knob::Color(_) | Knob::Label(_) => Self::SIDE,
        }
    }
}

impl fmt::Debug for RenderUnmarked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("RenderUnmarked");
        match &self.knob {
            Knob::Width(width) => out.field("width", &width.get()),
            Knob::IntrinsicWidth(width) => out.field("intrinsic_width", &width.get()),
            Knob::Color(color) => out.field("color", &color.get()),
            Knob::Label(label) => out.field("label", &label.get()),
        };
        out.finish()
    }
}

impl Inspect for RenderUnmarked {
    fn kind(&self) -> &'static str {
        "RenderUnmarked"
    }

    /// Nothing: the knob is not configuration, and a field of it would part `Configuration`
    /// before the seam the box plants.
    fn inspect(&self, _fields: &mut Fields<'_>) {}
}

impl RenderBox for RenderUnmarked {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> crate::RenderResult<Size> {
        let width = match &self.knob {
            Knob::Width(width) => width.get(),
            Knob::IntrinsicWidth(_) => 0.0,
            Knob::Color(_) | Knob::Label(_) => Self::SIDE,
        };
        Ok(ctx.constrain(Size::new(width, Self::SIDE)))
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> crate::RenderResult<f64> {
        Ok(self.intrinsic_width())
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> crate::RenderResult<f64> {
        Ok(self.intrinsic_width())
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> crate::RenderResult<f64> {
        Ok(Self::SIDE)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> crate::RenderResult<f64> {
        Ok(Self::SIDE)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let color = match &self.knob {
            Knob::Color(color) => color.get(),
            Knob::Width(_) | Knob::IntrinsicWidth(_) | Knob::Label(_) => Color::BLACK,
        };
        let area = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(area, &Paint::fill(color));
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        if let Knob::Label(label) = &self.knob {
            config.set_label(label.get());
        }
    }
}
