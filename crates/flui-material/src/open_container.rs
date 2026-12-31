//! [`OpenContainer`] — the container transform: a closed surface (a card, a
//! list row, a button) that grows into a full page and shrinks back.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;
use std::task::{Poll, Waker};
use std::time::Duration;

use flui_sdk::animation::{AnimationStatus, Curve, SharedCurve, curves};
use flui_sdk::foundation::{CreationSite, Subscription};
use flui_sdk::geometry::Rect;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, Color};
use flui_sdk::scheduler::AsyncDriver;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::element::ElementKind;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{BoxedView, RebuildHandle, RebuildReason, ViewExt};
use flui_sdk::widgets::__private::node::Description;
use flui_sdk::widgets::__private::{AnchoredBox, FlightSeat, SeatClaim, SeatHold};
use flui_sdk::widgets::prelude::BoxFit;
use flui_sdk::widgets::{
    AbsorbPointer, ActionOutcome, BoundPress, ExcludeSemantics, FittedBox, IgnorePointer,
    LayoutBuilder, Offstage, Opacity, PageHandle, PageTransitionBuilder, PopupRoute, Positioned,
    RouteAnimation, Semantics, SizedBox, Stack,
};

use crate::ink_well::InkWell;
use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// The default motion's duration.
const DEFAULT_DURATION: Duration = Duration::from_millis(300);

/// The eased progress the morph admits. Overshooting curves (back, elastic)
/// stay well inside it; a value beyond it is clamped so the interpolated
/// geometry stays finite.
const MIN_PROGRESS: f64 = -1.0;
const MAX_PROGRESS: f64 = 2.0;

/// How the closed and the open content trade places while the surface grows.
///
/// Both schedules run on the eased progress, so they follow the curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ContainerTransition {
    /// A dissolve: the closed content fades out over the first 40 % while the
    /// open content fades in from 20 %, so the two overlap.
    #[default]
    Fade,
    /// A fade through the surface colour: the closed content is gone after the
    /// first 30 % and only then does the open content fade in.
    FadeThrough,
}

impl ContainerTransition {
    /// The closed content's opacity at eased progress `t`.
    fn closed_opacity(self, t: f64) -> f64 {
        let end = match self {
            Self::Fade => 0.4,
            Self::FadeThrough => 0.3,
        };
        1.0 - interval(t, 0.0, end)
    }

    /// The open content's opacity at eased progress `t`.
    fn open_opacity(self, t: f64) -> f64 {
        let start = match self {
            Self::Fade => 0.2,
            Self::FadeThrough => 0.3,
        };
        interval(t, start, 1.0)
    }
}

/// `t` mapped from `[start, end]` onto `[0, 1]`, clamped.
fn interval(t: f64, start: f64, end: f64) -> f64 {
    ((t - start) / (end - start)).clamp(0.0, 1.0)
}

/// Opens the page of the [`OpenContainer`] it was handed to.
///
/// A closed content builder receives one to open the page from anywhere in
/// the closed content, for a container that is not [`tappable`](OpenContainer::tappable).
#[derive(Clone)]
pub struct OpenAction {
    /// Answers whether the page began to open.
    open: Rc<dyn Fn() -> bool>,
}

impl OpenAction {
    /// Open the page. Does nothing while it is already open, or when the
    /// container is on no route or has not been laid out.
    pub fn open(&self) {
        let _ = (self.open)();
    }

    /// An action that opens nothing: what the closed copy inside the morph
    /// holds.
    fn inert() -> Self {
        Self {
            open: Rc::new(|| false),
        }
    }
}

impl fmt::Debug for OpenAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenAction")
    }
}

/// Closes the open page of an [`OpenContainer`], optionally with a result.
///
/// It pops the open page's own route, so it closes the container only while
/// that page is on top.
pub struct CloseAction<T> {
    page: Option<PageHandle>,
    result: PhantomData<fn(T)>,
}

impl<T> Clone for CloseAction<T> {
    fn clone(&self) -> Self {
        Self {
            page: self.page.clone(),
            result: PhantomData,
        }
    }
}

impl<T> fmt::Debug for CloseAction<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseAction")
            .field("page", &self.page)
            .finish()
    }
}

impl<T: 'static> CloseAction<T> {
    /// The action for the page built at `ctx`.
    fn of(ctx: &dyn BuildContext) -> Self {
        Self {
            page: PageHandle::of(ctx),
            result: PhantomData,
        }
    }

    /// Close the page without a value: [`OpenContainer::on_closed`] receives
    /// `None`. Returns whether the page was popped.
    pub fn close(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.pop() == Ok(true))
    }

    /// Close the page with `result`. Returns whether the page was popped.
    pub fn close_with(&self, result: T) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.pop_with(result) == Ok(true))
    }
}

type ClosedBuilder = Rc<dyn Fn(&dyn BuildContext, &OpenAction) -> BoxedView>;
type OpenBuilder<T> = Rc<dyn Fn(&dyn BuildContext, &CloseAction<T>) -> BoxedView>;
type ClosedCallback<T> = Rc<dyn Fn(Option<T>)>;

/// A surface that opens into a page and closes back into the surface.
///
/// ```
/// use flui_material::{ContainerTransition, OpenContainer};
/// use flui_sdk::view::prelude::*;
/// use flui_sdk::widgets::Text;
///
/// let card = OpenContainer::<bool>::new(
///     |_ctx, _open| Text::new("Open me"),
///     |_ctx, _close| Text::new("Opened"),
/// )
/// .transition(ContainerTransition::FadeThrough)
/// .on_closed(|saved| println!("closed with {saved:?}"));
/// # let _ = card;
/// ```
///
/// # How it flies
///
/// The closed surface is the *source*. Tapping it measures where it sits and
/// pushes a route whose [`PageTransitionBuilder`] (ADR-0221) morphs one surface
/// from the source's rect to the navigator's rect. The morph's frame is new, so
/// it can only be measured once it has been laid out: until then the morph
/// draws nothing and the source shows in place. On that first measurement the
/// source freezes its [`FlightSeat`] (it keeps its size, its child goes
/// offstage so its state survives, and nothing under it can be hit or
/// announced) and the morph takes over, at the source's exact rect whatever
/// the navigator's offset in the window:
///
/// | Property | Closed → open |
/// |---|---|
/// | rect | linear in the eased progress |
/// | colour, elevation, corner radii | linear in the eased progress ([`BorderRadius::lerp`]) |
/// | closed content | laid out at its closed size, scaled to the surface width, faded out |
/// | open page | laid out at the navigator's size, scaled to the surface width, faded in |
///
/// [`ContainerTransition`] picks the fade schedule. The default motion is
/// 300 ms along `FAST_OUT_SLOW_IN`, and the exit runs the same curve flipped.
/// Under reduced motion the route animation settles on its first frame, so the
/// page is simply there.
///
/// # The source is measured again
///
/// The source may move while the page covers it (a list that scrolled, a
/// layout that changed). The morph re-measures it on every tick of the route
/// animation, in the morph frame's own coordinates, so the exit lands on where the
/// source is now. The measurement reads the previous frame's layout and never
/// the frame being built.
///
/// # The result
///
/// The open page closes with [`CloseAction::close_with`], which pops the route
/// with a typed value. [`OpenContainer::on_closed`] receives the route's
/// result: `Some(value)` for that value, `None` when the page was dismissed
/// without one. The callback runs once the exit morph has left the tree and the source is back
/// in its seat, never under the closing transform, so it may change or remove
/// the source freely. A page the navigator accepted reports its result even if
/// the container unmounted meanwhile.
///
/// # A popup over the page that opens it
///
/// The open page is a [`PopupRoute`] the container pushes through its page's
/// [`PageHandle`], as a dialog is (ADR-0330 §2):
/// it has no path, so a [`Router`](flui_sdk::widgets::Router) keeps it out of
/// its stack and location. The page below stays in the tree while the open
/// page covers it, as under any popup.
///
/// From a page inside an [`Outlet`](flui_sdk::widgets::Outlet) the open page
/// covers the shell too (ADR-0443 §2). Local and shell [`Theme`]
/// overrides are captured by [`PageHandle::of`] and replayed around the open
/// popup automatically (ADR-0548 §4), while a `Router::<C>::of` handle of the
/// `Outlet`'s run does not reach the outer popup: pass any nested router
/// handle the open page needs into its builder explicitly.
///
/// # Focus and hit testing
///
/// While the page is open the source is frozen offstage: it is not laid out at
/// its own size, painted, hit tested or announced, so it cannot compete with
/// the page. The closed copy the morph draws is decoration only: it ignores
/// pointers and is excluded from semantics. A second [`OpenAction::open`]
/// while the page is open does nothing, so a key press that still reaches the
/// hidden source cannot push a second page.
///
/// # Semantics
///
/// The closed container is a button that opens the page, named by
/// [`OpenContainer::semantic_label`].
///
/// # Not modelled
///
/// Morph shapes other than rounded rectangles, and a morph into a navigator
/// that is not a bounded rect (an unbounded page shows the page unmorphed).
pub struct OpenContainer<T> {
    closed: ClosedBuilder,
    open: OpenBuilder<T>,
    closed_color: Option<Color>,
    open_color: Option<Color>,
    closed_elevation: f64,
    open_elevation: f64,
    closed_radius: BorderRadius,
    open_radius: BorderRadius,
    transition: ContainerTransition,
    duration: Duration,
    curve: SharedCurve,
    tappable: bool,
    semantic_label: Option<String>,
    on_closed: Option<ClosedCallback<T>>,
    site: CreationSite,
}

impl<T> Clone for OpenContainer<T> {
    fn clone(&self) -> Self {
        Self {
            closed: Rc::clone(&self.closed),
            open: Rc::clone(&self.open),
            closed_color: self.closed_color,
            open_color: self.open_color,
            closed_elevation: self.closed_elevation,
            open_elevation: self.open_elevation,
            closed_radius: self.closed_radius,
            open_radius: self.open_radius,
            transition: self.transition,
            duration: self.duration,
            curve: self.curve.clone(),
            tappable: self.tappable,
            semantic_label: self.semantic_label.clone(),
            on_closed: self.on_closed.clone(),
            site: self.site,
        }
    }
}

impl<T> fmt::Debug for OpenContainer<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenContainer")
            .field("transition", &self.transition)
            .field("duration", &self.duration)
            .field("tappable", &self.tappable)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> OpenContainer<T> {
    /// A container showing `closed` until it is opened, then `open` as a page.
    ///
    /// `closed` is built inside the container's surface and gets an
    /// [`OpenAction`]; `open` is built as the page and gets a [`CloseAction`]
    /// for the result type `T`.
    #[must_use]
    #[track_caller]
    pub fn new<CV, OV>(
        closed: impl Fn(&dyn BuildContext, &OpenAction) -> CV + 'static,
        open: impl Fn(&dyn BuildContext, &CloseAction<T>) -> OV + 'static,
    ) -> Self
    where
        CV: IntoView,
        OV: IntoView,
    {
        Self {
            closed: Rc::new(move |ctx, action| closed(ctx, action).into_view().boxed()),
            open: Rc::new(move |ctx, action| open(ctx, action).into_view().boxed()),
            closed_color: None,
            open_color: None,
            closed_elevation: 1.0,
            open_elevation: 0.0,
            closed_radius: BorderRadius::all(flui_sdk::geometry::Radius::circular(12.0)),
            open_radius: BorderRadius::all(flui_sdk::geometry::Radius::ZERO),
            transition: ContainerTransition::default(),
            duration: DEFAULT_DURATION,
            curve: SharedCurve::new(curves::FAST_OUT_SLOW_IN),
            tappable: true,
            semantic_label: None,
            on_closed: None,
            site: CreationSite::here(),
        }
    }

    /// The closed surface's colour. Defaults to the theme's
    /// `surface_container_low`.
    #[must_use]
    pub fn closed_color(mut self, color: Color) -> Self {
        self.closed_color = Some(color);
        self
    }

    /// The open page's surface colour. Defaults to the theme's `surface`.
    #[must_use]
    pub fn open_color(mut self, color: Color) -> Self {
        self.open_color = Some(color);
        self
    }

    /// The closed surface's elevation. Defaults to 1.
    #[must_use]
    pub fn closed_elevation(mut self, elevation: f64) -> Self {
        self.closed_elevation = elevation;
        self
    }

    /// The open page's elevation. Defaults to 0.
    #[must_use]
    pub fn open_elevation(mut self, elevation: f64) -> Self {
        self.open_elevation = elevation;
        self
    }

    /// The closed surface's corner radii. Defaults to 12.
    #[must_use]
    pub fn closed_radius(mut self, radius: BorderRadius) -> Self {
        self.closed_radius = radius;
        self
    }

    /// The open page's corner radii. Defaults to square.
    #[must_use]
    pub fn open_radius(mut self, radius: BorderRadius) -> Self {
        self.open_radius = radius;
        self
    }

    /// How the closed and open content trade places. Defaults to
    /// [`ContainerTransition::Fade`].
    #[must_use]
    pub fn transition(mut self, transition: ContainerTransition) -> Self {
        self.transition = transition;
        self
    }

    /// How long the morph runs, in each direction. Defaults to 300 ms.
    #[must_use]
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// The morph's easing; the exit runs it flipped. Defaults to
    /// `FAST_OUT_SLOW_IN`.
    #[must_use]
    pub fn curve(mut self, curve: impl Curve + 'static) -> Self {
        self.curve = SharedCurve::new(curve);
        self
    }

    /// Whether tapping the surface opens the page. Defaults to `true`; with
    /// `false` the page opens only from an [`OpenAction`] the closed builder
    /// calls, and the surface is not announced as a button.
    #[must_use]
    pub fn tappable(mut self, tappable: bool) -> Self {
        self.tappable = tappable;
        self
    }

    /// The label assistive technology announces for the closed button.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<String>) -> Self {
        self.semantic_label = Some(label.into());
        self
    }

    /// Called with the page's result once the route completes: `Some(_)`
    /// with the value a [`CloseAction::close_with`] passed, `None` without
    /// one.
    #[must_use]
    pub fn on_closed(mut self, callback: impl Fn(Option<T>) + 'static) -> Self {
        self.on_closed = Some(Rc::new(callback));
        self
    }
}

/// What the morph needs from the container, fixed when the page opens.
#[derive(Clone)]
struct Look {
    closed_color: Color,
    open_color: Color,
    closed_elevation: f64,
    open_elevation: f64,
    closed_radius: BorderRadius,
    open_radius: BorderRadius,
    transition: ContainerTransition,
    curve: SharedCurve,
}

/// One open page: the source's seat, the rects the morph runs between, and
/// the phase that decides when the source freezes and when it comes back.
struct Flight {
    seat: Rc<FlightSeat>,
    claim: SeatClaim,
    /// Rebuilds the source when it freezes or is released.
    rebuild: Option<RebuildHandle>,
    look: Look,
    closed: ClosedBuilder,
    duration: Duration,
    /// The source's rect in the morph frame's own coordinates, measured again
    /// every tick; `None` until the frame has been laid out and measured. Until
    /// then the morph draws nothing and the source stays in place, so no frame
    /// shows it displaced. Mapped through the render root, so a transform
    /// above the navigator (a scale, a rotation) is not applied twice.
    closed_in_frame: Cell<Option<Rect>>,
    /// Changed only by [`Flight::take_off`], [`Flight::watch_result`],
    /// [`Flight::abort`] and the landing they and
    /// [`Flight::set_morph`] lead to.
    phase: Cell<FlightPhase>,
    /// Whether the page's morph is in the tree: an input to the phase, which
    /// the morph reports for the flight's whole life.
    morph: Cell<MorphPresence>,
    /// The task that delivers the result, waiting for the landing.
    landing_waker: RefCell<Option<Waker>>,
}

/// Where one flight is in its life. The container opens no second page
/// before its latest flight has landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlightPhase {
    /// The page is pushed and the source has not come back yet.
    Underway {
        source: SourcePlace,
        result: ResultWatch,
    },
    /// The source is back in its seat, and the task waiting for the landing
    /// may deliver the result. Final.
    Landed,
}

/// Where the source of a flight that is underway is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourcePlace {
    /// In its seat: the morph has not measured its frame yet.
    InSeat,
    /// Frozen under the flight's claim while the morph draws it.
    Frozen,
}

/// The page's morph, as its flight knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MorphPresence {
    /// The route is pushed and its morph not mounted yet.
    Expected,
    /// The morph is in the tree.
    Mounted,
    /// The morph left the tree. It mounts again when its route is shown
    /// again (a covered page built with `maintain_state: false`).
    Left,
}

/// Whether the route's completion is reported to the flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultWatch {
    /// No completion will be reported (no async driver, one that refused the
    /// task, or a task dropped before the route completed): the source comes
    /// back as soon as the morph leaves the tree.
    Unwatched,
    /// The task waits for the route's result.
    Awaited,
    /// The route has completed.
    Arrived,
}

impl ResultWatch {
    /// Whether nothing keeps the source frozen any longer while the morph is
    /// `morph`. A morph in the tree holds it; so does a completion still to
    /// come, so that a morph which leaves the tree while its route lives
    /// keeps the source frozen. Once the route has completed, a morph that
    /// never mounted holds nothing.
    fn releases(self, morph: MorphPresence) -> bool {
        match (morph, self) {
            (MorphPresence::Mounted, _)
            | (_, Self::Awaited)
            | (MorphPresence::Expected, Self::Unwatched) => false,
            (MorphPresence::Expected | MorphPresence::Left, Self::Arrived)
            | (MorphPresence::Left, Self::Unwatched) => true,
        }
    }
}

/// The task's watch over its flight's result, for as long as the task's
/// future lives. A future the driver drops before the route completes (its
/// runtime retired, or a poll that panicked) reports the watch ended, so the
/// source comes back once the morph has left the tree instead of staying
/// frozen with no completion ever to come.
struct ResultWatcher(Rc<Flight>);

impl ResultWatcher {
    /// The route has completed: hands the flight on, its result arrived.
    fn arrived(self) -> Rc<Flight> {
        let flight = Rc::clone(&self.0);
        flight.watch_result(ResultWatch::Arrived);
        flight
    }
}

impl Drop for ResultWatcher {
    fn drop(&mut self) {
        if let FlightPhase::Underway {
            result: ResultWatch::Awaited,
            ..
        } = self.0.phase.get()
        {
            self.0.watch_result(ResultWatch::Unwatched);
        }
    }
}

impl Flight {
    /// A flight for a page about to be pushed: the source in its seat, the
    /// morph expected, no completion watched yet.
    fn new(
        seat: Rc<FlightSeat>,
        rebuild: Option<RebuildHandle>,
        look: Look,
        closed: ClosedBuilder,
        duration: Duration,
    ) -> Self {
        Self {
            seat,
            claim: SeatClaim::default(),
            rebuild,
            look,
            closed,
            duration,
            closed_in_frame: Cell::new(None),
            phase: Cell::new(FlightPhase::Underway {
                source: SourcePlace::InSeat,
                result: ResultWatch::Unwatched,
            }),
            morph: Cell::new(MorphPresence::Expected),
            landing_waker: RefCell::new(None),
        }
    }

    fn is_landed(&self) -> bool {
        self.phase.get() == FlightPhase::Landed
    }

    fn is_morph_mounted(&self) -> bool {
        self.morph.get() == MorphPresence::Mounted
    }

    /// Measure the source and the frame again. A measurement that is not
    /// available (not laid out, or a layout pass in progress) keeps the last
    /// good one. The first frame measurement is when the source takes off.
    fn measure(&self, frame: &FlightSeat) {
        if let Some(rect) = self.seat.bounds_in_seat(frame) {
            self.closed_in_frame.set(Some(rect));
            self.take_off();
        }
    }

    /// Freeze the source once the morph can draw it where it sits.
    fn take_off(&self) {
        let FlightPhase::Underway {
            source: SourcePlace::InSeat,
            result,
        } = self.phase.get()
        else {
            // Already frozen, or back in its seat for good.
            return;
        };
        self.phase.set(FlightPhase::Underway {
            source: SourcePlace::Frozen,
            result,
        });
        if self
            .seat
            .freeze(SeatHold::Claimed(self.claim.clone()), true)
            .is_some()
            && let Some(rebuild) = &self.rebuild
        {
            rebuild.schedule(RebuildReason::StateChange);
        }
    }

    /// The morph mounted or left the tree; a flight underway lands once
    /// nothing holds its source.
    fn set_morph(&self, presence: MorphPresence) {
        self.morph.set(presence);
        self.settle();
    }

    /// Whether, from now on, the route's completion is reported.
    fn watch_result(&self, watch: ResultWatch) {
        match self.phase.get() {
            FlightPhase::Underway { source, .. } => {
                self.phase.set(FlightPhase::Underway {
                    source,
                    result: watch,
                });
                self.settle();
            }
            // A landed flight holds nothing a completion could release.
            FlightPhase::Landed => {}
        }
    }

    /// The page was not pushed: nothing will mount or complete, so the
    /// source lands at once.
    fn abort(&self) {
        match self.phase.get() {
            FlightPhase::Underway { .. } => self.land(),
            FlightPhase::Landed => {}
        }
    }

    /// Land if nothing holds the source any longer.
    fn settle(&self) {
        match self.phase.get() {
            FlightPhase::Underway { result, .. } if result.releases(self.morph.get()) => {
                self.land();
            }
            FlightPhase::Underway { .. } | FlightPhase::Landed => {}
        }
    }

    /// Bring the source back and wake the task waiting for the landing. It
    /// runs no user code itself, because it can be reached from the morph's
    /// `dispose`.
    fn land(&self) {
        self.phase.set(FlightPhase::Landed);
        if self.seat.release_for(&self.claim, false)
            && let Some(rebuild) = &self.rebuild
        {
            rebuild.schedule(RebuildReason::StateChange);
        }
        let waker = self.landing_waker.take();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Resolves once the flight has landed.
    fn landed(self: Rc<Self>) -> impl Future<Output = ()> {
        std::future::poll_fn(move |ctx| {
            if self.is_landed() {
                Poll::Ready(())
            } else {
                let previous = self.landing_waker.replace(Some(ctx.waker().clone()));
                drop(previous);
                Poll::Pending
            }
        })
    }
}

fn finite(rect: Rect) -> bool {
    [rect.left(), rect.top(), rect.width(), rect.height()]
        .iter()
        .all(|value| value.is_finite())
}

/// The state shared by a container's closures and its state object.
struct Shared<T> {
    seat: Rc<FlightSeat>,
    config: RefCell<OpenContainer<T>>,
    /// Made in `create_state`; `dispose` takes both, so a closure that
    /// outlives the container neither rebuilds it nor spawns on its driver.
    rebuild: RefCell<Option<RebuildHandle>>,
    driver: RefCell<Option<AsyncDriver>>,
    /// The latest flight; no second page opens before it has landed.
    flight: RefCell<Option<Rc<Flight>>>,
}

impl<T: 'static> Shared<T> {
    /// Push the page, and answer whether it is on its way; the source freezes once the morph has measured its
    /// frame. Does nothing while a page is already in the air, when the source has no committed layout to fly
    /// from, or where the navigator takes no page.
    fn open(&self, page_handle: &PageHandle, look: &Look) -> bool {
        let in_flight = self
            .flight
            .borrow()
            .as_ref()
            .is_some_and(|flight| !flight.is_landed());
        if in_flight || self.seat.size().is_none() {
            return false;
        }

        let config = self.config.borrow().clone();
        let flight = Rc::new(Flight::new(
            Rc::clone(&self.seat),
            self.rebuild.borrow().clone(),
            look.clone(),
            Rc::clone(&config.closed),
            config.duration,
        ));
        let previous = self.flight.replace(Some(Rc::clone(&flight)));
        drop(previous);

        let open = Rc::clone(&config.open);
        let page =
            move |ctx: &dyn BuildContext,
                  _primary: &RouteAnimation,
                  _secondary: &RouteAnimation| { open(ctx, &CloseAction::of(ctx)) };
        let transform = Rc::new(ContainerTransform {
            flight: Rc::clone(&flight),
        });
        // The open page is a popup: it has no path, so it never enters a
        // Router's stack, and it does not coordinate with the page below,
        // which stays still under the morph (ADR-0330 §2).
        // A page asks nothing, so its barrier takes a tap in silence where that of a
        // popup plays the system's alert.
        let popup = PopupRoute::<T>::new(page)
            .transition_builder(transform)
            .barrier_builder(|_ctx, _animation, _barrier| {
                AbsorbPointer::new().absorbing(true).into_view().boxed()
            });
        let result = match page_handle.push_popup(popup) {
            Ok(result) => result,
            Err(refused) => {
                tracing::warn!(%refused, "OpenContainer: the page was not opened");
                flight.abort();
                return false;
            }
        };

        let driver = self.driver.borrow().clone();
        let Some(driver) = driver else {
            tracing::warn!(
                "OpenContainer: no async driver on this tree; its result will not be delivered"
            );
            return true;
        };
        flight.watch_result(ResultWatch::Awaited);
        let on_closed = config.on_closed.clone();
        let task_flight = Rc::clone(&flight);
        // The task owns its own token: the result of a page the navigator has
        // accepted is delivered even if the container has unmounted by then.
        // The route resolves its result as soon as the pop is accepted; the
        // value is held until the exit morph has left the tree and the source
        // is back, so `on_closed` never runs under the closing transform.
        let token_slot = Rc::new(RefCell::new(None));
        let task_slot = Rc::clone(&token_slot);
        let watcher = ResultWatcher(task_flight);
        let token = driver.spawn_local(Box::pin(async move {
            let value = result.await;
            let task_flight = watcher.arrived();
            task_flight.landed().await;
            if let Some(on_closed) = on_closed {
                on_closed(value);
            }
            drop(task_slot);
        }));
        if token.is_cancelled() {
            flight.watch_result(ResultWatch::Unwatched);
        }
        *token_slot.borrow_mut() = Some(token);
        true
    }
}

/// Persistent state behind [`OpenContainer`]: the source's seat.
pub struct OpenContainerState<T> {
    shared: Rc<Shared<T>>,
}

impl<T> fmt::Debug for OpenContainerState<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenContainerState")
            .field("seat", &self.shared.seat)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> View for OpenContainer<T> {
    flui_sdk::view::__adopt_element!(flui_sdk::view::element::StatefulElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<T: 'static> StatefulView for OpenContainer<T> {
    type State = OpenContainerState<T>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let seat = FlightSeat::new();
        seat.bind(ctx.pipeline_owner().map(|owner| owner.downgrade()));
        OpenContainerState {
            shared: Rc::new(Shared {
                seat: Rc::new(seat),
                config: RefCell::new(self.clone()),
                rebuild: RefCell::new(Some(ctx.rebuild_handle())),
                driver: RefCell::new(ctx.async_driver()),
                flight: RefCell::new(None),
            }),
        }
    }
}

impl<T: 'static> ViewState<OpenContainer<T>> for OpenContainerState<T> {
    fn did_update_view(&mut self, _old: &OpenContainer<T>, new_view: &OpenContainer<T>) {
        let previous = self.shared.config.replace(new_view.clone());
        drop(previous);
    }

    fn build(&self, view: &OpenContainer<T>, ctx: &dyn BuildContext) -> impl IntoView {
        let scheme = Theme::of(ctx).color_scheme;
        let look = Look {
            closed_color: view.closed_color.unwrap_or(scheme.surface_container_low),
            open_color: view.open_color.unwrap_or(scheme.surface),
            closed_elevation: view.closed_elevation,
            open_elevation: view.open_elevation,
            closed_radius: view.closed_radius,
            open_radius: view.open_radius,
            transition: view.transition,
            curve: view.curve.clone(),
        };

        let page_handle = PageHandle::of(ctx);
        let shared = Rc::clone(&self.shared);
        let open_look = look.clone();
        let action = OpenAction {
            open: Rc::new(move || {
                page_handle
                    .as_ref()
                    .is_some_and(|page_handle| shared.open(page_handle, &open_look))
            }),
        };

        let content = (view.closed)(ctx, &action);
        let mut well = InkWell::new()
            .child(content)
            .shape(MaterialShape::RoundedRect(look.closed_radius));
        // Tappable, the well's own node is the button, which takes the keyboard focus, and these
        // semantics hold only it, so they name that node (ADR-0407 §2).
        let mut semantics = Semantics::new().container(!view.tappable);
        if let Some(label) = &view.semantic_label {
            semantics = semantics.label(label.clone());
        }
        if view.tappable {
            well = well
                .press(Some(BoundPress::acting(move || {
                    ActionOutcome::performed_if((action.open)())
                })))
                .description(Description::container(SemanticsRole::Button));
        }
        let surface = Material::new()
            .color(look.closed_color)
            .elevation(look.closed_elevation)
            .shape(MaterialShape::RoundedRect(look.closed_radius))
            .clip_behavior(Clip::AntiAlias)
            .child(well);
        let closed: BoxedView = semantics.child(surface).into_view().boxed();
        self.shared.seat.build(&closed, None)
    }

    fn dispose(&mut self) {
        self.shared.seat.withdraw();
        let rebuild = self.shared.rebuild.take();
        let driver = self.shared.driver.take();
        drop((rebuild, driver));
    }
}

// ============================================================================
// The route's transition
// ============================================================================

/// The page transition of one open container: wraps the route's page in the
/// morph.
struct ContainerTransform {
    flight: Rc<Flight>,
}

impl PageTransitionBuilder for ContainerTransform {
    fn duration(&self) -> Duration {
        self.flight.duration
    }

    fn build(
        &self,
        _ctx: &dyn BuildContext,
        primary: &RouteAnimation,
        _secondary: &RouteAnimation,
        child: BoxedView,
    ) -> BoxedView {
        ContainerMorph {
            flight: Rc::clone(&self.flight),
            primary: Rc::clone(primary),
            page: child,
        }
        .boxed()
    }
}

/// The morph: one surface running from the source's rect to the frame's.
#[derive(Clone, StatefulView)]
struct ContainerMorph {
    flight: Rc<Flight>,
    primary: RouteAnimation,
    page: BoxedView,
}

impl fmt::Debug for ContainerMorph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContainerMorph").finish_non_exhaustive()
    }
}

struct MorphState {
    flight: Rc<Flight>,
    primary: RouteAnimation,
    /// The morph's own frame: where the navigator's page area sits.
    frame: Rc<FlightSeat>,
    /// Re-measures on every tick of `primary`; re-made on the animation
    /// `did_update_view` swaps in.
    listener: Subscription,
}

impl fmt::Debug for MorphState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MorphState").finish_non_exhaustive()
    }
}

/// Re-measure `frame` for `flight` on every tick of `primary`.
fn listen_for_ticks(
    primary: &RouteAnimation,
    flight: &Rc<Flight>,
    frame: &Rc<FlightSeat>,
) -> Subscription {
    let flight = Rc::clone(flight);
    let frame = Rc::clone(frame);
    primary.listen(Rc::new(move || flight.measure(&frame)))
}

impl MorphState {
    /// Measure the frame once the frame it was mounted in has laid it out,
    /// then redraw. A route whose animation is already settled when the morph
    /// mounts (a zero duration) never ticks again, so the tick listener alone
    /// would leave the morph offstage for good.
    fn measure_after_first_frame(&self, ctx: &dyn LifecycleContext) {
        let Some(post_frame) = ctx.post_frame_handle() else {
            return;
        };
        let flight = Rc::clone(&self.flight);
        let frame = Rc::clone(&self.frame);
        let rebuild = ctx.rebuild_handle();
        let scheduled = post_frame.schedule(move |_timing| {
            if !flight.is_morph_mounted() || flight.closed_in_frame.get().is_some() {
                return;
            }
            flight.measure(&frame);
            if flight.closed_in_frame.get().is_some() {
                rebuild.schedule(RebuildReason::StateChange);
            }
        });
        if let Err(error) = scheduled {
            tracing::warn!(
                ?error,
                "OpenContainer: could not schedule the morph's first measurement"
            );
        }
    }
}

impl StatefulView for ContainerMorph {
    type State = MorphState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let frame = FlightSeat::new();
        frame.bind(ctx.pipeline_owner().map(|owner| owner.downgrade()));
        let frame = Rc::new(frame);
        MorphState {
            listener: listen_for_ticks(&self.primary, &self.flight, &frame),
            flight: Rc::clone(&self.flight),
            primary: Rc::clone(&self.primary),
            frame,
        }
    }
}

impl ViewState<ContainerMorph> for MorphState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.flight.set_morph(MorphPresence::Mounted);
        self.measure_after_first_frame(ctx);
    }

    fn did_update_view(&mut self, _old: &ContainerMorph, new_view: &ContainerMorph) {
        if !Rc::ptr_eq(&self.primary, &new_view.primary) {
            std::mem::replace(&mut self.listener, Subscription::inert()).detach();
            self.primary = Rc::clone(&new_view.primary);
            self.listener = listen_for_ticks(&self.primary, &self.flight, &self.frame);
        }
    }

    fn build(&self, view: &ContainerMorph, _ctx: &dyn BuildContext) -> impl IntoView {
        let flight = Rc::clone(&view.flight);
        let primary = Rc::clone(&view.primary);
        let page = view.page.clone();
        AnchoredBox::new(
            self.frame.anchor(),
            LayoutBuilder::new(move |ctx, constraints| {
                let size = constraints.biggest();
                if !size.width.is_finite() || !size.height.is_finite() {
                    return page.clone();
                }
                morph(
                    &flight,
                    &primary,
                    &page,
                    ctx,
                    Rect::from_ltwh(0.0, 0.0, size.width, size.height),
                )
            }),
        )
    }

    fn dispose(&mut self) {
        self.flight.set_morph(MorphPresence::Left);
    }
}

/// The eased progress of `primary`; the exit runs the curve flipped.
fn eased(primary: &RouteAnimation, curve: &SharedCurve) -> f64 {
    let raw = primary.value();
    if !raw.is_finite() {
        return 0.0;
    }
    match primary.status() {
        AnimationStatus::Reverse => 1.0 - curve.transform(1.0 - raw),
        _ => curve.transform(raw),
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// The morph at the current progress, inside a frame of `full`.
fn morph(
    flight: &Flight,
    primary: &RouteAnimation,
    page: &BoxedView,
    ctx: &dyn BuildContext,
    full: Rect,
) -> BoxedView {
    let look = &flight.look;
    // A curve may overshoot, but a finite value far outside the unit range
    // would carry the interpolated geometry to infinity: bound it to an
    // overshoot no real easing reaches.
    let t = eased(primary, &look.curve);
    let t = if t.is_finite() {
        t.clamp(MIN_PROGRESS, MAX_PROGRESS)
    } else {
        0.0
    };

    // Until the frame is measured the surface would land at the wrong place,
    // so the scene is kept offstage (same shape, nothing painted, hit or
    // announced) and the source, not yet frozen, still shows in its seat.
    let measured = flight.closed_in_frame.get();
    let closed = measured.unwrap_or(full);
    let rect = Rect::from_ltwh(
        lerp(closed.left(), full.left(), t),
        lerp(closed.top(), full.top(), t),
        lerp(closed.width(), full.width(), t).max(0.0),
        lerp(closed.height(), full.height(), t).max(0.0),
    );
    // Never publish non-finite geometry; the open rect is always valid.
    let rect = if finite(rect) { rect } else { full };

    let color = Color::lerp(look.closed_color, look.open_color, t.clamp(0.0, 1.0));
    let elevation = lerp(look.closed_elevation, look.open_elevation, t).max(0.0);
    let radius = BorderRadius::lerp(look.closed_radius, look.open_radius, t.clamp(0.0, 1.0));

    // Both layers are laid out at their own size and scaled to the surface's
    // width, so neither reflows while the surface grows.
    let closed_copy = (flight.closed)(ctx, &OpenAction::inert());
    let closed_layer = ExcludeSemantics::new().child(
        IgnorePointer::new().child(
            Opacity::new(look.transition.closed_opacity(t)).child(
                FittedBox::new()
                    .fit(BoxFit::FitWidth)
                    .alignment(Alignment::TOP_CENTER)
                    .child(SizedBox::new(closed.width(), closed.height()).child(closed_copy)),
            ),
        ),
    );
    let open_layer = Opacity::new(look.transition.open_opacity(t)).child(
        FittedBox::new()
            .fit(BoxFit::FitWidth)
            .alignment(Alignment::TOP_CENTER)
            .child(SizedBox::new(full.width(), full.height()).child(page.clone())),
    );

    let surface = Material::new()
        .color(color)
        .elevation(elevation)
        .shape(MaterialShape::RoundedRect(radius))
        .clip_behavior(Clip::AntiAlias)
        .child(Stack::new(vec![
            Positioned::fill(closed_layer).into_view().boxed(),
            Positioned::fill(open_layer).into_view().boxed(),
        ]));

    Offstage::new()
        .offstage(measured.is_none())
        .child(Stack::new(vec![
            Positioned::new(surface)
                .left(rect.left())
                .top(rect.top())
                .width(rect.width())
                .height(rect.height())
                .into_view()
                .boxed(),
        ]))
        .into_view()
        .boxed()
}
