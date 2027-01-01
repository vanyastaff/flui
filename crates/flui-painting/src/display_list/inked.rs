//! Where a command surely draws, which is less than its damage extent says: that one holds all it
//! may reach.

use flui_foundation::geometry::{Point, Rect, Size};

use super::command::{DrawCommand, DrawOp};
use crate::paint::{BlendMode, Paint, PaintStyle};
use crate::styling::Color;

/// What a command surely inks, in its own space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum InkedArea {
    /// The command does not tell, or draws nothing.
    Unknown,
    /// Ink touches each side of the rect from inside.
    Within(Rect<f64>),
    /// The whole canvas.
    Everywhere,
}

impl DrawCommand<'_> {
    /// What the command surely inks. It tells of the shapes whose ink is known whole from their
    /// geometry, in a colour that shows over everything: no shader, no mask, no dash.
    pub(crate) fn surely_inks(&self) -> InkedArea {
        match self.op {
            DrawOp::Line { p1, p2, paint } => line(*p1, *p2, paint),
            DrawOp::Rect { rect, paint } | DrawOp::Oval { rect, paint } => closed(*rect, paint),
            DrawOp::RRect { rrect, paint } => closed(self.payload(*rrect).bounding_rect(), paint),
            DrawOp::RSuperellipse {
                rsuperellipse,
                paint,
            } => closed(self.payload(*rsuperellipse).outer_rect(), paint),
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => closed(
                Rect::from_center_size(*center, Size::new(2.0 * radius, 2.0 * radius)),
                paint,
            ),
            DrawOp::Color { color, blend_mode } if shows(*color, *blend_mode) => {
                InkedArea::Everywhere
            }
            DrawOp::Paint { paint } if is_plain(paint) => InkedArea::Everywhere,
            // A path and an arc need not touch their boxes, an image may be transparent anywhere,
            // and a glyph's box is not its ink.
            DrawOp::Color { .. }
            | DrawOp::Paint { .. }
            | DrawOp::Path { .. }
            | DrawOp::Arc { .. }
            | DrawOp::DRRect { .. }
            | DrawOp::Border { .. }
            | DrawOp::Points { .. }
            | DrawOp::Shadow { .. }
            | DrawOp::BoxShadow { .. }
            | DrawOp::Paragraph { .. }
            | DrawOp::ParagraphShadow { .. }
            | DrawOp::Image { .. }
            | DrawOp::ImageRegion { .. }
            | DrawOp::ImageRepeat { .. }
            | DrawOp::ImageNineSlice { .. }
            | DrawOp::ImageFiltered { .. }
            | DrawOp::Texture { .. }
            | DrawOp::NativeView { .. }
            | DrawOp::Vertices { .. }
            | DrawOp::MeshGradient { .. }
            | DrawOp::LineMesh { .. }
            | DrawOp::AreaMesh { .. }
            | DrawOp::Atlas { .. }
            | DrawOp::Spatial { .. }
            | DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. }
            | DrawOp::SaveLayer { .. }
            | DrawOp::RestoreLayer
            | DrawOp::Save
            | DrawOp::Restore => InkedArea::Unknown,
        }
    }
}

/// A closed shape that touches each side of `around`, which has an area.
fn closed(around: Rect<f64>, paint: &Paint) -> InkedArea {
    if around.is_empty() || !is_plain(paint) {
        return InkedArea::Unknown;
    }
    InkedArea::Within(match paint.style {
        PaintStyle::Fill => around,
        PaintStyle::Stroke => around.expand(half_width(paint)),
    })
}

/// A line from `from` to `to`, without what a cap adds at its ends.
fn line(from: Point<f64>, to: Point<f64>, paint: &Paint) -> InkedArea {
    let along = to - from;
    let length = along.x.hypot(along.y);
    if !(length > 0.0 && length.is_finite() && is_plain(paint)) {
        return InkedArea::Unknown;
    }
    let half = half_width(paint) / length;
    let (x, y) = ((along.y * half).abs(), (along.x * half).abs());
    InkedArea::Within(Rect::from_ltrb(
        from.x.min(to.x) - x,
        from.y.min(to.y) - y,
        from.x.max(to.x) + x,
        from.y.max(to.y) + y,
    ))
}

fn half_width(paint: &Paint) -> f64 {
    paint.stroke_width.max(0.0) / 2.0
}

/// Whether what `paint` draws shows whole.
fn is_plain(paint: &Paint) -> bool {
    shows(paint.color, paint.blend_mode)
        && paint.shader.is_none()
        && paint.mask_filter.is_none()
        && paint.dash_pattern.is_none()
}

fn shows(color: Color, blend_mode: BlendMode) -> bool {
    // Less changes no pixel of 8 bits a channel.
    const FAINTEST: f32 = 1.0 / 255.0;
    color.opacity() >= FAINTEST && blend_mode == BlendMode::SrcOver
}
