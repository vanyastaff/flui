//! The drag session of a list or grid: what a drag carries, the gap a drop would
//! leave, the per-item records and the state ([`Shared`]) that the list's and the
//! grid's states hold.
//!
//! A "row" here is an item of either: a row of a list, a tile of a grid.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
#[expect(
    clippy::disallowed_types,
    reason = "keys are hashes of the application's item keys"
)]
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationRegistryUpdate, DrivenController,
    MotionSpec,
};

use flui_foundation::TextDirection;
use flui_foundation::ViewKey;
use flui_foundation::geometry::{Axis, Offset, Point, Size};
use flui_interaction::drag::DragView;
use flui_objects::{PlacedBand, Placement, PlacementSlot, SubtreeAnchor};
use flui_painting::styling::Color;
use flui_rendering::pipeline::WeakPipelineCell;
use flui_rendering::traits::TransformMotion;
use smallvec::SmallVec;

use crate::__private::AnchoredBox;
use crate::localization::Directionality;
use crate::scroll::ScrollView;
use crate::{AnimatedBuilder, PhysicalModel, Transform};
use flui_platform::transfer::TransferActions;
use flui_semantics::{Announcer, Urgency};
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::*;
use flui_view::{EventContext, RebuildHandle, WriterSource};

use crate::localization::{Messages, WidgetsMessages};
use crate::{DropTarget, GridView, ListView};

use super::config::{Config, Layout};
use super::reorder::{Reorder, ReorderCause, ReorderPreview};
use super::row::ReorderRow;
use super::steps::{GridShape, ShapeRecorder};

/// What one drag of a row carries: its list, so only that list's rows take
/// it, and the dragged item's key, so a drop finds where the item is now.
pub(super) struct RowPayload {
    pub(super) list: Rc<Shared>,
    pub(super) key: Rc<dyn ViewKey>,
}

/// How long a dragged item's lift takes.
pub(super) const LIFT: Duration = Duration::from_millis(150);
/// How long a row takes to make room, land or go to its new place.
pub(super) const SLIDE: Duration = Duration::from_millis(250);
/// The elevation and scale the default proxy decorator lifts to.
pub(super) const LIFT_ELEVATION: f64 = 6.0;
pub(super) const LIFT_SCALE: f64 = 1.02;

/// One running drag of a row.
pub(super) struct RowDrag {
    pub(super) key: Rc<dyn ViewKey>,
    /// Where a drop now moves the item. For the lead drag a position in the
    /// order the rows are shown in, which keeps a gap there; for any other
    /// the index of the row it is over.
    pub(super) over: Option<usize>,
    /// The lift the proxy decorator reads.
    pub(super) lift: DrivenController,
    /// How far the proxy was from the dragged item's row when the drag
    /// ended, in the window's space: the row lands from there.
    pub(super) landing: Option<Offset<f64>>,
}

/// Where the lead drag shows its item: the rows between `from` and `over`
/// each move one position toward `from`, and the item, painted as a gap,
/// sits at `over`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Gap {
    pub(super) from: usize,
    pub(super) over: usize,
}

impl Gap {
    /// The index of the item shown at position `slot`.
    pub(super) fn item_at(gap: Option<Self>, slot: usize) -> usize {
        match gap {
            Some(Self { from, over }) if slot == over => from,
            Some(Self { from, over }) if from < over && (from..over).contains(&slot) => slot + 1,
            Some(Self { from, over }) if over < from && (over + 1..=from).contains(&slot) => {
                slot - 1
            }
            _ => slot,
        }
    }

    /// The position item `index` is shown at.
    pub(super) fn slot_of(gap: Option<Self>, index: usize) -> usize {
        match gap {
            Some(Self { from, over }) if index == from => over,
            Some(Self { from, over }) if from < over && (from + 1..=over).contains(&index) => {
                index - 1
            }
            Some(Self { from, over }) if over < from && (over..from).contains(&index) => index + 1,
            _ => index,
        }
    }
}

/// How many sparse item records may accumulate during pure viewport scrolling
/// before unmounted records are reclaimed.
const PRUNE_RECORD_THRESHOLD: usize = 64;
/// Grace window (in record allocations) protecting newly built rows before
/// their render objects attach during a pure scroll pass.
const RECENT_RECORD_GRACE: u64 = 32;

/// What the list keeps for one item while the item is mounted or dragged: the
/// record its slides read, and the node its row's content is published in.
/// Both follow the item wherever it is shown.
#[derive(Clone)]
pub(super) struct ItemRecord {
    pub(super) key: Rc<dyn ViewKey>,
    pub(super) slot: Rc<PlacementSlot>,
    pub(super) anchor: SubtreeAnchor,
    pub(super) last_index: Rc<Cell<usize>>,
    born_tick: u64,
}

/// The active items' records by the hash of their keys.
#[expect(
    clippy::disallowed_types,
    reason = "keys are hashes of the application's item keys"
)]
pub(super) type Records = HashMap<u64, SmallVec<[ItemRecord; 1]>>;

/// The record of `key` among `records`.
pub(super) fn record_in(records: &Records, key: &dyn ViewKey) -> Option<ItemRecord> {
    records
        .get(&key.key_hash())?
        .iter()
        .find(|record| record.key.key_eq(key))
        .cloned()
}

/// Where a row rests in the list's drop target.
struct Rest {
    at: Offset<f64>,
    size: Size,
}

impl Rest {
    /// The middle of a gap as large as `gap`, opened at this row's place by an
    /// item whose own place is beyond it, there, or before it, as `place` says
    /// of this row: before the row, which goes on, or after it, which goes back.
    fn gap_middle(&self, gap: Option<Size>, place: Ordering, view: &Config, rtl: bool) -> Offset {
        let Size { width, height } = self.size;
        let middle = Offset::new(width / 2.0, height / 2.0);
        let gap = match (&view.layout, gap) {
            (Layout::List { .. }, Some(gap)) if place != Ordering::Equal => gap,
            // The tiles of a grid are one size, and an item's own place is its gap.
            _ => return self.at + middle,
        };
        let horizontal = view.scroll_direction == Axis::Horizontal;
        let to_the_end = (place == Ordering::Greater) != (horizontal && rtl);
        self.at
            + match (horizontal, to_the_end) {
                (true, false) => Offset::new(gap.width / 2.0, middle.dy),
                (true, true) => Offset::new(width - gap.width / 2.0, middle.dy),
                (false, false) => Offset::new(middle.dx, gap.height / 2.0),
                (false, true) => Offset::new(middle.dx, height - gap.height / 2.0),
            }
    }
}

/// One mounted list or grid, as its rows share it.
pub(super) struct Shared {
    pub(super) view: RefCell<Config>,
    /// How a grid laid its tiles out last; `None` for a list and before a
    /// grid's first layout.
    pub(super) grid: Rc<Cell<Option<GridShape>>>,
    /// The drags of this list's rows that run now, one per dragged item:
    /// two contacts may drag two rows at once, each with its own preview.
    /// The first is the lead, whose item the rows make room for.
    pub(super) drags: RefCell<Vec<RowDrag>>,
    /// The clock every slide of the rows shares: rows making room for a
    /// drag, an item landing, an item a command moved.
    pub(super) clock: RefCell<DrivenController>,
    /// Advances whenever the order the rows are shown in changes; the rows
    /// slide only across a change of it.
    pub(super) generation: Cell<u64>,
    /// The gap the rows were last built with, which their layout has.
    pub(super) laid: Cell<Option<Gap>>,
    /// The rows laid out last, and how far each is from its rest.
    pub(super) band: Rc<PlacedBand>,
    /// The node of the drop target around the rows.
    pub(super) target: SubtreeAnchor,
    /// Sparse records for mounted or actively dragged items.
    pub(super) records: RefCell<Records>,
    pub(super) records_len: Cell<usize>,
    pub(super) record_tick: Cell<u64>,
    pub(super) animation_registry: RefCell<Option<AnimationRegistry>>,
    pub(super) rebuild: RebuildHandle,
    pub(super) writer: WriterSource,
    pub(super) announcer: RefCell<Option<Announcer>>,
    /// The messages the list was last built with, for its announcements.
    pub(super) messages: RefCell<Option<Messages>>,
    /// The render tree the rows lay out in, for the size and place of a
    /// dragged row.
    pub(super) pipeline: RefCell<Option<WeakPipelineCell>>,
}

impl Shared {
    #[track_caller]
    pub(super) fn write(&self, invoke: impl FnOnce(&mut EventContext<'_>)) {
        self.writer.write(invoke);
    }

    pub(super) fn schedule_rebuild(&self) {
        self.rebuild.schedule(flui_view::RebuildReason::StateChange);
    }

    /// The order the rows are shown in changed: they slide on the next
    /// layout.
    pub(super) fn reshown(&self) {
        // The generation names no order: the sliver only compares it with the
        // one its last settled pass saw.
        self.generation.set(self.generation.get().wrapping_add(1));
        self.schedule_rebuild();
    }

    /// The laid-out size of the row published into `anchor`, or `None` when it
    /// is not laid out or a layout pass is running.
    pub(super) fn row_size(&self, anchor: &SubtreeAnchor) -> Option<Size> {
        let id = anchor.get()?;
        let owner = self.pipeline.borrow().as_ref()?.upgrade()?;
        owner.try_with_layout(|owner| owner.box_size(id))?
    }

    /// Where the top-left corner of the node published into `anchor` is
    /// painted in the window, or `None` when it is not laid out.
    pub(super) fn painted_at(&self, anchor: &SubtreeAnchor) -> Option<Offset<f64>> {
        self.painted_in(anchor, None)
    }

    /// The same in the space of the node published into `within`, or in the
    /// window's without one.
    fn painted_in(
        &self,
        anchor: &SubtreeAnchor,
        within: Option<&SubtreeAnchor>,
    ) -> Option<Offset<f64>> {
        let id = anchor.get()?;
        let within = match within {
            Some(within) => Some(within.get()?),
            None => None,
        };
        let owner = self.pipeline.borrow().as_ref()?.upgrade()?;
        owner
            .try_with(|owner| owner.local_to_global(id, Point::new(0.0, 0.0), within))
            .flatten()
            .map(|at| Offset::new(at.x, at.y))
            .filter(|at| at.dx.is_finite() && at.dy.is_finite())
    }

    /// The record of the item keyed `key`, while it is tracked.
    pub(super) fn record(&self, key: &dyn ViewKey) -> Option<ItemRecord> {
        record_in(&self.records.borrow(), key)
    }

    /// The current model index of `key`, probing its last known index first
    /// with no borrow held while `view`'s key closure runs.
    pub(super) fn index_of(&self, view: &Config, key: &dyn ViewKey) -> Option<usize> {
        let record = self.record(key);
        let hint = record.as_ref().map(|r| r.last_index.get());
        let found = view.index_of_near(key, hint);
        if let (Some(record), Some(index)) = (record, found) {
            record.last_index.set(index);
        }
        found
    }

    /// Where the lead drag shows its item now; `None` while no drag is over
    /// a row, which shows every row where the model has it.
    pub(super) fn gap(&self, view: &Config) -> Option<Gap> {
        let (key, over) = {
            let drags = self.drags.borrow();
            let lead = drags.first()?;
            (Rc::clone(&lead.key), lead.over?)
        };
        let from = self.index_of(view, &*key)?;
        // Rows may have left since: past the last place is the last.
        let over = over.min(view.item_count.checked_sub(1)?);
        Some(Gap { from, over })
    }

    /// Whether `key` is the lead drag's item, which its row shows as a gap.
    pub(super) fn is_gap(&self, key: &dyn ViewKey) -> bool {
        self.drags
            .borrow()
            .first()
            .is_some_and(|lead| lead.key.key_eq(key))
    }

    /// A drag of `key` started: any state left from an earlier drag of it is
    /// forgotten, and its lift begins.
    pub(super) fn started(&self, key: &Rc<dyn ViewKey>) {
        let lift = {
            let animation_registry = self.animation_registry.borrow();
            AnimationController::builder(LIFT)
                .debug_label("Reorderable.lift")
                .build_on(animation_registry.as_ref())
        };
        if let Err(error) = lift.controller().forward() {
            tracing::warn!(%error, "a reorderable item's lift did not start; it shows lifted");
            let _ = lift.controller().set_value(1.0);
        }
        let replaced = {
            let mut drags = self.drags.borrow_mut();
            let replaced = drags
                .iter()
                .position(|drag| drag.key.key_eq(&**key))
                .map(|at| drags.remove(at));
            drags.push(RowDrag {
                key: Rc::clone(key),
                over: None,
                lift,
                landing: None,
            });
            replaced
        };
        if let Some(mut replaced) = replaced {
            replaced.lift.dispose();
        }
        // The row becomes the gap the proxy leaves.
        self.schedule_rebuild();
    }

    /// The lift of the drag of `key`; at rest, lifted, when it has none.
    pub(super) fn lift(&self, key: &dyn ViewKey) -> Rc<dyn Animation<f64>> {
        let lift = self
            .drags
            .borrow()
            .iter()
            .find(|drag| drag.key.key_eq(key))
            .map(|drag| drag.lift.controller().clone());
        match lift {
            Some(lift) => Rc::new(lift),
            None => Rc::new(flui_animation::UNIT_END_ANIMATION),
        }
    }

    /// What a drag of the item at `index`, keyed `key`, shows under the
    /// pointer: `proxy` dressed by the decorator.
    pub(super) fn proxy(&self, proxy: BoxedView, index: usize, key: &dyn ViewKey) -> BoxedView {
        let lift = self.lift(key);
        let decorator = self.view.borrow().proxy_decorator.clone();
        match decorator {
            Some(decorator) => decorator(proxy, index, lift),
            None => lifted(proxy, lift),
        }
    }

    /// Run `change` on the state of the drag of `key`, if it runs; the cell
    /// is released before the caller runs app code.
    pub(super) fn with_drag<R>(
        &self,
        key: &dyn ViewKey,
        change: impl FnOnce(&mut RowDrag, bool) -> R,
    ) -> Option<R> {
        let mut drags = self.drags.borrow_mut();
        let at = drags.iter().position(|drag| drag.key.key_eq(key))?;
        Some(change(&mut drags[at], at == 0))
    }

    /// The drag of `key` is over `over` now; the preview hears of each
    /// change, per dragged item, and a change of the lead's moves the gap.
    fn hover(&self, key: &Rc<dyn ViewKey>, over: Option<usize>) {
        let Some((changed, lead)) = self.with_drag(&**key, |drag, lead| {
            (std::mem::replace(&mut drag.over, over) != over, lead)
        }) else {
            return;
        };
        if !changed {
            return;
        }
        if lead {
            self.reshown();
        }
        let view = self.view.borrow().clone();
        let (Some(preview), Some(from)) = (
            view.on_reorder_preview.clone(),
            self.index_of(&view, &**key),
        ) else {
            return;
        };
        self.write(|ctx| preview(ctx, ReorderPreview { from, over }));
    }

    /// The drag of `key` moved to `at` in the list's drop target: whether a
    /// drop there moves its item.
    ///
    /// The place is read among the rows as they rest, not as they are painted
    /// on their way there. The lead drag puts its item at the place whose gap
    /// has its middle nearest the pointer. That is one place for each point,
    /// wherever the gap is now, so the rows that make room send it nowhere
    /// else. Any other drag is over the item of the row there, or over nothing.
    pub(super) fn moved(&self, key: &Rc<dyn ViewKey>, at: Offset<f64>, rtl: bool) -> bool {
        let view = self.view.borrow().clone();
        let laid = self.laid.get();
        let Some(lead) = self.with_drag(&**key, |_, lead| lead) else {
            return false;
        };
        let over = if lead {
            let Some(item) = self.index_of(&view, &**key) else {
                return false;
            };
            let own = Gap::slot_of(laid, item);
            let gap = (self.record(&**key)).and_then(|record| self.row_size(&record.anchor));
            self.rests(&view, laid)
                .map(|(place, rest)| (place, rest.gap_middle(gap, place.cmp(&own), &view, rtl)))
                .map(|(place, middle)| (place, view.along(at - middle).distance_squared()))
                .min_by(|(_, one), (_, other)| one.total_cmp(other))
                .map(|(place, _)| place)
        } else {
            self.rests(&view, laid)
                .find(|(_, rest)| {
                    let from = view.along(at - rest.at);
                    let to =
                        view.along(rest.at + Offset::new(rest.size.width, rest.size.height) - at);
                    from.dx >= 0.0 && from.dy >= 0.0 && to.dx >= 0.0 && to.dy >= 0.0
                })
                .map(|(place, _)| Gap::item_at(laid, place))
        };
        self.hover(key, over);
        over.is_some()
    }

    /// The rows laid out last, each by its place in the order they are laid
    /// out in and where it rests in the list's drop target.
    fn rests<'a>(
        &'a self,
        view: &'a Config,
        laid: Option<Gap>,
    ) -> impl Iterator<Item = (usize, Rest)> + 'a {
        let band = (0..).map_while(|nth| self.band.get(nth));
        band.filter(|&(place, _)| place < view.item_count)
            .filter_map(move |(place, away)| {
                let key = (view.key_of)(Gap::item_at(laid, place));
                let anchor = self.record(&*key)?.anchor;
                let rest = Rest {
                    at: self.painted_in(&anchor, Some(&self.target))? - away,
                    size: self.row_size(&anchor)?,
                };
                Some((place, rest))
            })
    }

    /// The drag of `key` was let go over the list: the item goes where the
    /// drag shows it.
    pub(super) fn dropped(&self, ctx: &mut EventContext<'_>, key: &dyn ViewKey) {
        if let Some(Some(to)) = self.with_drag(key, |drag, _| drag.over) {
            let _ = self.reorder(ctx, key, to, ReorderCause::Drag);
        }
    }

    /// The proxy of the drag of `key` was at `proxy` in the window when the
    /// drag ended: the item's row lands from there. Read before anything the
    /// end changes is laid out, while the row is painted where it was.
    pub(super) fn proxy_ended(&self, key: &dyn ViewKey, proxy: Offset<f64>) {
        let painted = self
            .record(key)
            .and_then(|record| self.painted_at(&record.anchor));
        if let Some(painted) = painted {
            let _ = self.with_drag(key, |drag, _| drag.landing = Some(proxy - painted));
        }
    }

    /// The drag of `key` ended, dropped or not: its row lands from where the
    /// proxy was, the rows close the gap, and the drag is forgotten.
    pub(super) fn ended(&self, key: &Rc<dyn ViewKey>) {
        let preview = self
            .with_drag(&**key, |drag, _| drag.over.is_some())
            .unwrap_or(false);
        let ended = {
            let mut drags = self.drags.borrow_mut();
            drags
                .iter()
                .position(|drag| drag.key.key_eq(&**key))
                .map(|at| drags.remove(at))
        };
        let Some(mut ended) = ended else {
            return;
        };
        ended.lift.dispose();
        self.reshown();
        if let (Some(landing), Some(record)) = (ended.landing, self.record(&**key)) {
            record.slot.displace(landing, self.generation.get());
        }
        // The preview hears that the drag is over no row now.
        let view = self.view.borrow().clone();
        if preview
            && let (Some(callback), Some(from)) = (
                view.on_reorder_preview.clone(),
                self.index_of(&view, &**key),
            )
        {
            self.write(|ctx| callback(ctx, ReorderPreview { from, over: None }));
        }
    }

    /// The drag of `key` left the list: over no row, and the gap closes.
    pub(super) fn left(&self, key: &Rc<dyn ViewKey>) {
        self.hover(key, None);
    }

    /// Move the item keyed `key` to `to`, and announce its new position;
    /// nothing when it is there already.
    pub(super) fn reorder(
        &self,
        ctx: &mut EventContext<'_>,
        key: &dyn ViewKey,
        to: usize,
        cause: ReorderCause,
    ) -> bool {
        let view = self.view.borrow().clone();
        let Some(from) = self.index_of(&view, key) else {
            return false;
        };
        // Rows may have left since: past the last place is the last.
        let to = to.min(view.item_count.saturating_sub(1));
        if from == to {
            return false;
        }
        // Named before the app's model moves the item.
        let label = view.item_label.as_ref().map(|label| label(from));
        let message = {
            let messages = self
                .messages
                .borrow()
                .clone()
                .unwrap_or_else(Messages::detached);
            let (position, count) = (to + 1, view.item_count);
            String::from(match label.as_deref() {
                Some(item) => messages.text(WidgetsMessages::moved_item_to(item, position, count)),
                None => messages.text(WidgetsMessages::moved_to(position, count)),
            })
        };
        // The rows slide to the order the app's rebuild gives them.
        self.reshown();
        (view.on_reorder)(ctx, Reorder { from, to, cause });
        let announcer = self.announcer.borrow().clone();
        if let Some(announcer) = announcer {
            let _ = announcer.announce(message, Urgency::Polite);
        }
        true
    }
}

impl Shared {
    pub(super) fn new(view: &Config, ctx: &dyn LifecycleContext) -> Rc<Self> {
        let clock = AnimationController::builder(SLIDE)
            .debug_label("Reorderable.slide")
            .build_on(None);
        // At rest until the first slide.
        let _ = clock.controller().set_value(1.0);
        Rc::new(Self {
            view: RefCell::new(view.clone()),
            grid: Rc::new(Cell::new(None)),
            drags: RefCell::new(Vec::new()),
            clock: RefCell::new(clock),
            generation: Cell::new(0),
            laid: Cell::new(None),
            band: Rc::new(PlacedBand::new()),
            target: SubtreeAnchor::new(),
            records: RefCell::new(Records::default()),
            records_len: Cell::new(0),
            record_tick: Cell::new(0),
            animation_registry: RefCell::new(None),
            rebuild: ctx.rebuild_handle(),
            writer: ctx.writer_source(),
            announcer: RefCell::new(None),
            messages: RefCell::new(None),
            pipeline: RefCell::new(None),
        })
    }

    /// Take the capabilities the rows' moves use that an ancestor provides.
    pub(super) fn acquire(&self, ctx: &dyn LifecycleContext) {
        *self.announcer.borrow_mut() = ctx.announcer();
        *self.pipeline.borrow_mut() = ctx.pipeline_owner().map(|owner| owner.downgrade());
        let animation_registry = AnimationRegistryScope::maybe_of(ctx);
        let publication = {
            let mut clock = self.clock.borrow_mut();
            let mut drags = self.drags.borrow_mut();
            AnimationRegistryUpdate::prepare(|update| {
                update.rebind_controller(&mut clock, animation_registry.as_ref());
                for drag in drags.iter_mut() {
                    update.rebind_controller(&mut drag.lift, animation_registry.as_ref());
                }
            })
        };
        let rebound = publication.publish();
        // Logged once the cells are released: a subscriber is app code.
        if let Err(error) = rebound {
            tracing::error!(%error, "a reorderable list lost its frame registry");
        }
        *self.animation_registry.borrow_mut() = animation_registry;
    }

    /// Stop every clock: the list leaves the tree.
    pub(super) fn dispose(&self) {
        let drags = std::mem::take(&mut *self.drags.borrow_mut());
        for mut drag in drags {
            drag.lift.dispose();
        }
        self.clock.borrow_mut().dispose();
    }

    /// Return the existing [`ItemRecord`] for `key`, or insert a fresh one on
    /// demand for a visible or laid-out row. When `allow_prune` is set and the
    /// sparse table grew past [`PRUNE_RECORD_THRESHOLD`] during pure scrolling,
    /// unmounted records outside the recent-birth grace window are reclaimed.
    pub(super) fn ensure_record(
        &self,
        key: &Rc<dyn ViewKey>,
        index: usize,
        allow_prune: bool,
    ) -> ItemRecord {
        let hash = key.key_hash();
        if let Some(existing) = self
            .records
            .borrow()
            .get(&hash)
            .and_then(|bucket| bucket.iter().find(|r| r.key.key_eq(&**key)).cloned())
        {
            existing.last_index.set(index);
            return existing;
        }
        let tick = self.record_tick.get().saturating_add(1);
        self.record_tick.set(tick);
        let record = ItemRecord {
            key: Rc::clone(key),
            slot: Rc::new(PlacementSlot::new()),
            anchor: SubtreeAnchor::new(),
            last_index: Rc::new(Cell::new(index)),
            born_tick: tick,
        };
        let len = {
            let mut records = self.records.borrow_mut();
            records.entry(hash).or_default().push(record.clone());
            let len = self.records_len.get() + 1;
            self.records_len.set(len);
            len
        };
        if allow_prune && len >= PRUNE_RECORD_THRESHOLD {
            self.prune_records(Some(tick.saturating_sub(RECENT_RECORD_GRACE)));
        }
        record
    }

    /// Reclaim unmounted records that carry no active drag and no pending
    /// landing push. When `keep_born_since` is `Some(cutoff)`, records minted
    /// at or after `cutoff` are kept so newly built rows are not evicted
    /// before their render objects attach.
    fn prune_records(&self, keep_born_since: Option<u64>) {
        if self.records_len.get() == 0 {
            return;
        }
        let generation = self.generation.get();
        let mut evicted: Vec<ItemRecord> = Vec::new();
        {
            let drags = self.drags.borrow();
            let mut records = self.records.borrow_mut();
            let mut kept_count = 0usize;
            records.retain(|_, bucket| {
                let mut i = 0;
                while i < bucket.len() {
                    let record = &bucket[i];
                    let keep = record.anchor.is_anchored()
                        || record.slot.has_pending_push(generation)
                        || keep_born_since.is_some_and(|cutoff| record.born_tick >= cutoff)
                        || drags.iter().any(|drag| drag.key.key_eq(&*record.key));
                    if keep {
                        kept_count += 1;
                        i += 1;
                    } else {
                        evicted.push(bucket.swap_remove(i));
                    }
                }
                !bucket.is_empty()
            });
            self.records_len.set(kept_count);
        }
        // Dropped once every borrow is released: a key's destructor is app code.
        drop(evicted);
    }

    /// The list or grid of `view`'s rows in its scrollable, as one drop
    /// target around them.
    pub(super) fn build(self: &Rc<Self>, view: &Config, ctx: &dyn BuildContext) -> BoxedView {
        *self.messages.borrow_mut() = Some(Messages::of(ctx));
        let _prev = self.view.replace(view.clone());
        self.prune_records(None);
        let gap = self.gap(view);
        self.laid.set(gap);
        let slot_shared = Rc::clone(self);
        let slot_keys = Rc::clone(&view.key_of);
        let slot_count = view.item_count;
        let slot_memo: RefCell<rustc_hash::FxHashMap<usize, Rc<PlacementSlot>>> =
            RefCell::new(rustc_hash::FxHashMap::default());
        let placement = Placement::from_fn(
            self.clock.borrow().controller().clone(),
            MotionSpec::default().duration(SLIDE),
            move |slot| {
                (slot < slot_count).then(|| {
                    if let Some(cached) = slot_memo.borrow().get(&slot) {
                        return Rc::clone(cached);
                    }
                    let index = Gap::item_at(gap, slot);
                    let key = (slot_keys)(index);
                    let resolved = slot_shared.ensure_record(&key, index, false).slot;
                    let mut memo = slot_memo.borrow_mut();
                    if memo.len() >= PRUNE_RECORD_THRESHOLD {
                        memo.clear();
                    }
                    memo.insert(slot, Rc::clone(&resolved));
                    resolved
                })
            },
            self.generation.get(),
        )
        .band(Rc::clone(&self.band));
        let shared = Rc::clone(self);
        let config = view.clone();
        let rows = config.clone();
        let keys = config.clone();
        let find_shared = Rc::clone(self);
        let grid = Rc::clone(&shared.grid);
        let row = move |slot: usize| {
            (slot < rows.item_count).then(|| {
                let index = Gap::item_at(gap, slot);
                let key = (rows.key_of)(index);
                let record = shared.ensure_record(&key, index, true);
                ReorderRow {
                    index,
                    hidden: shared.is_gap(&*key),
                    anchor: record.anchor,
                    key,
                    list: Rc::clone(&shared),
                }
                .boxed()
            })
        };
        let find = move |key: &dyn ViewKey| {
            find_shared
                .index_of(&keys, key)
                .map(|index| Gap::slot_of(gap, index))
        };
        let scrollable = match &config.layout {
            Layout::List {
                item_extent_estimate,
            } => ListView::builder(config.item_count, *item_extent_estimate, row)
                .scroll_direction(config.scroll_direction)
                .find_index_by_key(find)
                .placement(placement)
                .focusable(true)
                .boxed(),
            Layout::Grid { delegate } => {
                let recorder = ShapeRecorder {
                    inner: Rc::clone(delegate),
                    shape: grid,
                };
                GridView::builder(recorder, config.item_count, row)
                    .scroll_direction(config.scroll_direction)
                    .find_index_by_key(find)
                    .placement(placement)
                    .focusable(true)
                    .boxed()
            }
        };
        let scrollable = AnchoredBox::new(self.target.clone(), scrollable).boxed();
        let rtl = Directionality::maybe_of(ctx) == Some(TextDirection::Rtl);
        let moved = Rc::clone(self);
        let dropped = Rc::clone(self);
        let left = Rc::clone(self);
        DropTarget::bare(
            move |drag: &DragView<'_>, at| {
                let payload = drag.value::<RowPayload>()?;
                (Rc::ptr_eq(&payload.list, &moved) && moved.moved(&payload.key, at.local, rtl))
                    .then_some(TransferActions::MOVE)
            },
            move |_hover| scrollable.clone(),
        )
        .on_drop(move |ctx, drag, _at, _action| {
            if let Some(payload) = drag.value::<RowPayload>()
                && Rc::ptr_eq(&payload.list, &dropped)
            {
                dropped.dropped(ctx, &*payload.key);
            }
        })
        .on_leave(move |drag| {
            if let Some(payload) = drag.value::<RowPayload>()
                && Rc::ptr_eq(&payload.list, &left)
            {
                left.left(&payload.key);
            }
        })
        .boxed()
    }
}

/// The default proxy decorator: `proxy` rises to elevation 6 and grows to
/// 102 % as `lift` runs; its scale states `Moving` while `lift` runs
/// (ADR-0425 §2).
pub(super) fn lifted(proxy: BoxedView, lift: Rc<dyn Animation<f64>>) -> BoxedView {
    let listenable: Rc<dyn flui_foundation::Listenable> = lift.clone();
    AnimatedBuilder::new(listenable, move || {
        let t = lift.value();
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let scale = 1.0 + (LIFT_SCALE - 1.0) * t;
        PhysicalModel::new(Color::TRANSPARENT)
            .elevation(LIFT_ELEVATION * t)
            .child(
                Transform::scale(scale, scale)
                    .alignment(flui_painting::Alignment::CENTER)
                    .motion(TransformMotion::when(lift.is_animating()))
                    .child(proxy.clone()),
            )
    })
    .boxed()
}
