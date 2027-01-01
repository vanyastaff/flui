//! A render object's dirty and boundary flags.
//!
//! Each render object tracks, in one `u32` bitset:
//! - what it needs: layout, paint, an update of its own layers;
//! - what it is: a relayout boundary, a repaint boundary;
//! - what the pipeline propagates and remembers between passes.
//!
//! [`RenderFlagsCell`] holds the set behind `&self`. It is a `Cell`, not an
//! atomic: the render tree is `!Send + !Sync` and one thread runs every
//! pipeline pass (ADR-0323 §1), so a flag needs interior mutability and no
//! ordering. A mark from another thread reaches the tree through
//! `RenderInvalidationHandle`'s queue, never through these bits.
//!
//! ```rust
//! use flui_rendering::storage::{RenderFlags, RenderFlagsCell};
//!
//! let flags = RenderFlagsCell::empty();
//! flags.mark_needs_layout();
//! assert!(flags.needs_layout());
//! flags.remove(RenderFlags::NEEDS_LAYOUT);
//! assert!(!flags.contains(RenderFlags::NEEDS_LAYOUT));
//! ```

use std::{cell::Cell, fmt};

use bitflags::bitflags;

bitflags! {
    /// Per-render-node state flags stored in a compact bitset.
    ///
    /// These flags track the dirty state of a render object and its properties.
    /// A node holds its set in a [`RenderFlagsCell`].
    ///
    /// # Flag Categories
    ///
    /// ## Dirty Flags (require processing)
    /// - `NEEDS_LAYOUT` - Layout recomputation required
    /// - `NEEDS_PAINT` - Painting pass required
    ///
    /// ## Boundary Flags (optimization)
    /// - `IS_RELAYOUT_BOUNDARY` - Layout change isolation boundary
    /// - `IS_REPAINT_BOUNDARY` - Paint change isolation boundary
    ///
    /// # Memory Layout
    ///
    /// Stored as a single `u32` (4 bytes) with bit positions:
    /// ```text
    /// Bit 0: NEEDS_LAYOUT
    /// Bit 1: NEEDS_PAINT
    /// Bit 2: unused
    /// Bit 3: IS_RELAYOUT_BOUNDARY
    /// Bit 4: IS_REPAINT_BOUNDARY
    /// Bits 5-9: unused
    /// Bit 10: WAS_REPAINT_BOUNDARY
    /// Bit 11: unused
    /// Bit 12: GEOMETRY_DEGRADED
    /// Bit 13: NEEDS_COMPOSITED_LAYER_UPDATE
    /// Bit 14: LAID_OUT_SINCE_PAINT
    /// Bit 15: PAINT_CHANGED
    /// Bit 16: CHILDREN_STAY_IN_SIZE
    /// Bit 17: LAYOUT_UNSETTLED
    /// Bit 18: LAYOUT_UNCOMMITTED
    /// Bit 19: PLACED_UNDER_TRANSFORM
    /// Bit 20: LAYOUT_PROVISIONAL
    /// Bit 21: HOLDS_UNBUILT
    /// Bit 22: LINE_READ
    /// Bit 23: SIZED_AGAIN
    /// Bit 24: ANSWER_TAKEN
    /// Bit 25: HIT_TEST_STAYS_IN_SIZE
    /// Bits 26-31: Reserved for future use
    /// ```
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct RenderFlags: u32 {
        // ===== Dirty Flags (Processing Required) =====

        /// Layout recomputation required.
        ///
        /// Set when:
        /// - Constraints change
        /// - Children added/removed
        /// - Properties affecting layout change
        const NEEDS_LAYOUT = 1 << 0;

        /// Painting pass required.
        ///
        /// Set when:
        /// - Visual properties change (color, opacity, etc.)
        /// - Layout changes (implies paint)
        /// - Decoration changes
        const NEEDS_PAINT = 1 << 1;


        // ===== Boundary Flags (Optimization) =====

        /// Layout change isolation boundary.
        ///
        /// When set, layout changes don't propagate to parent.
        /// This creates a relayout boundary that limits the scope
        /// of layout computation.
        const IS_RELAYOUT_BOUNDARY = 1 << 3;

        /// Paint change isolation boundary.
        ///
        /// When set, creates a compositing layer that can be
        /// cached and reused. Paint changes below this boundary
        /// don't require repainting ancestors.
        const IS_REPAINT_BOUNDARY = 1 << 4;


        /// Previous frame's `IS_REPAINT_BOUNDARY` value.
        ///
        /// Written by the paint phase (`PipelineOwner::enter_node`)
        /// when a node is painted. With `IS_REPAINT_BOUNDARY` it says that the
        /// node holds output of its own to repaint or patch, which a boundary
        /// not painted yet does not.
        ///
        /// It lives here rather than on the `RenderObject<P>` trait surface so
        /// the paint phase can flip it through `&self` without borrowing the
        /// render object mutably.
        const WAS_REPAINT_BOUNDARY = 1 << 10;

        /// The geometry this node last committed came from a pass that read a
        /// stand-in: a descendant's layout failed and its caller continued on
        /// a substitute, or a poisoned descendant served one.
        ///
        /// Sticky across frames, because the geometry is: a later pass that
        /// serves this node's cached geometry (clean, same constraints) never
        /// walks the broken descendant and would otherwise look healthy. It is
        /// cleared the first time the node completes a pass in which nothing
        /// below it degraded, a leaf's pass included. A relayout root whose
        /// walk recovers healthy marks its parent's layout when the parent
        /// carries the flag, so a recovery below a relayout boundary reaches
        /// the degraded nodes above it in the same frame.
        const GEOMETRY_DEGRADED = 1 << 12;

        /// This node's own composited-layer properties changed, but nothing it
        /// painted did.
        ///
        /// Set when a property that lands ONLY on a layer this node pushes
        /// changes — an opacity's alpha, a transform's matrix — so the frame
        /// can rebuild that layer and replay the rest of the enclosing
        /// boundary's retained output instead of repainting the subtree.
        ///
        /// Distinct from [`Self::NEEDS_PAINT`] and deliberately weaker: a node
        /// carrying this flag is NOT dirty for paint, and the enclosing
        /// boundary it enqueues is not either. Paint always wins — see
        /// `Scheduler::commit_needs_composited_layer_update`, which refuses to
        /// set this on a node already needing paint.
        const NEEDS_COMPOSITED_LAYER_UPDATE = 1 << 13;

        /// The node laid out since its last paint.
        ///
        /// Layout marks paint on its dirty root and on each repaint boundary
        /// it lays out, not on every node, so a node inside a boundary can
        /// change what it paints with [`Self::NEEDS_PAINT`] clear. Set by the
        /// layout walk on every node it lays out rather than serves from its
        /// cache, and taken by the paint walk on every node it reaches: the
        /// paint of a node carrying it, and of its descendants, which it may
        /// have moved, is not clean, so it keeps a chunk only when its run
        /// draws as the previous one (ADR-0304 §2).
        const LAID_OUT_SINCE_PAINT = 1 << 14;

        /// The node itself was marked for paint since its last paint.
        ///
        /// [`Self::NEEDS_PAINT`] is also set on every ancestor a mark walks
        /// up through; this one only on the node the mark names, whose own
        /// paint changed and with it, perhaps, where it paints its children.
        /// Taken by the paint walk on every node it reaches: the paint of a
        /// descendant of a node carrying it is not clean, so it keeps a chunk
        /// only when its run draws as the previous one (ADR-0304 §2).
        const PAINT_CHANGED = 1 << 15;

        /// Every child of this node that its last layout did not leave out was laid out by it and is hit
        /// only inside its own laid-out size (`RenderBox::HIT_TEST_STAYS_IN_SIZE`).
        ///
        /// Written by the layout walk when it commits the node's placement of
        /// its children, and read by the hit-test walk, which lends a node
        /// carrying it its children's laid-out rects (ADR-0440). It describes
        /// the last layout, so it holds only while the node is not marked for
        /// layout.
        const CHILDREN_STAY_IN_SIZE = 1 << 16;

        /// The node's last layout pass kept [`Self::NEEDS_LAYOUT`] set because a
        /// direct child failed with an open retriable error.
        ///
        /// Paint skips the node while [`Self::NEEDS_LAYOUT`] remains set from
        /// that pass, whereas a settled node marked `mark_needs_layout` between
        /// frames keeps its last painted frame live for hit testing until the
        /// next layout runs (ADR-0424 §3). Set only when a layout pass leaves
        /// [`Self::NEEDS_LAYOUT`] on for retry, and cleared by
        /// [`RenderFlagsCell::clear_needs_layout`] when a pass succeeds or
        /// every failing direct child poisons.
        const LAYOUT_UNSETTLED = 1 << 17;

        /// A layout of this node started and has not committed: it is running,
        /// or it failed.
        ///
        /// The constraints and geometry the node holds are then those of an
        /// older layout and no longer describe what is below, where a
        /// descendant may have committed under the constraints of the failed
        /// one. So the walk does not serve them as a cached layout, even under
        /// the same constraints and with [`Self::NEEDS_LAYOUT`] clear, which it
        /// is when a clean node fails under changed constraints and when a
        /// node poisons. Raised at the start, so no error or unwind can skip it.
        const LAYOUT_UNCOMMITTED = 1 << 18;

        /// The parent placed this node under a transform beside its offset
        /// (`LayoutContext::place_child_under`), which the tree keeps for it.
        ///
        /// Written with that transform when the parent's layout commits, and
        /// tested by every reader of the placement before it asks the tree.
        const PLACED_UNDER_TRANSFORM = 1 << 19;

        /// The last layout this node committed holds, in it or below it, a layout builder whose
        /// child was not built yet (`LayoutContext::note_provisional_layout`).
        ///
        /// Its viewport publishes no range over such a pass, and learns of it from the pass alone. So
        /// the geometry is not served in place of a layout while the flag stands: a viewport laid out
        /// again before the builder ran would publish the range of an empty builder. The first layout
        /// with the child built clears it, on every node that carries it: a relayout boundary, where
        /// the mark of the build stops, carries [`Self::HOLDS_UNBUILT`] in its place.
        const LAYOUT_PROVISIONAL = 1 << 20;

        /// The last layout this relayout boundary committed holds a layout builder whose child was
        /// not built yet, and [`Self::LAYOUT_PROVISIONAL`] ends here.
        ///
        /// The size of the box waits for nothing, so the box is served and no node above it hears
        /// of the builder. Its baseline may move with the build all the same: a parent that reads
        /// it takes part in the provisional pass, and is laid out again once the box is
        /// (`ReadLine::Unbuilt`). The first layout with the child built clears it.
        const HOLDS_UNBUILT = 1 << 21;
        /// A layout above this node took a line from it or through it, so the layout
        /// rests on more than the size of the node. Stays for the life of the node: a reader that
        /// ceased to read costs one layout of it for each change below.
        const LINE_READ = 1 << 22;

        /// An intrinsic or a dry question came to this node, by a layout above it or from outside. A kept
        /// answer says so too, but one over a child that refused a dry layout is used and not kept, and a
        /// layout that is given a kept one does not come to the nodes below.
        /// Stays for the life of the node, as [`Self::LINE_READ`].
        const ANSWER_TAKEN = 1 << 24;

        /// The last layout of the parent laid this node out more than once. The node holds the last
        /// answer alone, so the parent may rest on a size nobody can compare with.
        /// A box below it that changed may keep its size in the room of the last layout and have another
        /// in that of the first, so no layout ends below this node either.
        ///
        /// Written by the parent when its layout commits.
        const SIZED_AGAIN = 1 << 23;

        /// Cached `RenderObject::hit_test_stays_in_size()` answer, set once at
        /// node construction so hit-test AABB rejection avoids a virtual call.
        const HIT_TEST_STAYS_IN_SIZE = 1 << 25;
    }
}

impl RenderFlags {
    /// Returns all dirty flags (flags requiring processing).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlags;
    ///
    /// let dirty = RenderFlags::dirty_flags();
    /// assert!(dirty.contains(RenderFlags::NEEDS_LAYOUT));
    /// assert!(dirty.contains(RenderFlags::NEEDS_PAINT));
    /// ```
    #[must_use]
    pub const fn dirty_flags() -> Self {
        Self::NEEDS_LAYOUT.union(Self::NEEDS_PAINT)
    }

    /// Returns whether any dirty flags are set.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlags;
    ///
    /// let clean = RenderFlags::empty();
    /// assert!(!clean.is_dirty());
    ///
    /// let dirty = RenderFlags::NEEDS_LAYOUT;
    /// assert!(dirty.is_dirty());
    /// ```
    #[inline]
    #[must_use]
    pub const fn is_dirty(self) -> bool {
        self.intersects(Self::dirty_flags())
    }

    /// Returns whether the node is clean (no dirty flags).
    #[inline]
    #[must_use]
    pub const fn is_clean(self) -> bool {
        !self.is_dirty()
    }
}

impl Default for RenderFlags {
    fn default() -> Self {
        Self::empty()
    }
}

impl fmt::Display for RenderFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "RenderFlags(empty)");
        }

        let mut flags = Vec::new();
        if self.contains(Self::NEEDS_LAYOUT) {
            flags.push("NEEDS_LAYOUT");
        }
        if self.contains(Self::NEEDS_COMPOSITED_LAYER_UPDATE) {
            flags.push("NEEDS_COMPOSITED_LAYER_UPDATE");
        }
        if self.contains(Self::NEEDS_PAINT) {
            flags.push("NEEDS_PAINT");
        }
        if self.contains(Self::IS_RELAYOUT_BOUNDARY) {
            flags.push("IS_RELAYOUT_BOUNDARY");
        }
        if self.contains(Self::IS_REPAINT_BOUNDARY) {
            flags.push("IS_REPAINT_BOUNDARY");
        }
        if self.contains(Self::WAS_REPAINT_BOUNDARY) {
            flags.push("WAS_REPAINT_BOUNDARY");
        }

        write!(f, "RenderFlags({})", flags.join(" | "))
    }
}

// ============================================================================
// RENDER FLAGS CELL
// ============================================================================

/// A [`RenderFlags`] set that a render node changes through `&self`.
///
/// A `Cell`: the tree is owned by one thread, so no operation needs to be
/// atomic (see the module docs).
#[derive(Debug)]
pub struct RenderFlagsCell {
    bits: Cell<RenderFlags>,
}

impl RenderFlagsCell {
    /// Creates a flag set holding `flags`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::new(RenderFlags::NEEDS_LAYOUT | RenderFlags::NEEDS_PAINT);
    /// assert!(flags.needs_layout());
    /// ```
    #[must_use]
    pub const fn new(flags: RenderFlags) -> Self {
        Self {
            bits: Cell::new(flags),
        }
    }

    /// Creates an empty flag set.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// assert!(flags.is_clean());
    /// ```
    #[must_use]
    pub const fn empty() -> Self {
        Self::new(RenderFlags::empty())
    }

    // ========================================================================
    // LOW-LEVEL OPERATIONS
    // ========================================================================

    /// The current flags.
    ///
    /// Uses `Acquire` ordering to observe prior mutations.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::new(RenderFlags::NEEDS_LAYOUT);
    /// let current = flags.load();
    /// assert!(current.contains(RenderFlags::NEEDS_LAYOUT));
    /// ```
    #[inline]
    pub fn load(&self) -> RenderFlags {
        self.bits.get()
    }

    /// Replaces the whole set.
    ///
    /// Uses `Release` ordering to publish the new state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.store(RenderFlags::NEEDS_LAYOUT | RenderFlags::NEEDS_PAINT);
    /// assert!(flags.needs_layout());
    /// assert!(flags.needs_paint());
    /// ```
    #[inline]
    pub fn store(&self, flags: RenderFlags) {
        self.bits.set(flags);
    }

    /// Clears `flag` and answers whether it was set.
    #[inline]
    fn take(&self, flag: RenderFlags) -> bool {
        let bits = self.bits.get();
        self.bits.set(bits.difference(flag));
        bits.contains(flag)
    }

    /// Checks if the specified flag is set.
    ///
    /// # Performance
    ///
    /// This is an extremely fast operation (~1ns) suitable for hot paths.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::new(RenderFlags::NEEDS_LAYOUT);
    /// assert!(flags.contains(RenderFlags::NEEDS_LAYOUT));
    /// assert!(!flags.contains(RenderFlags::NEEDS_PAINT));
    /// ```
    #[inline]
    pub fn contains(&self, flag: RenderFlags) -> bool {
        self.load().contains(flag)
    }

    /// Sets a single flag.
    ///
    /// Uses `AcqRel` ordering for read-modify-write correctness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.set(RenderFlags::NEEDS_LAYOUT);
    /// assert!(flags.contains(RenderFlags::NEEDS_LAYOUT));
    /// ```
    #[inline]
    pub fn set(&self, flag: RenderFlags) {
        self.bits.set(self.bits.get() | flag);
    }

    /// Removes a single flag.
    ///
    /// Uses `AcqRel` ordering for read-modify-write correctness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::new(RenderFlags::NEEDS_LAYOUT);
    /// flags.remove(RenderFlags::NEEDS_LAYOUT);
    /// assert!(!flags.contains(RenderFlags::NEEDS_LAYOUT));
    /// ```
    #[inline]
    pub fn remove(&self, flag: RenderFlags) {
        self.bits.set(self.bits.get().difference(flag));
    }

    /// Toggles a flag.
    ///
    /// Uses `AcqRel` ordering for read-modify-write correctness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.toggle(RenderFlags::NEEDS_LAYOUT);
    /// assert!(flags.contains(RenderFlags::NEEDS_LAYOUT));
    /// flags.toggle(RenderFlags::NEEDS_LAYOUT);
    /// assert!(!flags.contains(RenderFlags::NEEDS_LAYOUT));
    /// ```
    #[inline]
    pub fn toggle(&self, flag: RenderFlags) {
        self.bits.set(self.bits.get() ^ flag);
    }

    /// Inserts several flags.
    ///
    /// Uses `AcqRel` ordering for read-modify-write correctness.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.insert(RenderFlags::NEEDS_LAYOUT | RenderFlags::NEEDS_PAINT);
    /// assert!(flags.needs_layout());
    /// assert!(flags.needs_paint());
    /// ```
    #[inline]
    pub fn insert(&self, flags: RenderFlags) {
        self.bits.set(self.bits.get() | flags);
    }

    /// Clears all flags.
    ///
    /// Uses `Release` ordering to publish the cleared state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::{RenderFlagsCell, RenderFlags};
    ///
    /// let flags = RenderFlagsCell::new(RenderFlags::NEEDS_LAYOUT | RenderFlags::NEEDS_PAINT);
    /// flags.clear();
    /// assert!(flags.is_clean());
    /// ```
    #[inline]
    pub fn clear(&self) {
        self.bits.set(RenderFlags::empty());
    }

    // ========================================================================
    // HIGH-LEVEL CONVENIENCE API
    // ========================================================================

    /// Marks the render object as needing layout.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.mark_needs_layout();
    /// assert!(flags.needs_layout());
    /// ```
    #[inline]
    pub fn mark_needs_layout(&self) {
        self.set(RenderFlags::NEEDS_LAYOUT);
    }

    /// Clears the needs-layout flag.
    ///
    /// Called after successful layout completion.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.mark_needs_layout();
    /// // ... perform layout ...
    /// flags.clear_needs_layout();
    /// assert!(!flags.needs_layout());
    /// ```
    #[inline]
    pub fn clear_needs_layout(&self) {
        self.remove(RenderFlags::NEEDS_LAYOUT | RenderFlags::LAYOUT_UNSETTLED);
    }

    /// Records that a layout pass left [`RenderFlags::NEEDS_LAYOUT`] set
    /// because an unpoisoned direct child failed during it, including when the
    /// parent entered layout clean under changed constraints.
    #[inline]
    pub(crate) fn mark_layout_unsettled(&self) {
        self.insert(RenderFlags::NEEDS_LAYOUT | RenderFlags::LAYOUT_UNSETTLED);
    }

    /// Whether the last layout pass left this node needing layout for retry
    /// ([`RenderFlags::LAYOUT_UNSETTLED`]).
    #[inline]
    pub(crate) fn layout_unsettled(&self) -> bool {
        self.contains(RenderFlags::LAYOUT_UNSETTLED)
    }

    /// Checks if the render object needs layout.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// assert!(!flags.needs_layout());
    /// flags.mark_needs_layout();
    /// assert!(flags.needs_layout());
    /// ```
    #[inline]
    pub fn needs_layout(&self) -> bool {
        self.contains(RenderFlags::NEEDS_LAYOUT)
    }

    /// Marks the render object as needing paint.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.mark_needs_paint();
    /// assert!(flags.needs_paint());
    /// ```
    #[inline]
    pub fn mark_needs_paint(&self) {
        self.set(RenderFlags::NEEDS_PAINT);
    }

    /// Clears the needs-paint flag.
    ///
    /// Called after successful paint completion.
    #[inline]
    pub fn clear_needs_paint(&self) {
        self.remove(RenderFlags::NEEDS_PAINT);
    }

    /// Checks if the render object needs paint.
    #[inline]
    pub fn needs_paint(&self) -> bool {
        self.contains(RenderFlags::NEEDS_PAINT)
    }

    /// Marks the render object as needing a composited-layer update.
    ///
    /// Only sets the flag. The eligibility decision and the
    /// enqueue live in `Scheduler::commit_needs_composited_layer_update`.
    #[inline]
    pub fn mark_needs_composited_layer_update(&self) {
        self.set(RenderFlags::NEEDS_COMPOSITED_LAYER_UPDATE);
    }

    /// Clears the needs-composited-layer-update flag.
    ///
    /// Called wherever [`Self::clear_needs_paint`] is, because a repaint
    /// subsumes a layer-property update.
    #[inline]
    pub fn clear_needs_composited_layer_update(&self) {
        self.remove(RenderFlags::NEEDS_COMPOSITED_LAYER_UPDATE);
    }

    /// Checks if the render object needs a composited-layer update.
    #[inline]
    pub fn needs_composited_layer_update(&self) -> bool {
        self.contains(RenderFlags::NEEDS_COMPOSITED_LAYER_UPDATE)
    }

    /// Records that the render object laid out since its last paint.
    #[inline]
    pub fn mark_laid_out_since_paint(&self) {
        self.set(RenderFlags::LAID_OUT_SINCE_PAINT);
    }

    /// Clears the laid-out-since-paint flag and answers whether it was set.
    #[inline]
    pub fn take_laid_out_since_paint(&self) -> bool {
        self.take(RenderFlags::LAID_OUT_SINCE_PAINT)
    }

    /// Records that the render object itself was marked for paint, and answers whether it was before.
    #[inline]
    pub fn mark_paint_changed(&self) -> bool {
        let bits = self.bits.get();
        self.bits.set(bits | RenderFlags::PAINT_CHANGED);
        bits.contains(RenderFlags::PAINT_CHANGED)
    }

    /// Clears the paint-changed flag and answers whether it was set.
    #[inline]
    pub fn take_paint_changed(&self) -> bool {
        self.take(RenderFlags::PAINT_CHANGED)
    }

    /// Sets whether this is a relayout boundary.
    ///
    /// Relayout boundaries prevent layout changes from propagating upward.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.set_relayout_boundary(true);
    /// assert!(flags.is_relayout_boundary());
    /// ```
    #[inline]
    pub fn set_relayout_boundary(&self, is_boundary: bool) {
        if is_boundary {
            self.set(RenderFlags::IS_RELAYOUT_BOUNDARY);
        } else {
            self.remove(RenderFlags::IS_RELAYOUT_BOUNDARY);
        }
    }

    /// Checks if this is a relayout boundary.
    #[inline]
    pub fn is_relayout_boundary(&self) -> bool {
        self.contains(RenderFlags::IS_RELAYOUT_BOUNDARY)
    }

    /// Sets whether this is a repaint boundary.
    ///
    /// Repaint boundaries create compositing layers for caching.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// flags.set_repaint_boundary(true);
    /// assert!(flags.is_repaint_boundary());
    /// ```
    #[inline]
    pub fn set_repaint_boundary(&self, is_boundary: bool) {
        if is_boundary {
            self.set(RenderFlags::IS_REPAINT_BOUNDARY);
        } else {
            self.remove(RenderFlags::IS_REPAINT_BOUNDARY);
        }
    }

    /// Checks if this is a repaint boundary.
    #[inline]
    pub fn is_repaint_boundary(&self) -> bool {
        self.contains(RenderFlags::IS_REPAINT_BOUNDARY)
    }

    /// Sets the previous-frame repaint-boundary value.
    ///
    /// Written by the paint phase before a node paints; the paint marks read
    /// it to tell a boundary that holds output of its own from a new one.
    #[inline]
    pub fn set_was_repaint_boundary(&self, was_boundary: bool) {
        if was_boundary {
            self.set(RenderFlags::WAS_REPAINT_BOUNDARY);
        } else {
            self.remove(RenderFlags::WAS_REPAINT_BOUNDARY);
        }
    }

    /// Returns the previous-frame repaint-boundary value.
    #[inline]
    pub fn was_repaint_boundary(&self) -> bool {
        self.contains(RenderFlags::WAS_REPAINT_BOUNDARY)
    }

    /// Whether the last committed geometry came from a degraded pass
    /// ([`RenderFlags::GEOMETRY_DEGRADED`]).
    #[inline]
    pub fn geometry_degraded(&self) -> bool {
        self.contains(RenderFlags::GEOMETRY_DEGRADED)
    }

    /// Records a committed layout, and whether its pass read a stand-in
    /// ([`RenderFlags::GEOMETRY_DEGRADED`]).
    #[inline]
    pub fn record_committed_layout(&self, degraded: bool) {
        self.remove(RenderFlags::LAYOUT_UNCOMMITTED);
        if degraded {
            self.insert(RenderFlags::GEOMETRY_DEGRADED);
        } else {
            self.remove(RenderFlags::GEOMETRY_DEGRADED);
        }
    }

    /// Records whether the layout a node commits is provisional
    /// ([`RenderFlags::LAYOUT_PROVISIONAL`]).
    #[inline]
    pub(crate) fn record_provisional_layout(&self, provisional: bool) {
        if provisional {
            self.insert(RenderFlags::LAYOUT_PROVISIONAL);
        } else {
            self.remove(RenderFlags::LAYOUT_PROVISIONAL);
        }
    }

    /// Records whether a provisional layout ends at this relayout boundary
    /// ([`RenderFlags::HOLDS_UNBUILT`]).
    #[inline]
    pub(crate) fn record_holds_unbuilt(&self, holds: bool) {
        if holds {
            self.insert(RenderFlags::HOLDS_UNBUILT);
        } else {
            self.remove(RenderFlags::HOLDS_UNBUILT);
        }
    }

    /// Records that a layout of the node started
    /// ([`RenderFlags::LAYOUT_UNCOMMITTED`]).
    #[inline]
    pub fn mark_layout_started(&self) {
        self.insert(RenderFlags::LAYOUT_UNCOMMITTED);
    }

    /// Whether the last layout the node started did not commit
    /// ([`RenderFlags::LAYOUT_UNCOMMITTED`]).
    #[inline]
    pub fn layout_uncommitted(&self) -> bool {
        self.contains(RenderFlags::LAYOUT_UNCOMMITTED)
    }

    /// Checks if the render object is dirty (needs any processing).
    ///
    /// Returns true if any dirty flags are set.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use flui_rendering::storage::RenderFlagsCell;
    ///
    /// let flags = RenderFlagsCell::empty();
    /// assert!(flags.is_clean());
    ///
    /// flags.mark_needs_layout();
    /// assert!(flags.is_dirty());
    /// ```
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.load().is_dirty()
    }

    /// Checks if the render object is clean (no processing needed).
    #[inline]
    pub fn is_clean(&self) -> bool {
        !self.is_dirty()
    }
}

impl Default for RenderFlagsCell {
    fn default() -> Self {
        Self::empty()
    }
}

impl Clone for RenderFlagsCell {
    fn clone(&self) -> Self {
        Self::new(self.load())
    }
}
