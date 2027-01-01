//! [`TapRegion`] and [`TapRegionScope`]: a subtree the gesture binding tells whether each
//! pointer contact started inside or outside it, and a subtree whose presses reach no region
//! painted beneath it (ADR-0424).
//!
//! The binding owns the regions (`flui_interaction::pointer::TapRegionRegistry`). A
//! `TapRegion`'s state registers its cell there once, from `create_state`, and holds the
//! registration for its life; the cell answers the region's group, its consume flag, whether
//! the window shows it, and receives the events. The render side is a `RenderTapRegion`,
//! which marks its hit entry with the region's id and publishes its `RenderId` into the
//! cell's anchor.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::{CreationSite, RenderId};
use flui_interaction::pointer::{
    TapPhase, TapRegionCell, TapRegionEvent, TapRegionGroup, TapRegionId, TapRegionRegistration,
    TapSide,
};
use flui_objects::{RenderTapRegion, RenderTapRegionScope, SubtreeAnchor};
use flui_rendering::pipeline::PipelineCell;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::ElementKind;
use flui_view::handler::{Handler, ref_callback};
use flui_view::prelude::*;
use flui_view::{
    BoxedView, Child, ConfiguredView, EventContext, EventOutcome, ProvidedSlot, ProvidedValue,
    RenderObjectContext, ViewExt, WriterSource, impl_render_view,
};

/// A callback a region runs for one event of a contact.
type TapCallback = Rc<dyn Fn(&mut EventContext<'_>, &TapRegionEvent)>;
/// A callback a region runs for every event, with its side.
type EventCallback = Rc<dyn Fn(&mut EventContext<'_>, &TapRegionEvent, TapSide)>;

/// A subtree that hears, for every pointer contact of its window, whether the contact's down
/// was inside or outside it.
///
/// A contact is classified once, at its down, against the hit path of that down: the region
/// is inside when the press lands in its box, whatever its child does with the press, or in
/// any other region of its [`group`](Self::group). Its events follow in order: `Down`, then
/// one `Up` or `Cancel`, and `Tap` after an `Up` when the contact stayed within its slop and
/// no other gesture held it on its down. [`on_tap_outside`](Self::on_tap_outside) and
/// [`on_tap_inside`](Self::on_tap_inside) run on the `Tap`; a region that acts at the press
/// itself reads [`on_event`](Self::on_event). A wheel, a trackpad pan or a swipe is no
/// contact and reaches no region.
///
/// A region that [consumes](Self::consume_outside) holds a contact whose down is outside it,
/// so no tap detector under the press acts while a drag still takes the contact. A region a
/// [`TapRegionScope`] painted over it hides, or one the window does not show, hears nothing.
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_interaction::pointer::TapRegionGroup;
/// # use flui_widgets::TapRegion;
/// # fn example(group: TapRegionGroup) {
/// # let menu = SizedBox::new(120.0, 200.0);
/// # let close = || {};
/// # let _ = {
/// TapRegion::new(menu)
///     .group(group)
///     .on_tap_outside(move |_, _| close())
/// # };
/// # }
/// ```
#[derive(Clone)]
pub struct TapRegion {
    child: BoxedView,
    group: Option<TapRegionGroup>,
    consume_outside: bool,
    on_tap_outside: Option<TapCallback>,
    on_tap_inside: Option<TapCallback>,
    on_event: Option<EventCallback>,
    site: CreationSite,
}

impl fmt::Debug for TapRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapRegion")
            .field("group", &self.group)
            .field("consume_outside", &self.consume_outside)
            .finish_non_exhaustive()
    }
}

impl TapRegion {
    /// A region around `child`, in a group its state mints.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            group: None,
            consume_outside: false,
            on_tap_outside: None,
            on_tap_inside: None,
            on_event: None,
            site: CreationSite::here(),
        }
    }

    /// Joins `group`: a down inside any region of the group is inside every one of them.
    /// A group is minted by the state that owns the surfaces it joins
    /// (`TapRegionRegistry::mint_group`); [`maybe_group_of`](Self::maybe_group_of) reads the
    /// group of the region above.
    #[must_use]
    pub fn group(mut self, group: TapRegionGroup) -> Self {
        self.group = Some(group);
        self
    }

    /// Whether a contact whose down is outside the region is held from the tap detectors
    /// under it. Off by default.
    #[must_use]
    pub fn consume_outside(mut self, consume: bool) -> Self {
        self.consume_outside = consume;
        self
    }

    /// Runs `callback` on the `Tap` of a contact whose down was outside the region.
    #[must_use]
    #[track_caller]
    pub fn on_tap_outside<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &TapRegionEvent) -> R + 'static,
        R: EventOutcome,
    {
        self.on_tap_outside = Some(ref_callback(callback));
        self
    }

    /// Runs `callback` on the `Tap` of a contact whose down was inside the region.
    #[must_use]
    #[track_caller]
    pub fn on_tap_inside<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &TapRegionEvent) -> R + 'static,
        R: EventOutcome,
    {
        self.on_tap_inside = Some(ref_callback(callback));
        self
    }

    /// Runs `callback` on every event the region hears, with the side of the contact.
    #[must_use]
    #[track_caller]
    pub fn on_event<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &TapRegionEvent, TapSide) -> R + 'static,
        R: EventOutcome,
    {
        let handler = Handler::new(callback);
        self.on_event = Some(Rc::new(
            move |ctx: &mut EventContext<'_>, event: &TapRegionEvent, side: TapSide| {
                handler.enter(ctx)(ctx, event, side).report();
            },
        ));
        self
    }

    /// The group of the nearest region above `ctx`, registering a dependency on it.
    pub fn maybe_group_of(ctx: &dyn BuildContext) -> Option<TapRegionGroup> {
        ctx.depend_on::<EnclosingTapGroup, _>(|enclosing| enclosing.group)
            .flatten()
    }
}

impl View for TapRegion {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for TapRegion {
    type State = TapRegionState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let registry = ctx.tap_regions();
        // An exhausted identity domain leaves the region unregistered: its child still
        // builds, and the binding never tells it anything.
        let own_group = registry.mint_group().ok();
        let initial_group = self.group.or(own_group);
        let cell = Rc::new(RegionCell {
            group: Cell::new(initial_group),
            consume_outside: Cell::new(self.consume_outside),
            callbacks: RefCell::new(Callbacks::of(self)),
            anchor: SubtreeAnchor::new(),
            pipeline: RefCell::new(ctx.pipeline_owner()),
            writer: ctx.writer_source(),
        });
        let registration = initial_group.and_then(|_| {
            let weak: std::rc::Weak<dyn TapRegionCell> = Rc::<RegionCell>::downgrade(&cell);
            registry.register(weak).ok()
        });
        TapRegionState {
            cell,
            own_group,
            registration,
        }
    }
}

/// The state of a [`TapRegion`]: its cell and its registration.
///
/// `pub` only because [`StatefulView::State`] must be as visible as [`TapRegion`].
pub struct TapRegionState {
    cell: Rc<RegionCell>,
    own_group: Option<TapRegionGroup>,
    registration: Option<TapRegionRegistration>,
}

impl fmt::Debug for TapRegionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TapRegionState")
            .field(
                "region",
                &self.registration.as_ref().map(TapRegionRegistration::id),
            )
            .finish_non_exhaustive()
    }
}

impl ViewState<TapRegion> for TapRegionState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let outgoing = self.cell.pipeline.replace(ctx.pipeline_owner());
        drop(outgoing);
    }

    /// The cell takes the view's group, flag and callbacks before each build; the next record
    /// or event reads them there.
    fn apply_view(&mut self, view: &TapRegion, _ctx: &dyn BuildContext) {
        let next_group = view.group.or(self.own_group);
        if next_group.is_none() {
            drop(self.registration.take());
        }
        self.cell.group.set(next_group);
        self.cell.consume_outside.set(view.consume_outside);
        let outgoing = self.cell.callbacks.replace(Callbacks::of(view));
        drop(outgoing);
    }

    fn build(&self, view: &TapRegion, _ctx: &dyn BuildContext) -> impl IntoView {
        match self.registration.as_ref() {
            Some(registration) => TapRegionBox {
                region: registration.id(),
                anchor: self.cell.anchor.clone(),
                child: Child::some(view.child.clone()),
            }
            .into_view()
            .boxed(),
            None => view.child.clone(),
        }
    }

    /// The region's group, for the views beneath it.
    fn provide(&self, _view: &TapRegion, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(EnclosingTapGroup {
            group: self.cell.group.get(),
        });
    }

    fn dispose(&mut self) {
        let registration = self.registration.take();
        drop(registration);
        let outgoing = self.cell.pipeline.borrow_mut().take();
        drop(outgoing);
    }
}

/// The group of the nearest region above, as [`TapRegion::maybe_group_of`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EnclosingTapGroup {
    group: Option<TapRegionGroup>,
}

impl ProvidedValue for EnclosingTapGroup {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

/// What a region runs for its events.
#[derive(Clone, Default)]
struct Callbacks {
    tap_outside: Option<TapCallback>,
    tap_inside: Option<TapCallback>,
    event: Option<EventCallback>,
}

impl Callbacks {
    fn of(view: &TapRegion) -> Self {
        Self {
            tap_outside: view.on_tap_outside.clone(),
            tap_inside: view.on_tap_inside.clone(),
            event: view.on_event.clone(),
        }
    }
}

/// The one owner of what a region says to the binding: its state writes it from the view,
/// and the registry reads it.
struct RegionCell {
    group: Cell<Option<TapRegionGroup>>,
    consume_outside: Cell<bool>,
    callbacks: RefCell<Callbacks>,
    anchor: SubtreeAnchor,
    pipeline: RefCell<Option<PipelineCell>>,
    /// Opens the `EventContext` each callback receives.
    writer: WriterSource,
}

impl TapRegionCell for RegionCell {
    fn group(&self) -> TapRegionGroup {
        // A region registers only when its state holds a group, and keeps one for life.
        self.group
            .get()
            .expect("BUG: a registered tap region holds a group")
    }

    fn consumes_outside(&self) -> bool {
        self.consume_outside.get()
    }

    fn render_id(&self) -> Option<RenderId> {
        self.anchor.get()
    }

    /// Live while its render object is mounted, the last frame showed it, and no scope on the
    /// path was painted after it. A tree that cannot be read answers `false`.
    fn is_live(&self, scopes: &[RenderId]) -> bool {
        let Some(id) = self.anchor.get() else {
            return false;
        };
        let pipeline = self.pipeline.borrow().clone();
        let Some(pipeline) = pipeline else {
            return false;
        };
        pipeline
            .try_with_layout(|owner| {
                owner.shows(id) && !scopes.iter().any(|&scope| owner.painted_before(id, scope))
            })
            .unwrap_or(false)
    }

    fn deliver(&self, event: &TapRegionEvent, side: TapSide) {
        // Copied out, so a callback that rebuilds the region finds the cell free.
        let callbacks = self.callbacks.borrow().clone();
        let on_tap = match (event.phase, side) {
            (TapPhase::Tap, TapSide::Inside) => callbacks.tap_inside,
            (TapPhase::Tap, _) => callbacks.tap_outside,
            _ => None,
        };
        if callbacks.event.is_none() && on_tap.is_none() {
            return;
        }
        self.writer.write_for_press(event.press, |ctx| {
            if let Some(on_event) = &callbacks.event {
                on_event(ctx, event, side);
            }
            if let Some(on_tap) = &on_tap {
                on_tap(ctx, event);
            }
        });
    }
}

/// The render side of a registered region.
#[derive(Clone, Debug)]
struct TapRegionBox {
    region: TapRegionId,
    anchor: SubtreeAnchor,
    child: Child,
}

impl ConfiguredView for TapRegionBox {
    type Protocol = BoxProtocol;
    type Render = RenderTapRegion;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderTapRegion>,
    ) -> RenderTapRegion {
        RenderTapRegion::new(self.region, self.anchor.clone())
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(TapRegionBox);

/// A subtree whose presses reach no tap region the last frame painted beneath it.
///
/// A modal surface (a dialog, a sheet) is drawn inside a scope, so a press on it is outside
/// nothing beneath it, and a consuming region beneath it holds nothing there. A region inside
/// the scope, or painted over it, still hears the press; a region above the scope's ancestors
/// still hears it too.
#[derive(Clone, Debug)]
pub struct TapRegionScope {
    child: Child,
    site: CreationSite,
}

impl TapRegionScope {
    /// A scope around `child`.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }
}

impl ConfiguredView for TapRegionScope {
    type Protocol = BoxProtocol;
    type Render = RenderTapRegionScope;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderTapRegionScope>,
    ) -> RenderTapRegionScope {
        RenderTapRegionScope
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(TapRegionScope, site = site);
