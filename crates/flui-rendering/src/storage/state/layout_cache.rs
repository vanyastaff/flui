//! Per-node layout calculation cache.
//!
//! Four bounded inline tables allocated behind one lazy `Box`:
//! intrinsic dimensions keyed by `(dimension, extent)`, dry-layout sizes
//! keyed by incoming constraints, dry baselines keyed by
//! `(baseline, constraints)` and sizes keyed by a [`Room`] that asks about the
//! content. The storage lives on the framework side
//! (`RenderState`), not on the render object: objects stay pure `compute_*`
//! functions and the pipeline owns memoization and invalidation.
//!
//! Invalidation contract: `mark_needs_layout` clears this storage; a
//! non-empty clear means some ancestor's layout read this node's
//! intrinsics or baseline, so the dirty walk must escalate to the parent
//! even across a relayout boundary.

use flui_foundation::geometry::Size;

use crate::constraints::BoxConstraints;
use crate::layout::Room;
use crate::traits::TextBaseline;

/// Slot count for cached intrinsic `(dimension, extent)` queries.
/// Holds all four [`IntrinsicDimension`] variants at two distinct extents
/// simultaneously without evicting.
const INTRINSIC_CAP: usize = 8;

/// Slot count for cached dry-layout constraint queries.
const DRY_LAYOUT_CAP: usize = 8;

/// Slot count for cached dry-baseline `(baseline, constraints)` queries.
const BASELINE_CAP: usize = 4;

/// Slot count for cached sizes in rooms that ask about the content: each end of each axis once.
const CONTENT_CAP: usize = 4;

/// Which intrinsic dimension a query asks for.
///
/// `MinWidth`/`MaxWidth` take a height extent; `MinHeight`/`MaxHeight`
/// take a width extent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an intrinsic is the minimum or maximum of a width or a height"
)]
pub enum IntrinsicDimension {
    /// Minimum width for a given height.
    MinWidth,
    /// Maximum width for a given height.
    MaxWidth,
    /// Minimum height for a given width.
    MinHeight,
    /// Maximum height for a given width.
    MaxHeight,
}

/// `f64` map key by exact bit pattern.
///
/// Cache keys need `Eq`, which `f64` lacks. Bit-exact keying is the right
/// equivalence for memoization: two extents that differ in any bit
/// (including `0.0` vs `-0.0`, or NaN payloads) at worst recompute and
/// can never alias to a wrong cached value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct F64Key(u64);

impl From<f64> for F64Key {
    fn from(value: f64) -> Self {
        Self(value.to_bits())
    }
}

/// Constraint key for the dry-layout and baseline caches: the four bounds,
/// bit-exact (same equivalence argument as [`F64Key`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConstraintsKey([u64; 4]);

impl From<BoxConstraints> for ConstraintsKey {
    fn from(c: BoxConstraints) -> Self {
        Self([
            c.min_width.to_bits(),
            c.max_width.to_bits(),
            c.min_height.to_bits(),
            c.max_height.to_bits(),
        ])
    }
}

/// Key for intrinsic dimension queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IntrinsicKey {
    dimension: IntrinsicDimension,
    extent: F64Key,
}

/// Key for dry-baseline queries across both [`TextBaseline`] variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BaselineKey {
    baseline: TextBaseline,
    constraints: ConstraintsKey,
}

/// Fixed-capacity inline cache with zero inner heap allocations and
/// ring-buffer eviction once full.
#[derive(Debug)]
struct SmallSlotCache<K, V, const CAP: usize> {
    entries: [(K, V); CAP],
    len: u8,
    next_evict: u8,
}

impl<K: Copy + Eq, V: Copy, const CAP: usize> SmallSlotCache<K, V, CAP> {
    #[inline]
    fn new(default_key: K, default_val: V) -> Self {
        const { assert!(CAP > 0 && CAP <= 255) };
        Self {
            entries: [(default_key, default_val); CAP],
            len: 0,
            next_evict: 0,
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn get(&self, key: K) -> Option<V> {
        let count = usize::from(self.len);
        for &(k, v) in &self.entries[..count] {
            if k == key {
                return Some(v);
            }
        }
        None
    }

    #[inline]
    fn insert(&mut self, key: K, value: V) {
        let count = usize::from(self.len);
        for entry in &mut self.entries[..count] {
            if entry.0 == key {
                entry.1 = value;
                return;
            }
        }
        if count < CAP {
            self.entries[count] = (key, value);
            self.len += 1;
        } else {
            let slot = usize::from(self.next_evict);
            self.entries[slot] = (key, value);
            self.next_evict = ((slot + 1) % CAP) as u8;
        }
    }

    #[inline]
    fn clear(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len = 0;
        self.next_evict = 0;
        true
    }
}

/// Box-protocol layout cache: four bounded inline tables lazily allocated
/// behind one `Box`. Most nodes are never probed for intrinsics, so a cold
/// cache costs one pointer (8 bytes), and a warm cache performs at most one
/// heap allocation with a hard upper bound on memory.
#[derive(Debug, Default)]
pub struct BoxLayoutCache {
    slots: Option<Box<InlineSlots>>,
}

/// The four bounded inline tables, allocated together on first insert.
#[derive(Debug)]
struct InlineSlots {
    /// `(dimension, extent) -> intrinsic size`.
    intrinsic_dimensions: SmallSlotCache<IntrinsicKey, f64, INTRINSIC_CAP>,
    /// `constraints -> dry-layout size`.
    dry_layout_sizes: SmallSlotCache<ConstraintsKey, Size, DRY_LAYOUT_CAP>,
    /// `(baseline, constraints) -> dry baseline` (`None` = computed, no baseline).
    dry_baselines: SmallSlotCache<BaselineKey, Option<f64>, BASELINE_CAP>,
    /// `room -> size`, for a room that asks about the content.
    content_sizes: SmallSlotCache<Room, Size, CONTENT_CAP>,
}

impl Default for InlineSlots {
    fn default() -> Self {
        Self {
            intrinsic_dimensions: SmallSlotCache::new(
                IntrinsicKey {
                    dimension: IntrinsicDimension::MinWidth,
                    extent: F64Key(0),
                },
                0.0,
            ),
            dry_layout_sizes: SmallSlotCache::new(ConstraintsKey([0; 4]), Size::ZERO),
            content_sizes: SmallSlotCache::new(Room::tight(Size::ZERO), Size::ZERO),
            dry_baselines: SmallSlotCache::new(
                BaselineKey {
                    baseline: TextBaseline::Alphabetic,
                    constraints: ConstraintsKey([0; 4]),
                },
                None,
            ),
        }
    }
}

impl BoxLayoutCache {
    /// Cached intrinsic value for `(dimension, extent)`, if present.
    ///
    /// Split from the insert (rather than a closure-memoize API)
    /// because the pipeline's walk computes the miss while the node is
    /// temporarily moved OUT of the borrow map; the cache cannot stay
    /// mutably borrowed across that recursion.
    #[must_use]
    pub fn peek_intrinsic(&self, dimension: IntrinsicDimension, extent: f64) -> Option<f64> {
        self.slots.as_ref()?.intrinsic_dimensions.get(IntrinsicKey {
            dimension,
            extent: extent.into(),
        })
    }

    /// Stores a computed intrinsic value.
    pub fn insert_intrinsic(&mut self, dimension: IntrinsicDimension, extent: f64, value: f64) {
        self.slots
            .get_or_insert_default()
            .intrinsic_dimensions
            .insert(
                IntrinsicKey {
                    dimension,
                    extent: extent.into(),
                },
                value,
            );
    }

    /// Cached dry-layout size for `constraints`, if present.
    #[must_use]
    pub fn peek_dry_layout(&self, constraints: BoxConstraints) -> Option<Size> {
        self.slots
            .as_ref()?
            .dry_layout_sizes
            .get(constraints.into())
    }

    /// Stores a computed dry-layout size.
    pub fn insert_dry_layout(&mut self, constraints: BoxConstraints, size: Size) {
        self.slots
            .get_or_insert_default()
            .dry_layout_sizes
            .insert(constraints.into(), size);
    }

    /// Cached dry baseline for `(constraints, baseline)`. The outer
    /// `Option` is the cache hit; the inner is the computed answer, so a
    /// computed `None` ("this box has no baseline") is a valid cached
    /// value and baseline-less boxes do not recompute every query.
    #[must_use]
    pub fn peek_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
    ) -> Option<Option<f64>> {
        self.slots.as_ref()?.dry_baselines.get(BaselineKey {
            baseline,
            constraints: constraints.into(),
        })
    }

    /// Stores a computed dry baseline (including a computed `None`).
    pub fn insert_dry_baseline(
        &mut self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        value: Option<f64>,
    ) {
        self.slots.get_or_insert_default().dry_baselines.insert(
            BaselineKey {
                baseline,
                constraints: constraints.into(),
            },
            value,
        );
    }

    /// The size kept for `room`, one that asks about the content.
    pub(crate) fn peek_content(&self, room: Room) -> Option<Size> {
        self.slots.as_ref()?.content_sizes.get(room)
    }

    /// Keeps the size answered in `room`, one that asks about the content.
    pub(crate) fn insert_content(&mut self, room: Room, size: Size) {
        self.slots
            .get_or_insert_default()
            .content_sizes
            .insert(room, size);
    }

    /// Drops cached dry-layout sizes, dry baselines and content sizes, leaving cached
    /// intrinsic dimensions intact. Returns `true` if any dry entry was
    /// cleared.
    pub fn clear_dry(&mut self) -> bool {
        let Some(slots) = &mut self.slots else {
            return false;
        };
        let cleared_layout = slots.dry_layout_sizes.clear();
        let cleared_baselines = slots.dry_baselines.clear();
        let cleared_content = slots.content_sizes.clear();
        cleared_layout || cleared_baselines || cleared_content
    }
}

/// Erased clear hook for the dirty-walk escalation; implemented by the
/// real Box cache and by the Sliver protocol's `()` placeholder.
pub trait ProtocolLayoutCache: std::fmt::Debug + Default + Send + Sync + 'static {
    /// Whether an answer is kept, which an ancestor's layout may rest on.
    fn has_answers(&self) -> bool {
        false
    }

    /// Drops every cached entry. Returns `true` if anything was cached,
    /// signaling that an ancestor's layout consumed this node's
    /// intrinsics and the invalidation must escalate past relayout
    /// boundaries.
    fn clear(&mut self) -> bool;

    /// Drops cached dry-layout sizes and dry baselines, keeping cached
    /// intrinsic dimensions. Returns `true` if any dry entry was cleared.
    fn clear_dry(&mut self) -> bool {
        false
    }

    /// Drops the backing allocation when no cached answers remain, giving back
    /// the room under memory pressure without altering [`Self::has_answers`].
    fn release_empty_room(&mut self) {}
}

impl ProtocolLayoutCache for BoxLayoutCache {
    fn has_answers(&self) -> bool {
        self.slots.as_ref().is_some_and(|slots| {
            !slots.intrinsic_dimensions.is_empty()
                || !slots.dry_layout_sizes.is_empty()
                || !slots.dry_baselines.is_empty()
                || !slots.content_sizes.is_empty()
        })
    }

    fn clear(&mut self) -> bool {
        let had_cache = self.has_answers();
        if let Some(slots) = self.slots.as_mut().filter(|_| had_cache) {
            // Keep the single boxed allocation so the next frame reuses it
            // with zero heap allocations.
            slots.intrinsic_dimensions.clear();
            slots.dry_layout_sizes.clear();
            slots.dry_baselines.clear();
            slots.content_sizes.clear();
        }
        had_cache
    }

    fn clear_dry(&mut self) -> bool {
        Self::clear_dry(self)
    }

    fn release_empty_room(&mut self) {
        if self.slots.is_some() && !self.has_answers() {
            self.slots = None;
        }
    }
}

/// Sliver nodes carry no layout cache yet: the sliver protocol's
/// geometry is scroll-driven and none of its objects expose intrinsic
/// queries today. `clear` reporting `false` means sliver invalidation
/// never escalates past a boundary on cache grounds.
impl ProtocolLayoutCache for () {
    fn clear(&mut self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_cache_is_pointer_sized_and_warm_slots_are_bounded() {
        assert_eq!(
            std::mem::size_of::<BoxLayoutCache>(),
            std::mem::size_of::<usize>()
        );
        assert!(std::mem::size_of::<InlineSlots>() <= 1024);
    }

    #[test]
    fn release_empty_room_drops_cleared_slots_and_keeps_live_answers() {
        let mut cache = BoxLayoutCache::default();
        cache.insert_intrinsic(IntrinsicDimension::MinWidth, 100.0, 42.0);
        assert!(cache.slots.is_some());

        // Live answers stay intact so ancestor invalidation escalation holds.
        cache.release_empty_room();
        assert!(cache.slots.is_some());
        assert_eq!(
            cache.peek_intrinsic(IntrinsicDimension::MinWidth, 100.0),
            Some(42.0)
        );

        // Once cleared, release_empty_room frees the boxed inline tables.
        assert!(cache.clear());
        assert!(cache.slots.is_some());
        cache.release_empty_room();
        assert!(cache.slots.is_none());
    }

    #[test]
    fn intrinsics_dry_layout_and_baselines_round_trip_and_clear_separately() {
        let mut cache = BoxLayoutCache::default();
        assert!(!cache.clear());
        assert!(!cache.clear_dry());

        let c1 = BoxConstraints::loose(Size::new(200.0, 100.0));
        let c2 = BoxConstraints::tight(Size::new(80.0, 40.0));

        cache.insert_intrinsic(IntrinsicDimension::MinWidth, 100.0, 42.0);
        cache.insert_intrinsic(IntrinsicDimension::MaxHeight, 200.0, 84.0);
        cache.insert_dry_layout(c1, Size::new(120.0, 60.0));
        cache.insert_dry_baseline(c1, TextBaseline::Alphabetic, Some(14.5));
        cache.insert_dry_baseline(c1, TextBaseline::Ideographic, None);
        cache.insert_dry_baseline(c2, TextBaseline::Alphabetic, Some(11.0));

        assert_eq!(
            cache.peek_intrinsic(IntrinsicDimension::MinWidth, 100.0),
            Some(42.0)
        );
        assert_eq!(
            cache.peek_intrinsic(IntrinsicDimension::MaxHeight, 200.0),
            Some(84.0)
        );
        assert_eq!(cache.peek_dry_layout(c1), Some(Size::new(120.0, 60.0)));
        assert_eq!(
            cache.peek_dry_baseline(c1, TextBaseline::Alphabetic),
            Some(Some(14.5))
        );
        assert_eq!(
            cache.peek_dry_baseline(c1, TextBaseline::Ideographic),
            Some(None)
        );
        assert_eq!(
            cache.peek_dry_baseline(c2, TextBaseline::Alphabetic),
            Some(Some(11.0))
        );

        // clear_dry drops dry layout and baselines while preserving intrinsics.
        assert!(cache.clear_dry());
        assert!(!cache.clear_dry());
        assert_eq!(cache.peek_dry_layout(c1), None);
        assert_eq!(cache.peek_dry_baseline(c1, TextBaseline::Alphabetic), None);
        assert_eq!(
            cache.peek_intrinsic(IntrinsicDimension::MinWidth, 100.0),
            Some(42.0)
        );

        // clear drops remaining intrinsics and signals escalation.
        assert!(cache.clear());
        assert!(!cache.clear());
        assert_eq!(
            cache.peek_intrinsic(IntrinsicDimension::MinWidth, 100.0),
            None
        );
    }

    #[test]
    fn overflow_evicts_oldest_in_ring_order_and_preserves_invalidation_signal() {
        let mut cache = BoxLayoutCache::default();
        for i in 0..(DRY_LAYOUT_CAP + 4) {
            let c = BoxConstraints::tight(Size::new(i as f64, 10.0));
            cache.insert_dry_layout(c, Size::new(i as f64, 10.0));
        }

        // Oldest 4 entries were evicted; latest DRY_LAYOUT_CAP entries remain hot.
        for i in 0..4 {
            let c = BoxConstraints::tight(Size::new(i as f64, 10.0));
            assert_eq!(cache.peek_dry_layout(c), None);
        }
        for i in 4..(DRY_LAYOUT_CAP + 4) {
            let c = BoxConstraints::tight(Size::new(i as f64, 10.0));
            assert_eq!(cache.peek_dry_layout(c), Some(Size::new(i as f64, 10.0)));
        }

        // Updating an existing key in place does not evict another entry.
        let existing = BoxConstraints::tight(Size::new(5.0, 10.0));
        cache.insert_dry_layout(existing, Size::new(55.0, 10.0));
        assert_eq!(cache.peek_dry_layout(existing), Some(Size::new(55.0, 10.0)));
        assert_eq!(
            cache.peek_dry_layout(BoxConstraints::tight(Size::new(4.0, 10.0))),
            Some(Size::new(4.0, 10.0))
        );

        assert!(cache.clear());
    }
}
