//! Tests for the protocol-agnostic [`Virtualizer`].
//!
//! Two layers:
//! - **Unit tests** pin specific behaviours (dual-range query, anchor
//!   correction, Estimated→Exact, boundary/edge cases, `O(log n)` seek scaling).
//! - **Property tests** ([`prop`]) run random op sequences against a naive
//!   `Vec<ItemExtent>` oracle, asserting the windowing invariants hold and the
//!   backing tree stays balanced.

use super::*;

const EPS: f64 = 1e-3;

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() <= EPS
}

// ============================================================================
// Construction, len, total_extent, Estimated -> Exact
// ============================================================================

// ============================================================================
// query: dual band + leading_offset
// ============================================================================

// ============================================================================
// Anchor correction — the jitter killer
// ============================================================================

#[test]
fn anchor_correction_keeps_content_stationary() {
    // Concretely: anchor item's pixel position must move by exactly `delta`,
    // and adding `delta` to the scroll offset cancels it.
    let mut v = Virtualizer::new(10, 10.0);
    let anchor_idx = 5;
    let before = v.offset_of(anchor_idx); // 50
    let corr = v
        .set_measured(2, 17.0, (anchor_idx, 0.0))
        .expect("above-anchor re-measure must emit a correction");
    let after = v.offset_of(anchor_idx); // 57
    assert!(
        approx(after - before, corr.delta),
        "anchor moved by {} but correction was {}",
        after - before,
        corr.delta
    );
}

// ============================================================================
// set_count — append and truncate
// ============================================================================

// ============================================================================
// splice — the edit in the middle, and the anchor it moves
// ============================================================================

/// Ten items, item `i` measured at `11 + i` px: every extent distinct, so an
/// item that moves to the wrong index or loses its measurement shows.
fn measured_ten() -> Virtualizer {
    let mut v = Virtualizer::new(10, 10.0);
    for i in 0..10 {
        let _ = v.set_measured(i, 11.0 + i as f64, (0, 0.0));
    }
    v
}

fn measured(extent: f64) -> ItemExtent {
    ItemExtent::Measured { extent }
}

/// A splice the test knows to be in range.
fn spliced(
    v: &mut Virtualizer,
    at: usize,
    removed: usize,
    inserted: usize,
    anchor: (usize, f64),
) -> SplicedAnchor {
    v.splice(at, removed, inserted, anchor)
        .expect("the test's splice is in range")
}

#[test]
fn a_splice_keeps_the_extents_on_both_sides() {
    let unmeasured = Some(ItemExtent::Unmeasured { hint: 10.0 });
    // (at, removed, inserted): a replacement, an insert at the top, a delete
    // to the end, and a removal past the end, which is clamped to it.
    for (at, removed, inserted) in [(3, 2, 4), (0, 0, 3), (4, 6, 0), (8, 5, 1)] {
        let mut v = measured_ten();
        let _ = spliced(&mut v, at, removed, inserted, (0, 0.0));
        let removed = removed.min(10 - at);
        let case = format!("splice({at}, {removed}, {inserted})");

        assert_eq!(v.len(), 10 - removed + inserted, "{case}: count");
        for i in 0..at {
            assert_eq!(
                v.extent_of(i),
                Some(measured(11.0 + i as f64)),
                "{case}: item {i}"
            );
        }
        for i in at..at + inserted {
            assert_eq!(v.extent_of(i), unmeasured, "{case}: inserted item {i}");
        }
        for old in at + removed..10 {
            let new = old - removed + inserted;
            assert_eq!(
                v.extent_of(new),
                Some(measured(11.0 + old as f64)),
                "{case}: item {old} now at {new}"
            );
        }
        assert_eq!(v.extent_of(v.len()), None, "{case}: past the end");
        assert_eq!(v.measured_count(), 10 - removed, "{case}: measured count");

        let expected_total: f64 = (0..at)
            .chain(at + removed..10)
            .map(|i| 11.0 + i as f64)
            .sum::<f64>()
            + 10.0 * inserted as f64;
        assert!(
            approx(v.total_extent().value(), expected_total),
            "{case}: total {} != {expected_total}",
            v.total_extent().value()
        );
        if inserted == 0 {
            assert_eq!(v.total_extent(), Extent::Exact(v.total_extent().value()));
        } else {
            assert!(matches!(v.total_extent(), Extent::Estimated(_)), "{case}");
        }
        // The running mean holds only the measurements that are left.
        let mean = v.measured_mean().expect("measured items remain");
        let expected_mean = (expected_total - 10.0 * inserted as f64) / (10 - removed) as f64;
        assert!(
            approx(mean, expected_mean),
            "{case}: mean {mean} != {expected_mean}"
        );
    }

    // Into an empty list: the items arrive, and the anchor, which named no
    // item, stays at the seed with no correction.
    let mut v = Virtualizer::new(0, 10.0);
    let result = spliced(&mut v, 0, 0, 3, (0, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (0, 0.0),
            correction: None
        }
    );
    assert_eq!(v.anchor_item(), (0, 0.0));
    assert_eq!(v.len(), 3);
    assert_eq!(v.extent_of(2), unmeasured);
    assert_eq!(v.total_extent(), Extent::Estimated(30.0));

    // Every item removed: an empty list, an empty tally, the seed anchor.
    let mut v = measured_ten();
    let _ = spliced(&mut v, 0, 10, 0, (0, 0.0));
    assert!(v.is_empty());
    assert_eq!(v.anchor_item(), (0, 0.0));
    assert_eq!(v.measured_count(), 0);
    assert_eq!(v.measured_mean(), None);
    assert_eq!(v.total_extent(), Extent::Exact(0.0));

    // A splice that removes every measurement leaves no phantom total behind:
    // measured in one order and tallied in index order, the sums differ in
    // their last bit, which would skew the next mean.
    let mut v = Virtualizer::new(4, 10.0);
    for (i, extent) in [(2, 12.345), (0, 0.1), (1, 0.2)] {
        let _ = v.set_measured(i, extent, (0, 0.0));
    }
    let _ = spliced(&mut v, 0, 3, 0, (0, 0.0));
    assert_eq!(v.measured_mean(), None);
    let _ = v.set_measured(0, 0.001, (0, 0.0));
    assert_eq!(v.measured_mean(), Some(0.001));
}

#[test]
fn a_splice_leaves_no_equal_runs_side_by_side() {
    // Every 50th item measured at 30 px among 20 px estimates: runs
    // alternate measured, unmeasured, over a tree several levels deep, and
    // there are exactly two runs per measured item.
    let mut v = Virtualizer::new(100_000, 20.0);
    for i in (0..100_000).step_by(50) {
        let _ = v.set_measured(i, 30.0, (0, 0.0));
    }
    let two_runs_per_measurement = |v: &Virtualizer, case: &str| {
        assert_eq!(v.tree.seams(), 0, "{case}: equal runs side by side");
        assert_eq!(v.tree.run_count(), 2 * v.measured_count(), "{case}: runs");
        v.tree
            .check_invariants()
            .unwrap_or_else(|e| panic!("{case}: {e}"));
    };
    assert!(
        v.tree.depth() >= 4,
        "the case needs joins above leaf height"
    );
    two_runs_per_measurement(&v, "before");

    // A measured item leaves: the estimates on both sides become one run.
    let _ = spliced(&mut v, 500, 1, 0, (0, 0.0));
    two_runs_per_measurement(&v, "a measured item removed");
    // A measured item replaced by an estimate: the same, with the insert.
    let _ = spliced(&mut v, 999, 1, 1, (0, 0.0));
    two_runs_per_measurement(&v, "a measured item replaced");
    // Estimates inserted inside a run of estimates join it.
    let _ = spliced(&mut v, 25, 0, 3, (0, 0.0));
    two_runs_per_measurement(&v, "estimates inserted among estimates");
    // A range that spans many measured items: what is left on both sides
    // of it meets as one run.
    let _ = spliced(&mut v, 2_010, 3_000, 0, (0, 0.0));
    two_runs_per_measurement(&v, "a range of many runs removed");
}

#[test]
fn a_splice_moves_the_anchor_with_its_item() {
    // After the edit: index shifts by inserted - removed, sub-offset kept,
    // and the result names where it landed for the next edit.
    let mut v = measured_ten();
    let first = spliced(&mut v, 2, 1, 3, (6, 2.5));
    assert_eq!(first.anchor, (8, 2.5));
    let second = spliced(&mut v, 0, 4, 0, first.anchor);
    assert_eq!(second.anchor, (4, 2.5));
    // An insert at the anchor's own index goes before it.
    let third = spliced(&mut v, 4, 0, 2, second.anchor);
    assert_eq!(third.anchor, (6, 2.5));
    assert_eq!(v.anchor_item(), third.anchor);

    // Before the edit: the anchor stays.
    let mut v = measured_ten();
    let result = spliced(&mut v, 2, 3, 7, (1, 4.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (1, 4.0),
            correction: None
        }
    );

    // The caller's anchor wins over a stale one the virtualizer stored: an
    // earlier pass anchored item 3, the list has since scrolled to item 200,
    // and an insert at 100 sits above what the user sees.
    let mut v = Virtualizer::new(1000, 24.0);
    let _ = v.set_measured(3, 24.0, (3, 0.0));
    let result = spliced(&mut v, 100, 0, 5, (200, 0.0));
    assert_eq!(result.anchor, (205, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection { delta: 5.0 * 24.0 })
    );

    // An out-of-range anchor names no content: the stored anchor still
    // moves with its item, and there is no correction.
    let mut v = measured_ten();
    let _ = spliced(&mut v, 0, 0, 0, (6, 0.0));
    let result = spliced(&mut v, 2, 0, 3, (10, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (9, 0.0),
            correction: None
        }
    );
}

#[test]
fn a_splice_above_the_anchor_returns_its_correction() {
    let mut v = measured_ten();
    let before = v.offset_of(6);
    // Item 2 (13 px) leaves, three 10 px estimates arrive: +17 px above.
    let result = spliced(&mut v, 2, 1, 3, (6, 0.0));
    let correction = result
        .correction
        .expect("an edit above the anchor moves it");
    assert_eq!(correction.delta, v.offset_of(8) - before);
    assert_eq!(correction.delta, 17.0);

    // A delete above: the anchor moves up by what left.
    let before = v.offset_of(8);
    let result = spliced(&mut v, 0, 2, 0, result.anchor);
    assert_eq!(result.anchor, (6, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection {
            delta: -(11.0 + 12.0)
        })
    );
    assert_eq!(v.offset_of(6) - before, -(11.0 + 12.0));

    // Below the anchor: no correction, and the anchor's offset is unchanged.
    let before = v.offset_of(6);
    let result = spliced(&mut v, 7, 2, 5, result.anchor);
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (6, 0.0),
            correction: None
        }
    );
    assert_eq!(v.offset_of(6), before);
}

#[test]
fn a_splice_that_moves_no_content_returns_no_correction() {
    // Twenty fractional extents in index order: a tree of several leaves
    // whose prefix sums round differently once a splice regroups them, so a
    // correction taken as the difference of two offsets would not be zero.
    let extents: Vec<f64> = (0..20).map(|i| 0.1 * f64::from(i + 1)).collect();
    let build = || {
        let mut v = Virtualizer::new(20, extents[2]);
        for (i, &extent) in extents.iter().enumerate() {
            let _ = v.set_measured(i, extent, (0, 0.0));
        }
        v
    };

    // A removal that begins at the anchor leaves the anchored content where
    // it was.
    let mut v = build();
    let before = v.offset_of(8);
    let result = spliced(&mut v, 8, 1, 0, (8, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (8, 0.0),
            correction: None
        }
    );
    assert_ne!(
        v.offset_of(8) - before,
        0.0,
        "the case must be one where two offsets disagree"
    );

    // Item 2, measured at the default estimate, replaced by an estimate above
    // the anchor: the same extent leaves and arrives.
    let mut v = build();
    let result = spliced(&mut v, 2, 1, 1, (15, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (15, 0.0),
            correction: None
        }
    );
    assert_eq!(
        v.extent_of(2),
        Some(ItemExtent::Unmeasured { hint: extents[2] })
    );
}

#[test]
fn a_splice_of_a_removed_anchor_lands_on_the_edit() {
    // Removed from the middle: the anchor lands on the first inserted item,
    // and the correction brings the edit to where the anchor was.
    let mut v = measured_ten();
    let before = v.offset_of(5);
    let result = spliced(&mut v, 3, 4, 2, (5, 3.0));
    assert_eq!(result.anchor, (3, 0.0));
    let correction = result
        .correction
        .expect("items between the edit and the anchor left");
    assert_eq!(correction.delta, v.offset_of(3) - before);
    assert_eq!(correction.delta, -(14.0 + 15.0));

    // The anchor is the first removed item: it lands where it was.
    let mut v = measured_ten();
    let result = spliced(&mut v, 3, 2, 0, (3, 1.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (3, 0.0),
            correction: None
        }
    );

    // Removed with the whole tail: the anchor lands on the last item left,
    // and the correction is measured to that item.
    let mut v = measured_ten();
    let before = v.offset_of(8);
    let result = spliced(&mut v, 7, 3, 0, (8, 0.0));
    assert_eq!(result.anchor, (6, 0.0));
    let correction = result
        .correction
        .expect("items 6 and 7 sat above the anchor");
    assert_eq!(correction.delta, v.offset_of(6) - before);
    assert_eq!(correction.delta, -(17.0 + 18.0));

    // Removed with every item: the content above it is gone.
    let mut v = measured_ten();
    let result = spliced(&mut v, 0, 10, 0, (5, 0.0));
    assert_eq!(result.anchor, (0, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection {
            delta: -(11.0 + 12.0 + 13.0 + 14.0 + 15.0)
        })
    );
}

#[test]
fn a_splice_or_a_measure_past_the_end_changes_nothing() {
    let mut v = measured_ten();
    let _ = v.set_measured(0, 11.0, (4, 1.0));
    let total = v.total_extent();
    assert_eq!(
        v.splice(11, 0, 1, (6, 0.0)),
        Err(SpliceOutOfRange { at: 11, len: 10 })
    );
    assert_eq!(v.len(), 10);
    assert_eq!(v.measured_count(), 10);
    assert_eq!(v.total_extent(), total);
    assert_eq!(v.anchor_item(), (4, 1.0));

    assert_eq!(v.set_measured(10, 99.0, (6, 0.0)), None);
    assert_eq!(v.len(), 10);
    assert_eq!(v.measured_count(), 10);
    assert_eq!(v.total_extent(), total);
    assert_eq!(v.anchor_item(), (4, 1.0));
}

#[test]
fn a_splice_of_an_unbounded_list_keeps_it_endless() {
    let mut v = Virtualizer::new(usize::MAX, 24.0);
    for i in 0..4 {
        let _ = v.set_measured(i, 30.0 + i as f64, (3, 0.0));
    }
    // An insert near the top: the items after it keep their extents at their
    // shifted indices, and what passes `usize::MAX` falls off the far end.
    let result = spliced(&mut v, 1, 0, 5, (3, 0.0));
    assert_eq!(v.len(), usize::MAX);
    assert_eq!(result.anchor, (8, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection { delta: 5.0 * 24.0 })
    );
    assert_eq!(v.extent_of(0), Some(measured(30.0)));
    assert_eq!(v.extent_of(6), Some(measured(31.0)));
    assert_eq!(v.extent_of(8), Some(measured(33.0)));
    assert_eq!(v.measured_count(), 4);

    // A delete of nearly every item finishes, which an item-wise edit would
    // not.
    let _ = spliced(&mut v, 2, usize::MAX - 10, 0, result.anchor);
    assert_eq!(v.len(), 10);
    assert_eq!(v.extent_of(0), Some(measured(30.0)));
    assert_eq!(v.measured_count(), 1);
    assert_eq!(v.anchor_item(), (2, 0.0));

    // An anchor pushed off the far end is clamped to the last item with no
    // correction, and the measurements pushed off leave the tally and its
    // total. The items that fall off are large, so a correction measured
    // against the new end of the list would show at offsets this far out.
    let mut v = Virtualizer::new(usize::MAX, 1.0);
    let anchor = (usize::MAX - 2, 0.0);
    let _ = v.set_measured(0, 2.0, anchor);
    for i in usize::MAX - 5..usize::MAX - 2 {
        let _ = v.set_measured(i, 1e9, anchor);
    }
    let _ = v.set_measured(usize::MAX - 1, 7.0, anchor);
    assert_eq!(v.measured_count(), 5);
    let result = spliced(&mut v, 0, 0, 5, (usize::MAX - 2, 6.5));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (usize::MAX - 1, 0.0),
            correction: None
        }
    );
    assert_eq!(v.extent_of(5), Some(measured(2.0)));
    assert_eq!(v.measured_count(), 1);
    assert_eq!(v.measured_mean(), Some(2.0));
    assert_eq!(
        v.extent_of(usize::MAX - 1),
        Some(ItemExtent::Unmeasured { hint: 1.0 })
    );
}

#[test]
fn a_splice_past_the_sentinel_truncates_a_deep_tree() {
    // Twenty distinct measurements at each end of an endless list: a tree
    // of several levels, so the far-end cut descends internal nodes.
    let build = || {
        let mut v = Virtualizer::new(usize::MAX, 24.0);
        for i in 0..20 {
            let _ = v.set_measured(i, 30.0 + i as f64, (0, 0.0));
            let _ = v.set_measured(usize::MAX - 20 + i, 1000.0 + i as f64, (0, 0.0));
        }
        v
    };
    let v = build();
    assert!(v.tree.depth() >= 2, "the case needs an internal root");

    // Ten inserted at the top push the last ten measurements off.
    let mut v = build();
    let _ = spliced(&mut v, 0, 0, 10, (0, 0.0));
    assert_eq!(v.len(), usize::MAX);
    assert_eq!(v.measured_count(), 30);
    assert_eq!(v.measured_mean(), Some((790.0 + 10_045.0) / 30.0));
    assert_eq!(v.extent_of(10), Some(measured(30.0)));
    assert_eq!(v.extent_of(usize::MAX - 1), Some(measured(1009.0)));
    v.tree
        .check_invariants()
        .unwrap_or_else(|e| panic!("after a far-end cut: {e}"));

    // An insert of `usize::MAX` items is clamped to the room left: every
    // item from the edit on is pushed off, and the count stays at the
    // sentinel.
    let mut v = build();
    let result = spliced(&mut v, 5, 0, usize::MAX, (2, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (2, 0.0),
            correction: None
        }
    );
    assert_eq!(v.len(), usize::MAX);
    assert_eq!(v.measured_count(), 5);
    // The measured item at the edit, the rest of its run, fell off with
    // its extent: the mean holds only items 0 to 4.
    assert_eq!(v.measured_mean(), Some(32.0));
    assert_eq!(v.extent_of(4), Some(measured(34.0)));
    assert_eq!(v.extent_of(5), Some(ItemExtent::Unmeasured { hint: 24.0 }));
    assert_eq!(
        v.extent_of(usize::MAX - 1),
        Some(ItemExtent::Unmeasured { hint: 24.0 })
    );
    v.tree
        .check_invariants()
        .unwrap_or_else(|e| panic!("after a clamped insert: {e}"));
}

// ============================================================================
// extent_of
// ============================================================================

#[test]
fn extent_of_returns_what_set_measured_stored() {
    let mut v = Virtualizer::new(4, 10.0);
    let _ = v.set_measured(0, 12.345, (0, 0.0));
    let _ = v.set_measured(1, 33.3, (0, 0.0));
    let _ = v.set_measured(2, 100.0, (0, 0.0));

    // The extents above item 2 do not sum exactly, so the difference of two
    // offsets is not what was stored. That is the case this read is for.
    assert_ne!(v.offset_of(3) - v.offset_of(2), 100.0);
    assert_eq!(v.extent_of(2), Some(measured(100.0)));
    assert_eq!(v.extent_of(0), Some(measured(12.345)));
    assert_eq!(v.extent_of(3), Some(ItemExtent::Unmeasured { hint: 10.0 }));
    assert_eq!(v.extent_of(4), None);
}

// ============================================================================
// invalidate_from
// ============================================================================

// ============================================================================
// scroll_to_item
// ============================================================================

// ============================================================================
// O(log n) seek both directions on 10k items
// ============================================================================

// ============================================================================
// Boundary edge cases: offset==0 and offset==total
// ============================================================================

// ============================================================================
// Property tests vs a naive Vec<ItemExtent> oracle
// ============================================================================

/// A float in `[lo, hi]` drawn WITHOUT proptest's uniform float sampler.
///
/// That sampler panics from inside its own strategy on some seeds (#889:
/// `assertion failed: self.low - result < self.intervals.step`,
/// `proptest-1.11.0/src/num/float_samplers.rs:466`), which fires while
/// *generating* a value, before any assertion here runs.
///
/// The grid is 2^24 steps, not a round decimal, so subpixel and
/// near-degenerate geometry stays reachable: across a 20,000 px range that is
/// ~0.0012 px between neighbours. A coarse grid would quietly narrow these
/// tests to whole-pixel cases, which is the opposite of what a geometry
/// property suite is for.
fn extent_in(lo: f64, hi: f64) -> impl proptest::strategy::Strategy<Value = f64> {
    const STEPS: u32 = 1 << 24;
    use proptest::strategy::Strategy as _;
    (0u32..=STEPS).prop_map(move |n| {
        let t = f64::from(n) / f64::from(STEPS);
        lo + t * (hi - lo)
    })
}

mod prop {
    use super::*;
    use proptest::prelude::*;

    /// Compares two extent sums that were accumulated in different orders (the
    /// tree folds leaf→summary→total, the oracle folds left→right), tolerating
    /// f64 round-off proportional to the magnitude. The invariant being checked
    /// is "same sum up to float accumulation", not bit-exact equality — exact
    /// equality across two summation orders is not a real property of f64.
    fn approx_sum(a: f64, b: f64) -> bool {
        let tol = 1e-3 + 1e-4 * a.abs().max(b.abs());
        (a - b).abs() <= tol
    }

    /// Naive reference model: a flat `Vec` of extents. Every invariant the
    /// `Virtualizer` claims is checked against this `O(n)` oracle.
    #[derive(Debug, Clone, Default)]
    struct Oracle {
        items: Vec<ItemExtent>,
        default_estimate: f64,
    }

    impl Oracle {
        fn new(count: usize, default_estimate: f64) -> Self {
            Self {
                items: vec![
                    ItemExtent::Unmeasured {
                        hint: default_estimate
                    };
                    count
                ],
                default_estimate,
            }
        }

        fn set_count(&mut self, n: usize) {
            let est = self.default_estimate;
            self.items.resize(n, ItemExtent::Unmeasured { hint: est });
        }

        fn set_measured(&mut self, index: usize, extent: f64) {
            if index < self.items.len() {
                self.items[index] = ItemExtent::Measured {
                    extent: extent.max(0.0),
                };
            }
        }

        fn invalidate_from(&mut self, index: usize) {
            let est = self.default_estimate;
            for it in self.items.iter_mut().skip(index) {
                *it = ItemExtent::Unmeasured { hint: est };
            }
        }

        fn splice(&mut self, at: usize, removed: usize, inserted: usize) {
            let est = self.default_estimate;
            let end = at + removed.min(self.items.len() - at);
            self.items.splice(
                at..end,
                std::iter::repeat_n(ItemExtent::Unmeasured { hint: est }, inserted),
            );
        }

        fn measured_mean(&self) -> Option<f64> {
            let measured: Vec<f64> = self
                .items
                .iter()
                .filter(|i| i.is_measured())
                .map(ItemExtent::extent)
                .collect();
            (!measured.is_empty()).then(|| measured.iter().sum::<f64>() / measured.len() as f64)
        }

        fn total(&self) -> f64 {
            self.items.iter().map(ItemExtent::extent).sum()
        }

        fn offset_of(&self, index: usize) -> f64 {
            self.items.iter().take(index).map(ItemExtent::extent).sum()
        }

        fn measured_count(&self) -> usize {
            self.items.iter().filter(|i| i.is_measured()).count()
        }

        /// First item whose span `[start, start+extent)` contains `offset`
        /// (clamped to `[0, total]`), matching the tree's seek contract.
        fn seek(&self, offset: f64) -> usize {
            let n = self.items.len();
            if n == 0 {
                return 0;
            }
            let total = self.total();
            if offset <= 0.0 {
                return 0;
            }
            if offset >= total {
                return n - 1;
            }
            let mut acc = 0.0;
            for (i, it) in self.items.iter().enumerate() {
                let e = it.extent();
                if acc + e > offset {
                    return i;
                }
                acc += e;
            }
            n - 1
        }
    }

    /// One randomized operation against both the `Virtualizer` and the oracle.
    #[derive(Debug, Clone)]
    enum Op {
        SetCount(usize),
        SetMeasured {
            index: usize,
            extent: f64,
        },
        InvalidateFrom(usize),
        Splice {
            at: usize,
            removed: usize,
            inserted: usize,
            /// The caller's anchor index, taken modulo two past the length,
            /// so it is sometimes out of range.
            anchor: usize,
        },
        /// Stores an anchor through `scroll_to_item`, the one a splice keeps
        /// when the caller's is out of range.
        ScrollTo(usize),
    }

    fn op_strategy() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0usize..200).prop_map(Op::SetCount),
            (0usize..200, extent_in(0.1, 100.0))
                .prop_map(|(index, extent)| Op::SetMeasured { index, extent }),
            (0usize..200).prop_map(Op::InvalidateFrom),
        ]
    }

    /// The ops of [`op_strategy`] with splices and anchor moves among them.
    fn splice_op_strategy() -> impl Strategy<Value = Op> {
        // Small edits and edits that span many leaves; the truncating ops of
        // `op_strategy` are rare, so the trees stay deep.
        let span = || prop_oneof![0usize..8, 0usize..600];
        prop_oneof![
            6 => (0usize..4000, span(), span(), 0usize..4000).prop_map(
                |(at, removed, inserted, anchor)| Op::Splice { at, removed, inserted, anchor }
            ),
            2 => (0usize..4000).prop_map(Op::ScrollTo),
            3 => (0usize..4000, extent_in(0.1, 100.0))
                .prop_map(|(index, extent)| Op::SetMeasured { index, extent }),
            1 => op_strategy(),
        ]
    }

    /// Applies `op` to both models. `index`-bearing ops are taken modulo the
    /// current length so they stay in range as the list resizes.
    fn apply(op: &Op, v: &mut Virtualizer, oracle: &mut Oracle) {
        match *op {
            Op::SetCount(n) => {
                v.set_count(n);
                oracle.set_count(n);
            }
            Op::SetMeasured { index, extent } => {
                if !oracle.items.is_empty() {
                    let i = index % oracle.items.len();
                    let anchor = v.anchor_item();
                    v.set_measured(i, extent, anchor);
                    oracle.set_measured(i, extent);
                }
            }
            Op::InvalidateFrom(index) => {
                let len = oracle.items.len();
                let i = if len == 0 { 0 } else { index % (len + 1) };
                v.invalidate_from(i);
                oracle.invalidate_from(i);
            }
            Op::Splice { .. } => {
                unreachable!("splice_matches_the_item_wise_model applies its splices itself")
            }
            Op::ScrollTo(index) => {
                if !oracle.items.is_empty() {
                    let _ = v.scroll_to_item(index % oracle.items.len(), 0.0, 100.0);
                }
            }
        }
    }

    /// Where the item-wise model puts `anchor` after
    /// `oracle.splice(at, removed, inserted)`, and the correction it expects:
    /// `None` where none may be returned, else the change of the landed
    /// item's offset. `before` is the model's length and the anchor item's
    /// offset before the edit; `caller_in_range` whether `anchor` is the
    /// caller's own rather than the stored one.
    fn spliced_anchor(
        oracle: &Oracle,
        before: (usize, f64),
        anchor: (usize, f64),
        caller_in_range: bool,
        (at, removed, inserted): (usize, usize, usize),
    ) -> ((usize, f64), Option<f64>) {
        let (len, offset_before) = before;
        if len == 0 || anchor.0 < at {
            return (anchor, None);
        }
        let removed = removed.min(len - at);
        let new_len = oracle.items.len();
        let (landed, delta) = if anchor.0 >= at + removed {
            let moved = anchor.0 - removed + inserted;
            (
                (moved, anchor.1),
                Some(oracle.offset_of(moved) - offset_before),
            )
        } else if anchor.0 == at && at < new_len {
            // A removal that begins at the anchor moves no content.
            ((at, 0.0), None)
        } else {
            let landed = if at < new_len {
                at
            } else {
                new_len.saturating_sub(1)
            };
            (
                (landed, 0.0),
                Some(oracle.offset_of(landed) - offset_before),
            )
        };
        (landed, delta.filter(|_| caller_in_range))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]

        /// (a) total_extent == naive sum; (b) offset_of == naive prefix-sum;
        /// (c) query round-trips; (d) tree stays balanced; (e) count matches.
        #[test]
        fn invariants_hold_under_random_ops(
            initial_count in 0usize..100,
            default_estimate in extent_in(0.5, 50.0),
            ops in proptest::collection::vec(op_strategy(), 0..120),
        ) {
            let mut v = Virtualizer::new(initial_count, default_estimate);
            let mut oracle = Oracle::new(initial_count, default_estimate);

            for op in &ops {
                apply(op, &mut v, &mut oracle);

                // (e) count.
                prop_assert_eq!(v.len(), oracle.items.len());

                // (d) balance + summary correctness (debug-only invariant check).
                v.tree
                    .check_invariants()
                    .map_err(|e| TestCaseError::fail(format!("tree invariant: {e}")))?;
                // Depth must be logarithmic: a balanced B-tree with branching
                // factor >= MIN(=B) over n items has depth <= log_B(n) + 1.
                let n = v.len();
                let max_depth = depth_bound(n);
                prop_assert!(
                    v.tree.depth() <= max_depth,
                    "depth {} exceeds log-bound {} for n={}",
                    v.tree.depth(), max_depth, n
                );

                // (a) total.
                prop_assert!(
                    approx_sum(v.total_extent().value(), oracle.total()),
                    "total {} != oracle {}", v.total_extent().value(), oracle.total()
                );

                // measured_count must agree, and the Exact/Estimated tag with it.
                prop_assert_eq!(v.measured_count(), oracle.measured_count());
                let all_measured = v.len() == v.measured_count();
                match v.total_extent() {
                    Extent::Exact(_) => prop_assert!(all_measured),
                    Extent::Estimated(_) => prop_assert!(!all_measured),
                }
            }

            // (b) offset_of == naive prefix-sum, at every index incl. len().
            for i in 0..=v.len() {
                prop_assert!(
                    approx_sum(v.offset_of(i), oracle.offset_of(i)),
                    "offset_of({}) {} != oracle {}", i, v.offset_of(i), oracle.offset_of(i)
                );
            }

            // (c) query round-trip. The robust law is tree-self-consistent span
            // containment: the item `query` returns for `off` has a span (per the
            // tree's own offset_of) that contains `off`. We also check agreement
            // with the oracle's seek, tolerating a ±1 index difference only when
            // `off` is within float tolerance of the shared item boundary (a
            // sampled offset can land exactly on an edge, where two summation
            // orders legitimately disagree on which side it falls).
            let total = oracle.total();
            if !v.is_empty() && total > 0.0 {
                for k in 0..=20u32 {
                    let off = total * (k as f64) / 20.0;
                    let r = v.query(&ScrollWindow::new(off, 1.0));

                    if off < total {
                        let start = v.offset_of(r.first);
                        let end = v.offset_of(r.first + 1);
                        let tol = 1e-3 + 1e-4 * total;
                        prop_assert!(
                            start <= off + tol && off < end + tol,
                            "offset {} not within item {}'s span [{}, {})",
                            off, r.first, start, end
                        );
                    }

                    let oracle_idx = oracle.seek(off);
                    let agree = r.first == oracle_idx
                        || (r.first.abs_diff(oracle_idx) == 1
                            && approx_sum(v.offset_of(r.first.max(oracle_idx)), off));
                    prop_assert!(
                        agree,
                        "query.first {} vs oracle {} for offset {} (not a boundary tie)",
                        r.first, oracle_idx, off
                    );
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// `splice` against `Vec::splice` on the item-wise model, over trees
        /// of up to 2000 distinct runs (four levels), so the cuts and joins
        /// meet subtrees of every height: the items, their extents read back
        /// exactly, the offsets, the measured tally and its mean, the tree's
        /// balance, and the anchor with its correction.
        #[test]
        fn splice_matches_the_item_wise_model(
            measured_head in proptest::collection::vec(extent_in(0.1, 100.0), 0..2000),
            unmeasured_tail in 0usize..60,
            default_estimate in extent_in(0.5, 50.0),
            ops in proptest::collection::vec(splice_op_strategy(), 0..80),
        ) {
            let count = measured_head.len() + unmeasured_tail;
            let mut v = Virtualizer::new(count, default_estimate);
            let mut oracle = Oracle::new(count, default_estimate);
            for (i, &extent) in measured_head.iter().enumerate() {
                let _ = v.set_measured(i, extent, (0, 0.0));
                oracle.set_measured(i, extent);
            }

            for op in &ops {
                if let Op::Splice { at, removed, inserted, anchor } = *op {
                    let len = oracle.items.len();
                    let at = at % (len + 1);
                    // An index past the end hands the splice an anchor it
                    // must ignore in favour of the stored one.
                    let caller = (anchor % (len + 2), 2.5);
                    let caller_in_range = caller.0 < len;
                    let anchor = if caller_in_range { caller } else { v.anchor_item() };
                    let offset_before = if anchor.0 < len { oracle.offset_of(anchor.0) } else { 0.0 };
                    let seams_before = v.tree.seams();
                    let result = v
                        .splice(at, removed, inserted, caller)
                        .expect("`at` is taken modulo one past the length");
                    oracle.splice(at, removed, inserted);

                    let (expected_anchor, expected_delta) = spliced_anchor(
                        &oracle,
                        (len, offset_before),
                        anchor,
                        caller_in_range,
                        (at, removed, inserted),
                    );
                    prop_assert_eq!(result.anchor, expected_anchor);
                    prop_assert_eq!(v.anchor_item(), expected_anchor);
                    match expected_delta {
                        None => prop_assert_eq!(
                            result.correction, None,
                            "splice({}, {}, {}) corrected where nothing above the anchor moved",
                            at, removed, inserted
                        ),
                        Some(expected) => {
                            let delta = result.correction.map_or(0.0, |c| c.delta);
                            prop_assert!(
                                approx_sum(delta, expected),
                                "splice({}, {}, {}) corrected {} where the model moved the anchor by {}",
                                at, removed, inserted, delta, expected
                            );
                        }
                    }
                    prop_assert!(
                        v.tree.seams() <= seams_before,
                        "splice({}, {}, {}) left equal runs side by side: {} seams, {} before",
                        at, removed, inserted, v.tree.seams(), seams_before
                    );
                } else {
                    apply(op, &mut v, &mut oracle);
                }
                assert_matches_model(&v, &oracle)?;
            }

            for (i, item) in oracle.items.iter().enumerate() {
                prop_assert_eq!(v.extent_of(i), Some(*item), "item {}", i);
            }
            prop_assert_eq!(v.extent_of(oracle.items.len()), None);
            for i in 0..=v.len() {
                prop_assert!(
                    approx_sum(v.offset_of(i), oracle.offset_of(i)),
                    "offset_of({}) {} != oracle {}", i, v.offset_of(i), oracle.offset_of(i)
                );
            }
        }
    }

    /// The per-op checks of `splice_matches_the_item_wise_model`: count,
    /// balance, total, the measured tally, its tag and its mean.
    fn assert_matches_model(v: &Virtualizer, oracle: &Oracle) -> Result<(), TestCaseError> {
        prop_assert_eq!(v.len(), oracle.items.len());
        v.tree
            .check_invariants()
            .map_err(|e| TestCaseError::fail(format!("tree invariant: {e}")))?;
        prop_assert!(
            v.tree.depth() <= depth_bound(v.len()),
            "depth {} exceeds log-bound {} for n={}",
            v.tree.depth(),
            depth_bound(v.len()),
            v.len()
        );
        prop_assert!(
            approx_sum(v.total_extent().value(), oracle.total()),
            "total {} != oracle {}",
            v.total_extent().value(),
            oracle.total()
        );
        prop_assert_eq!(v.measured_count(), oracle.measured_count());
        match (v.total_extent(), v.len() == v.measured_count()) {
            (Extent::Exact(_), true) | (Extent::Estimated(_), false) => {}
            (total, all_measured) => {
                return Err(TestCaseError::fail(format!(
                    "{total:?} with every item measured: {all_measured}"
                )));
            }
        }
        match (v.measured_mean(), oracle.measured_mean()) {
            (None, None) => {}
            (Some(mean), Some(expected)) => prop_assert!(
                approx_sum(mean, expected),
                "measured mean {} != oracle {}",
                mean,
                expected
            ),
            (mean, expected) => {
                return Err(TestCaseError::fail(format!(
                    "measured mean {mean:?} != oracle {expected:?}"
                )));
            }
        }
        Ok(())
    }

    /// A provably-safe upper bound on the depth of the balanced B-tree holding
    /// `n` items, independent of the exact branching factor.
    ///
    /// Every non-root internal node holds at least 2 children (the tree's `MIN`
    /// is well above 2), so each level at least doubles the item capacity:
    /// `capacity(depth) >= 2^(depth-1)`. Hence `depth <= log2(n) + 2`. This is a
    /// loose `O(log n)` envelope — its only job is to catch a tree that has gone
    /// linear (an unbalanced-shape regression), not to assert a tight constant.
    fn depth_bound(n: usize) -> usize {
        let mut bound = 1usize;
        let mut capacity = 2usize;
        while capacity < n.max(1) {
            capacity = capacity.saturating_mul(2);
            bound += 1;
        }
        bound + 1
    }
}
