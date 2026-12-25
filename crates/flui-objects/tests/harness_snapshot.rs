//! Structural paint snapshot for the render harness.

use flui_foundation::geometry::Size;
use flui_objects::RenderColoredBox;
use flui_rendering::testing::{RenderTester, box_node};

/// Structural paint snapshots: a plain fill, and the shadow, fill, border
/// ordering of a decorated box.
#[test]
fn paint_snapshots() {
    colored_box_snapshot();
    decorated_box_snapshot();
}

fn colored_box_snapshot() {
    let run = RenderTester::mount(box_node(RenderColoredBox::red(40.0, 40.0)))
        .with_size(Size::new(40.0, 40.0))
        .run_frame();
    insta::assert_snapshot!("colored_box", run.snapshot());
    assert_eq!(run.draw_list().rects().len(), 1);
}

// ============================================================================
// Snapshots — paint-logic-heavy objects
//
// Each test proves the structural snapshot catches facts that geometry/structure
// asserts miss, such as the shadow, fill and border ordering of a decorated box.
// ============================================================================

// ---------------------------------------------------------------------------
// 1. RenderDecoratedBox — shadow + border + fill ordering
// ---------------------------------------------------------------------------

/// Snapshot of a `RenderDecoratedBox` carrying a box-shadow, a solid border,
/// and a background fill color.
///
/// The snapshot must show:
/// - a `DrawBoxShadow` before the fill/border,
/// - a border command (`DrawDRRect` or `DrawRRect` stroke) and/or a fill `DrawRect`,
/// - all in a sensible order consistent with CSS-style painting (shadow-behind-fill).
///
/// This is the highest-value snapshot: the command sequence (shadow → fill →
/// border) is invisible to `structure()` and `picture_bounds()`.
fn decorated_box_snapshot() {
    use flui_foundation::geometry::Offset;
    use flui_objects::RenderDecoratedBox;
    use flui_painting::styling::{
        Border, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color,
    };
    use flui_rendering::layout::Mounted;

    let decoration = BoxDecoration::<f64>::new()
        .set_color(Some(Color::WHITE))
        .set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            2.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![BoxShadow::new(
            Color::rgba(0, 0, 0, 128),
            Offset::new(2.0, 4.0),
            6.0,
            0.0,
        )]));

    let run = RenderTester::mount(box_node(Mounted::new(RenderDecoratedBox::new(decoration))))
        .with_size(Size::new(80.0, 60.0))
        .run_frame();

    insta::assert_snapshot!("decorated_box", run.snapshot());
}

// ---------------------------------------------------------------------------
// 2. RenderSliverList — the request-strategy band tracks scroll position
//    across head/mid/tail stops, staying bounded
// ---------------------------------------------------------------------------
//
// The paint-layer virtualization claim this section used to make against
// `RenderSliverListLazy` (only a bounded set of `DrawRect`s appear out of
// 1 000 declared items) had no analog once the render-owned build strategy
// was deleted: `RenderSliverList` never builds a child itself, so what
// paints depends entirely on what a `ChildManager` attached beforehand.  A
// bare render-only harness carries no `ChildManager`, so seeding a bounded
// set of residents directly would prove nothing about virtualization — it
// would just paint exactly the residents seeded, whatever that count is.
// Through a real `ChildManager`, `crates/flui-widgets/tests/lazy_list.rs`
// (`lazy_list_view_builder_stateful_items_init_and_dispose_with_the_band`)
// checks sampled items initializing as they enter the band and disposing as
// they leave it, and an item beyond the band staying unbuilt; no test bounds
// how many items are resident end to end.
//
// What a render-only harness CAN still verify is the render-side half of the
// seam: the layout pass's own windowing math must ask for the right logical
// indices via `request_child_build`, tracking scroll position, regardless of
// who services the request.  That is what the test below checks.

/// Scrolls a `RenderSliverList` of 1 000 declared items from the top, to a
/// mid offset (~item 500), to a deep offset (the tail), and at each stop
/// asserts the logical indices requested via `request_child_build` are both
/// bounded (virtualization: distant items are never requested) and correctly
/// windowed (the requested band tracks the scroll position, not a stale one).
///
/// Nothing is ever attached in this harness (no `ChildManager`), so every
/// in-band index is "absent" on every pass and re-requested in full — this
/// test is about the freshly computed window each pass, not about anything
/// persisting across passes.
pub fn scrolling_lazy_sliver_request_band_tracks_scroll_position_and_stays_bounded() {
    use flui_objects::RenderSliverList;
    use flui_rendering::constraints::AxisDirection;
    use flui_rendering::{testing::sliver_node, view::ScrollPosition};

    let n_items = 1_000usize;
    let item_height = 50.0_f64;
    let viewport_height = 200.0_f64;
    // Default cache_extent ≈ 250 px each side → band ≈ (200+500)/50 ≈ 14;
    // +5 covers rounding at the window edges.
    let band_limit = ((viewport_height + 500.0) / item_height).ceil() as usize + 5;
    let max_scroll = n_items as f64 * item_height - viewport_height;
    let mid_scroll = 500.0 * item_height;

    let mut run = RenderTester::mount(
        box_node(flui_objects::RenderViewport::new(
            AxisDirection::TopToBottom,
        ))
        .child(sliver_node(RenderSliverList::new(n_items, item_height)).label("list")),
    )
    .with_size(Size::new(300.0, viewport_height))
    .run_layout();

    let vp_id = run.root();

    let requested_indices = |run: &mut flui_rendering::testing::LayoutRun| -> Vec<usize> {
        let mut indices: Vec<usize> = run
            .owner_mut()
            .take_pending_child_requests()
            .into_iter()
            .map(|(_sliver_id, logical_index)| logical_index)
            .collect();
        indices.sort_unstable();
        indices
    };

    let scroll_to = |run: &mut flui_rendering::testing::LayoutRun, pixels: f64| {
        run.update::<flui_objects::RenderViewport<ScrollPosition>>(vp_id, |vp| {
            let _ = vp.set_offset(ScrollPosition::fixed(pixels));
        });
        run.relayout();
    };

    // ---- Stop 1: offset 0 — the band sits at the head ---------------------
    let head = requested_indices(&mut run);
    assert!(
        !head.is_empty(),
        "head stop: at least one index must be requested"
    );
    assert!(
        head.len() <= band_limit,
        "head stop: {} requested indices exceeds band_limit {band_limit} \
         (virtualization violated): {head:?}",
        head.len(),
    );
    assert!(
        head.iter().all(|&idx| idx < 100),
        "head stop: a far-tail item was requested at scroll_offset=0 \
         (virtualization violated): {head:?}",
    );
    assert!(
        !head.contains(&999),
        "head stop: the very last item must not be requested while scrolled to the top",
    );

    // ---- Stop 2: mid offset (~item 500) ------------------------------------
    scroll_to(&mut run, mid_scroll);
    let mid = requested_indices(&mut run);
    assert!(
        !mid.is_empty(),
        "mid stop: at least one index must be requested"
    );
    assert!(
        mid.len() <= band_limit,
        "mid stop: {} requested indices exceeds band_limit {band_limit}: {mid:?}",
        mid.len(),
    );
    assert!(
        mid.iter().all(|&idx| (440..=560).contains(&idx)),
        "mid stop: requested band did not track scroll_offset={mid_scroll} \
         (expected indices near item 500): {mid:?}",
    );
    assert!(
        !mid.contains(&0) && !mid.contains(&999),
        "mid stop: head/tail items must not still be requested after scrolling away: {mid:?}",
    );

    // ---- Stop 3: deep offset (the tail) ------------------------------------
    scroll_to(&mut run, max_scroll);
    let tail = requested_indices(&mut run);
    assert!(
        !tail.is_empty(),
        "tail stop: at least one index must be requested"
    );
    assert!(
        tail.len() <= band_limit,
        "tail stop: {} requested indices exceeds band_limit {band_limit}: {tail:?}",
        tail.len(),
    );
    assert!(
        tail.iter().all(|&idx| idx >= 900),
        "tail stop: requested band did not reach the list's tail \
         at scroll_offset={max_scroll}: {tail:?}",
    );
    assert!(
        !tail.contains(&0) && !tail.contains(&500),
        "tail stop: head/mid items must not still be requested at the tail: {tail:?}",
    );
}
