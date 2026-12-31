//! A painter a render object shows, as a part of its configuration.

use std::rc::Rc;

use flui_foundation::{Arity, panic::FirstPanic};
use flui_layer::TrackTime;
use flui_rendering::{
    RenderUpdateImpact,
    context::PaintContext,
    delegates::{CustomPaintContext, CustomPainter, PainterLanguage},
    layout::{RenderConfig, Sampling, Watches},
    pipeline::LocalRenderInvalidationHandle,
};

use crate::subscription::RenderSubscription;

/// What a painter that arrives, leaves or tells of a change marks: it draws, and may describe
/// regions of what it drew.
const PAINTER_MARKS: RenderUpdateImpact =
    RenderUpdateImpact::PAINT.union(RenderUpdateImpact::SEMANTICS);

/// What a painter's listenable was subscribed by.
#[derive(Debug)]
enum Listening {
    /// The painter was not asked for its listenable, or panicked as it was.
    Unasked,
    /// It is asked once: `None` where it named no listenable.
    Asked(Option<RenderSubscription>),
}

/// A [`CustomPainter`] in a render object, listened to through [`CustomPainter::repaint`] while the
/// object is mounted.
#[derive(Debug)]
struct PainterPart {
    // Dropped before the painter whose listenable it listens to.
    listening: Listening,
    painter: Rc<dyn CustomPainter>,
}

impl PainterPart {
    /// What `next` in place of the shown painter marks, painting and semantics apart. One of another
    /// type marks everything a painter can; one of the same type says what differs.
    fn difference(&self, next: &dyn CustomPainter) -> RenderUpdateImpact {
        if !crate::dynamic_type::same_concrete_type(&*self.painter, next) {
            return PAINTER_MARKS;
        }
        let mut impact = RenderUpdateImpact::NONE;
        if next.should_repaint(self.painter.as_ref()) {
            impact |= RenderUpdateImpact::PAINT;
        }
        if next.should_rebuild_semantics(self.painter.as_ref()) {
            impact |= RenderUpdateImpact::SEMANTICS;
        }
        impact
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        if let Listening::Asked(Some(listener)) =
            std::mem::replace(&mut self.listening, Listening::Unasked)
        {
            listener.close(failure);
        }
    }
}

/// The place of a painter that may be absent.
///
/// Its [`RenderConfig`] is written by hand: a painter has no equality, and says itself whether
/// another in its place shows something else.
#[derive(Debug)]
pub(crate) struct PainterPlace {
    part: Option<PainterPart>,
    /// The latest report that the motion tracks of the object rest: a painter here, one that
    /// arrives later too, states no track that rests by then.
    settled: Option<TrackTime>,
}

impl PainterPlace {
    /// `painter`, not listened to yet.
    pub(crate) fn new(painter: Option<Rc<dyn CustomPainter>>) -> Self {
        Self {
            part: painter.map(|painter| PainterPart {
                listening: Listening::Unasked,
                painter,
            }),
            settled: None,
        }
    }

    pub(crate) fn painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.part.as_ref().map(|part| &part.painter)
    }

    pub(crate) fn paint<A: Arity>(
        &self,
        ctx: &mut PaintContext<'_, A>,
        language: &PainterLanguage,
    ) {
        if let Some(part) = &self.part {
            CustomPaintContext::paint_with(ctx, part.painter.as_ref(), self.settled, language);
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
    type Left = ();

    /// Takes over the painter of `next`, and stops listening to the one it replaces. A comparison
    /// that panics leaves both as they are.
    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        let impact = match (&self.part, &next.part) {
            (None, None) => return RenderUpdateImpact::NONE,
            (Some(shown), Some(next)) if Rc::ptr_eq(&shown.painter, &next.painter) => {
                return RenderUpdateImpact::NONE;
            }
            (Some(shown), Some(next)) => shown.difference(next.painter.as_ref()),
            _ => PAINTER_MARKS,
        };
        std::mem::swap(&mut self.part, &mut next.part);
        // The two often share a listenable: the one replaced leaves it before the other joins, or the
        // list of its listeners grows past the one it has room for.
        let mut failure = FirstPanic::new();
        if let Some(replaced) = &mut next.part {
            replaced.silence(&mut failure);
        }
        failure.resume();
        impact
    }

    fn visit_watched(&mut self, visit: &mut dyn FnMut(&mut dyn Watches)) {
        visit(self);
    }
}

impl Watches for PainterPlace {
    /// A painter that panics as it is asked for its listenable, or as that is listened to, is asked
    /// again at the next update.
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        if let Some(part) = &mut self.part
            && matches!(part.listening, Listening::Unasked)
        {
            let mut failure = FirstPanic::new();
            let listener = RenderSubscription::subscribe(
                || part.painter.repaint(),
                Some(node),
                PAINTER_MARKS,
                &mut failure,
            );
            if !failure.is_held() {
                part.listening = Listening::Asked(listener);
            }
            failure.resume();
        }
        RenderUpdateImpact::NONE
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        if let Some(part) = &mut self.part {
            part.silence(failure);
        }
    }

    /// Tells the painter that its tracks rest by `at`: what it drew by them is painted next as it
    /// rests.
    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        self.settled = self.settled.max(Some(at));
        let Some(part) = &self.part else {
            return RenderUpdateImpact::NONE;
        };
        sampling
            .failure()
            .contain(|| part.painter.motion_settled(at));
        RenderUpdateImpact::PAINT
    }
}

/// Each painter of every `CustomPaint` in the tree has a place, a painter or not.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<PainterPlace>() <= 88);
