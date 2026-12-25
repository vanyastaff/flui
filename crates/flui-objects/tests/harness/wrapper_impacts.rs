//! Rows of the wrappers of one child whose every field takes one mark: what a change of each
//! field asks the pipeline for, and that an equal configuration asks for nothing. The
//! wrappers whose mark depends on a pair of values have tables of their own beside their
//! rows: `RenderOpacity` and `RenderVisibility`.

use std::sync::Arc;

use flui_foundation::geometry::EdgeInsets;
use flui_interaction::pointer::{HitMetadata, HitTestBehavior};
use flui_objects::{
    HitShape, RenderAbsorbPointer, RenderContentShape, RenderExcludeSemantics, RenderHitSlop,
    RenderIgnorePointer, RenderIndexedSemantics, RenderInputRegion, RenderMergeSemantics,
    RenderMetadata, RenderPaintAnchor, RenderPressPassThrough, RenderRepaintBoundary,
    RenderSliverSemanticsAnnotations, RenderTapRegionScope, RenderVisibility,
};
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::input_regions::InputRegionKind;
use flui_rendering::layout::{Mounted, Render};

/// What going from `shown` to `next` asks for.
fn change<T: Render>(shown: T, mut next: T) -> Impact {
    Mounted::new(shown).update(&mut next)
}

/// Every field of every wrapper: the marks of going from one value to another and back, and
/// none for going to the same value. The pointer's next hit test finds a changed hit area,
/// shape or payload with no pass over the tree, so those ask for nothing at all.
pub(crate) fn harness_wrapper_updates_ask_for_the_marks_their_change_needs() {
    const NONE: Impact = Impact::NONE;
    const PAINT: Impact = Impact::PAINT;
    const SEM: Impact = Impact::SEMANTICS;

    let slop = |inset, min| RenderHitSlop::new(EdgeInsets::all(inset), min);
    let payload = |tag: u32, behavior| RenderMetadata::new(Some(HitMetadata::new(tag)), behavior);
    let region = RenderInputRegion::new;
    let named = |name: &str| RenderMergeSemantics::default().with_identifier(Some(Arc::from(name)));
    let sliver = |label| {
        RenderSliverSemanticsAnnotations::from_configuration(super::labelled(label))
            .with_exclude_descendants(false)
    };
    let excluding = |exclude| {
        RenderSliverSemanticsAnnotations::from_configuration(super::labelled("a"))
            .with_exclude_descendants(exclude)
    };
    let (defer, opaque) = (HitTestBehavior::DeferToChild, HitTestBehavior::Opaque);
    let (moves, content) = (InputRegionKind::WindowMove, InputRegionKind::WindowContent);

    /// The marks of a wrapper's change from the first value to the second, of the way back,
    /// and of staying at each.
    macro_rules! marks {
        ($make:expr, $from:expr, $to:expr) => {{
            let make = $make;
            [
                change(make($from), make($to)),
                change(make($to), make($from)),
                change(make($from), make($from)),
                change(make($to), make($to)),
            ]
        }};
    }

    let table: [(&str, [Impact; 4], Impact); 17] = [
        (
            "RenderAbsorbPointer",
            marks!(RenderAbsorbPointer::new, false, true),
            SEM,
        ),
        (
            "RenderIgnorePointer",
            marks!(RenderIgnorePointer::new, false, true),
            SEM | PAINT,
        ),
        (
            "RenderContentShape",
            marks!(RenderContentShape::new, HitShape::Oval, HitShape::Rect),
            NONE,
        ),
        (
            "RenderHitSlop insets",
            marks!(|inset| slop(inset, 0.0), 1.0, 2.0),
            NONE,
        ),
        (
            "RenderHitSlop target",
            marks!(|min| slop(1.0, min), 10.0, 44.0),
            NONE,
        ),
        (
            "RenderMetadata payload",
            marks!(|tag| payload(tag, defer), 1, 2),
            NONE,
        ),
        (
            "RenderMetadata behavior",
            marks!(|behavior| payload(1, behavior), defer, opaque),
            NONE,
        ),
        (
            "RenderPressPassThrough",
            marks!(RenderPressPassThrough::new, false, true),
            PAINT,
        ),
        (
            "RenderInputRegion kind",
            marks!(region, moves, content),
            PAINT,
        ),
        (
            "RenderInputRegion enabled",
            marks!(|enabled| region(moves).with_enabled(enabled), false, true),
            PAINT,
        ),
        (
            "RenderIndexedSemantics",
            marks!(RenderIndexedSemantics::new, 1, 2),
            SEM,
        ),
        ("RenderMergeSemantics", marks!(named, "a", "b"), SEM),
        (
            "RenderExcludeSemantics",
            marks!(RenderExcludeSemantics::new, false, true),
            SEM,
        ),
        (
            "RenderSliverSemanticsAnnotations configuration",
            marks!(sliver, "a", "b"),
            SEM,
        ),
        (
            "RenderSliverSemanticsAnnotations exclude",
            marks!(excluding, false, true),
            SEM,
        ),
        (
            "RenderVisibility maintain, shown",
            marks!(
                |maintain| RenderVisibility::new(true).with_maintain_semantics(maintain),
                false,
                true
            ),
            NONE,
        ),
        (
            "RenderVisibility maintain, hidden",
            marks!(
                |maintain| RenderVisibility::new(false).with_maintain_semantics(maintain),
                false,
                true
            ),
            SEM,
        ),
    ];
    for (what, marks, expected) in table {
        assert_eq!(marks, [expected, expected, NONE, NONE], "{what}");
    }

    // Nothing to configure, so nothing to ask for.
    assert_eq!(change(RenderRepaintBoundary, RenderRepaintBoundary), NONE);
    assert_eq!(change(RenderPaintAnchor, RenderPaintAnchor), NONE);
    assert_eq!(change(RenderTapRegionScope, RenderTapRegionScope), NONE);
}
