//! [`VisibilityObserver`]: reports the fraction of its child the clips above
//! it leave in the window, after a frame in which that fraction crossed one
//! of its thresholds.

use flui_foundation::ShortSort as _;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{EdgeInsets, Matrix4, Rect, Size};
use flui_foundation::panic::commit;
use flui_foundation::{CreationSite, Listenable, Subscription};
use flui_layer::LayerLink;
use flui_rendering::pipeline::{LeaderGeometry, LeaderWatch};
use flui_scheduler::PostFrameHandle;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, EventContext, EventOutcome, IntoView, ViewState, WriterSource};

use super::leader::ObservedLeader;
use flui_view::handler::{ValueCallback, value_callback};

/// How much of an observed subtree the clips above it leave in the window,
/// in the frame a [`VisibilityObserver`] reports.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ObservedVisibility {
    /// The part of the child's bounding rectangle in the window that lies
    /// inside the clip, grown by the observer's margin, over the area of that
    /// rectangle: `0.0 ..= 1.0`. Under a rotation or a skew it is the
    /// fraction of the rectangle that covers the child, not of the child's
    /// own shape. Zero for a child of no area, one taken out of the painted
    /// scene (offstage), one a transform puts partly behind the eye, and one
    /// under a clip the window has no rect for (not finite, or partly behind
    /// the eye of a perspective).
    pub fraction: f64,
    /// That part of the bounding rectangle, in logical pixels in the window;
    /// `Rect::ZERO` when [`Self::fraction`] is zero.
    pub visible_rect: Rect,
}

impl ObservedVisibility {
    /// Nothing of the child is left.
    const NONE: Self = Self {
        fraction: 0.0,
        visible_rect: Rect::ZERO,
    };

    /// The visibility `geometry`, a leader watch's reading in logical
    /// pixels, gives the child against its clip grown by `margin`; finite in
    /// every field.
    fn of_leader(geometry: Option<LeaderGeometry>, margin: EdgeInsets) -> Self {
        let Some(geometry) = geometry else {
            return Self::NONE;
        };
        let Some(transform) = geometry.transform else {
            return Self::NONE;
        };
        let Some(bounds) = bounds_in_window(&transform, geometry.size) else {
            return Self::NONE;
        };
        // The fraction is a product of two ratios, not of two areas, so a
        // bounding rectangle whose area overflows still reads its share; one
        // of no area shows nothing.
        let (width, height) = (bounds.width(), bounds.height());
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Self::NONE;
        }
        let Some(clip) = grown(geometry.clip, margin) else {
            return Self::NONE;
        };
        let Some(visible) = bounds.intersect(&clip) else {
            return Self::NONE;
        };
        let visible = flush(visible, bounds);
        let fraction = ((visible.width() / width) * (visible.height() / height)).clamp(0.0, 1.0);
        if fraction <= 0.0 {
            return Self::NONE;
        }
        Self {
            fraction,
            visible_rect: visible,
        }
    }
}

/// The rectangle that covers a box of `size` at its local origin mapped by
/// `transform`; `None` when a corner lands at or behind the eye of a
/// perspective, or anywhere not finite.
fn bounds_in_window(transform: &Matrix4, size: Size) -> Option<Rect> {
    let m = &transform.m;
    let mut bounds: Option<Rect> = None;
    for (x, y) in [
        (0.0, 0.0),
        (size.width, 0.0),
        (0.0, size.height),
        (size.width, size.height),
    ] {
        let w = m[3] * x + m[7] * y + m[15];
        if !w.is_finite() || w <= 0.0 {
            return None;
        }
        let px = (m[0] * x + m[4] * y + m[12]) / w;
        let py = (m[1] * x + m[5] * y + m[13]) / w;
        if !(px.is_finite() && py.is_finite()) {
            return None;
        }
        let corner = Rect::from_ltrb(px, py, px, py);
        bounds = Some(bounds.map_or(corner, |bounds| bounds.union(&corner)));
    }
    bounds
}

/// `visible`, the part of `bounds` a clip leaves, with each edge that lies
/// within rounding of an edge of `bounds` on its axis moved onto it: onto
/// the same edge first, so a child flush with its clip reads whole, and else
/// onto the opposite one, so a child that only meets its clip reads nothing.
/// The edges of the child and of its clip reach the window along different
/// sums, so at a ratio that is not a power of two either can read a unit in
/// the last place past the other.
fn flush(visible: Rect, bounds: Rect) -> Rect {
    let near = |edge: f64, bound: f64| {
        (edge - bound).abs() <= FLUSH * edge.abs().max(bound.abs()).max(1.0)
    };
    let onto = |edge: f64, same: f64, opposite: f64| {
        if near(edge, same) {
            same
        } else if near(edge, opposite) {
            opposite
        } else {
            edge
        }
    };
    Rect::from_ltrb(
        onto(visible.left(), bounds.left(), bounds.right()),
        onto(visible.top(), bounds.top(), bounds.bottom()),
        onto(visible.right(), bounds.right(), bounds.left()),
        onto(visible.bottom(), bounds.bottom(), bounds.top()),
    )
}

/// How near, relative to its magnitude or to one logical pixel, a clip's
/// edge counts as the child's own: far above what rounding leaves, far below
/// any pixel.
const FLUSH: f64 = 1e-9;

/// `clip` with each edge moved outward by `margin`, a finite inset each
/// ([`VisibilityObserver::margin`] takes one that is not as zero), inward for
/// a negative one; `None` when `clip` leaves nothing or the margin shrinks it
/// past nothing. Every edge stays finite: a sum past `f64::MAX` stops there.
///
/// `clip` is what the window and every clip on the chain leave together, so
/// the margin reaches past the window's edge as past a viewport's. A clip
/// that leaves nothing has no place to grow from (`Rect::ZERO`): a child
/// whose clips leave nothing of the window, a drawer closed past its edge,
/// reports zero whatever the margin.
fn grown(clip: Rect, margin: EdgeInsets) -> Option<Rect> {
    if clip.is_empty() {
        return None;
    }
    let edge = |value: f64| value.clamp(-f64::MAX, f64::MAX);
    let grown = Rect::from_ltrb(
        edge(clip.left() - margin.left),
        edge(clip.top() - margin.top),
        edge(clip.right() + margin.right),
        edge(clip.bottom() + margin.bottom),
    );
    (grown.left() < grown.right() && grown.top() < grown.bottom()).then_some(grown)
}

/// The fractions at which a [`VisibilityObserver`] reports: it reports when
/// the visible fraction of its child moves from one side of a threshold to
/// the other. A fraction is past a threshold `t` when it is above zero and at
/// least `t`, so a threshold of `0.0` is crossed between nothing shown and
/// something shown, and one of `1.0` when the child becomes or stops being
/// whole.
///
/// The default is the single threshold `0.0`.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibilityThresholds(Rc<[f64]>);

/// Why [`VisibilityThresholds::try_new`] refused a list.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum VisibilityThresholdsError {
    /// The list names no threshold.
    #[error("a visibility observer needs at least one threshold")]
    Empty,
    /// The list is longer than [`VisibilityThresholds::MAX_LEN`].
    #[error(
        "{len} visibility thresholds, more than {}",
        VisibilityThresholds::MAX_LEN
    )]
    TooMany {
        /// The length of the list.
        len: usize,
    },
    /// A threshold is not a number in `0.0 ..= 1.0`.
    #[error("the visibility threshold {threshold} is not in 0.0..=1.0")]
    OutOfRange {
        /// The threshold refused.
        threshold: f64,
    },
}

impl VisibilityThresholds {
    /// The most thresholds one observer takes: a report per threshold
    /// crossed, so a list long enough to report on every frame of a scroll is
    /// refused.
    pub const MAX_LEN: usize = 32;

    /// The thresholds in `thresholds`, in any order, a repeated one counted
    /// once.
    ///
    /// # Errors
    ///
    /// [`VisibilityThresholdsError`] when the list is empty, longer than
    /// [`Self::MAX_LEN`], or holds a value outside `0.0 ..= 1.0` (a NaN
    /// included).
    pub fn try_new(thresholds: &[f64]) -> Result<Self, VisibilityThresholdsError> {
        if thresholds.is_empty() {
            return Err(VisibilityThresholdsError::Empty);
        }
        if thresholds.len() > Self::MAX_LEN {
            return Err(VisibilityThresholdsError::TooMany {
                len: thresholds.len(),
            });
        }
        if let Some(&threshold) = thresholds
            .iter()
            .find(|threshold| !(0.0..=1.0).contains(*threshold))
        {
            return Err(VisibilityThresholdsError::OutOfRange { threshold });
        }
        let mut sorted = thresholds.to_vec();
        sorted.sort_short_by(f64::total_cmp);
        sorted.dedup();
        Ok(Self(Rc::from(sorted)))
    }

    /// How many thresholds `fraction` is past: two fractions are on the same
    /// side of every threshold exactly when their counts are equal.
    fn passed(&self, fraction: f64) -> usize {
        if fraction > 0.0 {
            self.0
                .iter()
                .filter(|&&threshold| fraction >= threshold)
                .count()
        } else {
            0
        }
    }
}

impl Default for VisibilityThresholds {
    fn default() -> Self {
        Self(Rc::from([0.0]))
    }
}

/// Reports how much of its child the clips above it leave in the window
/// ([`ObservedVisibility`]), after a frame in which that fraction crossed one
/// of its [`thresholds`](Self::thresholds), and once after the first frame
/// that paints the child.
///
/// The fraction is taken against the clips that cut the child's pixels: a
/// scroll view's viewport, a clip widget, the window. Siblings painted over
/// the child are not counted, a pinned header over a list's row included, so
/// a fraction says how much of the child is not clipped away, never how much
/// of it is seen. Under a rotation or a skew the fraction is that of the
/// rectangle that covers the child in the window. Only a painted child is in
/// the scene, whatever the margin: an observer whose child no frame has
/// painted yet reports nothing, a row of a lazy list past what the list
/// builds ahead of its viewport among them, and a child that was painted
/// and then is not, taken offstage, reports zero. A row a lazy list drops
/// disposes its observer, which reports nothing more.
/// A row a lazy list builds ahead is painted under the viewport's clip, so a
/// margin reaches it.
///
/// A frame in which the fraction stays on the same side of every threshold
/// runs no callback, so a scroll reports only the frames that cross one,
/// however many frames it runs. A report compares with the fraction last
/// reported, not with the frame before: a report a panic put off (below)
/// that finds the fraction back on the side last reported runs nothing. A
/// rebuilt observer reports to the callback of its latest build. A rebuild
/// that changes the thresholds or the margin reads the child's place again
/// after that frame, the child static or not, and reports when the fraction
/// under the new margin lies on another side of the new thresholds than the
/// fraction last reported. Once the observer is disposed its callback runs
/// no more and its captures are released with its state.
///
/// The report runs after the frame is laid out and painted, from the
/// post-frame lane, with no borrow of the tree held, so the callback may
/// write signals; what it changes is built in the next frame. A callback that
/// panics is contained: its panic is resumed from the frame's post-frame
/// lane, the change it was called for counts as reported and is not
/// delivered again, and the reports queued after it run in the next frame,
/// which reads the fraction that frame painted.
///
/// A presentation that draws no frame while it is hidden or minimised keeps
/// the scene it last drew, so the report that stands is the last one, and the
/// frame it paints when it shows again reports only a crossing that happened
/// meanwhile. An application that needs to know whether the window shows
/// reads its lifecycle state (`flui_scheduler::AppLifecycleState`) beside the
/// report.
///
/// The counterpart of the web's `IntersectionObserver`, with the window as
/// its root and [`margin`](Self::margin) as its root margin, which the
/// observer applies to the clip the child is cut by.
///
/// ```rust
/// use flui_widgets::prelude::*;
/// use flui_widgets::{VisibilityObserver, VisibilityThresholds};
///
/// let thresholds = VisibilityThresholds::try_new(&[0.0, 0.5, 1.0]).expect("in 0.0..=1.0");
/// let _observed = VisibilityObserver::new(
///     |_ctx, visibility| {
///         let _half_shown = visibility.fraction >= 0.5;
///     },
///     SizedBox::new(80.0, 40.0),
/// )
/// .thresholds(thresholds);
/// ```
#[derive(Clone, StatefulView)]
pub struct VisibilityObserver {
    on_change: ValueCallback<ObservedVisibility>,
    thresholds: VisibilityThresholds,
    margin: EdgeInsets,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl VisibilityObserver {
    /// Observes `child`, reporting how much of it shows to `on_change`, which
    /// receives an [`EventContext`] and may write signals.
    #[must_use]
    #[track_caller]
    pub fn new<F, R>(on_change: F, child: impl IntoView) -> Self
    where
        F: Fn(&mut EventContext<'_>, ObservedVisibility) -> R + 'static,
        R: EventOutcome,
    {
        Self {
            on_change: value_callback(on_change),
            thresholds: VisibilityThresholds::default(),
            margin: EdgeInsets::ZERO,
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Reports when the fraction crosses one of `thresholds`.
    #[must_use]
    pub fn thresholds(mut self, thresholds: VisibilityThresholds) -> Self {
        self.thresholds = thresholds;
        self
    }

    /// Grows the clip the fraction is taken against by `margin` on each
    /// side, in logical pixels, or shrinks it by a negative inset: a row of a
    /// scroll view that paints its whole content, observed with a margin of a
    /// row's height, reports before it shows. The margin grows what the
    /// window and every clip above the child leave together, so it reaches
    /// past the window's edge as past a viewport's; it never grows a clip
    /// that leaves nothing (a drawer closed past the window's edge reports
    /// zero whatever the margin), and it reaches only what is painted (see
    /// the type's documentation). An inset that is not finite counts as zero.
    #[must_use]
    pub fn margin(mut self, margin: EdgeInsets) -> Self {
        // Held finite, so a rebuild with the same margin compares equal to
        // it: a NaN never does.
        self.margin = margin.map(|&inset| if inset.is_finite() { inset } else { 0.0 });
        self
    }
}

impl std::fmt::Debug for VisibilityObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisibilityObserver")
            .field("thresholds", &self.thresholds)
            .field("margin", &self.margin)
            .finish_non_exhaustive()
    }
}

/// The state of a [`VisibilityObserver`]: the link its leader publishes under
/// and, while it observes, the watch on that leader.
pub struct VisibilityObserverState {
    link: LayerLink,
    child: Child,
    /// The watch and its listener's registration. `None` where the element
    /// has no pipeline or no post-frame lane to report through. Dropped with
    /// the state, which ends every report.
    observing: Option<Observing>,
}

impl std::fmt::Debug for VisibilityObserverState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisibilityObserverState")
            .field("link", &self.link)
            .field("observing", &self.observing.is_some())
            .finish_non_exhaustive()
    }
}

/// A live watch: dropping it ends every report.
struct Observing {
    /// Declared first, so the listener leaves the watch's notifier before the
    /// watch itself drops.
    _listening: Subscription,
    observation: Rc<Observation>,
}

/// What the observer's latest build configured.
struct Configuration {
    on_change: ValueCallback<ObservedVisibility>,
    thresholds: VisibilityThresholds,
    margin: EdgeInsets,
}

/// What a report reads. The state holds the only strong reference; the
/// watch's listener holds a [`Weak`] one, so the watch never keeps the state's
/// callback alive.
struct Observation {
    watch: LeaderWatch,
    writer: WriterSource,
    /// The lane a rebuild that changes the thresholds or the margin queues
    /// its report through, after the frame it builds in.
    lane: PostFrameHandle,
    /// Whether a rebuild's report waits in the lane. Cleared before the
    /// report runs, so a rebuild during it queues another.
    queued: Cell<bool>,
    configuration: RefCell<Configuration>,
    /// The fraction the last report carried: `None` before the first. A
    /// report is due when the fraction now lies on another side of the
    /// current thresholds than this one.
    reported: Cell<Option<f64>>,
}

impl Observation {
    /// Reports the watch's reading, which changed in the frame whose
    /// post-frame lane runs this or in one before it, or which a rebuild
    /// asked to be read again, when it lies on another side of a threshold
    /// than the fraction last reported. Before the child is first painted it
    /// reports nothing.
    fn report(&self) {
        let geometry = self.watch.geometry();
        commit(&self.configuration, |configuration, outbox| {
            let last = self.reported.get();
            if geometry.is_none() && last.is_none() {
                return;
            }
            let observed = ObservedVisibility::of_leader(geometry, configuration.margin);
            let thresholds = &configuration.thresholds;
            if last
                .is_some_and(|last| thresholds.passed(last) == thresholds.passed(observed.fraction))
            {
                return;
            }
            self.reported.set(Some(observed.fraction));
            let on_change = Rc::clone(&configuration.on_change);
            let writer = self.writer.clone();
            outbox.call(move || writer.write(|ctx| on_change(ctx, observed)));
        });
    }

    /// Queues a report in the post-frame lane, once however many rebuilds
    /// ask before it runs. Registering while a retained segment waits to
    /// resume runs the scheduler's frame-scheduled hook, host code whose
    /// panic propagates with the report still queued; a closed lane is
    /// logged by a `tracing` event.
    fn queue_report(self: &Rc<Self>) {
        if self.queued.replace(true) {
            return;
        }
        let target: Weak<Self> = Rc::downgrade(self);
        let scheduled = self.lane.schedule(move |_| {
            if let Some(observation) = target.upgrade() {
                observation.queued.set(false);
                observation.report();
            }
        });
        if let Err(error) = scheduled {
            self.queued.set(false);
            tracing::warn!(
                ?error,
                "VisibilityObserver: the post-frame lane is closed; the new thresholds or \
                 margin are not read until the child next moves"
            );
        }
    }
}

impl Observing {
    /// Takes a watch on `link` and listens to it, or `None` where `ctx` has
    /// no pipeline or no post-frame lane to report through.
    fn start(
        link: LayerLink,
        ctx: &dyn LifecycleContext,
        view: &VisibilityObserver,
    ) -> Option<Self> {
        let (Some(pipeline), Some(lane)) = (ctx.pipeline_owner(), ctx.post_frame_handle()) else {
            tracing::warn!(
                "VisibilityObserver: the element has no pipeline or post-frame lane; \
                 its child's visibility is not reported"
            );
            return None;
        };
        let observation = Rc::new(Observation {
            watch: pipeline.watch_leader(link, lane.clone()),
            writer: ctx.writer_source(),
            lane,
            queued: Cell::new(false),
            configuration: RefCell::new(Configuration {
                on_change: Rc::clone(&view.on_change),
                thresholds: view.thresholds.clone(),
                margin: view.margin,
            }),
            reported: Cell::new(None),
        });
        let target: Weak<Observation> = Rc::downgrade(&observation);
        let listening = observation.watch.listen(Rc::new(move || {
            if let Some(observation) = target.upgrade() {
                observation.report();
            }
        }));
        Some(Self {
            _listening: listening,
            observation,
        })
    }
}

impl StatefulView for VisibilityObserver {
    type State = VisibilityObserverState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let link = LayerLink::new();
        VisibilityObserverState {
            link,
            child: self.child.clone(),
            observing: Observing::start(link, ctx, self),
        }
    }
}

impl ViewState<VisibilityObserver> for VisibilityObserverState {
    fn build(&self, _view: &VisibilityObserver, _ctx: &dyn BuildContext) -> impl IntoView {
        ObservedLeader::new(self.link, self.child.clone())
    }

    fn did_update_view(&mut self, _old_view: &VisibilityObserver, new_view: &VisibilityObserver) {
        self.child = new_view.child.clone();
        if let Some(observing) = &self.observing {
            let observation = &observing.observation;
            let reconfigured = {
                let configuration = observation.configuration.borrow();
                configuration.thresholds != new_view.thresholds
                    || configuration.margin != new_view.margin
            };
            let latest = Rc::clone(&new_view.on_change);
            let queued = reconfigured.then(|| Rc::clone(observation));
            // The new configuration is stored first. Queueing the report can
            // run the scheduler's frame hook and releasing the old callback
            // its `Drop`, both user code: each runs after the borrow ends and
            // is contained, so a panic in either leaves the other done, the
            // configuration stored and its report due.
            commit(&observation.configuration, |configuration, outbox| {
                configuration.thresholds = new_view.thresholds.clone();
                configuration.margin = new_view.margin;
                if let Some(observation) = queued {
                    outbox.call(move || observation.queue_report());
                }
                outbox.release(std::mem::replace(&mut configuration.on_change, latest));
            });
        }
    }
}
