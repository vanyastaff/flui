//! `Virtualizer`'s structural edit and stored-extent read through the
//! crate's public surface: `splice` with the `SplicedAnchor` it returns and
//! the `SpliceOutOfRangeError` it refuses with, `extent_of`, and the refusal of a
//! measurement past the end. The cases that read the tree's own invariants
//! stay beside it, in `src/virtualization/tests.rs`.

use flui_rendering::virtualization::{
    AnchorCorrection, Extent, ItemExtent, ScrollWindow, SpliceOutOfRangeError, SplicedAnchor,
    Virtualizer,
};

const EPS: f64 = 1e-3;

fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() <= EPS
}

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
    // Each landing is the leading edge of an item, and the correction moves
    // the anchored position there: after the splice, the landed item's offset
    // plus its sub-offset is the old position plus `delta`.
    let lands = |v: &Virtualizer, result: SplicedAnchor, position_before: f64, case: &str| {
        let delta = result.correction.map_or(0.0, |c| c.delta);
        assert_eq!(result.anchor.1, 0.0, "{case}: a leading edge");
        assert_eq!(v.anchor_item(), result.anchor, "{case}: stored");
        assert_eq!(
            v.offset_of(result.anchor.0) + result.anchor.1,
            position_before + delta,
            "{case}: the anchor and its correction describe one landing"
        );
    };

    // Removed from the middle, 3 px into item 5: the anchor lands on the
    // first inserted item, and the removed items above it and the 3 px leave.
    let mut v = measured_ten();
    let before = v.offset_of(5) + 3.0;
    let result = spliced(&mut v, 3, 4, 2, (5, 3.0));
    assert_eq!(result.anchor, (3, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection {
            delta: -(14.0 + 15.0 + 3.0)
        })
    );
    lands(&v, result, before, "the middle");

    // The anchor is the first removed item, at its leading edge: it lands
    // where it was, and nothing moves.
    let mut v = measured_ten();
    let before = v.offset_of(3);
    let result = spliced(&mut v, 3, 2, 0, (3, 0.0));
    assert_eq!(
        result,
        SplicedAnchor {
            anchor: (3, 0.0),
            correction: None
        }
    );
    lands(&v, result, before, "at the anchor's leading edge");

    // The same, 1 px into it: the landing drops the pixel.
    let mut v = measured_ten();
    let before = v.offset_of(3) + 1.0;
    let result = spliced(&mut v, 3, 2, 0, (3, 1.0));
    assert_eq!(result.correction, Some(AnchorCorrection { delta: -1.0 }));
    lands(&v, result, before, "inside the anchor");

    // Removed with the whole tail: the anchor lands on the last item left,
    // which sat above the edit, and the correction is measured to it.
    let mut v = measured_ten();
    let before = v.offset_of(8) + 2.0;
    let result = spliced(&mut v, 7, 3, 0, (8, 2.0));
    assert_eq!(result.anchor, (6, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection {
            delta: -(17.0 + 18.0 + 2.0)
        })
    );
    lands(&v, result, before, "the tail");

    // Removed with every item: the anchor is the seed `(0, 0.0)`, and the
    // content above it is gone.
    let mut v = measured_ten();
    let before = v.offset_of(5) + 4.0;
    let result = spliced(&mut v, 0, 10, 0, (5, 4.0));
    assert_eq!(result.anchor, (0, 0.0));
    assert_eq!(
        result.correction,
        Some(AnchorCorrection {
            delta: -(11.0 + 12.0 + 13.0 + 14.0 + 15.0 + 4.0)
        })
    );
    lands(&v, result, before, "every item");
}

/// At the index level, a splice's `AnchorCorrection` shifts the pre-splice
/// offset of the anchored item to its post-splice offset, so querying the
/// index at `scroll + delta` lands on `result.anchor.0` and subsequent
/// measurements below it yield no correction (slivers measure the move of the
/// shown row on laid-out rows per ADR-0417 rather than summing splice deltas).
#[test]
fn a_splices_anchor_correction_shifts_the_anchored_item_to_its_post_splice_offset() {
    // Every item measured at 24 px; the last layout showed item 200 at the
    // top, at scroll offset 4800.
    let mut v = Virtualizer::new(1000, 24.0);
    for i in 0..1000 {
        let _ = v.set_measured(i, 24.0, (0, 0.0));
    }
    let scroll = 4800.0;
    let viewport = 600.0;
    assert_eq!(v.query(&ScrollWindow::new(scroll, viewport)).first, 200);

    // Five rows leave above it: the anchor moves to item 195, 120 px up.
    let result = spliced(&mut v, 100, 5, 0, (200, 0.0));
    assert_eq!(result.anchor, (195, 0.0));
    let owed = result
        .correction
        .expect("the removed rows sat above the anchor")
        .delta;
    assert_eq!(owed, -120.0);

    // Applied first, the next layout queries at the corrected offset and
    // finds the anchored row at the top.
    let corrected = scroll + owed;
    let window = v.query(&ScrollWindow::new(corrected, viewport));
    assert_eq!(window.first, result.anchor.0);

    // That layout's walk then measures against the row it found: row 197,
    // below the anchor, grows, and owes nothing.
    assert_eq!(v.set_measured(197, 74.0, (window.first, 0.0)), None);
    assert_eq!(v.offset_of(result.anchor.0), corrected);

    // Not applied first, the layout would query at the old offset, find
    // item 200 there, and measure row 197 as above it: a correction for a
    // row the user is not looking at.
    let mut stale = Virtualizer::new(1000, 24.0);
    for i in 0..1000 {
        let _ = stale.set_measured(i, 24.0, (0, 0.0));
    }
    let _ = spliced(&mut stale, 100, 5, 0, (200, 0.0));
    let wrong = stale.query(&ScrollWindow::new(scroll, viewport));
    assert_eq!(wrong.first, 200);
    assert_eq!(
        stale.set_measured(197, 74.0, (wrong.first, 0.0)),
        Some(AnchorCorrection { delta: 50.0 })
    );
}

#[test]
fn a_splice_or_a_measure_past_the_end_changes_nothing() {
    let mut v = measured_ten();
    let _ = v.set_measured(0, 11.0, (4, 1.0));
    let total = v.total_extent();
    assert_eq!(
        v.splice(11, 0, 1, (6, 0.0)),
        Err(SpliceOutOfRangeError { at: 11, len: 10 })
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
fn an_insert_into_an_endless_feed_drops_no_measurement() {
    // The run at the edit is the unmeasured one that reaches the sentinel:
    // what the insert pushes off is ten estimates, not measurements.
    let mut v = Virtualizer::new(usize::MAX, 24.0);
    let _ = v.set_measured(0, 30.0, (0, 0.0));
    let _ = spliced(&mut v, 5, 0, 10, (0, 0.0));
    assert_eq!(v.len(), usize::MAX);
    assert_eq!(v.measured_count(), 1);
    assert_eq!(v.measured_mean(), Some(30.0));
    assert_eq!(v.extent_of(0), Some(measured(30.0)));
    assert_eq!(
        v.extent_of(usize::MAX - 1),
        Some(ItemExtent::Unmeasured { hint: 24.0 })
    );
}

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
