//! What a control draws beside its child, as a part of its render object.

use std::rc::Rc;

use flui_foundation::Arity;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::context::PaintContext;
use flui_rendering::delegates::{CustomPainter, PainterLanguage};
use flui_rendering::layout::{RenderConfig, Watches};

use crate::painter_part::PainterPlace;

/// Where a control's drawing lies against its child.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a drawing lies under the child or over it"
)]
pub enum PaintOrder {
    /// The child covers it.
    #[default]
    UnderChild,
    /// It covers the child, and what the child holds.
    OverChild,
}

/// A painter of the control's box, asked for its picture alone: where the control is hit, its
/// cursor and its semantics are the render object's own answers (ADR-0593 §2).
#[derive(Debug)]
pub(super) struct Drawing {
    painter: PainterPlace<false>,
    // The painter is given no language: a control writes its text in its child.
    language: PainterLanguage,
    order: PaintOrder,
}

impl Drawing {
    pub(super) fn new(painter: Rc<dyn CustomPainter>, order: PaintOrder) -> Self {
        Self {
            painter: PainterPlace::new(Some(painter)),
            language: PainterLanguage::new(None),
            order,
        }
    }

    pub(super) fn painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.painter.painter()
    }

    /// Paints it where `order` is its place.
    pub(super) fn paint_at<A: Arity>(&self, order: PaintOrder, ctx: &mut PaintContext<'_, A>) {
        if self.order == order {
            self.painter.paint(ctx, &self.language);
        }
    }
}

/// Written by hand: a painter has no equality, and says itself whether another in its place shows
/// something else.
impl RenderConfig for Drawing {
    type Recall = ();
    type Left = ();

    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        let impact = self.painter.update(&mut next.painter);
        if self.order == next.order {
            return impact;
        }
        std::mem::swap(&mut self.order, &mut next.order);
        RenderUpdateImpact::PAINT
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        self.painter.visit_watched(visit);
    }
}
