//! A painter a render object shows, as a part of its configuration.

use std::rc::Rc;

use flui_foundation::{Arity, panic::FirstPanic};
use flui_layer::TrackTime;
use flui_rendering::{
    RenderUpdateImpact,
    context::PaintContext,
    delegates::{CustomPaintContext, CustomPainter},
    layout::{RenderConfig, Sampling, Watches},
    pipeline::LocalRenderInvalidationHandle,
};

use crate::subscription::RenderSubscription;

/// What a painter can mark: it draws, and may describe
/// regions of what it drew.
const PAINTER_MARKS: RenderUpdateImpact =
    RenderUpdateImpact::PAINT.union(RenderUpdateImpact::SEMANTICS);

/// A [`CustomPainter`] in a render object, listened to through [`CustomPainter::repaint`] while the
/// object is mounted.
///
/// Its [`RenderConfig`] is written by hand: a painter has no equality, and says itself whether
/// another in its place shows something else.
#[derive(Debug)]
pub(crate) struct PainterPart {
    // Dropped before the painter whose listenable it listens to.
    listener: Option<RenderSubscription>,
    /// Whether the painter named its listenable, or that it has none: it is asked once.
    is_asked: bool,
    painter: Rc<dyn CustomPainter>,
    /// The latest report that the painter's motion tracks rest: one that rests by then is not
    /// stated again. A painter that an update takes over is held to it too.
    settled: Option<TrackTime>,
    /// What its object reads of the painter: a painter whose regions nobody asks for marks a paint
    /// alone.
    marks: RenderUpdateImpact,
}

impl PainterPart {
    /// `painter`, not listened to yet, in an object that reads both its picture and its regions.
    pub(crate) const fn new(painter: Rc<dyn CustomPainter>) -> Self {
        Self {
            listener: None,
            is_asked: false,
            painter,
            settled: None,
            marks: PAINTER_MARKS,
        }
    }

    /// The same, in an object that reads the picture alone.
    pub(crate) const fn drawing_alone(mut self) -> Self {
        self.marks = RenderUpdateImpact::PAINT;
        self
    }

    pub(crate) const fn painter(&self) -> &Rc<dyn CustomPainter> {
        &self.painter
    }

    pub(crate) fn paint<A: Arity>(&self, ctx: &mut PaintContext<'_, A>) {
        CustomPaintContext::paint_with(ctx, self.painter.as_ref(), self.settled);
    }

    /// What `next` in place of the shown painter marks, painting and semantics apart. One of another
    /// type marks everything its object reads; one of the same type says what differs.
    fn difference(&self, next: &dyn CustomPainter) -> RenderUpdateImpact {
        if !crate::dynamic_type::same_concrete_type(&*self.painter, next) {
            return self.marks;
        }
        let mut impact = RenderUpdateImpact::NONE;
        if next.should_repaint(self.painter.as_ref()) {
            impact |= RenderUpdateImpact::PAINT;
        }
        if self.marks.needs_semantics_update()
            && next.should_rebuild_semantics(self.painter.as_ref())
        {
            impact |= RenderUpdateImpact::SEMANTICS;
        }
        impact
    }
}

impl RenderConfig for PainterPart {
    type Recall = ();

    /// Takes over the painter of `next`. A comparison that panics leaves both as they are.
    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        if Rc::ptr_eq(&self.painter, &next.painter) {
            return RenderUpdateImpact::NONE;
        }
        let impact = self.difference(next.painter.as_ref());
        std::mem::swap(&mut self.painter, &mut next.painter);
        std::mem::swap(&mut self.listener, &mut next.listener);
        std::mem::swap(&mut self.is_asked, &mut next.is_asked);
        impact
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        visit(self);
    }
}

impl Watches for PainterPart {
    /// A painter that panics as it is asked for its listenable, or as that is listened to, is asked
    /// again at the next update.
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        if !self.is_asked {
            let mut failure = FirstPanic::new();
            self.listener = RenderSubscription::subscribe(
                || self.painter.repaint(),
                Some(node),
                self.marks,
                &mut failure,
            );
            self.is_asked = !failure.is_held();
            failure.resume();
        }
        RenderUpdateImpact::NONE
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        self.is_asked = false;
        if let Some(listener) = self.listener.take() {
            listener.close(failure);
        }
    }

    /// Tells the painter that its tracks rest by `at`: what it drew by them is painted next as it
    /// rests.
    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        self.settled = self.settled.max(Some(at));
        sampling
            .failure()
            .contain(|| self.painter.motion_settled(at));
        RenderUpdateImpact::PAINT
    }
}

/// The place of a painter that may be absent.
///
/// It remembers the latest report that the tracks of its object rest while it is empty too, so a
/// painter that arrives after one states no track that rests by then.
#[derive(Debug)]
pub(crate) struct PainterPlace {
    part: Option<PainterPart>,
    settled: Option<TrackTime>,
}

impl PainterPlace {
    pub(crate) fn new(painter: Option<Rc<dyn CustomPainter>>) -> Self {
        Self {
            part: painter.map(PainterPart::new),
            settled: None,
        }
    }

    pub(crate) fn painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.part.as_ref().map(PainterPart::painter)
    }

    pub(crate) fn paint<A: Arity>(&self, ctx: &mut PaintContext<'_, A>) {
        if let Some(part) = &self.part {
            part.paint(ctx);
        }
    }

    /// Lets go of the painter, whose `Drop` and whose listenable are application code.
    pub(crate) fn clear(&mut self, failure: &mut FirstPanic) {
        if let Some(mut part) = self.part.take() {
            part.silence(failure);
            failure.retire(part);
        }
    }
}

impl RenderConfig for PainterPlace {
    type Recall = ();

    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        match (&mut self.part, &mut next.part) {
            (None, None) => RenderUpdateImpact::NONE,
            (Some(shown), Some(next)) => shown.update(next),
            _ => {
                std::mem::swap(&mut self.part, &mut next.part);
                if let Some(arrived) = &mut self.part {
                    arrived.settled = self.settled;
                }
                PAINTER_MARKS
            }
        }
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        visit(self);
    }
}

impl Watches for PainterPlace {
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        (self.part.as_mut()).map_or(RenderUpdateImpact::NONE, |part| part.listen(node))
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        if let Some(part) = &mut self.part {
            part.silence(failure);
        }
    }

    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        self.settled = self.settled.max(Some(at));
        (self.part.as_mut()).map_or(RenderUpdateImpact::NONE, |part| part.settle(at, sampling))
    }
}
