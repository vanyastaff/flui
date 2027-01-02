//! FLIP placement for the lazy multi-box slivers: a child whose laid-out
//! position moves is painted from where it was and slides to where it is.
//!
//! The owner of an animated list keeps one [`PlacementSlot`] per item and one
//! clock for the whole list, and hands both to the sliver as a
//! [`Placement`]. The sliver compares each child's position with the one it
//! recorded in the previous layout pass and, when an item moved, restarts the
//! clock with every visible child's remaining displacement rebased onto the
//! new run. Only a child laid out in both passes can move: one that enters the
//! band appears at its place, so scrolling an item in never animates it.
//!
//! Comparison is armed only by a change of the owner's roster
//! ([`Placement::generation`]): scrolling, an estimate correction or an item
//! resizing moves children without a reorder, and those land at once. The
//! arm stays set across the passes of the frame that applies the change,
//! until a pass requests no further children, so an item built mid-frame
//! still shifts its followers. Displacements add up across those passes.
//!
//! Positions are content coordinates — the main-axis layout offset and the
//! cross-axis offset — so the scroll offset cancels out. The sliver turns a
//! displaced content position into a paint offset with its own placement
//! function, which keeps the growth and cross-axis directions consistent.
//! Paint and hit testing both read the displaced offset.
//!
//! An owner can also move one item without a reorder: [`PlacementSlot::displace`]
//! paints the item away from where it is painted now and slides it home on
//! the run its roster change starts, so an item a drag put down lands from
//! where it was let go.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use smallvec::SmallVec;

use crate::subscription::RenderSubscription;
use flui_animation::Curve;
use flui_animation::{
    Animation, AnimationController, MotionSpec, SpringSimulation, Tolerance, curves,
};
use flui_foundation::geometry::{Axis, Offset};
use flui_foundation::panic::FirstPanic;
use flui_rendering::constraints::{SliverConstraints, right_way_up};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

/// A position along both sliver axes: main-axis layout offset, cross-axis
/// offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Axes {
    main: f64,
    cross: f64,
}

impl Axes {
    const ZERO: Self = Self {
        main: 0.0,
        cross: 0.0,
    };

    fn plus(self, other: Self) -> Self {
        Self {
            main: self.main + other.main,
            cross: self.cross + other.cross,
        }
    }

    fn minus(self, other: Self) -> Self {
        Self {
            main: self.main - other.main,
            cross: self.cross - other.cross,
        }
    }

    fn scaled(self, factor: f64) -> Self {
        Self {
            main: self.main * factor,
            cross: self.cross * factor,
        }
    }

    /// `offset` in a sliver's physical space (x right, y down) along its
    /// main and cross axes: the main axis runs against the paint direction
    /// when the sliver is not the right way up, the cross axis never does.
    fn of_physical(offset: Offset, constraints: &SliverConstraints) -> Self {
        let sign = if right_way_up(constraints.axis_direction, constraints.growth_direction) {
            1.0
        } else {
            -1.0
        };
        match constraints.axis_direction.axis() {
            Axis::Vertical => Self {
                main: sign * offset.dy,
                cross: offset.dx,
            },
            Axis::Horizontal => Self {
                main: sign * offset.dx,
                cross: offset.dy,
            },
        }
        .or_zero()
    }

    /// The way back from [`of_physical`](Self::of_physical).
    fn to_physical(self, constraints: &SliverConstraints) -> Offset {
        let main = if right_way_up(constraints.axis_direction, constraints.growth_direction) {
            self.main
        } else {
            -self.main
        };
        match constraints.axis_direction.axis() {
            Axis::Vertical => Offset::new(self.cross, main),
            Axis::Horizontal => Offset::new(main, self.cross),
        }
    }

    /// Finite on both axes; a non-finite displacement is dropped rather than
    /// published as geometry.
    fn or_zero(self) -> Self {
        if self.main.is_finite() && self.cross.is_finite() {
            self
        } else {
            Self::ZERO
        }
    }
}

/// One item's placement record, shared by an animated list's owner and the
/// sliver that lays the item out.
///
/// The owner creates one per item and keeps it for the item's whole life,
/// whatever index the item moves to; the sliver reads and writes it during
/// layout. It holds no animation of its own: the displacement is
/// `from × remaining`, where `remaining` is the shared clock's share of the
/// run still ahead.
#[derive(Debug, Default)]
pub struct PlacementSlot {
    /// Where the item was laid out, and the sliver's pass that did it.
    last: Cell<Option<(Axes, u64)>>,
    /// The displacement from the laid-out position when the clock last
    /// restarted.
    from: Cell<Axes>,
    /// A displacement the owner asked for, in the sliver's physical space,
    /// and the roster generation it comes with.
    pushed: Cell<Option<(Offset, u64)>>,
}

impl PlacementSlot {
    /// A slot for an item that has not been laid out yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Paint the item `offset` away from where it is painted now, and slide
    /// it home with the run its roster change starts: an item put down where
    /// the pointer let it go lands in its slot from there.
    ///
    /// `offset` is in the sliver's own space (x right, y down, logical
    /// pixels). It applies in the first pass of the placement whose
    /// [`generation`](Placement::new) is `generation`, which the owner hands
    /// the sliver with this change, and only if that pass lays the item out;
    /// otherwise, or when `offset` is not finite, the item lands at once.
    pub fn displace(&self, offset: Offset, generation: u64) {
        let finite = offset.dx.is_finite() && offset.dy.is_finite();
        self.pushed.set(finite.then_some((offset, generation)));
    }

    /// Whether this slot holds an unapplied displacement for `generation`.
    #[must_use]
    pub fn has_pending_push(&self, generation: u64) -> bool {
        matches!(self.pushed.get(), Some((_, pushed_gen)) if pushed_gen == generation)
    }
}

/// The children a sliver last placed in its band, each with how far it is shown from
/// where it rests: an owner takes that off a child's painted place and learns
/// where the child will be once its slide is over.
///
/// The owner makes one, keeps it, and hands it over with every
/// [`Placement`]; the sliver fills it as it places its children. A child kept
/// alive outside the band is not in it, and a layout that places no band leaves
/// it as it was, so the owner checks an index against its own items.
#[derive(Debug, Default)]
pub struct PlacedBand(RefCell<Vec<(usize, Offset)>>);

impl PlacedBand {
    /// A band of nothing, until the first layout.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The `nth` child of the band: its logical index, and how far it is shown
    /// from where it rests, in the sliver's own space (x right, y down).
    /// Nothing stays borrowed, so the caller may run any code between two.
    #[must_use]
    pub fn get(&self, nth: usize) -> Option<(usize, Offset)> {
        self.0.borrow().get(nth).copied()
    }
}

#[derive(Clone)]
enum PlacementSlots {
    Slice(Rc<[Rc<PlacementSlot>]>),
    Lazy(Rc<dyn Fn(usize) -> Option<Rc<PlacementSlot>>>),
}

/// What a lazy sliver needs to animate its children's placement: one
/// [`PlacementSlot`] per logical index, the clock that runs every slide, how
/// the clock moves, and the generation of the owner's roster.
///
/// The owner bumps `generation` whenever items are inserted, removed or
/// reordered; a placement with an unchanged generation only records
/// positions.
#[derive(Clone)]
pub struct Placement {
    clock: AnimationController,
    motion: MotionSpec,
    slots: PlacementSlots,
    generation: u64,
    band: Option<Rc<PlacedBand>>,
}

impl fmt::Debug for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Placement");
        debug.field("motion", &self.motion);
        match &self.slots {
            PlacementSlots::Slice(slots) => {
                debug.field("slots", &slots.len());
            }
            PlacementSlots::Lazy(_) => {
                debug.field("slots", &"lazy");
            }
        }
        debug
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Placement {
    /// A placement over `slots`, indexed by the sliver's logical child index.
    ///
    /// `clock` belongs to the owner, which binds it to a frame registry and
    /// disposes it; the sliver only restarts it and listens to it. It should
    /// rest at its upper bound until the first move.
    #[must_use]
    pub fn new(
        clock: AnimationController,
        motion: MotionSpec,
        slots: Rc<[Rc<PlacementSlot>]>,
        generation: u64,
    ) -> Self {
        Self {
            clock,
            motion,
            slots: PlacementSlots::Slice(slots),
            generation,
            band: None,
        }
    }

    /// A placement that resolves each laid-out child's [`PlacementSlot`] on
    /// demand by logical index, avoiding an `O(item_count)` eager slice on
    /// large virtualized lists.
    #[must_use]
    pub fn from_fn(
        clock: AnimationController,
        motion: MotionSpec,
        slot_of: impl Fn(usize) -> Option<Rc<PlacementSlot>> + 'static,
        generation: u64,
    ) -> Self {
        Self {
            clock,
            motion,
            slots: PlacementSlots::Lazy(Rc::new(slot_of)),
            generation,
            band: None,
        }
    }

    fn slot(&self, logical: usize) -> Option<Rc<PlacementSlot>> {
        match &self.slots {
            PlacementSlots::Slice(slots) => slots.get(logical).cloned(),
            PlacementSlots::Lazy(slot_of) => slot_of(logical),
        }
    }

    /// Tell `band` what each layout placed, and how far from its rest.
    #[must_use]
    pub fn band(mut self, band: Rc<PlacedBand>) -> Self {
        self.band = Some(band);
        self
    }

    /// Whether `other` describes the same roster with the same motion, so
    /// the sliver has nothing to redo.
    fn same_as(&self, other: &Self) -> bool {
        let same_slots = match (&self.slots, &other.slots) {
            (PlacementSlots::Slice(a), PlacementSlots::Slice(b)) => Rc::ptr_eq(a, b),
            (PlacementSlots::Lazy(a), PlacementSlots::Lazy(b)) => Rc::ptr_eq(a, b),
            _ => false,
        };
        self.generation == other.generation
            && same_slots
            && self.motion == other.motion
            && self.band.as_ref().map(Rc::as_ptr) == other.band.as_ref().map(Rc::as_ptr)
    }

    /// The share of the current slide still ahead: `1` at its start, `0` at
    /// rest.
    fn remaining(&self) -> f64 {
        let t = self.clock.value();
        let eased = match &self.motion {
            MotionSpec::Curve { curve, .. } => curve.transform(t),
            MotionSpec::Spring(_) => t,
            _ => curves::EASE_IN_OUT.transform(t),
        };
        let remaining = 1.0 - eased;
        if remaining.is_finite() {
            remaining
        } else {
            0.0
        }
    }

    /// Start a fresh slide from the beginning. A refused run leaves the clock
    /// where it is, so displacements land at once instead of sticking.
    fn restart(&self) {
        let run = match &self.motion {
            MotionSpec::Spring(spring) => {
                SpringSimulation::try_new(*spring, 0.0, 1.0, 0.0, Tolerance::DEFAULT)
                    .map_err(|error| tracing::warn!(%error, "placement spring refused"))
                    .ok()
                    .map(|simulation| {
                        self.clock
                            .set_value(0.0)
                            .and_then(|()| self.clock.animate_with(simulation))
                    })
            }
            MotionSpec::Curve { duration, .. } => {
                self.clock.set_duration(*duration);
                Some(self.clock.forward_from(0.0))
            }
            _ => {
                self.clock.set_duration(MotionSpec::DEFAULT_DURATION);
                Some(self.clock.forward_from(0.0))
            }
        };
        if let Some(Err(error)) = run {
            tracing::warn!(%error, "placement clock refused a slide; children land at once");
        }
    }
}

/// One child the sliver laid out this pass, at its undisplaced content
/// position.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedChild {
    /// The child's dense slot.
    pub(crate) slot: usize,
    /// The child's logical index, which picks its [`PlacementSlot`].
    pub(crate) logical: usize,
    /// Main-axis layout offset.
    pub(crate) main: f64,
    /// Cross-axis offset.
    pub(crate) cross: f64,
    /// Main-axis extent, for the sliver's placement function.
    pub(crate) extent: f64,
}

/// A sliver's side of a [`Placement`]: the current placement, its pass
/// counter and its subscription to the clock.
#[derive(Default)]
pub(crate) struct PlacementTrack {
    placement: Option<Placement>,
    /// The last generation whose comparison finished: a later generation arms
    /// the next passes.
    applied: Option<u64>,
    /// Layout passes run so far.
    pass: u64,
    handle: Option<LocalRenderInvalidationHandle>,
    listener: Option<RenderSubscription>,
}

impl fmt::Debug for PlacementTrack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlacementTrack")
            .field("placement", &self.placement)
            .field("applied", &self.applied)
            .field("pass", &self.pass)
            .finish_non_exhaustive()
    }
}

impl Clone for PlacementTrack {
    /// A clone shares the placement but is detached: it has no subscription.
    fn clone(&self) -> Self {
        Self {
            placement: self.placement.clone(),
            applied: self.applied,
            pass: self.pass,
            handle: None,
            listener: None,
        }
    }
}

impl PlacementTrack {
    /// Whether a placement is installed.
    pub(crate) fn is_active(&self) -> bool {
        self.placement.is_some()
    }

    /// Install `placement`. A different roster or motion needs layout; the
    /// clock subscription follows the installed placement while attached.
    pub(crate) fn set(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        let unchanged = match (&self.placement, placement) {
            (None, None) => true,
            (Some(current), Some(next)) => current.same_as(next),
            _ => false,
        };
        if unchanged {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.unsubscribe();
        self.placement = placement.cloned();
        self.subscribe();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    pub(crate) fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.unsubscribe();
        self.handle = Some(handle);
        self.subscribe();
    }

    pub(crate) fn detach(&mut self) {
        self.unsubscribe();
        self.handle = None;
    }

    /// Relayout on every tick of the installed clock while attached.
    fn subscribe(&mut self) {
        if let (Some(placement), Some(handle)) = (&self.placement, &self.handle) {
            let mut failure = FirstPanic::new();
            self.listener = RenderSubscription::subscribe(
                || Some(Rc::new(placement.clock.clone())),
                Some(handle),
                flui_rendering::RenderUpdateImpact::LAYOUT,
                &mut failure,
            );
            failure.resume();
        }
    }

    fn unsubscribe(&mut self) {
        if let Some(subscription) = self.listener.take() {
            let mut failure = FirstPanic::new();
            subscription.close(&mut failure);
            failure.resume();
        }
    }

    /// Record where this pass laid `children` out, start a slide when an
    /// armed pass moved one of them or carries an owner's
    /// [`displace`](PlacementSlot::displace), and hand each displaced child to
    /// `position` with its displaced content position `(main, cross)`.
    ///
    /// `settled` says the pass requested no children and corrected no scroll
    /// offset, so the roster change it armed for is fully applied.
    /// `constraints` turn an owner's physical displacement into the sliver's
    /// axes.
    pub(crate) fn place(
        &mut self,
        children: &[PlacedChild],
        settled: bool,
        constraints: &SliverConstraints,
        mut position: impl FnMut(&PlacedChild, f64, f64),
    ) {
        // Saturates rather than wraps: past the last pass no child has a
        // previous one, so children land instead of sliding from a stale spot.
        self.pass = self.pass.saturating_add(1);
        let pass = self.pass;
        let Some(placement) = &self.placement else {
            return;
        };
        let armed = self.applied != Some(placement.generation);
        let remaining = placement.remaining();

        struct ResolvedChild<'a> {
            child: &'a PlacedChild,
            slot: Option<Rc<PlacementSlot>>,
        }
        struct TrackedChild<'a> {
            slot: &'a PlacementSlot,
            previous: Option<Axes>,
            here: Axes,
            pushed: Option<Axes>,
        }

        // Resolve each laid-out child's slot once up front so lazy lookups run
        // at most once per child and never while `band` is borrowed.
        let resolved: SmallVec<[ResolvedChild<'_>; 16]> = children
            .iter()
            .map(|child| ResolvedChild {
                child,
                slot: placement.slot(child.logical),
            })
            .collect();

        // A child's slot, where the previous pass laid it out (when it did),
        // where this pass lays it out, and what its owner pushed it by for
        // this generation. A push for this generation that an unarmed pass
        // sees came after the change was applied: it lands at once.
        let tracked: SmallVec<[TrackedChild<'_>; 16]> = resolved
            .iter()
            .filter_map(|entry| {
                let slot = entry.slot.as_deref()?;
                let previous = slot
                    .last
                    .get()
                    .and_then(|(at, laid)| (laid.checked_add(1) == Some(pass)).then_some(at));
                let here = Axes {
                    main: entry.child.main,
                    cross: entry.child.cross,
                };
                let pushed = match slot.pushed.get() {
                    Some((offset, generation)) if generation == placement.generation => {
                        slot.pushed.set(None);
                        armed.then(|| Axes::of_physical(offset, constraints))
                    }
                    _ => None,
                };
                Some(TrackedChild {
                    slot,
                    previous,
                    here,
                    pushed,
                })
            })
            .collect();
        let moved = armed
            && tracked.iter().any(|item| {
                item.pushed.is_some()
                    || item
                        .previous
                        .is_some_and(|at| at.minus(item.here).or_zero() != Axes::ZERO)
            });

        // A moved pass rebases every continuing child's displacement onto a
        // fresh run; a child new to the band appears where it is laid out;
        // a push adds to either.
        for item in tracked {
            match item.previous {
                Some(at) if moved => {
                    let now = item.slot.from.get().scaled(remaining).or_zero();
                    item.slot.from.set(now.plus(at.minus(item.here).or_zero()));
                }
                Some(_) => {}
                None => item.slot.from.set(Axes::ZERO),
            }
            if let Some(pushed) = item.pushed {
                item.slot
                    .from
                    .set(item.slot.from.get().plus(pushed).or_zero());
            }
            item.slot.last.set(Some((item.here, pass)));
        }
        if moved {
            placement.restart();
        }
        if settled {
            self.applied = Some(placement.generation);
        }

        let remaining = placement.remaining();
        let factor = remaining.max(0.0);
        if let Some(band) = &placement.band {
            let mut band = band.0.borrow_mut();
            band.clear();
            band.extend(resolved.iter().map(|entry| {
                let away = entry
                    .slot
                    .as_deref()
                    .map_or(Axes::ZERO, |s| s.from.get().scaled(factor).or_zero());
                (entry.child.logical, away.to_physical(constraints))
            }));
        }
        if remaining <= 0.0 {
            return;
        }
        for entry in &resolved {
            let away = entry
                .slot
                .as_deref()
                .map_or(Axes::ZERO, |s| s.from.get().scaled(factor).or_zero());
            let (main, cross) = (entry.child.main + away.main, entry.child.cross + away.cross);
            if (main, cross) != (entry.child.main, entry.child.cross) {
                position(entry.child, main, cross);
            }
        }
    }

    /// The content position `child` is shown at, `(main, cross)`: where it is laid out, away by
    /// what is left of its slide.
    pub(crate) fn shown_at(&self, child: &PlacedChild) -> (f64, f64) {
        self.placement
            .as_ref()
            .map_or((child.main, child.cross), |placement| {
                shown_at(placement, child, placement.remaining())
            })
    }
}

/// The content position `child` is shown at with `remaining` of the slide of `placement` ahead.
fn shown_at(placement: &Placement, child: &PlacedChild, remaining: f64) -> (f64, f64) {
    let away = placement.slot(child.logical).map_or(Axes::ZERO, |slot| {
        slot.from.get().scaled(remaining.max(0.0)).or_zero()
    });
    (child.main + away.main, child.cross + away.cross)
}
