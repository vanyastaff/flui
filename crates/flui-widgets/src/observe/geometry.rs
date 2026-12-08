//! [`GeometryObserver`]: reports its child's size and its top-left corner in
//! the window after a frame that changed either.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Point, Size};
use flui_foundation::panic::commit;
use flui_foundation::{Listenable, Subscription};
use flui_layer::LayerLink;
use flui_rendering::pipeline::{LeaderGeometry, LeaderWatch, PipelineCell, PipelineOwner};
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{Child, EventContext, EventOutcome, IntoView, ViewState, WriterSource};

use super::leader::ObservedLeader;
use crate::support::{ValueCallback, value_callback};

/// Where an observed subtree was placed by the frame that last changed it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ObservedGeometry {
    /// The child's laid-out size, in logical pixels.
    pub size: Size,
    /// The child's top-left corner in the window, in logical pixels: a
    /// scroll or a transform above the observer moves it while the size
    /// stays. `None` when the transforms above the child give the corner no
    /// place in the window, as a perspective that puts it behind the eye
    /// does. A child that a transform scales to nothing is not painted, so it
    /// is not reported.
    pub origin: Option<Point>,
}

impl ObservedGeometry {
    /// The report of `geometry`, which a leader watch reads from the scene:
    /// its size in logical pixels and its corner in the scene root's device
    /// pixels, `scale` device pixels to a logical one.
    fn of_leader(geometry: LeaderGeometry, scale: f64) -> Self {
        Self {
            size: geometry.size,
            origin: geometry
                .origin
                .map(|origin| Point::new(origin.x / scale, origin.y / scale)),
        }
    }
}

/// Reports its child's [`ObservedGeometry`] after each frame that changed the
/// child's size or its place in the window, and once after the first frame
/// that paints it.
///
/// The report runs after the frame is laid out and painted, from the
/// post-frame lane, with no borrow of the tree held, so the callback may
/// write signals; what it changes is built in the next frame, one frame
/// after the geometry it read. A frame in which the child neither resized
/// nor moved runs no callback and asks for no frame, whatever else that
/// frame did, so a callback that writes only when the geometry it receives
/// calls for it settles. A frame that moves the child reports once, and a
/// later frame that moves it back reports again. A report carries the
/// geometry of the last frame painted when it runs: a report put off to a
/// later frame (by a panic, below) that finds the child back where it was
/// last reported runs nothing.
///
/// The observer does not lay out, paint or hit-test anything of its own: it
/// places a leader around the child, a compositing layer the scene records
/// the child's placement in. A child taken out of the painted scene
/// (offstage) is not reported while it is out, and when it is painted again
/// it is reported, even at the place it left, unless a delivery put off by a
/// panic (below) runs after it left and came back: the watch coalesces the two
/// moves, the observer never sees the removal, and it reports nothing. A presentation that draws no
/// frame while it is hidden or minimised keeps the scene it last drew, so
/// the report that stands is the last one, and the frame it paints when it
/// shows again reports only a size or a place that changed meanwhile. An
/// application that needs to know whether the window shows reads its
/// lifecycle state (`flui_scheduler::AppLifecycleState`) beside the report.
///
/// A rebuilt observer reports to the callback of its latest build, a change
/// that frame painted included. Once the observer is disposed its callback
/// runs no more and its captures are released with its state.
///
/// A callback that panics is contained: its panic is resumed from the
/// frame's post-frame lane, which stops that frame's deliveries there, and
/// the reports queued after it run in the next frame, which the lane asks
/// for, with the geometry of that frame. The observer reports its next
/// change; the change it panicked on is not delivered again.
///
/// The watch compares the corner in the device pixels of the scene's root,
/// so a change of the window's scale factor that moves a stationary child's
/// corner in device pixels queues a delivery. The observer compares the
/// logical geometry it would report with the last one and runs no callback
/// when they are equal. A logical move that a scale change cancels in device
/// pixels (x = 20 at scale 1, x = 10 at scale 2) queues no delivery, so it is
/// not reported.
///
/// The counterpart of Flutter's `SizeChangedLayoutNotifier`, which reports a
/// size change from inside layout and never the first size, through a
/// notification, and of Compose's `onGloballyPositioned`, which runs when the
/// position may have changed.
///
/// ```rust
/// use flui_widgets::prelude::*;
/// use flui_widgets::GeometryObserver;
///
/// let _observed = GeometryObserver::new(
///     |_ctx, geometry| {
///         let _height = geometry.size.height;
///     },
///     SizedBox::new(80.0, 40.0),
/// );
/// ```
#[derive(Clone, StatefulView)]
pub struct GeometryObserver {
    on_change: ValueCallback<ObservedGeometry>,
    child: Child,
}

impl GeometryObserver {
    /// Observes `child`, reporting its geometry to `on_change`, which
    /// receives an [`EventContext`] and may write signals.
    #[must_use]
    pub fn new<F, R>(on_change: F, child: impl IntoView) -> Self
    where
        F: Fn(&mut EventContext<'_>, ObservedGeometry) -> R + 'static,
        R: EventOutcome,
    {
        Self {
            on_change: value_callback(on_change),
            child: Child::some(child.into_view()),
        }
    }
}

impl std::fmt::Debug for GeometryObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeometryObserver").finish_non_exhaustive()
    }
}

/// The state of a [`GeometryObserver`]: the link its leader publishes under
/// and, while it observes, the watch on that leader.
pub struct GeometryObserverState {
    link: LayerLink,
    child: Child,
    /// The watch and its listener's registration. `None` where the element
    /// has no pipeline or no post-frame lane to report through, so this field
    /// alone says whether a report can run. Dropped with the state, which ends
    /// every report.
    observing: Option<Observing>,
}

impl std::fmt::Debug for GeometryObserverState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeometryObserverState")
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

/// What a report reads. The state holds the only strong reference; the
/// watch's listener holds a [`Weak`] one, so the watch never keeps the state's
/// callback alive.
struct Observation {
    watch: LeaderWatch,
    /// The pipeline the watch is on, whose scale factor the scene was painted
    /// at.
    pipeline: PipelineCell,
    writer: WriterSource,
    /// The callback of the observer's latest build.
    on_change: RefCell<ValueCallback<ObservedGeometry>>,
    /// The geometry the last report carried, in logical pixels at the scale
    /// of that report: `None` before the first and after a report found the
    /// leader out of the scene. The watch compares each applied scene with
    /// the scene before it, in device pixels, not with what the callback
    /// heard: a delivery a panic put off to the next frame reads the watch
    /// then, after that frame may have moved the leader back, and a change of
    /// scale factor queues a delivery whose logical geometry is unchanged.
    reported: Cell<Option<ObservedGeometry>>,
}

impl Observation {
    /// Reports the watch's geometry, which changed in the frame whose
    /// post-frame lane runs this or in one before it. A leader that left the
    /// scene, or whose logical geometry equals the last report's, is not
    /// reported.
    fn report(&self) {
        let Some(geometry) = self.watch.geometry() else {
            self.reported.set(None);
            return;
        };
        let scale = self.pipeline.with(PipelineOwner::device_pixel_ratio).get();
        let observed = ObservedGeometry::of_leader(geometry, scale);
        if self.reported.replace(Some(observed)) == Some(observed) {
            return;
        }
        commit(&self.on_change, |on_change, outbox| {
            let on_change = Rc::clone(on_change);
            let writer = self.writer.clone();
            outbox.call(move || writer.write(|ctx| on_change(ctx, observed)));
        });
    }
}

impl Observing {
    /// Takes a watch on `link` and listens to it, or `None` where `ctx` has
    /// no pipeline or no post-frame lane to report through.
    fn start(
        link: LayerLink,
        ctx: &dyn LifecycleContext,
        on_change: &ValueCallback<ObservedGeometry>,
    ) -> Option<Self> {
        let (Some(pipeline), Some(lane)) = (ctx.pipeline_owner(), ctx.post_frame_handle()) else {
            tracing::warn!(
                "GeometryObserver: the element has no pipeline or post-frame lane; \
                 its child's geometry is not reported"
            );
            return None;
        };
        let observation = Rc::new(Observation {
            watch: pipeline.watch_leader(link, lane),
            pipeline,
            writer: ctx.writer_source(),
            on_change: RefCell::new(Rc::clone(on_change)),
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

impl StatefulView for GeometryObserver {
    type State = GeometryObserverState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let link = LayerLink::new();
        GeometryObserverState {
            link,
            child: self.child.clone(),
            observing: Observing::start(link, ctx, &self.on_change),
        }
    }
}

impl ViewState<GeometryObserver> for GeometryObserverState {
    fn build(&self, _view: &GeometryObserver, _ctx: &dyn BuildContext) -> impl IntoView {
        ObservedLeader::new(self.link, self.child.clone())
    }

    fn did_update_view(&mut self, _old_view: &GeometryObserver, new_view: &GeometryObserver) {
        self.child = new_view.child.clone();
        if let Some(observing) = &self.observing {
            let latest = Rc::clone(&new_view.on_change);
            commit(&observing.observation.on_change, |on_change, outbox| {
                outbox.release(std::mem::replace(on_change, latest));
            });
        }
    }
}
