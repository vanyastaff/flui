//! [`TextAnchorObserver`]: reports where a place in a text is, after a frame that changed it.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_foundation::panic::commit;
use flui_foundation::{CreationSite, Listenable, Subscription};
use flui_layer::LeaderParts;
use flui_rendering::pipeline::{LeaderWatch, PipelineCell};
use flui_scheduler::PostFrameHandle;
use flui_view::handler::{ValueCallback, value_callback};
use flui_view::prelude::*;
use flui_view::{BoxedView, EventContext, EventOutcome, IntoView, ViewState, WriterSource};

use super::TextAnchor;

/// Where the place a [`TextAnchor`] names is, in the frame last painted.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextAnchorGeometry {
    /// The smallest rectangle over the whole place, in a space of its own: its top left corner is
    /// at the origin.
    pub bounds: Rect<f64>,
    /// The two ends of the place and its boxes, in the same space. A caret has no box.
    pub parts: Arc<LeaderParts>,
    /// The map from that space into the window, in logical pixels: `None` where a transform or a
    /// clip above the text gives the place none there, as a perspective that puts it behind the eye
    /// does.
    pub to_window: Option<Matrix4>,
    /// What the clips above the text leave of the window, in logical pixels: `Rect::ZERO` where
    /// they leave nothing. A text behind a clip keeps its place, and this tells that nothing of it
    /// shows.
    pub clip: Rect<f64>,
}

impl TextAnchorGeometry {
    /// What `watch` read in the scene last applied: `None` where the place is not drawn.
    fn read(watch: &LeaderWatch) -> Option<Self> {
        let leader = watch.geometry()?;
        Some(Self {
            bounds: Rect::from_origin_size(Point::ZERO, leader.size),
            parts: watch.parts()?,
            to_window: leader.transform,
            clip: leader.clip,
        })
    }
}

/// Reports where the place a [`TextAnchor`] names is, after each frame that changed it.
///
/// The callback hears a value once the observer is mounted and the place is drawn, and then after
/// each frame that gave it another: the text was edited, broken into other lines, scrolled or
/// turned, or a clip above it moved. It hears `None` when the place is no longer drawn: the text
/// left the tree or the scene, as a row does past the cache of its list and a sliver out of its
/// viewport, or its lines were cut before it. A text that is replaced by another with the same
/// anchor in one frame is one report, with the new place, and none where the place is the same. A
/// frame that leaves the value as it was calls nothing and asks for no frame. The same value is told
/// twice only after a rebuild that names another anchor, or where the text left the scene and came
/// back before the first change was told.
///
/// The callback runs after the frame is painted, with no borrow of the tree held, and may write
/// signals; what it changes is built in the next frame, one after the frame it read. What has to
/// move with the text in the same frame is a [`TextFollower`](super::TextFollower).
///
/// A callback that moves its own text each time it hears of a move asks for a frame each time, and
/// the window never settles. In a debug build the report of that names the line that made the
/// anchor.
///
/// A callback that panics is contained as that of a
/// [`GeometryObserver`](crate::GeometryObserver) is: its panic is resumed from the frame's
/// post-frame lane, and the reports queued after it run in the next frame, which the lane asks for.
/// The value it panicked on is not told again.
///
/// Flutter tells nobody that a place in a text moved
/// ([flutter/flutter#140756](https://github.com/flutter/flutter/issues/140756)): an application asks
/// the render object again after each frame.
///
/// ```rust
/// use flui_widgets::prelude::*;
/// use flui_widgets::{AnchoredText, TextAnchor, TextAnchorObserver};
///
/// let word = TextAnchor::new();
/// let _observed = TextAnchorObserver::new(
///     &word,
///     |_ctx, place| {
///         let _boxes = place.map(|place| place.parts.fragments.len());
///     },
///     Text::new("Read the terms").anchor(&word, AnchoredText::Range(9..14)),
/// );
/// ```
#[derive(Clone, StatefulView)]
pub struct TextAnchorObserver {
    anchor: TextAnchor,
    on_change: ValueCallback<Option<TextAnchorGeometry>>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl TextAnchorObserver {
    /// Shows `child` and reports the place of `anchor` to `on_change`. The anchored text may be in
    /// `child` or anywhere else in the window.
    #[must_use]
    #[track_caller]
    pub fn new<F, R>(anchor: &TextAnchor, on_change: F, child: impl IntoView) -> Self
    where
        F: Fn(&mut EventContext<'_>, Option<TextAnchorGeometry>) -> R + 'static,
        R: EventOutcome,
    {
        Self {
            anchor: anchor.clone(),
            on_change: value_callback(on_change),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl fmt::Debug for TextAnchorObserver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextAnchorObserver")
            .field("anchor", &self.anchor)
            .finish_non_exhaustive()
    }
}

/// The state of a [`TextAnchorObserver`].
pub struct TextAnchorObserverState {
    child: BoxedView,
    /// `None` where the element has no pipeline or no post-frame lane to report through. Dropped
    /// with the state, which ends every report.
    observation: Option<Rc<Observation>>,
}

impl fmt::Debug for TextAnchorObserverState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextAnchorObserverState")
            .field("observing", &self.observation.is_some())
            .finish_non_exhaustive()
    }
}

/// What a report reads. The state holds the only strong reference.
struct Observation {
    pipeline: PipelineCell,
    lane: PostFrameHandle,
    writer: WriterSource,
    /// The callback of the latest build.
    on_change: RefCell<ValueCallback<Option<TextAnchorGeometry>>>,
    /// The anchor of the latest build, and what hears that another text holds it.
    anchor: RefCell<(TextAnchor, Subscription)>,
    /// The watch on the leader the anchor followed last, and what hears of its moves.
    watch: RefCell<Option<(LeaderWatch, Subscription)>>,
    /// Whether [`Self::catch_up`] waits in the post-frame lane.
    queued: Cell<bool>,
    /// What the callback was told last.
    reported_anchor: RefCell<ReportedAnchor>,
}

/// What the callback of an observer was told last, and what it was read from.
struct ReportedAnchor {
    /// The place, `None` before the first report.
    place: Option<TextAnchorGeometry>,
    /// The absences ([`LeaderWatch::absence_epoch`]) of the watch it was read from: a text that
    /// left the scene and came back to its place, under the same claim, before its report ran is
    /// told.
    absences: u64,
    /// The anchor it is the place of: that of another is told though it is the same.
    anchor: TextAnchor,
}

impl Observation {
    /// Observes the anchor of `view`, or answers `None` where `ctx` has nothing to report through.
    fn start(view: &TextAnchorObserver, ctx: &dyn LifecycleContext) -> Option<Rc<Self>> {
        let (Some(pipeline), Some(lane)) = (ctx.pipeline_owner(), ctx.post_frame_handle()) else {
            tracing::warn!(
                "TextAnchorObserver: the element has no pipeline or post-frame lane; \
                 the place of its anchor is not reported"
            );
            return None;
        };
        let observation = Rc::new_cyclic(|observation| Self {
            pipeline,
            lane,
            writer: ctx.writer_source(),
            on_change: RefCell::new(Rc::clone(&view.on_change)),
            anchor: RefCell::new(Self::hold(observation, &view.anchor)),
            watch: RefCell::new(None),
            queued: Cell::new(false),
            reported_anchor: RefCell::new(ReportedAnchor {
                place: None,
                absences: 0,
                anchor: view.anchor.clone(),
            }),
        });
        observation.queue();
        Some(observation)
    }

    /// `anchor`, with what makes `observation` catch up when another text holds it.
    fn hold(observation: &Weak<Self>, anchor: &TextAnchor) -> (TextAnchor, Subscription) {
        let observation = Weak::clone(observation);
        let listening = anchor.claims.listen(Rc::new(move || {
            if let Some(observation) = observation.upgrade() {
                observation.queue();
            }
        }));
        (anchor.clone(), listening)
    }

    /// Catches up after the frame under way, unless that waits already. A text claims its anchor
    /// while the tree is built, and the scene that shows the text is applied after that.
    fn queue(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let observation = Rc::downgrade(self);
        let scheduled = self.lane.schedule(move |_| {
            if let Some(observation) = observation.upgrade() {
                observation.queued.set(false);
                observation.catch_up();
            }
        });
        if let Err(error) = scheduled {
            self.queued.set(false);
            tracing::debug!(
                ?error,
                "TextAnchorObserver: its window closes; the place is not reported",
            );
        }
    }

    /// Watches the leader the anchor follows now, and reports its place.
    fn catch_up(self: &Rc<Self>) {
        let followed = self.anchor.borrow().0.claims.followed();
        let watched = self.watch.borrow().as_ref().map(|(watch, _)| watch.link());
        if watched != Some(followed) {
            let watch = self.pipeline.watch_leader(followed, self.lane.clone());
            let observation = Rc::downgrade(self);
            let listening = watch.listen(Rc::new(move || {
                if let Some(observation) = observation.upgrade() {
                    observation.report_followed();
                }
            }));
            self.reported_anchor.borrow_mut().absences = watch.absence_epoch();
            let replaced = self.watch.replace(Some((watch, listening)));
            drop(replaced);
        }
        self.report();
    }

    /// Reports what the watch heard, unless the anchor follows another leader by now, as after a
    /// frame that replaced the text while this report was put off: the read queued for that change
    /// moves the watch and reports.
    fn report_followed(&self) {
        let followed = self.anchor.borrow().0.claims.followed();
        let watched = self.watch.borrow().as_ref().map(|(watch, _)| watch.link());
        if watched == Some(followed) {
            self.report();
        }
    }

    /// Gives the callback the place in the scene last applied. One equal to the last told is told
    /// again only if the text left the scene in between, or the view names another anchor since.
    fn report(&self) {
        let (mut place, absences) = {
            let watch = self.watch.borrow();
            watch.as_ref().map_or((None, 0), |(watch, _)| {
                (TextAnchorGeometry::read(watch), watch.absence_epoch())
            })
        };
        let anchor = self.anchor.borrow().0.clone();
        let site = anchor.site;
        let (before, unchanged) = {
            let mut reported_anchor = self.reported_anchor.borrow_mut();
            let anew = place.is_some()
                && (reported_anchor.anchor != anchor || reported_anchor.absences != absences);
            let unchanged = reported_anchor.place == place && !anew;
            let now = ReportedAnchor {
                place: place.clone(),
                absences,
                anchor,
            };
            (std::mem::replace(&mut *reported_anchor, now), unchanged)
        };
        drop(before);
        if unchanged {
            return;
        }
        commit(&self.on_change, |on_change, outbox| {
            let on_change = Rc::clone(on_change);
            let (writer, lane) = (self.writer.clone(), self.lane.clone());
            outbox.call(move || {
                let place = place.take();
                lane.asking_for(site, || writer.write(|ctx| on_change(ctx, place)));
            });
        });
    }
}

impl StatefulView for TextAnchorObserver {
    type State = TextAnchorObserverState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        TextAnchorObserverState {
            child: self.child.clone(),
            observation: Observation::start(self, ctx),
        }
    }
}

impl ViewState<TextAnchorObserver> for TextAnchorObserverState {
    fn build(&self, _view: &TextAnchorObserver, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn did_update_view(&mut self, _old_view: &TextAnchorObserver, new_view: &TextAnchorObserver) {
        self.child = new_view.child.clone();
        let Some(observation) = &self.observation else {
            return;
        };
        if observation.anchor.borrow().0 != new_view.anchor {
            let held = Observation::hold(&Rc::downgrade(observation), &new_view.anchor);
            let replaced = observation.anchor.replace(held);
            drop(replaced);
            observation.queue();
        }
        let latest = Rc::clone(&new_view.on_change);
        commit(&observation.on_change, |on_change, outbox| {
            outbox.release(std::mem::replace(on_change, latest));
        });
    }
}
