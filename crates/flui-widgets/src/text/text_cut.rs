//! [`TextCut`]: tells an application whether a text is cut.

use std::cell::Cell;
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::CreationSite;
use flui_objects::TextCutListener;
use flui_scheduler::PostFrameHandle;
#[cfg(doc)]
use flui_view::StatefulView;
use flui_view::{
    BuildContextExt, LifecycleContext, ReadScope, Signal, SignalWriteExt, WriterSource,
};

/// Whether some of a text is left out of its box: what a "Show more" button, or a hint with the
/// whole text only where it is cut, is shown by.
///
/// Make it in [`create_state`](StatefulView::create_state), give it to a text with
/// [`Text::report_cut`](crate::Text::report_cut) and read it with [`is_cut`](Self::is_cut): in
/// `build`, which runs again when the answer changes, or in an event callback. It holds a signal of
/// the element that made it, and lives as long as that element.
///
/// A text is cut where an ellipsis stands for some of it, `max_lines` drops some, or the edge of its
/// box clips some. One whose [`TextOverflow`](flui_painting::typography::TextOverflow) is `Visible`
/// is drawn past its box and is not cut by it, and what a clip above the text hides is not counted.
/// Of several texts given one, any that is cut makes it so; a text that goes no longer counts.
///
/// The answer follows the layout, so what is built from it shows in the frame after. A button that
/// the answer shows, and whose room makes the text fit, changes the answer back: keep it where it
/// takes no width or lines from the text. And a text that is expanded is not cut, so what shrinks it
/// again reads the state that expanded it.
///
/// ```rust
/// use flui_widgets::TextCut;
/// use flui_widgets::prelude::*;
///
/// #[derive(Clone, StatefulView)]
/// struct Review {
///     text: String,
/// }
///
/// struct ReviewState {
///     cut: TextCut,
/// }
///
/// impl StatefulView for Review {
///     type State = ReviewState;
///
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> ReviewState {
///         ReviewState { cut: TextCut::new(ctx) }
///     }
/// }
///
/// impl ViewState<Review> for ReviewState {
///     fn build(&self, view: &Review, ctx: &dyn BuildContext) -> impl IntoView {
///         let more = if self.cut.is_cut(ctx) { "There is more" } else { "" };
///         Column::new((
///             Text::new(view.text.clone()).max_lines(3).report_cut(&self.cut),
///             Text::new(more),
///         ))
///     }
/// }
/// ```
#[derive(Clone)]
pub struct TextCut(Rc<Reports>);

/// What the texts given one [`TextCut`] said, and where the answer goes.
struct Reports {
    /// How many of the texts are cut.
    cut: Cell<usize>,
    /// The answer as the application reads it.
    answer: Signal<bool>,
    writer: WriterSource,
    lane: Option<PostFrameHandle>,
    /// Whether [`Self::publish`] waits in the post-frame lane.
    queued: Cell<bool>,
    /// Names the handle in the report of a window that never settles.
    site: CreationSite,
}

impl TextCut {
    /// A handle for the element of `ctx`, which no text is given yet.
    #[must_use]
    #[track_caller]
    pub fn new(ctx: &dyn LifecycleContext) -> Self {
        let lane = ctx.post_frame_handle();
        if lane.is_none() {
            tracing::warn!("TextCut: the element has no post-frame lane; no cut is reported");
        }
        Self(Rc::new(Reports {
            cut: Cell::new(0),
            answer: ctx.signal(false),
            writer: ctx.writer_source(),
            lane,
            queued: Cell::new(false),
            site: CreationSite::here(),
        }))
    }

    /// Whether a text given this handle is cut in the frame laid out last. A `build` that reads it
    /// runs again when that changes.
    ///
    /// # Panics
    ///
    /// As [`Signal::get`]: once the element that made the handle is unmounted.
    #[must_use]
    pub fn is_cut<S: ReadScope + ?Sized>(&self, ctx: &S) -> bool {
        self.0.answer.get(ctx)
    }

    /// The part one mounted text has in the answer, until it is dropped.
    fn claim(&self) -> CutClaim {
        let is_cut = Rc::new(Cell::new(false));
        let (reports, said) = (Rc::downgrade(&self.0), Rc::downgrade(&is_cut));
        CutClaim {
            reports: Rc::clone(&self.0),
            is_cut,
            listener: TextCutListener::new(move |is_cut| {
                if let (Some(reports), Some(said)) = (reports.upgrade(), Weak::upgrade(&said)) {
                    reports.record(&said, is_cut);
                }
            }),
        }
    }
}

impl Reports {
    /// Takes what one text says for what it `said` before.
    fn record(self: &Rc<Self>, said: &Cell<bool>, is_cut: bool) {
        if said.replace(is_cut) == is_cut {
            return;
        }
        let cut = self.cut.get();
        self.cut.set(if is_cut { cut + 1 } else { cut - 1 });
        self.queue();
    }

    /// Publishes the answer after the frame under way, unless that waits already: a text says it in
    /// layout or as it is unmounted, where no signal is written.
    fn queue(self: &Rc<Self>) {
        let Some(lane) = &self.lane else {
            return;
        };
        if self.queued.replace(true) {
            return;
        }
        let reports = Rc::downgrade(self);
        // The text may stand in another window than the reader, whose own draws no frame.
        let scheduled = lane
            .schedule(move |_| {
                if let Some(reports) = reports.upgrade() {
                    reports.queued.set(false);
                    reports.publish();
                }
            })
            .and_then(|()| lane.schedule_frame());
        if let Err(error) = scheduled {
            self.queued.set(false);
            tracing::debug!(
                ?error,
                "TextCut: its window closes; the cut is not reported"
            );
        }
    }

    fn publish(&self) {
        let Some(lane) = &self.lane else {
            return;
        };
        let is_cut = self.cut.get() > 0;
        let written = lane.asking_for(self.site, || {
            self.writer
                .write(|ctx| self.answer.set_if_changed(ctx, is_cut))
        });
        if let Err(error) = written {
            tracing::debug!(?error, "TextCut: the element that made it is gone");
        }
    }
}

/// Clones of one handle are equal, and nothing else is.
impl PartialEq for TextCut {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for TextCut {}

impl fmt::Debug for TextCut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextCut")
            .field("cut", &self.0.cut)
            .field("site", &self.0.site)
            .finish_non_exhaustive()
    }
}

/// What one mounted text says to the [`TextCut`] of its view. Dropped with the text or when the view
/// names another, which takes the text out of the answer.
struct CutClaim {
    reports: Rc<Reports>,
    /// What the text said last, which its listener reaches only while the claim stands.
    is_cut: Rc<Cell<bool>>,
    listener: TextCutListener,
}

impl Drop for CutClaim {
    fn drop(&mut self) {
        self.reports.record(&self.is_cut, false);
    }
}

/// A mounted text's claim to the [`TextCut`] of its view, if the view names one.
/// Boxed: every text has room for it, and few report.
#[derive(Default)]
pub(super) struct ReportedCut(Option<Box<CutClaim>>);

impl ReportedCut {
    /// The claim of a text that mounts with `cut`.
    pub(super) fn of(cut: Option<&TextCut>) -> Self {
        Self(cut.map(|cut| Box::new(cut.claim())))
    }

    /// Reports to `cut`, and no longer to another. A claim that stays keeps what it said.
    pub(super) fn follow(&mut self, cut: Option<&TextCut>) {
        let held = self.0.as_ref().map(|claim| Rc::as_ptr(&claim.reports));
        if held != cut.map(|cut| Rc::as_ptr(&cut.0)) {
            *self = Self::of(cut);
        }
    }

    /// What the text's paragraph tells of a cut.
    pub(super) fn listener(&self) -> Option<TextCutListener> {
        self.0.as_ref().map(|claim| claim.listener.clone())
    }
}
