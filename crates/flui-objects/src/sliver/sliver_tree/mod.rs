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
//! - **A revision's edits.** A new revision of the same roster names the edits since the
//!   revision the index applied ([`TreeRowDelegate::edits_since`]); each is spliced into the
//!   index in order (`Virtualizer::splice`), so every other row keeps its stored extent and
//!   only the rows an edit inserts are asked. A revision of another roster, one the edit log no
//!   longer reaches, or edits that do not add up to the revision's length reset the index:
//!   every row is asked again.
//! - **An answer** is stored the first time a layout needs it, by the eager pass or by the
//!   walk.
//! - **New dimensions** while the rows read them forget every answer.
//!
//! Nothing else sets the count: not the element's item count, which this object ignores, and
//! not a row the builder fails to build, which ends the band for that layout only.
//!
//! # Where a row lies
//!
//! A row starts where the offset index puts it, less what the blocks above it hide
//! ([`reveal`]), and is set in across the axis by its depth times the indentation, from the
//! right when the cross axis runs right to left. Paint, hit testing and semantics read one
//! record of each row's place and clip ([`SliverParts`]), so a row the clip hides whole takes
//! no tap and is not published. The point of the rows the viewport shows is kept in place
//! across every change above it by [`anchor`].

mod anchor;
mod indentation;
mod reveal;
mod roster;

use std::collections::{BTreeMap, BTreeSet};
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
    parent_data::SliverMultiBoxAdaptorParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderSliver,
    virtualization::{ScrollWindow, Virtualizer},
};

use self::anchor::{Step, TreeAnchor, moved_since, moves};
use self::reveal::{RevealMap, RowPlace};
use super::item_extent::{EAGER_EXTENT_LIMIT, ExtentAnswers, ItemExtentDimensions};
use super::pinned::{PinnedChildren, PinnedPlace};
use super::placement::Placed;
use super::virtualized_band::{
    AuthoredExtents, BandExtents, BandRows, band_geometry, constraints_to_scroll_window,
    estimate_at_the_mean_of_every_answer, walk_virtualizer_band,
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

/// The ranges of rows inserted since the last eager pass and not yet asked, kept in the
/// coordinates of the revision the index applied, so the eager pass asks the rows an edit
/// added without visiting every row.
#[derive(Debug, Default)]
struct Unasked(Vec<Range<usize>>);

impl Unasked {
    /// Every row of a reset index of `len` rows.
    fn all(len: usize) -> Self {
        Self(if len == 0 { Vec::new() } else { vec![0..len] })
    }

    /// The same rows after `edit`, and the rows it inserts.
    fn edit(&mut self, edit: RosterEdit) {
        let removed_end = edit.at + edit.removed;
        let moved = |row: usize| {
            if row >= removed_end {
                row - edit.removed + edit.inserted
            } else {
                row.min(edit.at)
            }
        };
        let mut kept: Vec<Range<usize>> = Vec::with_capacity(self.0.len() + 1);
        for range in self.0.drain(..) {
            // The part before the edit and the part after the rows it removed.
            if range.start < edit.at {
                kept.push(range.start..range.end.min(edit.at));
            }
            if range.end > removed_end {
                kept.push(moved(range.start.max(removed_end))..moved(range.end));
            }
        }
        if edit.inserted > 0 {
            kept.push(edit.at..edit.at + edit.inserted);
        }
        self.0 = kept;
    }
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
}

/// A lazy list of the visible rows of a tree (see the module documentation).
///
/// The element tree builds the children: `SliverAdaptorElement<RenderTreeSliver>` in
/// `flui-view` services the build requests this object emits for the absent rows of its band
/// and evicts the children outside the band it retains.
pub struct RenderTreeSliver {
    /// The revision of the rows the offset index applied: the count's one source.
    rows: Rc<dyn TreeRowDelegate>,
    /// The revision whose edits the index applied.
    applied: RosterRevision,
    indentation: TreeIndentation,
    /// One sample per reveal, at most [`MAX_TREE_REVEALS`].
    reveals: Vec<RevealSample>,
    /// Where the samples are subscribed while the object is attached.
    handle: Option<LocalRenderInvalidationHandle>,
    collection: Option<flui_semantics::SemanticsCollection>,
    collection_label: Option<std::sync::Arc<str>>,

    /// The dimensions the stored answers were asked under; `None` before the first layout.
    dimensions: Option<ItemExtentDimensions>,
    /// The stored answers belong to dimensions since replaced.
    stale: bool,
    /// The offset index: one entry per row of `applied`.
    virtualizer: Virtualizer,
    /// The rows inserted since the last eager pass.
    unasked: Unasked,
    /// Logical → dense-slot map rebuilt on every pass; a field to reuse the allocation.
    logical_to_slot: BTreeMap<usize, usize>,
    /// What changes above the viewport owe it.
    anchor: TreeAnchor,

    /// The rows the last layout shows, and the pinned residents it announces.
    shown: SliverParts,
    warned_unbounded: Option<usize>,
    placed: Vec<Placed>,
    pinned: PinnedChildren,
}

impl RenderTreeSliver {
    /// A tree sliver over the rows of `rows`, set in by `indentation` per level.
    #[must_use]
    pub fn new(rows: Rc<dyn TreeRowDelegate>, indentation: TreeIndentation) -> Self {
        let len = rows.len();
        Self {
            applied: rows.revision(),
            rows,
            indentation,
            reveals: Vec::new(),
            handle: None,
            collection: None,
            collection_label: None,
            dimensions: None,
            stale: false,
            virtualizer: Virtualizer::new(len, FIRST_ESTIMATE),
            unasked: Unasked::all(len),
            logical_to_slot: BTreeMap::new(),
            anchor: TreeAnchor::default(),
            shown: SliverParts::new(),
            warned_unbounded: None,
            placed: Vec::new(),
            pinned: PinnedChildren::default(),
        }
    }

    /// How many rows the revision this object lays out holds.
    #[must_use]
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The revision of the rows this object lays out.
    #[must_use]
    pub fn revision(&self) -> RosterRevision {
        self.applied
    }

    /// Where row `index` starts in the offset index, in logical pixels from the sliver's start,
    /// before any reveal moves it. `None` at or past the row count.
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn row_offset(&self, index: usize) -> Option<f64> {
        (index < self.virtualizer.len()).then(|| self.virtualizer.offset_of(index))
    }

    /// The indentation per level.
    #[must_use]
    pub fn indentation(&self) -> TreeIndentation {
        self.indentation
    }

    /// Hands over the next revision of the rows (see the module documentation). The revision
    /// held already is no change.
    pub fn set_rows(&mut self, rows: Rc<dyn TreeRowDelegate>) -> RenderUpdateImpact {
        if Rc::ptr_eq(&rows, &self.rows) {
            return RenderUpdateImpact::NONE;
        }
        let revision = rows.revision();
        if revision == self.applied {
            // The same revision answers the same: only the handle changes.
            let old = std::mem::replace(&mut self.rows, rows);
            drop(old);
            return RenderUpdateImpact::NONE;
        }
        let applied = match rows.edits_since(self.applied) {
            Some(edits) => self.splice(&edits, rows.len()),
            None => false,
        };
        if !applied {
            self.reset(rows.len());
        }
        self.applied = revision;
        // The old revision's `Drop` is user code: it runs once the object's state is committed.
        let old = std::mem::replace(&mut self.rows, rows);
        drop(old);
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// Splices `edits` into the index in order. False, with the index to be reset, when one
    /// falls past the rows or the result is not `len` rows long.
    fn splice(&mut self, edits: &[RosterEdit], len: usize) -> bool {
        for &edit in edits {
            if self
                .virtualizer
                .splice(edit.at, edit.removed, edit.inserted, (0, 0.0))
                .is_err()
            {
                tracing::error!(
                    ?edit,
                    rows = self.virtualizer.len(),
                    "a roster edit falls past its rows; the tree's offset index is reset"
                );
                return false;
            }
            self.anchor.edit(edit);
            self.unasked.edit(edit);
        }
        if self.virtualizer.len() != len {
            tracing::error!(
                spliced = self.virtualizer.len(),
                rows = len,
                "a roster's edits do not add up to its length; the tree's offset index is reset"
            );
            return false;
        }
        true
    }

    /// Forgets every answer and the point the viewport showed, for `len` rows.
    fn reset(&mut self, len: usize) {
        self.virtualizer.set_count(len);
        self.virtualizer.invalidate_from(0);
        self.unasked = Unasked::all(len);
        self.anchor.forget();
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
            let entry = match reused {
                Some(mut held) => {
                    held.rows = reveal.rows();
                    held.reveal = reveal.clone();
                    held
                }
                None => {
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
            .collect()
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

    /// Declares the accessible member count of the list node. `None` declares an unknown total.
    pub fn set_semantic_set_size(&mut self, count: Option<usize>) -> RenderUpdateImpact {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        let collection = SemanticsCollection::new(SemanticsCollectionKind::List, count);
        if self.collection == Some(collection) {
            return RenderUpdateImpact::NONE;
        }
        self.collection = Some(collection);
        RenderUpdateImpact::SEMANTICS
    }

    /// The logical indices of pinned residents outside the band: each is laid out after the
    /// band where its row lies, adds nothing to the geometry or the anchor, and is announced.
    pub fn set_pinned_indices(&mut self, pinned: &BTreeSet<usize>) -> RenderUpdateImpact {
        self.pinned.set(pinned)
    }

    /// Marks the answers stale when the dimensions changed and the rows read them.
    fn adopt_dimensions(&mut self, dimensions: ItemExtentDimensions) {
        if let Some(previous) = self.dimensions
            && previous != dimensions
            && self.rows.depends_on_dimensions()
        {
            self.stale = true;
        }
        self.dimensions = Some(dimensions);
    }

    /// Asks every row not yet answered when the count is at most the eager limit: the rows the
    /// edits since the last pass inserted, or every row after a reset.
    fn ask_eagerly(
        &mut self,
        answers: &RowAnswers<'_>,
        dimensions: ItemExtentDimensions,
    ) -> flui_rendering::RenderResult<()> {
        let count = self.virtualizer.len();
        if count > EAGER_EXTENT_LIMIT {
            // The walk asks what its band reaches; a smaller count later asks every row left.
            self.unasked = Unasked::default();
            return Ok(());
        }
        if self.virtualizer.measured_count() == count {
            self.unasked = Unasked::default();
            return Ok(());
        }
        let authored = AuthoredExtents::new(answers, dimensions, &[]);
        let ranges = std::mem::take(&mut self.unasked.0);
        for range in &ranges {
            for index in range.start..range.end.min(count) {
                authored.answer(&mut self.virtualizer, index)?;
            }
        }
        if self.virtualizer.measured_count() < count {
            // Rows left unasked by a pass above the limit.
            for index in 0..count {
                authored.answer(&mut self.virtualizer, index)?;
            }
        }
        estimate_at_the_mean_of_every_answer(&mut self.virtualizer);
        Ok(())
    }

    /// Readies the answers, returns the correction owed alone, or walks the band and shows
    /// every row it positions where the reveals put it.
    fn lay_out(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverMultiBoxAdaptorParentData>,
        mut pass: PartsBuilder,
    ) -> flui_rendering::RenderResult<(SliverGeometry, PartsBuilder)> {
        let constraints = *ctx.constraints();
        let scroll = constraints.scroll_offset;
        let dimensions = ItemExtentDimensions::of(&constraints);
        self.adopt_dimensions(dimensions);
        let rows = Rc::clone(&self.rows);
        let answers = RowAnswers(&*rows);
        if std::mem::take(&mut self.stale) {
            self.virtualizer.invalidate_from(0);
            self.unasked = Unasked::all(self.virtualizer.len());
        }
        self.ask_eagerly(&answers, dimensions)?;

        let fractions = self.reveal_fractions();
        let map = RevealMap::new(&fractions, &self.virtualizer);
        let (owed, from) = match self.anchor.prepare(scroll, &map, &self.virtualizer) {
            Step::Alone(correction) => {
                return Ok((SliverGeometry::scroll_offset_correction(correction), pass));
            }
            Step::Walk { owed, from } => (owed, from),
        };

        let frame = RowsFrame {
            rows: &*rows,
            reveals: &fractions,
            indentation: self.indentation,
        };
        let extents = BandExtents::Authored(
            AuthoredExtents::new(&answers, dimensions, &[]).placed_by(&frame),
        );
        let mut item_count = rows.len();
        // The walk measures its own moves in the index's coordinates; the anchor measures them
        // on the rows as laid out instead, below.
        let mut index_moves = 0.0;
        let (_, cache_first, cache_last) = walk_virtualizer_band(
            &mut self.virtualizer,
            &mut self.logical_to_slot,
            &mut item_count,
            &mut index_moves,
            &mut self.warned_unbounded,
            &constraints,
            ctx,
            &extents,
            &mut |logical_i, _dense_count, _box_constraints, ctx| {
                ctx.request_child_build(logical_i)
            },
            &mut self.placed,
        )?;

        let map = RevealMap::new(&fractions, &self.virtualizer);
        let correction = owed + moved_since(from, &map, &self.virtualizer);
        let geometry = band_geometry(&constraints, map.total(&self.virtualizer));
        let geometry = if moves(scroll, correction) {
            geometry.with_scroll_offset_correction(correction)
        } else {
            geometry
        };
        self.anchor
            .walked(scroll, correction, &map, &self.virtualizer);

        for child in &self.placed {
            let place = map.row(&self.virtualizer, child.logical);
            let cross = self.cross_offset(&*rows, child.logical, &constraints);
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

        let row_count = rows.len();
        let virtualizer = &self.virtualizer;
        let indentation = self.indentation;
        self.pinned
            .lay_out(cache_first..cache_last, ctx, &mut pass, |index| {
                (index < row_count).then(|| {
                    let place = map.row(virtualizer, index);
                    let inset = indentation.inset(rows.depth(index), constraints.cross_axis_extent);
                    let cross = if constraints.cross_axis_direction.is_reversed() {
                        0.0
                    } else {
                        inset
                    };
                    PinnedPlace {
                        constraints: constraints.as_box_constraints(
                            place.extent,
                            place.extent,
                            Some((constraints.cross_axis_extent - inset).max(0.0)),
                        ),
                        layout_offset: place.start,
                        paint_offset: grid_child_paint_offset(
                            &constraints,
                            &geometry,
                            place.start,
                            place.extent,
                            cross,
                        ),
                    }
                })
            })?;
        ctx.emit_retain_band(cache_first, cache_last);
        Ok((geometry, pass))
    }

    /// Where row `index` starts across the axis: after its inset, or at the leading edge when
    /// the cross axis runs backward, where the inset is on the far side.
    fn cross_offset(
        &self,
        rows: &dyn TreeRowDelegate,
        index: usize,
        constraints: &SliverConstraints,
    ) -> f64 {
        if constraints.cross_axis_direction.is_reversed() {
            0.0
        } else {
            self.indentation
                .inset(rows.depth(index), constraints.cross_axis_extent)
        }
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
            .field("revision", &self.applied)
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
    /// exact (every row answered), and the correction it owes the viewport.
    fn inspect_layout(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.shown_count());
        out.field(
            "exact",
            &(self.virtualizer.measured_count() == self.virtualizer.len()),
        );
        out.field("pending_correction", &self.anchor.owed())
            .unit(Unit::LogicalPx);
    }

    fn describe_semantics_configuration(
        &self,
        config: &mut flui_semantics::SemanticsConfiguration,
    ) {
        use flui_semantics::{SemanticsCollection, SemanticsCollectionKind};
        config.set_lazy_collection(self.collection.unwrap_or_else(|| {
            SemanticsCollection::new(SemanticsCollectionKind::List, Some(self.rows.len()))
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
