//! What a control draws beside its child, as a part of its render object.

use std::rc::Rc;

use flui_foundation::Arity;
use flui_foundation::panic::FirstPanic;
use flui_layer::TrackTime;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::context::PaintContext;
use flui_rendering::delegates::CustomPainter;
use flui_rendering::layout::{RenderConfig, Sampling, Watches};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use crate::painter_part::PainterPart;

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
    painter: PainterPart,
    order: PaintOrder,
}

impl Drawing {
    pub(super) const fn new(painter: Rc<dyn CustomPainter>, order: PaintOrder) -> Self {
        Self {
            painter: PainterPart::new(painter).drawing_alone(),
            order,
        }
    }

    pub(super) const fn painter(&self) -> &Rc<dyn CustomPainter> {
        self.painter.painter()
    }

    /// Paints it where `order` is its place.
    pub(super) fn paint_at<A: Arity>(&self, order: PaintOrder, ctx: &mut PaintContext<'_, A>) {
        if self.order == order {
            self.painter.paint(ctx);
        }
    }
}

/// Written by hand: a painter has no equality, and says itself whether another in its place shows
/// something else.
impl RenderConfig for Drawing {
    type Recall = ();

    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        let impact = self.painter.update(&mut next.painter);
        if self.order == next.order {
            return impact;
        }
        std::mem::swap(&mut self.order, &mut next.order);
        RenderUpdateImpact::PAINT
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        visit(self);
    }
}

impl Watches for Drawing {
    /// Asks a painter that named no listenable, or panicked as it was asked, again at each update.
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        if self.painter.is_heard() {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        self.painter.listen(Some(node), &mut failure);
        if failure.is_held() {
            // The unwind loses the paint that the update which brought the painter marks.
            failure.contain(|| {
                let _ = node.request_update(RenderUpdateImpact::PAINT);
            });
        }
        failure.resume();
        RenderUpdateImpact::NONE
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        self.painter.silence(failure);
    }

    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        self.painter.settle(at, sampling.failure());
        RenderUpdateImpact::PAINT
    }
}
