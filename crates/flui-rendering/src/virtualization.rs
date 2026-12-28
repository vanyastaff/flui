//! Protocol-agnostic virtualization (windowing) math.
//!
//! This module owns *windowing math only*: given a [`ScrollWindow`] and a set of
//! per-item extents (measured or estimated), it answers "which item indices are
//! visible (plus a cache buffer)?" in `O(log n)`, edits the middle of the list
//! with [`Virtualizer::splice`] in `O(log n)` plus the runs it removes (a
//! mid-list insert or delete; [`Virtualizer::set_count`] only appends or
//! truncates), and corrects the scroll anchor, by **item identity**, not raw
//! pixel, when a measured extent differs from its estimate or an edit above
//! the anchor moves it.
//!
//! # Agnostic by contract (no render or sliver types in the public surface)
//!
//! Nothing in this module's public surface names a render, sliver, or protocol
//! type. The only types crossing the boundary are [`ScrollWindow`],
//! [`VisibleRange`], [`AnchorCorrection`], [`SplicedAnchor`],
//! [`SpliceOutOfRangeError`], [`Extent`], [`ItemExtent`], the [`Virtualizer`]
//! itself, and primitives (`usize`, `f64`). This is deliberate:
//! it keeps the core a general-purpose abstraction (equally the math behind a
//! virtualized list, grid, data table, timeline, or text view) and keeps it
//! cheaply extractable into a standalone crate later, without coupling it to the
//! render layer or creating a dependency cycle. The consumer-side
//! `SliverConstraints → ScrollWindow` adapter lives *outside* this module.
//!
//! # Backbone
//!
//! The [`Virtualizer`] is backed by a focused augmented B+-tree
//! (`sumtree::ExtentTree`) over per-item extents — `{ count, total_extent }`
//! summaries at every node give `O(log n)` seek in both directions
//! (offset→index and index→offset) *and* an `O(log n)` splice. Each item is
//! type-level [`ItemExtent::Unmeasured`] | [`ItemExtent::Measured`] so
//! "estimated vs. measured" is unrepresentable as anything but a variant — not a
//! side boolean.
//!
//! # Anchor is item-identity, not raw pixel
//!
//! The scroll anchor is `(index, sub_offset)`. A raw-pixel anchor silently jumps
//! when an item *above* the viewport is re-measured (the canonical "items jump"
//! bug). [`Virtualizer::set_measured`] therefore returns a **signed**
//! [`AnchorCorrection`] iff a re-measure shifts content above the anchor item,
//! and [`Virtualizer::splice`] returns the index-level shift of the anchored
//! position in [`SplicedAnchor`]. For slivers that edit their rows, the scroll
//! correction of a structural edit is not the sum of splice deltas (which is
//! wrong by what a part-hidden or animated block hides): slivers measure the
//! move of the shown row on the rows as laid out (ADR-0417). The *policy* of
//! when to apply, defer, or suppress a correction lives with the consumer, not
//! here.
//!
//! # Example
//!
//! ```
//! use flui_rendering::virtualization::{Extent, ScrollWindow, Virtualizer};
//!
//! // 1000 items, each estimated at 24px until measured.
//! let mut v = Virtualizer::new(1000, 24.0);
//! assert_eq!(v.total_extent(), Extent::Estimated(24_000.0));
//!
//! // Which items intersect a 600px viewport scrolled to 1200px (+ cache)?
//! let window = ScrollWindow::new(1200.0, 600.0)
//!     .with_cache_before(100.0)
//!     .with_cache_after(100.0);
//! let range = v.query(&window);
//! assert!(range.first <= range.last);
//! assert!(range.cache_first <= range.first && range.last <= range.cache_last);
//!
//! // Feed back a real measurement; a larger-than-estimated item above the
//! // anchor yields a correction the consumer applies to stay stationary.
//! let anchor = v.anchor_item();
//! if let Some(correction) = v.set_measured(0, 40.0, (anchor.0.max(1), 0.0)) {
//!     assert_eq!(correction.delta, 16.0); // 40 measured - 24 estimated
//! }
//! ```

mod sumtree;

use sumtree::ExtentTree;

/// A scroll window: the viewport plus the cache buffer the caller wants kept
/// built ahead of and behind it. All fields are main-axis pixels.
///
/// This is the sole *input* value type the [`Virtualizer`] reads for a query. It
/// names nothing render- or sliver-specific; a consumer adapts its own
/// scroll/viewport state onto it (the `SliverConstraints → ScrollWindow` adapter
/// lives outside this module).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ScrollWindow {
    /// Scroll offset of the leading visible edge, in main-axis pixels.
    pub offset: f64,
    /// Size of the viewport along the main axis, in pixels.
    pub main_extent: f64,
    /// Extra main-axis pixels to keep built *ahead of* the leading edge.
    pub cache_before: f64,
    /// Extra main-axis pixels to keep built *past* the trailing edge.
    pub cache_after: f64,
}

impl ScrollWindow {
    /// Convenience constructor with no cache buffer on either side.
    #[must_use]
    pub fn new(offset: f64, main_extent: f64) -> Self {
        Self {
            offset,
            main_extent,
            cache_before: 0.0,
            cache_after: 0.0,
        }
    }

    /// This window with `extent` more pixels kept built ahead of its leading edge.
    #[must_use]
    pub const fn with_cache_before(mut self, extent: f64) -> Self {
        self.cache_before = extent;
        self
    }

    /// This window with `extent` more pixels kept built past its trailing edge.
    #[must_use]
    pub const fn with_cache_after(mut self, extent: f64) -> Self {
        self.cache_after = extent;
        self
    }

    /// Leading edge of the cache region (`offset - cache_before`, floored at 0).
    #[inline]
    #[must_use]
    fn cache_start(&self) -> f64 {
        (self.offset - self.cache_before).max(0.0)
    }

    /// Trailing edge of the cache region (`offset + main_extent + cache_after`).
    #[inline]
    #[must_use]
    fn cache_end(&self) -> f64 {
        self.offset + self.main_extent + self.cache_after
    }

    /// Trailing edge of the tight visible band (`offset + main_extent`).
    #[inline]
    #[must_use]
    fn visible_end(&self) -> f64 {
        self.offset + self.main_extent
    }
}

/// The result of a [`Virtualizer::query`]: a **dual** range of item indices.
///
/// The tight visible band `[first, last)` is what intersects the viewport; the
/// extended cache band `[cache_first, cache_last)` additionally covers the cache
/// buffer. `cache_first <= first <= last <= cache_last` always holds, so a
/// caller can prioritize rendering the visible band while measuring/prefetching
/// the cache band. All ranges are half-open and empty when `first == last`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
#[non_exhaustive]
pub struct VisibleRange {
    /// First item index intersecting the viewport (inclusive).
    pub first: usize,
    /// One past the last item index intersecting the viewport (exclusive).
    pub last: usize,
    /// First item index in the cache band (inclusive); `<= first`.
    pub cache_first: usize,
    /// One past the last item index in the cache band (exclusive); `>= last`.
    pub cache_last: usize,
    /// The first *visible* item's offset minus `window.offset`, with a negative
    /// (overscrolled) `window.offset` taken as `0.0`. Always `<= 0` (the item
    /// starts at or before the leading edge), so a consumer places the leading
    /// child at this relative offset. `0.0` for an empty range.
    pub leading_offset: f64,
}

impl VisibleRange {
    /// The empty range (no items visible or cached). `leading_offset` is `0.0`.
    const EMPTY: Self = Self {
        first: 0,
        last: 0,
        cache_first: 0,
        cache_last: 0,
        leading_offset: 0.0,
    };
}

/// A signed scroll-anchor correction, in main-axis pixels.
///
/// Emitted by [`Virtualizer::set_measured`] when re-measuring an item *above*
/// the anchor changes the total extent of the content preceding the anchor, by
/// [`Virtualizer::adapt_default_estimate`] when a re-hint does, and by
/// [`Virtualizer::splice`] as the index-level offset shift of the anchored item
/// across an edit: the anchor's index offset shifted by `delta`. The sign is
/// meaningful (a larger-than-estimated item yields a positive delta; smaller
/// yields negative). The caller decides when and whether to apply a correction
/// (this type carries no policy): slivers accumulate re-measure corrections
/// during a pass, while structural edits are corrected by measuring the shown
/// row's move on the laid-out rows rather than by summing splice deltas
/// (ADR-0417; see [`Virtualizer::splice`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
#[non_exhaustive]
pub struct AnchorCorrection {
    /// Signed pixel delta to add to the scroll offset to keep the anchored
    /// content stationary.
    pub delta: f64,
}

/// Where a [`Virtualizer::splice`] left the anchor, and the index-level shift
/// of that anchored position across the edit.
///
/// A caller that tracks an anchor across several index-only edits passes
/// `anchor` to the next splice so each edit updates where that item landed.
/// Slivers do not sum `correction` to compute a structural edit's scroll
/// correction: a part-hidden block hides part of its extent, so slivers
/// measure the move of the shown row on the laid-out rows instead (ADR-0417;
/// see [`Virtualizer::splice`]).
///
/// When `correction` is `Some`, `offset_of(anchor.0) + anchor.1` is the
/// anchored position before the splice plus its `delta`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
#[non_exhaustive]
pub struct SplicedAnchor {
    /// The anchor `(index, sub_offset)` after the edit, which
    /// [`Virtualizer::anchor_item`] now also returns.
    pub anchor: (usize, f64),
    /// The change of the anchored position, or `None` when it did not
    /// move.
    pub correction: Option<AnchorCorrection>,
}

/// A [`Virtualizer::splice`] at a position past the end of the list. Nothing
/// changed: not the items, not the tally, not the anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("splice at {at} is past the end of a list of {len} items")]
#[non_exhaustive]
pub struct SpliceOutOfRangeError {
    /// The position the splice named.
    pub at: usize,
    /// The list's length, which `at` passed.
    pub len: usize,
}

/// The total scroll extent of all items, distinguishing "fully known" from
/// "still estimated".
///
/// While any item is still [`ItemExtent::Unmeasured`] the total is
/// [`Extent::Estimated`] (it includes estimate hints and may change as items are
/// measured); once every item is [`ItemExtent::Measured`] it is
/// [`Extent::Exact`]. A consumer uses this for scrollbar stability — an exact
/// extent need not be re-derived, an estimated one is provisional.
#[derive(Debug, Clone, Copy, PartialEq)]
#[must_use]
#[expect(clippy::exhaustive_enums, reason = "a total is final or provisional")]
pub enum Extent {
    /// Every item is measured; this total is final.
    Exact(f64),
    /// At least one item is still estimated; this total is provisional.
    Estimated(f64),
}

impl Extent {
    /// The pixel value, regardless of exact/estimated.
    #[inline]
    #[must_use]
    pub fn value(self) -> f64 {
        match self {
            Extent::Exact(v) | Extent::Estimated(v) => v,
        }
    }
}

/// A single item's extent: either an estimate (not yet laid out) or a measured
/// value. Type-level so "estimated vs. measured" is a variant, never a side
/// boolean — illegal states (e.g. "measured but no value") are unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(clippy::exhaustive_enums, reason = "an item is measured or it is not")]
pub enum ItemExtent {
    /// Not yet laid out; `hint` is the estimate used for windowing until a real
    /// measurement arrives.
    Unmeasured {
        /// Estimated main-axis extent in pixels.
        hint: f64,
    },
    /// Laid out; `extent` is the real measured main-axis extent in pixels.
    Measured {
        /// Measured main-axis extent in pixels.
        extent: f64,
    },
}

impl ItemExtent {
    /// The pixel extent this item contributes, whether estimated or measured.
    ///
    /// A negative value would corrupt the prefix sums and break the seek
    /// monotonicity the backing tree relies on; the constructors floor extents
    /// at zero (see [`Virtualizer::new`] / [`Virtualizer::set_measured`]), so the
    /// stored value is already non-negative and is returned as-is.
    #[inline]
    #[must_use]
    pub fn extent(&self) -> f64 {
        match *self {
            ItemExtent::Unmeasured { hint } => hint,
            ItemExtent::Measured { extent } => extent,
        }
    }

    /// Whether this item has been measured (vs. still carrying an estimate).
    #[inline]
    #[must_use]
    pub fn is_measured(&self) -> bool {
        matches!(self, ItemExtent::Measured { .. })
    }
}

/// Protocol-agnostic windowing engine over a list of `n` items with per-item
/// extents.
///
/// Answers *visible-range* and *anchor* queries only — it is **build-agnostic**:
/// it never builds, lays out, or names a child render object. It is pure
/// arithmetic over `usize` indices and `f64` extents, backed by a focused
/// augmented B+-tree so a seek, a point update and a splice are `O(log n)`
/// (worst case as well as average; the tree is balanced by construction).
/// Each method states its own complexity.
///
/// # Estimate-then-correct
///
/// New items start [`ItemExtent::Unmeasured`] with a caller-supplied default
/// estimate, so [`total_extent`](Self::total_extent) and the scrollbar are
/// stable before every item is laid out. As real extents arrive via
/// [`set_measured`](Self::set_measured), the total converges and may emit an
/// [`AnchorCorrection`] to keep on-screen content stationary.
#[derive(Debug, Clone)]
pub struct Virtualizer {
    /// Augmented B+-tree over per-item extents.
    tree: ExtentTree,
    /// Default estimate seeded into newly-created [`ItemExtent::Unmeasured`]
    /// items (by `set_count` growth, `splice` and `invalidate_from`).
    default_estimate: f64,
    /// How many items are currently [`ItemExtent::Measured`]. Maintained
    /// incrementally so [`total_extent`](Self::total_extent) /
    /// [`measured_count`](Self::measured_count) are `O(1)`.
    measured: usize,
    /// Sum of every [`ItemExtent::Measured`] extent, kept in step with
    /// `measured` so [`measured_mean`](Self::measured_mean) — the adaptive
    /// hint for still-unmeasured items, read on every layout pass — is `O(1)`.
    measured_total: f64,
    /// The current scroll anchor `(index, sub_offset)`. Item-identity, not raw
    /// pixel — see the module docs.
    anchor: (usize, f64),
}

impl Virtualizer {
    /// Creates a virtualizer over `item_count` items, each seeded as
    /// [`ItemExtent::Unmeasured`] with `default_estimate`.
    ///
    /// Complexity: `O(1)`. Every item starts with the same estimate, so the
    /// backing tree holds a single run — which is also what makes an unbounded
    /// list (ADR-0053's `usize::MAX` sentinel) constructible at all.
    #[must_use]
    pub fn new(item_count: usize, default_estimate: f64) -> Self {
        let est = default_estimate.max(0.0);
        let tree = ExtentTree::uniform(item_count, ItemExtent::Unmeasured { hint: est });
        Self {
            tree,
            default_estimate: est,
            measured: 0,
            measured_total: 0.0,
            anchor: (0, 0.0),
        }
    }

    /// Number of items.
    ///
    /// Complexity: `O(1)`.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.tree.len()
    }

    /// Whether there are no items.
    ///
    /// Complexity: `O(1)`.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tree.len() == 0
    }

    /// Resizes to `n` items: appends new [`ItemExtent::Unmeasured`] items (with
    /// the default estimate) when growing, or removes trailing items when
    /// shrinking.
    ///
    /// `O(runs)`, which is `O(measured)` — growth appends a single run whatever
    /// its size, and truncation drops whole runs. That is what lets a count
    /// change cross the unbounded sentinel: an item-wise resize would insert or
    /// remove up to `usize::MAX` items one at a time when a feed is discovered
    /// to be endless, or when an endless one later reports a real end. The
    /// anchor index is clamped into range if shrinking dropped it.
    pub fn set_count(&mut self, n: usize) {
        let (dropped, dropped_total) = self.tree.resize(n, self.default_estimate);
        self.measured -= dropped;
        self.measured_total -= dropped_total;
        if self.measured == 0 {
            // Never let float drift leave a phantom total behind an empty set.
            self.measured_total = 0.0;
        }
        self.clamp_anchor();
    }

    /// Replaces the `removed` items starting at `at` with `inserted` new
    /// [`ItemExtent::Unmeasured`] items carrying the default estimate: a
    /// mid-list insert (`removed == 0`), delete (`inserted == 0`) or
    /// replacement. Every other item keeps its extent, measured or not.
    ///
    /// `anchor` is the caller's anchor `(index, sub_offset)`, the content it
    /// keeps still: as for [`set_measured`](Self::set_measured), it becomes
    /// the virtualizer's anchor when it points at a live item, and an
    /// out-of-range one is ignored, the stored anchor kept. The anchor then
    /// moves with its item:
    ///
    /// - one before `at` stays where it is;
    /// - one after the removed range shifts by `inserted - removed` and keeps
    ///   its sub-offset;
    /// - one inside the removed range lands on the leading edge of the item
    ///   now at `at`, `(at, 0.0)`; of the last item, `(len() - 1, 0.0)`, when
    ///   the edit took the tail; or `(0, 0.0)` when it removed every item.
    ///
    /// The result carries where it landed, so a caller with several edits
    /// passes it to the next.
    ///
    /// The correction is the change of the anchored position: after the
    /// splice, `offset_of(anchor.0) + anchor.1` is the position before it plus
    /// `delta`. It is the extent inserted above the anchor minus the extent
    /// removed above it (and, for a removed anchor, the sub-offset into its
    /// removed item), each summed over the edit's own runs, not a difference
    /// of two offsets over two trees. So it is `None` exactly when the
    /// anchored position does not move: an edit that begins after the anchor
    /// item, a removal that begins at the anchor's leading edge, an edit
    /// whose removed and inserted extents are equal. It is also `None` for an
    /// out-of-range `anchor`, which names no content to keep, for an empty
    /// list, and for an anchor that falls off the far end (below), whose
    /// content is gone. An insert at the anchor's own index goes before it
    /// and moves it.
    ///
    /// `SplicedAnchor::correction` is the index-level offset shift relative to
    /// the offset the anchor sat at before the edit (useful to pure index
    /// callers). Slivers do not return the sum of splice corrections as a
    /// structural edit's `SliverGeometry::scroll_offset_correction`: a
    /// part-hidden or animated block hides part of its extent, so slivers
    /// measure the move of the shown row directly on the laid-out rows
    /// (ADR-0417) and only accumulate [`set_measured`](Self::set_measured) /
    /// [`adapt_default_estimate`](Self::adapt_default_estimate) deltas during a
    /// pass. `splice` retains its `anchor` parameter and [`SplicedAnchor`]
    /// return value for pure index callers and backwards compatibility.
    ///
    /// `removed` is clamped to the items from `at` to the end. The count stays
    /// at most `usize::MAX`, the unbounded sentinel (ADR-0053): the items an
    /// insert pushes past it fall off the far end, so an endless list stays
    /// endless and every item before the end keeps its index; an anchor that
    /// falls off lands on the last item, `(len() - 1, 0.0)`, with no
    /// correction.
    ///
    /// # Errors
    /// [`SpliceOutOfRangeError`] when `at` is past [`len`](Self::len); nothing
    /// changes, in every build.
    ///
    /// Complexity: `O(log n)` plus the runs removed: the tree is cut at `at`
    /// and at the end of the run after the edit, and the head, one leaf of
    /// the inserted run with what that run keeps, and the tail are joined;
    /// the subtrees beside the cuts move whole.
    pub fn splice(
        &mut self,
        at: usize,
        removed: usize,
        inserted: usize,
        anchor: (usize, f64),
    ) -> Result<SplicedAnchor, SpliceOutOfRangeError> {
        let len = self.tree.len();
        if at > len {
            return Err(SpliceOutOfRangeError { at, len });
        }
        let removed = removed.min(len - at);
        let anchor_in_range = anchor.0 < len;
        if anchor_in_range {
            self.anchor = anchor;
        }
        if removed == 0 && inserted == 0 {
            return Ok(SplicedAnchor {
                anchor: self.anchor,
                correction: None,
            });
        }
        let (anchor_index, sub_offset) = self.anchor;
        // How many removed items lie above the anchor: all of them for an
        // anchor after the edit, those before it for one inside.
        let above = if anchor_index >= at {
            (anchor_index - at).min(removed)
        } else {
            0
        };
        let tally = self.tree.splice(
            at,
            removed,
            inserted,
            ItemExtent::Unmeasured {
                hint: self.default_estimate,
            },
            above,
        );
        self.measured -= tally.dropped_measured;
        self.measured_total -= tally.dropped_measured_total;
        if self.measured == 0 {
            // Never let float drift leave a phantom total behind an empty set.
            self.measured_total = 0.0;
        }

        let new_len = self.tree.len();
        let delta = if len == 0 || anchor_index < at {
            // An empty list's anchor names no item; one before the edit has
            // nothing above it that changed.
            0.0
        } else if anchor_index >= at + removed {
            let moved = (anchor_index - removed).saturating_add(tally.inserted);
            if moved < new_len {
                self.anchor = (moved, sub_offset);
                tally.inserted_extent - tally.removed_prefix_extent
            } else {
                // The anchor item fell off the far end of an endless list: no
                // item is left whose content could be kept. `moved` passed the
                // new count, so the list is not empty.
                self.anchor = (new_len - 1, 0.0);
                0.0
            }
        } else if at < new_len {
            // The anchor lands on the leading edge of the item now at `at`:
            // the removed content above the anchor and its sub-offset into
            // the removed item both leave the position.
            self.anchor = (at, 0.0);
            -(tally.removed_prefix_extent + sub_offset)
        } else if new_len == 0 {
            // Every item left (`at` is 0): the content above the anchor was
            // the removed items before it and the sub-offset into its own.
            self.anchor = (0, 0.0);
            -(tally.removed_prefix_extent + sub_offset)
        } else {
            // The edit removed the tail: the anchor lands on the leading edge
            // of the last item, which sat just above the edit, so its own
            // extent is above the old anchor too.
            let last = new_len - 1;
            self.anchor = (last, 0.0);
            -(tally.removed_prefix_extent + sub_offset + self.tree.get(last).extent())
        };
        Ok(SplicedAnchor {
            anchor: self.anchor,
            correction: (anchor_in_range && delta != 0.0).then_some(AnchorCorrection { delta }),
        })
    }

    /// What the item at `index` holds: the extent
    /// [`set_measured`](Self::set_measured) stored, exactly as stored, or the
    /// estimate it is hinted with. `None` for an out-of-range index.
    ///
    /// Read this rather than `offset_of(index + 1) - offset_of(index)`: the
    /// two offsets are sums of every earlier extent, and their difference
    /// carries those sums' rounding, so a stored `100.0` can read back as
    /// `99.99999999999999`.
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn extent_of(&self, index: usize) -> Option<ItemExtent> {
        (index < self.tree.len()).then(|| *self.tree.get(index))
    }

    /// The extent currently hinted for every unmeasured item.
    #[inline]
    #[must_use]
    pub fn default_estimate(&self) -> f64 {
        self.default_estimate
    }
    /// The running mean of the measured extents, or `None` before the first
    /// measurement. This is what the unmeasured items should be hinted with
    /// once real sizes exist — the caller's seed estimate is only a guess for
    /// the very first pass.
    #[must_use]
    pub fn measured_mean(&self) -> Option<f64> {
        (self.measured > 0).then_some(self.measured_total / self.measured as f64)
    }
    /// The mean of the measured, non-zero extents among the items in `range`,
    /// or `None` when there is no such item.
    ///
    /// This is the hint a band should adapt to: the running mean over *every*
    /// measurement ([`Self::measured_mean`]) is dominated by history — after
    /// a jump from a region of tall items into one of short items it stays
    /// tall for hundreds of measurements — while the band's own children
    /// track the region being scrolled through. Zero-extent
    /// children are left out: a collapsed row or a `SizedBox.shrink`
    /// placeholder says nothing about the extent of a row that has not been
    /// measured, and counting it would shrink every unmeasured hint (and the
    /// scrollable total with it) for a placeholder's sake. O(band) tree reads.
    #[must_use]
    pub fn measured_mean_in(&self, range: std::ops::Range<usize>) -> Option<f64> {
        let end = range.end.min(self.tree.len());
        let mut total = 0.0_f64;
        let mut count = 0usize;
        for index in range.start..end {
            if let ItemExtent::Measured { extent } = self.tree.get(index)
                && *extent > 0.0
            {
                total += *extent;
                count += 1;
            }
        }
        (count > 0).then_some(total / count as f64)
    }
    /// Re-hint every unmeasured item with `estimate` while keeping `anchor`'s
    /// content pixel-stationary.
    ///
    /// A hint change moves the offset of every item below any unmeasured
    /// item, the anchor included; the returned correction is exactly the
    /// anchor's offset delta, for the same accumulator [`Self::set_measured`]
    /// feeds. `None` when the estimate is unchanged or the anchor is out of
    /// range (the hints are still updated in that case — only the correction
    /// is withheld, mirroring `set_measured`'s refusal to enshrine a bad
    /// anchor). O(n) over the items, like [`Self::set_default_estimate`]; the
    /// caller gates it on a material change.
    pub fn adapt_default_estimate(
        &mut self,
        estimate: f64,
        anchor: (usize, f64),
    ) -> Option<AnchorCorrection> {
        let anchor_in_range = anchor.0 < self.tree.len();
        let anchor_offset_before = anchor_in_range.then(|| self.offset_of(anchor.0));
        if !self.set_default_estimate(estimate) {
            return None;
        }
        let before = anchor_offset_before?;
        self.anchor = anchor;
        let delta = self.offset_of(anchor.0) - before;
        (delta != 0.0).then_some(AnchorCorrection { delta })
    }

    /// Replaces the estimate used by every still-unmeasured item and by
    /// future growth, preserving already-measured extents.
    ///
    /// Returns whether the estimate changed.
    pub fn set_default_estimate(&mut self, estimate: f64) -> bool {
        let estimate = estimate.max(0.0);
        if self.default_estimate == estimate {
            return false;
        }
        self.default_estimate = estimate;
        self.tree.rehint_unmeasured(estimate);
        true
    }

    /// Records the real measured `extent` for the item at `index`, replacing its
    /// estimate (or a previous measurement).
    ///
    /// `anchor` is the caller's current anchor `(index, sub_offset)`; it becomes
    /// the virtualizer's anchor **when it points at a live item**. An
    /// out-of-range anchor index is ignored (the prior anchor is kept, never
    /// silently clamped), since a fabricated anchor would mis-compute the
    /// correction. The measurement itself always lands regardless of the anchor.
    ///
    /// Returns `Some(AnchorCorrection)` **iff** the anchor was in range, the
    /// measured item lies strictly *above* the anchor item, and its extent
    /// actually changed — in which case `delta` is the signed pixel shift the
    /// anchored content would otherwise undergo (`new_extent - old_extent`),
    /// which the caller adds to its scroll offset to stay stationary. Returns
    /// `None` for a measure at or below the anchor, an out-of-range anchor, or
    /// one that did not change the extent.
    ///
    /// An `index` past the end is refused in every build: nothing changes,
    /// the anchor included, and the result is `None`.
    ///
    /// Complexity: `O(log n)` (one tree point-update plus the anchor compare).
    pub fn set_measured(
        &mut self,
        index: usize,
        extent: f64,
        anchor: (usize, f64),
    ) -> Option<AnchorCorrection> {
        if index >= self.tree.len() {
            return None;
        }
        // Adopt the caller's anchor only when it points at a live item. An
        // out-of-range anchor is a caller error we refuse to enshrine: a silent
        // clamp would fabricate an anchor and mis-compute the correction below.
        // `self.anchor` is otherwise kept valid by every structural edit, so a
        // measurement (which never changes `len`) leaves it valid.
        let anchor_in_range = anchor.0 < self.tree.len();
        if anchor_in_range {
            self.anchor = anchor;
        }

        let new_extent = extent.max(0.0);
        let old = self
            .tree
            .set(index, ItemExtent::Measured { extent: new_extent });
        if old.is_measured() {
            self.measured_total -= old.extent();
        } else {
            self.measured += 1;
        }
        self.measured_total += new_extent;
        let old_extent = old.extent();

        let delta = new_extent - old_extent;
        // A correction is owed only when the changed item sits strictly above
        // the anchor item: only then does the anchor's pixel position move. A
        // measure at or below the anchor — or one against an out-of-range anchor
        // we declined to adopt — leaves the anchored content where it is.
        if anchor_in_range && index < anchor.0 && delta != 0.0 {
            Some(AnchorCorrection { delta })
        } else {
            None
        }
    }

    /// Returns the dual visible/cache [`VisibleRange`] for `window`.
    ///
    /// `[first, last)` is the tight band intersecting the viewport;
    /// `[cache_first, cache_last)` additionally spans the cache buffer.
    /// `leading_offset` is the first visible item's offset minus `window.offset`,
    /// with a negative `window.offset` taken as `0.0` (`<= 0`). Empty (`VisibleRange::EMPTY`) when there are no items.
    ///
    /// Pure read: the returned range is a function of `window` and the current
    /// extents only, so this takes `&self` and never mutates the windowing state.
    ///
    /// Complexity: `O(log n)`. The four band edges (visible/cache start/end) are
    /// resolved in a **single shared-prefix descent** (`ExtentTree::seek_sorted`):
    /// because the edges cluster around the viewport they share their root-to-leaf
    /// path, so the cost is `O(log n + 4)`, not four independent descents. The two
    /// band starts needed for the empty-band check are recovered from the seeks,
    /// not re-descended. (The returned [`VisibleRange`] is itself `#[must_use]`.)
    pub fn query(&self, window: &ScrollWindow) -> VisibleRange {
        let count = self.tree.len();
        if count == 0 {
            return VisibleRange::EMPTY;
        }

        // The four band edges, ascending for non-negative window extents:
        // cache_start <= visible_start <= visible_end <= cache_end.
        let cache_start = window.cache_start();
        let visible_start = window.offset.max(0.0);
        let visible_end = window.visible_end();
        let cache_end = window.cache_end();

        // Resolve all four with ONE shared-prefix descent. The seek points must
        // be ascending; a running max keeps them so under overscroll / degenerate
        // input without changing any *used* result (an out-of-order edge can only
        // feed the empty-band early-out in `exclusive_end`, which discards its
        // seek). For valid (non-negative) extents the maxes are no-ops.
        let s1 = visible_start.max(cache_start);
        let s2 = visible_end.max(s1);
        let s3 = cache_end.max(s2);
        let mut seeks = [(0usize, 0.0_f64); 4];
        self.tree
            .seek_sorted(&[cache_start, s1, s2, s3], &mut seeks);
        // [0] = cache_start, [1] = visible_start, [2] = visible_end, [3] = cache_end.
        let (cache_first, cache_into) = seeks[0];
        let (first, leading_into) = seeks[1];
        let leading_offset = -leading_into;
        // `offset_of(first)` / `offset_of(cache_first)`, recovered from the seeks
        // (each returns `queried_offset - offset_of(idx)`) — no extra descents.
        let first_start = visible_start - leading_into;
        let cache_first_start = cache_start - cache_into;

        let last = self.exclusive_end(visible_end, first, first_start, seeks[2]);
        let cache_last = self.exclusive_end(cache_end, cache_first, cache_first_start, seeks[3]);

        VisibleRange {
            first,
            last,
            cache_first,
            cache_last,
            leading_offset,
        }
    }

    /// Computes the exclusive end index for a band whose first item is `first`
    /// and which ends at pixel `end`. `band_start` is `offset_of(first)` and
    /// `end_seek` is `seek_offset(end)` — both already computed by `query`'s
    /// single batched seek and passed in, so this does no tree descent of its own.
    ///
    /// The end item is the one whose span contains `end`; it is *included* (so
    /// the exclusive end is its index + 1) when `end` falls strictly inside it,
    /// and *excluded* when `end` lands exactly on its leading edge (a half-open
    /// `[start, end)` band touching a boundary does not intersect the next
    /// item). The result is clamped to `[first, count]`, so an empty band
    /// (`end <= band_start`) yields `first` — never an inverted range.
    fn exclusive_end(
        &self,
        end: f64,
        first: usize,
        band_start: f64,
        end_seek: (usize, f64),
    ) -> usize {
        let count = self.tree.len();
        if end >= self.tree.total_extent() {
            return count;
        }
        if end <= band_start {
            // Zero-or-negative-width band: empty.
            return first;
        }
        let (end_idx, into) = end_seek;
        // `into == 0` means `end` is exactly on item `end_idx`'s leading edge:
        // that item is not intersected, so the exclusive end is `end_idx`.
        let exclusive = if into <= 0.0 { end_idx } else { end_idx + 1 };
        exclusive.clamp(first, count)
    }

    /// The offset (in main-axis pixels) at which item `index` starts; equals the
    /// sum of all earlier items' extents. `offset_of(0) == 0.0`,
    /// `offset_of(len())` is the total extent.
    ///
    /// Complexity: `O(log n)`.
    ///
    /// # Panics
    /// Panics if `index > len()`.
    #[must_use]
    pub fn offset_of(&self, index: usize) -> f64 {
        assert!(index <= self.tree.len(), "offset_of index out of range");
        self.tree.offset_of(index)
    }

    /// Whether the item at `index` has been measured (vs. still estimated).
    /// Returns `false` for an out-of-range index.
    ///
    /// Complexity: `O(log n)`.
    #[must_use]
    pub fn is_measured(&self, index: usize) -> bool {
        if index >= self.tree.len() {
            return false;
        }
        self.tree.get(index).is_measured()
    }

    /// Resets items at `index..len()` back to [`ItemExtent::Unmeasured`] with the
    /// default estimate — a watermark to discard stale measurements after a
    /// structural change invalidates everything from `index` onward.
    ///
    /// Complexity: `O(runs)`, which is `O(measured)` — the invalidated tail
    /// collapses to a single run whatever its length, so this is bounded even
    /// on an unbounded list.
    pub fn invalidate_from(&mut self, index: usize) {
        // The tree tallies the measured items it discards during the same run
        // walk, so the accumulators are repaired without a per-item loop —
        // which an unbounded list could not survive.
        let (dropped, dropped_total) = self.tree.invalidate_from(index, self.default_estimate);
        self.measured -= dropped;
        self.measured_total -= dropped_total;
        if self.measured == 0 {
            // Never let float drift leave a phantom total behind an empty set.
            self.measured_total = 0.0;
        }
    }

    /// The current scroll anchor `(index, sub_offset)`. A consumer reads this to
    /// restore position after a layout invalidation.
    ///
    /// Complexity: `O(1)`.
    #[must_use]
    pub fn anchor_item(&self) -> (usize, f64) {
        self.anchor
    }

    /// The total scroll extent, tagged [`Extent::Exact`] once every item is
    /// measured and [`Extent::Estimated`] while any estimate remains.
    ///
    /// Complexity: `O(1)` (the total is a cached tree summary; the
    /// exact/estimated tag is an `O(1)` measured-count compare). (The returned
    /// [`Extent`] is itself `#[must_use]`.)
    pub fn total_extent(&self) -> Extent {
        let total = self.tree.total_extent();
        if self.measured == self.tree.len() {
            Extent::Exact(total)
        } else {
            Extent::Estimated(total)
        }
    }

    /// How many items have been measured.
    ///
    /// Complexity: `O(1)`.
    #[inline]
    #[must_use]
    pub fn measured_count(&self) -> usize {
        self.measured
    }

    /// How many items are still estimated (`len() - measured_count()`).
    ///
    /// Complexity: `O(1)`.
    #[inline]
    #[must_use]
    pub fn estimated_count(&self) -> usize {
        self.tree.len() - self.measured
    }

    /// Computes the scroll offset that brings item `index` into view at the
    /// given `alignment` within the viewport, and adopts `index` (leading edge)
    /// as the anchor.
    ///
    /// `alignment` is `0.0` for the item's leading edge flush with the viewport
    /// leading edge, `1.0` for the item's trailing edge flush with the viewport
    /// trailing edge, `0.5` for centered; it is clamped to `[0, 1]`. The
    /// `viewport_extent` is supplied by the caller (clamped to `>= 0`); the
    /// `Virtualizer` holds no viewport state of its own. The returned offset is
    /// clamped to `[0, max_scroll]` where
    /// `max_scroll = max(0, total_extent - viewport_extent)`.
    ///
    /// **Fixpoint-measure caveat:** if `index` (or any item before it) is still
    /// [`ItemExtent::Unmeasured`], the offset is computed from estimates; a
    /// consumer needing pixel-exact alignment to an unmeasured target must
    /// measure it (lay it out) and re-query, iterating to a fixpoint.
    ///
    /// Complexity: `O(log n)`.
    ///
    /// # Panics
    /// Panics if `index >= len()` (there is no such item to scroll to).
    #[must_use]
    pub fn scroll_to_item(&mut self, index: usize, alignment: f64, viewport_extent: f64) -> f64 {
        assert!(index < self.tree.len(), "scroll_to_item index out of range");
        let item_start = self.tree.offset_of(index);
        let item_extent = self.tree.get(index).extent();
        let viewport = viewport_extent.max(0.0);
        let a = alignment.clamp(0.0, 1.0);

        // Offset that places the item's leading edge at fraction `a` of the way
        // the item can travel across the viewport: a=0 → leading flush, a=1 →
        // trailing flush, a=0.5 → centered.
        let target = item_start - a * (viewport - item_extent);

        self.anchor = (index, 0.0);

        let max_scroll = (self.tree.total_extent() - viewport).max(0.0);
        target.clamp(0.0, max_scroll)
    }

    /// Clamps the anchor index into `[0, len())` (or `(0, 0.0)` when empty),
    /// after a structural change may have dropped the anchored item.
    fn clamp_anchor(&mut self) {
        let count = self.tree.len();
        if count == 0 {
            self.anchor = (0, 0.0);
        } else if self.anchor.0 >= count {
            self.anchor = (count - 1, 0.0);
        }
    }
}

#[cfg(test)]
mod tests;
