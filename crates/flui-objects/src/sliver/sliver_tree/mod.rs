//! `RenderTreeSliver`: a lazy list of the visible rows of a tree, each set in by its depth,
//! whose expanding and collapsing nodes reveal and hide their rows as one block.
//!
//! The rows come from one revision of a roster ([`TreeRowDelegate`]), the visible nodes in
//! depth-first order, which the widget owning the tree's expansion hands over whole. Their
//! extents are stored in the offset index of `RenderSliverVariedExtentList`, asked as that
//! list asks them: every row not yet asked when the count is at most
//! [`EAGER_EXTENT_LIMIT`](crate::EAGER_EXTENT_LIMIT), and the rows the band reaches above it.
//!
//! # Every writer of the offset index
//!
//! Every one of them is a step of a layout, so the index between two layouts holds the rows as
//! the last layout laid them out, which is what the scroll offset of the next one names.
//!
//! - **A revision's edits.** A hand-over only replaces the revision the object holds. The next
//!   layout asks that revision for the edits since the one the index holds
//!   ([`TreeRowDelegate::edits_since`]) and splices each into the index in order
//!   (`Virtualizer::splice`), so every other row keeps its stored extent and only the rows an
//!   edit inserts are asked. A revision of another roster, one the edit log no longer reaches,
//!   or edits that do not add up to the revision's length reset the index: every row is asked
//!   again, and the revision says where the row at the top of the viewport went
//!   ([`TreeRowDelegate::row_of`]).
//! - **An answer** is stored the first time a layout needs it, by the eager pass or by the
//!   walk.
//! - **New dimensions** while the rows read them forget every answer.
//!
//! Nothing else sets the count: not the element's item count, which this object ignores, and not
//! the walk, which wants a row that has no child and never hears that it has none. A
//! pinned row outside the band is laid out at its own answer, asked once and held beside the
//! index, whose offsets a pin moves none of (ADR-0265 §2).
//!
//! # Where a row lies
//!
//! A row starts where the offset index puts it, less what the blocks above it hide
//! ([`reveal`]), and is set in across the axis by its depth times the indentation, from the
//! right when the cross axis runs right to left. Paint, hit testing and semantics read one
//! record of each row's place and clip ([`SliverParts`]), so a row the clip hides whole takes
//! no tap and is not published.
//!
//! # The row at the top of the viewport stays
//!
//! A layout finds the row its scroll offset names on the rows as the last layout placed them,
//! then applies the revision's edits, the fractions its reveals show now and the answers it
//! asks, and returns how far that row moved as its scroll offset correction (ADR-0417). The
//! shared [`AnswerSettlement`](super::answer_settlement) owns the point, as it does for the
//! varied-extent list; here the rows it measures are the index's rows as the reveals place them
//! ([`reveal::RevealedRows`]).

mod indentation;
mod reveal;
mod roster;

use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use flui_animation::ProxyAnimation;
use flui_foundation::Variable;
use flui_foundation::geometry::{Axis, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::{
    RenderUpdateImpact,
    constraints::{SliverConstraints, SliverGeometry, grid_child_paint_offset},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    lazy::{IndexBand, LazyDemand},
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderSliver,
    virtualization::{ScrollWindow, Virtualizer},
};

use self::reveal::{RevealMap, RevealedRows, RowPlace};
use super::answer_settlement::{AnswerSettlement, Settled};
use super::item_extent::{ExtentAnswers, ItemExtentDimensions};
use super::key_slots::KeySlots;
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::Placed;
use super::virtualized_band::{
    AuthoredExtents, BandExtents, BandRows, WalkedBand, band_geometry,
    constraints_to_scroll_window, walk_virtualizer_band,
};
use crate::animation_sample::AnimationSample;
use crate::shown::{PartsBuilder, SliverParts};

pub use self::indentation::{TreeIndentation, TreeIndentationError};
pub use self::reveal::{MAX_TREE_REVEALS, TreeReveal};
pub use self::roster::{RosterEdit, RosterId, RosterRevision, TreeRowDelegate};

/// The extent a row not yet asked is estimated at before a layout has an answer to adapt to,
/// in logical pixels.
const FIRST_ESTIMATE: f64 = 50.0;

/// A row delegate as the shared walk asks it.
struct RowAnswers<'a>(&'a dyn TreeRowDelegate);

impl ExtentAnswers for RowAnswers<'_> {
    fn extent(&self, index: usize, dimensions: &ItemExtentDimensions) -> f64 {
        self.0.extent(index, dimensions)
    }

    fn refusal(&self) -> (&'static str, &'static str) {
        (
            "RenderTreeSliver",
            "its row delegate answered an extent that is not finite or is negative",
        )
    }
}

/// One reveal as the object holds it: its rows, its animation, and the sample of the
/// animation layout reads.
struct RevealSample {
    rows: Range<usize>,
    reveal: TreeReveal,
    sample: AnimationSample<f64>,
}

/// The fraction a reveal shows is a finite value; anything else keeps the last one admitted.
fn finite_fraction(value: &f64) -> bool {
    value.is_finite()
}

/// Where the rows of one layout lie when not at the index's offsets: set in by their depth and
/// moved by the blocks of its reveals.
struct RowsFrame<'a> {
    rows: &'a dyn TreeRowDelegate,
    reveals: &'a [(Range<usize>, f64)],
    indentation: TreeIndentation,
}

impl BandRows for RowsFrame<'_> {
    fn window(&self, virtualizer: &Virtualizer, constraints: &SliverConstraints) -> ScrollWindow {
        let window = constraints_to_scroll_window(constraints);
        RevealMap::new(self.reveals, virtualizer).index_window(virtualizer, &window)
    }

    fn inset(&self, index: usize, cross_axis_extent: f64) -> f64 {
        self.indentation
            .inset(self.rows.depth(index), cross_axis_extent)
    }

    fn is_hidden(&self, virtualizer: &Virtualizer, index: usize) -> bool {
        if self.reveals.is_empty() {
            return false;
        }
        RevealMap::new(self.reveals, virtualizer)
            .row(virtualizer, index)
            .hidden()
    }

    fn next_visible(&self, virtualizer: &Virtualizer, index: usize, last: usize) -> usize {
        if self.reveals.is_empty() {
            return index.min(last);
        }
        RevealMap::new(self.reveals, virtualizer).next_visible(virtualizer, index, last)
    }

    fn previous_visible(
        &self,
        virtualizer: &Virtualizer,
        index: usize,
        first: usize,
    ) -> Option<usize> {
        if self.reveals.is_empty() {
            return (index > first).then(|| index - 1);
        }
        RevealMap::new(self.reveals, virtualizer).previous_visible(virtualizer, index, first)
    }
}

/// A lazy list of the visible rows of a tree (see the module documentation).
///
/// The element tree builds the children: `SliverAdaptorElement<RenderTreeSliver>` in
/// `flui-view` builds the absent rows of its band, which the object names in its demand,
/// and evicts the children outside the band it retains.
pub struct RenderTreeSliver {
    /// The revision handed over last: the count's one source.
    rows: Rc<dyn TreeRowDelegate>,
    /// The revision whose rows the offset index holds: the one the last layout applied.
    laid: Rc<dyn TreeRowDelegate>,
    /// The revisions a layout moved the index past, released by the next hand-over: a
    /// revision's `Drop` is the application's code, which no layout runs.
    retired: Vec<Rc<dyn TreeRowDelegate>>,
    indentation: TreeIndentation,
    /// One sample per reveal, at most [`MAX_TREE_REVEALS`].
    reveals: Vec<RevealSample>,
    /// The blocks the last layout placed the index's rows under, each with the fraction it
    /// showed then: with the index, the rows as that layout laid them out.
    laid_reveals: Vec<(Range<usize>, f64)>,
    /// Where the samples are subscribed while the object is attached.
    handle: Option<LocalRenderInvalidationHandle>,
    collection: Option<flui_semantics::SemanticsCollection>,
    collection_label: Option<std::sync::Arc<str>>,

    /// The dimensions the stored answers were asked under; `None` before the first layout.
    dimensions: Option<ItemExtentDimensions>,
    /// The offset index: one entry per row of `laid`.
    virtualizer: Virtualizer,
    /// Logical → dense-slot map rebuilt on every pass; a field to reuse the allocation.
    slots: KeySlots<usize>,
    /// What the changes of the rows owe the viewport, and the answers of pinned rows outside
    /// the band.
    settlement: AnswerSettlement,

    /// The rows the last layout shows, and the pinned residents it announces.
    shown: SliverParts,
    warned_unbounded: Option<usize>,
    placed: Vec<Placed>,
    pinned: PinnedChildren<usize>,
    /// The items the last layout keeps built, and the absent ones it wants.
    demand: LazyDemand<usize>,
}

impl RenderTreeSliver {
    /// A tree sliver over the rows of `rows`, set in by `indentation` per level.
    #[must_use]
    pub fn new(rows: Rc<dyn TreeRowDelegate>, indentation: TreeIndentation) -> Self {
        let len = rows.len();
        Self {
            laid: Rc::clone(&rows),
            rows,
            retired: Vec::new(),
            indentation,
            reveals: Vec::new(),
            laid_reveals: Vec::new(),
            handle: None,
            collection: None,
            collection_label: None,
            dimensions: None,
            virtualizer: Virtualizer::new(len, FIRST_ESTIMATE),
            slots: KeySlots::new(),
            settlement: AnswerSettlement::new(),
            shown: SliverParts::new(),
            warned_unbounded: None,
            placed: Vec::new(),
            pinned: PinnedChildren::default(),
            demand: LazyDemand::new(),
        }
    }

    /// How many rows the revision handed over last holds.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Where row `index` of the revision the last layout applied starts in the offset index,
    /// in logical pixels from the sliver's start, before any reveal moves it. `None` at or past
    /// that revision's row count. The keyboard traversal of a tree is to read it, as the
    /// focusable list reads
    /// [`RenderSliverVariedExtentList::reveal_offset`](crate::RenderSliverVariedExtentList::reveal_offset)
    /// (`docs/gaps.md`, "A tree sliver has no keyboard traversal").
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn row_offset(&self, index: usize) -> Option<f64> {
        (index < self.virtualizer.len()).then(|| self.virtualizer.offset_of(index))
    }

    /// Hands over the next revision of the rows, which the next layout applies to the offset
    /// index (see the module documentation). The revision held already is no change.
    pub fn set_rows(&mut self, rows: Rc<dyn TreeRowDelegate>) -> RenderUpdateImpact {
        if Rc::ptr_eq(&rows, &self.rows) {
            return RenderUpdateImpact::NONE;
        }
        let changed = rows.revision() != self.rows.revision();
        // A revision's `Drop` is user code: the replaced one and those the last layout moved
        // past are released once the object's state is committed.
        let old = std::mem::replace(&mut self.rows, rows);
        let retired = std::mem::take(&mut self.retired);
        drop(old);
        drop(retired);
        if changed {
            RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
        } else {
            // The same revision answers the same: only the handle changes.
            RenderUpdateImpact::NONE
        }
    }

    /// Brings the offset index from the revision it holds to `rows`: the edits between the two
    /// spliced in order, or every row asked again when `rows` names no such edits.
    fn apply_revision(&mut self, rows: &Rc<dyn TreeRowDelegate>) {
        if Rc::ptr_eq(rows, &self.laid) {
            return;
        }
        let since = self.laid.revision();
        if rows.revision() != since {
            let edits = rows
                .edits_since(since)
                .filter(|edits| self.add_up(edits, rows.len()));
            match edits {
                Some(edits) => self.splice(&edits),
                None => self.replace(&**rows),
            }
        }
        let old = std::mem::replace(&mut self.laid, Rc::clone(rows));
        self.retired.push(old);
    }

    /// Whether `edits`, applied in order to the rows the index holds, each start within the
    /// rows and leave `len` of them. An edit that names more removed rows than run from its
    /// start removes every one of them.
    fn add_up(&self, edits: &[RosterEdit], len: usize) -> bool {
        let mut rows = self.virtualizer.len();
        for &edit in edits {
            if edit.at > rows {
                tracing::error!(
                    ?edit,
                    rows,
                    "a roster edit falls past its rows; the tree's offset index is reset"
                );
                return false;
            }
            rows = (rows - edit.removed.min(rows - edit.at)).saturating_add(edit.inserted);
        }
        if rows != len {
            tracing::error!(
                spliced = rows,
                rows = len,
                "a roster's edits do not add up to its length; the tree's offset index is reset"
            );
            return false;
        }
        true
    }

    /// Splices `edits`, which [`add_up`](Self::add_up), into the index in order, and moves the
    /// row the viewport shows with each.
    fn splice(&mut self, edits: &[RosterEdit]) {
        // The pinned answers are held by index; an edit moves the rows under them.
        self.settlement.forget_pinned();
        for &edit in edits {
            // The splice's own correction is in the index's coordinates and is not read: the
            // settlement measures the move on the rows as the reveals place them (ADR-0417).
            let spliced = self
                .virtualizer
                .splice(edit.at, edit.removed, edit.inserted, (0, 0.0));
            debug_assert!(spliced.is_ok(), "the edits were checked against the rows");
            self.settlement.edit(edit.at, edit.removed, edit.inserted);
        }
    }

    /// Forgets every answer for the rows of `rows`, which replace the ones the index held, and
    /// moves the row the viewport shows to where `rows` says it went.
    fn replace(&mut self, rows: &dyn TreeRowDelegate) {
        // The delegate is asked before anything changes: its answer is the application's code.
        let laid = &*self.laid;
        // A point on the rows' end, where an edit took every row from the point on, names no
        // row of the roster replaced, so the delegate is not asked for one.
        let followed = self
            .settlement
            .shown_row()
            .map(|row| (row < laid.len()).then(|| rows.row_of(laid, row)).flatten());
        self.virtualizer.set_count(rows.len());
        self.virtualizer.invalidate_from(0);
        self.settlement.forget_pinned();
        if let Some(row) = followed {
            self.settlement.follow(row.filter(|&row| row < rows.len()));
        }
    }

    /// Sets the indentation per level.
    pub fn set_indentation(&mut self, indentation: TreeIndentation) -> RenderUpdateImpact {
        if self.indentation == indentation {
            return RenderUpdateImpact::NONE;
        }
        self.indentation = indentation;
        RenderUpdateImpact::LAYOUT
    }

    /// Replaces the blocks that reveal or hide, each over rows of the revision handed over
    /// with them. The first [`MAX_TREE_REVEALS`] are kept. A reveal whose animation the object
    /// samples already keeps its sample.
    pub fn set_reveals(&mut self, reveals: &[TreeReveal]) -> RenderUpdateImpact {
        if reveals.len() > MAX_TREE_REVEALS {
            tracing::warn!(
                reveals = reveals.len(),
                limit = MAX_TREE_REVEALS,
                "a tree sliver animates at most its limit of blocks; the rest are shown whole"
            );
        }
        let reveals = &reveals[..reveals.len().min(MAX_TREE_REVEALS)];
        if reveals.len() == self.reveals.len()
            && reveals
                .iter()
                .zip(&self.reveals)
                .all(|(new, held)| new.same_as(&held.reveal))
        {
            return RenderUpdateImpact::NONE;
        }
        let mut old = std::mem::take(&mut self.reveals);
        for reveal in reveals {
            let reused = old
                .iter()
                .position(|held| Rc::ptr_eq(held.reveal.progress(), reveal.progress()))
                .map(|at| old.swap_remove(at));
            let entry = if let Some(mut held) = reused {
                held.rows = reveal.rows();
                held.reveal = reveal.clone();
                held
            } else {
                let mut sample = AnimationSample::new(
                    ProxyAnimation::new(Rc::clone(reveal.progress())),
                    1.0,
                    finite_fraction,
                );
                if let Some(handle) = &self.handle {
                    sample.attach(handle, RenderUpdateImpact::LAYOUT);
                }
                RevealSample {
                    rows: reveal.rows(),
                    reveal: reveal.clone(),
                    sample,
                }
            };
            self.reveals.push(entry);
        }
        for mut gone in old {
            gone.sample.detach();
        }
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// The fraction each reveal shows now, by its rows.
    fn reveal_fractions(&self) -> Vec<(Range<usize>, f64)> {
        self.reveals
            .iter()
            .map(|held| (held.rows.clone(), held.sample.get()))
            .collect::<Vec<(Range<usize>, f64)>>()
    }

    /// The element's item count. The rows' revision is the count's one source, so the count is
    /// ignored; a count that differs is logged.
    pub fn set_item_count(&mut self, count: usize) -> RenderUpdateImpact {
        if count != self.rows.len() {
            tracing::debug!(
                count,
                rows = self.rows.len(),
                "a tree sliver's item count differs from its rows; the rows decide"
            );
        }
        RenderUpdateImpact::NONE
    }

    /// Names the collection for assistive technology.
    pub fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> RenderUpdateImpact {
        if self.collection_label.as_ref() == label {
            return RenderUpdateImpact::NONE;
        }
        self.collection_label = label.cloned();
        RenderUpdateImpact::SEMANTICS
    }

    /// Declares the accessible member count of the tree node. `None` declares an unknown total.
    pub fn set_semantic_set_size(&mut self, count: Option<usize>) -> RenderUpdateImpact {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        let collection = SemanticsCollection::new(SemanticsCollectionKind::Tree, count);
        if self.collection == Some(collection) {
            return RenderUpdateImpact::NONE;
        }
        self.collection = Some(collection);
        RenderUpdateImpact::SEMANTICS
    }

    /// The indices of the pinned residents outside the band, ascending: each is laid out after the
    /// band where its row lies, adds nothing to the geometry or the anchor, and is announced.
    pub fn set_pinned(&mut self, indices: &[usize]) -> RenderUpdateImpact {
        self.pinned.set(indices)
    }

    /// What the last layout asked of the host that builds this sliver's children. It is the
    /// host's to read: a second reader takes the host's keys, and the next layout names them
    /// again.
    pub fn demand_mut(&mut self) -> &mut LazyDemand<usize> {
        &mut self.demand
    }

    /// What the last layout asked of the host, to read: the region it keeps.
    #[must_use]
    pub const fn demand(&self) -> &LazyDemand<usize> {
        &self.demand
    }

    /// Marks the answers stale when the dimensions changed and `rows` read them.
    fn adopt_dimensions(&mut self, dimensions: ItemExtentDimensions, rows: &dyn TreeRowDelegate) {
        if let Some(previous) = self.dimensions
            && previous != dimensions
            && rows.depends_on_dimensions()
        {
            self.settlement.invalidate();
        }
        self.dimensions = Some(dimensions);
    }

    /// Finds the row the scroll offset names, applies what changed since the last layout,
    /// returns the correction that owes alone, or walks the band and shows every row it
    /// positions where the reveals put it.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let dimensions = ItemExtentDimensions::of(&constraints);
        let rows = Rc::clone(&self.rows);

        // The scroll offset is a place in the rows as the last layout laid them out, so the
        // point is taken on those before anything below changes them. It stays with the
        // settlement until this layout returns: a refusal or a panic below leaves it for the
        // next layout, which measures everything that moved it while its offset names the
        // same row.
        let before = RevealMap::new(&self.laid_reveals, &self.virtualizer);
        self.settlement.begin(
            &RevealedRows {
                map: &before,
                virtualizer: &self.virtualizer,
            },
            constraints.scroll_offset,
        );
        // The fractions belong to the rows as they were: the index changes from here on, and a
        // layout that returns records its own.
        self.laid_reveals.clear();
        self.apply_revision(&rows);
        self.adopt_dimensions(dimensions, &*rows);
        let answers = RowAnswers(&*rows);
        self.settlement
            .ask(&mut self.virtualizer, &answers, dimensions)?;

        let fractions = self.reveal_fractions();
        let map = RevealMap::new(&fractions, &self.virtualizer);
        let settled = self.settlement.settle(
            &RevealedRows {
                map: &map,
                virtualizer: &self.virtualizer,
            },
            constraints.scroll_offset,
        );
        if let Settled::Alone(correction) = settled {
            self.laid_reveals = fractions;
            return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
        }

        let frame = RowsFrame {
            rows: &*rows,
            reveals: &fractions,
            indentation: self.indentation,
        };
        let extents = BandExtents::Authored(
            AuthoredExtents::new(&answers, dimensions, self.settlement.held()).placed_by(&frame),
        );
        let mut item_count = rows.len();
        // The walk measures its own moves in the index's coordinates; the settlement measures
        // them on the rows as laid out instead, below.
        let mut index_moves = 0.0;
        let mut demand = ctx.demand_pass(&mut self.demand);
        let WalkedBand { band, shown, .. } = walk_virtualizer_band(
            &mut self.virtualizer,
            &mut self.slots,
            &mut item_count,
            &mut index_moves,
            &mut self.warned_unbounded,
            &constraints,
            ctx,
            &extents,
            &mut |index| demand.want(index),
            &mut self.placed,
        )?;

        let map = RevealMap::new(&fractions, &self.virtualizer);
        let indentation = self.indentation;
        let geometry = band_geometry(&constraints, map.total(&self.virtualizer));
        for child in &self.placed {
            let place = map.row(&self.virtualizer, child.logical);
            let cross = cross_offset(indentation, &*rows, child.logical, &constraints);
            if let Some(data) = ctx.child_parent_data_mut(child.slot) {
                data.layout_offset = place.start;
            }
            ctx.position_child(
                child.slot,
                grid_child_paint_offset(&constraints, &geometry, place.start, place.extent, cross),
            );
            if place.hidden() {
                continue;
            }
            pass.show(child.slot, clip_rect(&constraints, &geometry, &place));
        }

        // A pinned row outside the band is laid out at its own extent, asked once and held
        // beside the index, never at the estimate (ADR-0265 §2).
        let outside_band = self
            .pinned
            .keys()
            .iter()
            .copied()
            .filter(|index| !band.contains(index));
        self.settlement
            .ask_pinned(&self.virtualizer, &answers, &dimensions, outside_band)?;
        let row_count = rows.len();
        let virtualizer = &self.virtualizer;
        let settlement = &self.settlement;
        self.pinned.lay_out(band.clone(), ctx, &mut pass, |index| {
            (index < row_count).then(|| {
                let place = map.row(virtualizer, index);
                let extent = settlement.pinned_extent(virtualizer, index);
                let inset = indentation.inset(rows.depth(index), constraints.cross_axis_extent);
                let cross = if constraints.cross_axis_direction.is_reversed() {
                    0.0
                } else {
                    inset
                };
                PinnedPlace {
                    constraints: constraints.as_box_constraints(
                        extent,
                        extent,
                        Some((constraints.cross_axis_extent - inset).max(0.0)),
                    ),
                    layout_offset: place.start,
                    paint_offset: grid_child_paint_offset(
                        &constraints,
                        &geometry,
                        place.start,
                        extent,
                        cross,
                    ),
                }
            })
        })?;
        ctx.retain(demand, IndexBand::new(band).showing(shown));

        // Nothing fails past this point. What the walk's answers moved the shown row leaves on
        // the geometry, and the viewport lays the rows out again at the corrected offset.
        let moved = self.settlement.moved(&RevealedRows {
            map: &map,
            virtualizer: &self.virtualizer,
        });
        self.settlement.close();
        self.laid_reveals = fractions;
        let geometry = if moved == 0.0 {
            geometry
        } else {
            geometry.with_scroll_offset_correction(moved)
        };
        Ok((geometry, pass))
    }
}

/// Where row `index` starts across the axis: after its inset, or at the leading edge when the
/// cross axis runs backward, where the inset is on the far side.
fn cross_offset(
    indentation: TreeIndentation,
    rows: &dyn TreeRowDelegate,
    index: usize,
    constraints: &SliverConstraints,
) -> f64 {
    if constraints.cross_axis_direction.is_reversed() {
        0.0
    } else {
        indentation.inset(rows.depth(index), constraints.cross_axis_extent)
    }
}

/// The clip of a row in the sliver's paint coordinates, when the blocks holding it clip it.
fn clip_rect(
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    place: &RowPlace,
) -> Option<Rect> {
    let (from, to) = place.clip?;
    let to = to.max(from);
    let origin = grid_child_paint_offset(constraints, geometry, from, to - from, 0.0);
    Some(match constraints.axis() {
        Axis::Vertical => Rect::from_ltwh(
            origin.dx,
            origin.dy,
            constraints.cross_axis_extent,
            to - from,
        ),
        Axis::Horizontal => Rect::from_ltwh(
            origin.dx,
            origin.dy,
            to - from,
            constraints.cross_axis_extent,
        ),
    })
}

impl fmt::Debug for RenderTreeSliver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderTreeSliver")
            .field("rows", &self.rows.len())
            .field("revision", &self.laid.revision())
            .field("reveals", &self.reveals.len())
            .field("shown", &self.shown.shown_count())
            .finish_non_exhaustive()
    }
}

impl Inspect for RenderTreeSliver {
    fn kind(&self) -> &'static str {
        "RenderTreeSliver"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("rows", &self.rows.len());
        out.field("indentation", &self.indentation.per_level())
            .unit(Unit::LogicalPx);
        out.field("reveals", &self.reveals.len());
    }
}

impl RenderSliver for RenderTreeSliver {
    type Arity = Variable;
    type ParentData = SliverMultiBoxAdaptorParentData;

    /// What the last layout shows, the number of rows it shows, whether its scroll extent is
    /// exact (every row answered), and the correction a layout that did not return left owed.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        out.field(
            "exact",
            &(self.virtualizer.measured_count() == self.virtualizer.len()),
        );
        let fractions = self.reveal_fractions();
        let map = RevealMap::new(&fractions, &self.virtualizer);
        let owed = self.settlement.moved(&RevealedRows {
            map: &map,
            virtualizer: &self.virtualizer,
        });
        out.field("pending_correction", &owed).unit(Unit::LogicalPx);
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        config.set_lazy_collection(self.collection.unwrap_or_else(|| {
            SemanticsCollection::new(SemanticsCollectionKind::Tree, Some(self.rows.len()))
        }));
        if let Some(label) = &self.collection_label {
            config.set_label(label.as_ref());
        }
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        let pass = self.shown.begin(&constraints);
        let laid_out = self.lay_out(ctx, pass);
        self.shown.commit(laid_out)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.shown.paint(ctx);
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        for held in &mut self.reveals {
            held.sample.attach(&handle, RenderUpdateImpact::LAYOUT);
        }
        self.handle = Some(handle);
    }

    fn detach(&mut self) {
        for held in &mut self.reveals {
            held.sample.detach();
        }
        self.handle = None;
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Variable, Self::ParentData>) -> bool {
        self.shown.hit_test(ctx)
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.shown.publishes(child_slot)
    }

    fn describe_approximate_paint_clip(&self, child_slot: usize, _size: Size) -> Option<Rect> {
        self.shown.clip_of(child_slot)
    }
}
