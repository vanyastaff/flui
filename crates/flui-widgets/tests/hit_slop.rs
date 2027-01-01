//! `HitSlop`, `ContentShape` and `ClipPath`: which target a tap reaches when hit areas are
//! expanded, shaped or clipped.
//!
//! Resolution order for expanded areas: a visual hit on another target, then
//! the nearest edge, then the topmost; an area never takes a point that hit
//! content in another composited layer or a pointer barrier. Every scenario taps through the UI runtime's real input path and
//! counts the taps each `GestureDetector` recognises.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::gesture_settings::SettingsScope;
use flui_foundation::geometry::Size;
use flui_foundation::geometry::{EdgeInsets, Rect};
use flui_interaction::events::PointerKind;
use flui_interaction::gesture::{GestureSettings, GestureSettingsSource};
use flui_objects::{ClipSourceToken, HitShape};
use flui_painting::paint::{Path, TextureId};
use flui_painting::styling::Color;
use flui_platform::TargetPlatform;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_view::{IntoView, ViewExt};
use flui_widgets::{
    AbsorbPointer, Center, ClipPath, ColoredBox, ContentShape, GestureDetector, HitSlop,
    InsertPosition, Overlay, OverlayEntry, OverlayHandle, Positioned, RepaintBoundary, SizedBox,
    Stack, Texture,
};

/// A `side`-square tap target that counts its taps.
fn target(side: f64, taps: &Arc<AtomicUsize>) -> GestureDetector {
    let taps = Arc::clone(taps);
    GestureDetector::new()
        .on_tap(move |_ctx| {
            taps.fetch_add(1, Ordering::SeqCst);
        })
        .child(SizedBox::new(side, side).child(ColoredBox::new(Color::rgb(10, 20, 30))))
}

/// `view` in a window of exactly `size`.
fn mount(view: impl IntoView, size: Size) -> Tester {
    Tester::mount(Constrain::tight(size).child(view))
}

/// A touch tap at a point of the window.
fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(LogicalPoint::new(x, y)));
}

fn counts(taps: &[&Arc<AtomicUsize>]) -> Vec<usize> {
    taps.iter().map(|t| t.load(Ordering::SeqCst)).collect()
}

fn page() -> ColoredBox {
    ColoredBox::new(Color::rgb(240, 240, 240))
}

/// Two 20-px targets 30 px apart, each with 30 px of slop, so their areas
/// overlap across the whole gap; the right one is on top.
#[test]
pub(crate) fn overlapping_slops_go_to_the_nearest_edge_then_the_topmost() {
    let left = Arc::new(AtomicUsize::new(0));
    let right = Arc::new(AtomicUsize::new(0));
    let mut t = mount(
        Stack::new((
            SizedBox::new(200.0, 200.0).child(page()),
            Positioned::new(
                HitSlop::new()
                    .slop(EdgeInsets::all(30.0))
                    .child(target(20.0, &left)),
            )
            .left(50.0)
            .top(90.0),
            Positioned::new(
                HitSlop::new()
                    .slop(EdgeInsets::all(30.0))
                    .child(target(20.0, &right)),
            )
            .left(100.0)
            .top(90.0),
        )),
        Size::new(200.0, 200.0),
    );

    // 5 px from the left target, 25 px from the right one: nearest wins even
    // though the right one is on top.
    tap(&mut t, 75.0, 100.0);
    assert_eq!(counts(&[&left, &right]), [1, 0], "nearest edge");
    // Equidistant (15 px each): the topmost wins.
    tap(&mut t, 85.0, 100.0);
    assert_eq!(counts(&[&left, &right]), [1, 1], "topmost on a tie");
    // Beyond both areas: nobody.
    tap(&mut t, 10.0, 10.0);
    assert_eq!(counts(&[&left, &right]), [1, 1], "outside every area");
}

/// A target hit visually keeps the tap even when a neighbour drawn above it
/// reaches the same point with its slop.
#[test]
pub(crate) fn a_visual_hit_beats_a_neighbours_slop() {
    let plain = Arc::new(AtomicUsize::new(0));
    let slopped = Arc::new(AtomicUsize::new(0));
    let mut t = mount(
        Stack::new((
            SizedBox::new(200.0, 200.0).child(page()),
            Positioned::new(target(20.0, &plain)).left(50.0).top(90.0),
            Positioned::new(
                HitSlop::new()
                    .slop(EdgeInsets::all(30.0))
                    .child(target(20.0, &slopped)),
            )
            .left(72.0)
            .top(90.0),
        )),
        Size::new(200.0, 200.0),
    );

    tap(&mut t, 65.0, 100.0);
    assert_eq!(counts(&[&plain, &slopped]), [1, 0], "visual hit wins");
    // Just right of the plain target, inside only the neighbour's slop.
    tap(&mut t, 71.0, 100.0);
    assert_eq!(counts(&[&plain, &slopped]), [1, 1], "slop takes the gap");
}

/// A target in its own composited layer above the page cannot take a tap
/// that visually lands on the page; in the page's layer it can. A `Texture`
/// page is a layer of its own, so a slop over it stays off it.
#[test]
pub(crate) fn slop_does_not_leave_its_composited_layer() {
    #[derive(Clone, Copy, Debug)]
    enum Page {
        Plain,
        Texture,
    }

    fn overlay(kind: Page, isolated: bool, taps: &Arc<AtomicUsize>) -> Tester {
        let content = Stack::new((Positioned::new(
            HitSlop::new()
                .slop(EdgeInsets::all(30.0))
                .child(target(20.0, taps)),
        )
        .left(90.0)
        .top(90.0),));
        let layer = if isolated {
            RepaintBoundary::new().child(content).into_view().boxed()
        } else {
            content.into_view().boxed()
        };
        let page = match kind {
            Page::Plain => page().into_view().boxed(),
            Page::Texture => Texture::new(TextureId::new(1)).into_view().boxed(),
        };
        mount(
            Stack::new((SizedBox::new(200.0, 200.0).child(page), layer)),
            Size::new(200.0, 200.0),
        )
    }

    // The page, whether the target is isolated, and the taps at (80, 100),
    // in the slop beside the target, that the target takes.
    for (kind, isolated, slop_taps, why) in [
        (Page::Plain, false, 1, "same layer: the slop takes the tap"),
        (Page::Plain, true, 0, "the tap landed in the page's layer"),
        (
            Page::Texture,
            false,
            0,
            "the tap landed on the texture's layer",
        ),
    ] {
        let taps = Arc::new(AtomicUsize::new(0));
        let mut t = overlay(kind, isolated, &taps);
        tap(&mut t, 80.0, 100.0);
        assert_eq!(
            counts(&[&taps]),
            [slop_taps],
            "{kind:?} page, target isolated {isolated}: {why}"
        );
        tap(&mut t, 100.0, 100.0);
        assert_eq!(
            counts(&[&taps]),
            [slop_taps + 1],
            "{kind:?} page, target isolated {isolated}: a visual hit still works"
        );
    }
}

/// A target's slop stays inside its overlay entry: a toast in the entry above
/// that covers part of a page button's slop keeps the taps that land on it,
/// though it takes no pointer input itself and shares the page's layer; the
/// slop the toast leaves uncovered still reaches the button.
#[test]
pub(crate) fn slop_does_not_cross_an_overlay_entry() {
    let taps = Arc::new(AtomicUsize::new(0));
    let page_taps = Arc::clone(&taps);
    let page_entry = OverlayEntry::new(move |_ctx| {
        Stack::new((
            SizedBox::new(200.0, 200.0).child(page()),
            Positioned::new(
                HitSlop::new()
                    .slop(EdgeInsets::all(30.0))
                    .child(target(20.0, &page_taps)),
            )
            .left(90.0)
            .top(90.0),
        ))
        .into_view()
        .boxed()
    });
    let toast = OverlayEntry::new(|_ctx| {
        Stack::new((Positioned::new(
            SizedBox::new(25.0, 20.0).child(ColoredBox::new(Color::rgb(30, 30, 30))),
        )
        .left(60.0)
        .top(90.0),))
        .into_view()
        .boxed()
    });
    let handle = OverlayHandle::new();
    handle.insert(&page_entry, &InsertPosition::Top);
    handle.insert(&toast, &InsertPosition::Top);
    let mut t = mount(Overlay::new(handle), Size::new(200.0, 200.0));

    tap(&mut t, 80.0, 100.0);
    assert_eq!(counts(&[&taps]), [0], "the toast keeps the tap");
    tap(&mut t, 80.0, 80.0);
    assert_eq!(counts(&[&taps]), [1], "uncovered slop reaches the button");
}

/// A circular target ignores taps in the corners of its bounding box; they
/// reach what is below.
#[test]
pub(crate) fn content_shape_rejects_the_corners_of_a_circle() {
    let circle = Arc::new(AtomicUsize::new(0));
    let below = Arc::new(AtomicUsize::new(0));
    let mut t = mount(
        Stack::new((
            target(100.0, &below),
            ContentShape::new(HitShape::Oval).child(target(100.0, &circle)),
        )),
        Size::new(100.0, 100.0),
    );

    tap(&mut t, 8.0, 8.0);
    assert_eq!(counts(&[&circle, &below]), [0, 1], "corner falls through");
    tap(&mut t, 50.0, 50.0);
    assert_eq!(counts(&[&circle, &below]), [1, 1], "centre hits the circle");
}

/// Without an authored size, the minimum target is the gesture settings'
/// `min_target`: 44 px for iOS touch, 24 px for a Windows mouse.
#[test]
pub(crate) fn min_target_defaults_to_the_settings_preset() {
    fn tap_beside(platform: TargetPlatform, kind: PointerKind) -> usize {
        let taps = Arc::new(AtomicUsize::new(0));
        let mut t = mount(
            SettingsScope::new(
                GestureSettings::preset(platform, kind),
                Stack::new((
                    SizedBox::new(200.0, 200.0).child(page()),
                    Positioned::new(HitSlop::new().child(target(20.0, &taps)))
                        .left(90.0)
                        .top(90.0),
                )),
            ),
            Size::new(200.0, 200.0),
        );
        // 10 px left of a 20 px target: inside a 44 px minimum (12 px per
        // side), outside a 24 px one (2 px per side).
        tap(&mut t, 80.0, 100.0);
        taps.load(Ordering::SeqCst)
    }

    assert_eq!(tap_beside(TargetPlatform::iOS, PointerKind::Touch), 1);
    assert_eq!(tap_beside(TargetPlatform::Windows, PointerKind::Mouse), 0);
}

/// A host update to the live settings changes the minimum target at the next
/// tap. Publishing schedules no frame and rebuilds nothing.
#[test]
pub(crate) fn min_target_follows_a_live_settings_update() {
    let source = GestureSettingsSource::new(GestureSettings::preset(
        TargetPlatform::iOS,
        PointerKind::Touch,
    ));
    let taps = Arc::new(AtomicUsize::new(0));
    let mut t = mount(
        SettingsScope::new(
            source.provider(),
            Stack::new((
                SizedBox::new(200.0, 200.0).child(page()),
                Positioned::new(HitSlop::new().child(target(20.0, &taps)))
                    .left(90.0)
                    .top(90.0),
            )),
        ),
        Size::new(200.0, 200.0),
    );

    tap(&mut t, 80.0, 100.0);
    assert_eq!(counts(&[&taps]), [1], "44 px target");
    assert!(source.replace(GestureSettings::preset(
        TargetPlatform::Windows,
        PointerKind::Mouse
    )));
    tap(&mut t, 80.0, 100.0);
    assert_eq!(counts(&[&taps]), [1], "24 px target after the update");
}

/// List items that are each their own layer, with transparent padding between
/// their buttons: a tap in that gap hits only the items' shared ancestors, so
/// it goes to the nearest button's slop. (Item bounds still clip each slop.)
#[test]
pub(crate) fn slop_takes_the_gap_between_items_in_their_own_layers() {
    let first = Arc::new(AtomicUsize::new(0));
    let second = Arc::new(AtomicUsize::new(0));
    let item = |taps: &Arc<AtomicUsize>| {
        RepaintBoundary::new().child(
            SizedBox::new(60.0, 40.0).child(
                Center::new().child(
                    HitSlop::new()
                        .slop(EdgeInsets::all(30.0))
                        .child(target(20.0, taps)),
                ),
            ),
        )
    };
    let mut t = mount(
        ColoredBox::new(Color::rgb(250, 250, 250)).child(Stack::new((
            // Buttons at x 60..80 and 120..140; the cells meet at x 100.
            Positioned::new(item(&first)).left(40.0).top(80.0),
            Positioned::new(item(&second)).left(100.0).top(80.0),
        ))),
        Size::new(200.0, 200.0),
    );

    tap(&mut t, 90.0, 100.0);
    assert_eq!(counts(&[&first, &second]), [1, 0], "nearer the first");
    tap(&mut t, 110.0, 100.0);
    assert_eq!(counts(&[&first, &second]), [1, 1], "nearer the second");
}

/// A modal barrier keeps every tap that lands on it: from a page target's slop
/// beneath it and from a dialog target's slop above it.
#[test]
pub(crate) fn a_modal_barrier_blocks_slop_on_both_sides() {
    let page_target = Arc::new(AtomicUsize::new(0));
    let dialog_target = Arc::new(AtomicUsize::new(0));
    let slop = |taps: &Arc<AtomicUsize>| {
        HitSlop::new()
            .slop(EdgeInsets::all(30.0))
            .child(target(20.0, taps))
    };
    let mut t = mount(
        Stack::new((
            SizedBox::new(200.0, 200.0).child(page()),
            Positioned::new(slop(&page_target)).left(20.0).top(90.0),
            AbsorbPointer::new().child(SizedBox::new(200.0, 200.0)),
            Positioned::new(slop(&dialog_target)).left(120.0).top(90.0),
        )),
        Size::new(200.0, 200.0),
    );

    tap(&mut t, 15.0, 100.0);
    tap(&mut t, 30.0, 100.0);
    assert_eq!(counts(&[&page_target, &dialog_target]), [0, 0], "beneath");
    tap(&mut t, 110.0, 100.0);
    assert_eq!(counts(&[&page_target, &dialog_target]), [0, 0], "above");
    tap(&mut t, 130.0, 100.0);
    assert_eq!(
        counts(&[&page_target, &dialog_target]),
        [0, 1],
        "on the dialog"
    );
}

/// A `ClipPath` rebuilt with the token it had and a new function is hit by the new function, also
/// when a pointer already asked the old one since the last paint.
#[test]
pub(crate) fn a_reused_clip_token_is_hit_by_the_new_function() {
    if crate::common::is_not_for_recomputation(
        "a clip function changes under the token of the one before",
    ) {
        return;
    }
    let token = ClipSourceToken::fresh();
    let taps = Arc::new(AtomicUsize::new(0));
    let clipped = |width: f64| {
        let token = token.clone();
        Constrain::tight(Size::new(100.0, 100.0)).child(
            ClipPath::with_source(token, move |size| {
                Path::rectangle(Rect::from_xywh(0.0, 0.0, width, size.height))
            })
            .child(target(100.0, &taps)),
        )
    };
    let mut t = Tester::mount(clipped(100.0));
    tap(&mut t, 80.0, 50.0);
    assert_eq!(
        counts(&[&taps]),
        [1],
        "premise: the first function lets the tap in"
    );

    t.replace_root(clipped(50.0));
    t.pump();
    tap(&mut t, 80.0, 50.0);
    assert_eq!(
        counts(&[&taps]),
        [1],
        "outside the clip of the new function"
    );
    tap(&mut t, 20.0, 50.0);
    assert_eq!(counts(&[&taps]), [2], "inside it");
    t.finish();
}
