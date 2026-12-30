//! A painter a render object shows, with what the object keeps for it while it is attached.

use std::rc::Rc;

use flui_foundation::{Arity, panic::FirstPanic};
use flui_layer::TrackTime;
use flui_rendering::{
    RenderUpdateImpact,
    context::PaintContext,
    delegates::{CustomPaintContext, CustomPainter},
    pipeline::LocalRenderInvalidationHandle,
};

use crate::subscription::RenderSubscription;

/// What a painter that arrives, leaves or tells of a change marks: it draws, and may describe
/// regions of what it drew.
const PAINTER_MARKS: RenderUpdateImpact =
    RenderUpdateImpact::PAINT.union(RenderUpdateImpact::SEMANTICS);

/// A [`CustomPainter`] in a render object, listened to through [`CustomPainter::repaint`] from
/// [`listen`](Self::listen) to [`silence`](Self::silence).
///
/// Every call into the painter is application code. Those that change the part take the caller's
/// [`FirstPanic`], so an object with two painters finishes both.
#[derive(Debug)]
pub(crate) struct PainterPart {
    // Dropped before the painter whose listenable it listens to.
    listener: Option<RenderSubscription>,
    painter: Rc<dyn CustomPainter>,
    /// The latest report that the painter's motion tracks rest: one that rests by then is not
    /// stated again.
    settled: Option<TrackTime>,
}

impl PainterPart {
    /// `painter`, not listened to yet.
    pub(crate) const fn new(painter: Rc<dyn CustomPainter>) -> Self {
        Self {
            listener: None,
            painter,
            settled: None,
        }
    }

    pub(crate) const fn painter(&self) -> &Rc<dyn CustomPainter> {
        &self.painter
    }

    /// Shows `next` in place of `shown`, listened to for `node`, and answers what that marks. Tracks
    /// that rest by `settled`, the latest report the object had, are not stated again.
    ///
    /// A painter that arrives, leaves or is of another type marks everything a painter can; one of
    /// the same type says what differs. A comparison that panics leaves `shown` as it is. A panic
    /// after that leaves `next` shown and `node` marked.
    pub(crate) fn replace(
        shown: &mut Option<Self>,
        next: Option<Rc<dyn CustomPainter>>,
        settled: Option<TrackTime>,
        node: Option<&LocalRenderInvalidationHandle>,
    ) -> RenderUpdateImpact {
        let mut failure = FirstPanic::new();
        let impact = failure.contain(|| change(shown.as_ref().map(Self::painter), next.as_ref()));
        let Some(impact) = impact else {
            failure.retire(next);
            failure.resume();
            return RenderUpdateImpact::NONE;
        };
        let mut outgoing = std::mem::replace(shown, next.map(Self::new));
        if let Some(outgoing) = &mut outgoing {
            outgoing.silence(&mut failure);
        }
        if let Some(shown) = shown {
            shown.settled = settled;
            shown.listen(node, &mut failure);
        }
        failure.retire(outgoing);
        if failure.is_held()
            && let Some(node) = node
        {
            failure.contain(|| {
                let _ = node.request_update(impact);
            });
        }
        failure.resume();
        impact
    }

    /// Marks `node` whenever the painter's listenable tells of a change (ADR-0013). Nothing is
    /// asked of the painter without a node.
    pub(crate) fn listen(
        &mut self,
        node: Option<&LocalRenderInvalidationHandle>,
        failure: &mut FirstPanic,
    ) {
        self.listener =
            RenderSubscription::subscribe(|| self.painter.repaint(), node, PAINTER_MARKS, failure);
    }

    /// Ends the subscription, on the listenable it was made on.
    pub(crate) fn silence(&mut self, failure: &mut FirstPanic) {
        if let Some(listener) = self.listener.take() {
            listener.close(failure);
        }
    }

    /// Tells the painter that its tracks rest by `at`: what it drew by them is painted next as it
    /// rests.
    pub(crate) fn settle(&mut self, at: TrackTime, failure: &mut FirstPanic) {
        self.settled = self.settled.max(Some(at));
        failure.contain(|| self.painter.motion_settled(at));
    }

    pub(crate) fn paint<A: Arity>(&self, ctx: &mut PaintContext<'_, A>) {
        CustomPaintContext::paint_with(ctx, self.painter.as_ref(), self.settled);
    }
}

/// What a painter in place of another marks, painting and semantics apart.
fn change(
    shown: Option<&Rc<dyn CustomPainter>>,
    next: Option<&Rc<dyn CustomPainter>>,
) -> RenderUpdateImpact {
    let (shown, next) = match (shown, next) {
        (None, None) => return RenderUpdateImpact::NONE,
        (Some(shown), Some(next)) => (shown, next),
        _ => return PAINTER_MARKS,
    };
    if Rc::ptr_eq(shown, next) {
        return RenderUpdateImpact::NONE;
    }
    if !crate::dynamic_type::same_concrete_type(&**shown, &**next) {
        return PAINTER_MARKS;
    }
    let mut impact = RenderUpdateImpact::NONE;
    if next.should_repaint(shown.as_ref()) {
        impact |= RenderUpdateImpact::PAINT;
    }
    if next.should_rebuild_semantics(shown.as_ref()) {
        impact |= RenderUpdateImpact::SEMANTICS;
    }
    impact
}
