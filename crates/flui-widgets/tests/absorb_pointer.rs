//! Tests for `AbsorbPointer` — a layout pass-through whose real behavior is
//! hit-test absorption: when
//! `absorbing = true` (the default), its subtree must never receive a hit,
//! not even a `GestureDetector` directly beneath it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_widgets::{AbsorbPointer, ColoredBox, GestureDetector};

/// A hit-testable child so the detector's tap recognizer registers.
fn target() -> ColoredBox {
    ColoredBox::new(Color::rgb(10, 20, 30))
}

/// A tap at the centre of a detector under `barrier`, as the count of taps it saw.
fn taps_under(barrier: AbsorbPointer) -> usize {
    let taps = Arc::new(AtomicUsize::new(0));
    let in_cb = Arc::clone(&taps);
    let mut t = Tester::mount(
        Constrain::tight(Size::new(100.0, 100.0)).child(
            barrier.child(
                GestureDetector::new()
                    .on_tap(move |_ctx| {
                        in_cb.fetch_add(1, Ordering::SeqCst);
                    })
                    .child(target()),
            ),
        ),
    );
    t.perform(&tap_at(LogicalPoint::new(50.0, 50.0)));
    taps.load(Ordering::SeqCst)
}

/// An absorbing `AbsorbPointer`, which is the default, keeps a tap from the detector under it,
/// and one that does not absorb lets the same tap through.
///
/// Fails if the subtree of an absorbing box is hit-tested, or if the tap of this test reaches
/// no detector at all, which would leave the first claim true of any widget.
#[test]
pub(crate) fn absorbing_true_blocks_the_tap_from_reaching_a_child_gesture_detector() {
    assert_eq!(taps_under(AbsorbPointer::new()), 0, "the default absorbs");
    assert_eq!(taps_under(AbsorbPointer::new().absorbing(true)), 0);
    assert_eq!(
        taps_under(AbsorbPointer::new().absorbing(false)),
        1,
        "the same tap reaches the detector"
    );
}
