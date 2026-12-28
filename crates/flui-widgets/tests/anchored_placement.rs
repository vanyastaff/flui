//! `AnchoredLayout` places a floating child in its window's overlay: it keeps
//! the side the child is on across rebuilds through the state's
//! `PlacementMemory`, gives the preferred side back once it has room to spare,
//! follows the reading direction, holds the child to the placement's limit,
//! and its area keeps clear of the keyboard and the safe area. The placement's
//! own rows are in `flui-platform`'s `popup_placement`; the popup menu's and
//! the selection toolbar's are in `context_menu_area` and `selection_menu`.

use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Rect, Size};
use flui_platform::{KeyboardPlacement, SoftKeyboard, WindowInsets};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{
    AnchoredLayout, CustomSingleChildLayout, NoFit, PlacementArea, PlacementMemory, PlacementSide,
    PopupPlacement, Semantics, SizedBox,
};

const LTR: TextDirection = TextDirection::Ltr;
const RTL: TextDirection = TextDirection::Rtl;

/// A floating child whose anchor, placement and reading direction signals
/// set, laid out by `AnchoredLayout` with the memory its state was born with.
#[derive(Clone, StatefulView)]
struct Floating {
    anchor: SharedSignal<Rect>,
    placement: SharedSignal<PopupPlacement>,
    direction: SharedSignal<TextDirection>,
    child: Size,
}

impl Floating {
    fn new(anchor: Rect, placement: PopupPlacement, child: Size) -> Self {
        Self {
            anchor: SharedSignal::new(anchor),
            placement: SharedSignal::new(placement),
            direction: SharedSignal::new(LTR),
            child,
        }
    }

    /// A 60 × 50 child placed by [`under_or_over`].
    fn under_or_over(anchor: Rect) -> Self {
        Self::new(anchor, under_or_over(), Size::new(60.0, 50.0))
    }

    fn mount(&self) -> Tester {
        Tester::mount_in(self.clone(), TestWindow::new(WindowSpec::new(400, 300)))
    }
}

struct FloatingState {
    anchor: Signal<Rect>,
    placement: Signal<PopupPlacement>,
    direction: Signal<TextDirection>,
    memory: PlacementMemory,
}

impl StatefulView for Floating {
    type State = FloatingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FloatingState {
            anchor: self.anchor.bind(ctx),
            placement: self.placement.bind(ctx),
            direction: self.direction.bind(ctx),
            memory: PlacementMemory::new(),
        }
    }
}

impl ViewState<Floating> for FloatingState {
    fn build(&self, view: &Floating, ctx: &dyn BuildContext) -> impl IntoView {
        let layout = AnchoredLayout::new(
            self.placement.get(ctx),
            self.anchor.get(ctx),
            PlacementArea::of(ctx),
            self.direction.get(ctx),
            self.memory.clone(),
        );
        CustomSingleChildLayout::new(layout).child(
            Semantics::new()
                .container(true)
                .identifier("floating")
                .label("floating")
                .child(SizedBox::new(view.child.width, view.child.height)),
        )
    }
}

/// Over-or-under placement, preferring under.
fn under_or_over() -> PopupPlacement {
    PopupPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::Above)
        .no_fit(NoFit::Overlap)
}

/// The top edge of the floating child in the window.
fn floating_top(t: &mut Tester) -> f64 {
    t.rect(&find::id("floating")).y
}

/// A rebuild of the popup with its anchor moved to where under has room
/// again only just keeps the child over the anchor, where it went first; a
/// move that leaves under 16 to spare takes it back under, and a new
/// placement lays it out again. A popup opened afresh where under has room
/// only just goes under.
#[test]
fn a_placement_keeps_its_side_across_a_rebuild() {
    let floating = Floating::under_or_over(Rect::from_ltwh(100.0, 231.0, 40.0, 20.0));
    let mut t = floating.mount();
    for (anchor_top, top, what) in [
        (231.0, 181.0, "no room under: over the anchor"),
        (
            229.0,
            179.0,
            "rebuilt with room under, the child stays over the anchor",
        ),
        (213.0, 233.0, "with room to spare under, back under"),
    ] {
        floating
            .anchor
            .set(Rect::from_ltwh(100.0, anchor_top, 40.0, 20.0));
        t.pump();
        assert!((floating_top(&mut t) - top).abs() < 0.5, "{what}");
    }

    floating.placement.set(
        PopupPlacement::new(PlacementSide::Above)
            .fallback(PlacementSide::Below)
            .no_fit(NoFit::Overlap),
    );
    t.pump();
    assert!(
        (floating_top(&mut t) - 163.0).abs() < 0.5,
        "a placement preferring over lays the child out over the anchor"
    );
    t.finish();

    let mut fresh = Floating::under_or_over(Rect::from_ltwh(100.0, 229.0, 40.0, 20.0)).mount();
    assert!(
        (floating_top(&mut fresh) - 249.0).abs() < 0.5,
        "a new popup there goes under the anchor"
    );
    fresh.finish();
}

/// A laid-out child goes to the anchor's other side when the reading
/// direction changes.
#[test]
fn a_laid_out_placement_follows_the_reading_direction() {
    let anchor = Rect::from_ltwh(150.0, 100.0, 40.0, 20.0);
    let before = PopupPlacement::new(PlacementSide::Start).no_fit(NoFit::Overlap);
    let floating = Floating::new(anchor, before, Size::new(60.0, 30.0));
    let mut t = floating.mount();
    assert!((t.rect(&find::id("floating")).x - 90.0).abs() < 0.5);
    floating.direction.set(RTL);
    t.pump();
    assert!(
        (t.rect(&find::id("floating")).x - 190.0).abs() < 0.5,
        "a change of direction lays the child out again"
    );
    t.finish();
}

/// A child that wants more than the placement's limit is held to it on both
/// axes: under `NoFit::Shrink`, the room under the anchor.
#[test]
fn a_laid_out_child_is_held_to_the_limit() {
    let anchor = Rect::from_ltwh(100.0, 100.0, 40.0, 20.0);
    let placement = PopupPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(4.0)
        .margin(8.0);
    let mut t = Floating::new(anchor, placement, Size::new(1000.0, 1000.0)).mount();
    let laid = t.rect(&find::id("floating"));
    assert!(
        (laid.width - 384.0).abs() < 0.5
            && (laid.x - 8.0).abs() < 0.5
            && (laid.height - 168.0).abs() < 0.5
            && (laid.y - 124.0).abs() < 0.5,
        "the child is held to the room under the anchor: {laid:?}"
    );
    t.finish();
}

/// The area a laid-out placement uses is the window less the docked keyboard
/// and the safe area: a child that would go under an anchor just above
/// either goes over it and stays clear of it, a keyboard over a safe area of
/// its height takes that height once, a keyboard or a safe area that grows
/// after the child is shown moves it, and a keyboard taller than the window
/// leaves an empty area at the window's top.
#[test]
fn a_placement_stays_above_the_keyboard() {
    const FRAME: Duration = Duration::from_millis(16);
    let docked = |bottom: f64| {
        WindowInsets::ZERO.with_keyboard(
            SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
                inset: EdgeInsets::new(0.0, 0.0, bottom, 0.0),
            })
            .expect("a docked keyboard"),
        )
    };
    let bottom_100 = EdgeInsets::new(0.0, 0.0, 100.0, 0.0);
    let safe_area = WindowInsets::ZERO
        .try_with_safe_area(bottom_100)
        .expect("a safe area 100 tall at the bottom");
    let keyboard_over_safe_area = docked(100.0)
        .try_with_safe_area(bottom_100)
        .expect("a safe area 100 tall at the bottom");
    // The anchor's top, then where the child's top is expected.
    for (name, mounted, later, anchor_top, top) in [
        ("a keyboard 100 tall", docked(100.0), None, 170.0, 120.0),
        ("nothing", WindowInsets::ZERO, None, 170.0, 190.0),
        ("a safe area 100 tall", safe_area, None, 170.0, 120.0),
        (
            "a keyboard 100 tall over a safe area 100 tall",
            keyboard_over_safe_area,
            None,
            120.0,
            140.0,
        ),
        (
            "a keyboard that rises after mount",
            WindowInsets::ZERO,
            Some(docked(100.0)),
            170.0,
            120.0,
        ),
        (
            "a safe area that grows after mount",
            WindowInsets::ZERO,
            Some(safe_area),
            170.0,
            120.0,
        ),
        (
            "a keyboard taller than the window",
            docked(400.0),
            None,
            170.0,
            0.0,
        ),
    ] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(400, 300).with_insets(mounted));
        host.enable_semantics();
        host.attach(&Floating::under_or_over(Rect::from_ltwh(
            100.0, anchor_top, 40.0, 20.0,
        )))
        .expect("a fresh host has no root yet");
        let floating_top = |host: &mut HeadlessHost| {
            host.pump_until_settled(FRAME, 16)
                .expect("the placement settles");
            let tree = host
                .published_a11y_tree(host.primary_window())
                .expect("semantics are on");
            let node = tree
                .find_by_label("floating")
                .expect("the child is published");
            tree.window_bounds(&node).expect("the child has bounds").y0
        };
        if let Some(later) = later {
            assert!(
                (floating_top(&mut host) - 190.0).abs() < 0.5,
                "{name}: under the anchor before the change"
            );
            host.set_window_insets(host.primary_window(), later);
        }
        let y = floating_top(&mut host);
        assert!(
            (y - top).abs() < 0.5,
            "with {name} the child's top is at {top}, not {y}"
        );
    }
}

/// Asking a `RenderCustomSingleChildLayoutBox` over an `AnchoredLayout` for
/// its dry baseline between two layouts must not overwrite the remembered
/// side in `PlacementMemory`.
#[test]
fn a_dry_baseline_query_leaves_the_remembered_side_unchanged() {
    use std::rc::Rc;

    use flui_objects::{RenderCustomSingleChildLayoutBox, RenderSizedBox};
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};
    use flui_rendering::traits::TextBaseline;
    use flui_widgets::{AnchoredLayout, PlacementArea, PlacementMemory};

    let placement = PopupPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(0.0)
        .margin(0.0);
    let memory = PlacementMemory::new();
    let area = PlacementArea::default();
    let delegate_for = |anchor_top: f64| {
        Rc::new(AnchoredLayout::new(
            placement,
            Rect::from_ltwh(100.0, anchor_top, 40.0, 20.0),
            area,
            LTR,
            memory.clone(),
        ))
    };

    let mut run = RenderTester::mount(
        box_node(RenderCustomSingleChildLayoutBox::new(delegate_for(10.0)))
            .label("layout")
            .child(box_node(RenderSizedBox::fixed(60.0, 30.0)).label("child")),
    )
    .with_size(Size::new(400.0, 300.0))
    .run_layout();
    let layout_id = run.id("layout");
    let child_id = run.id("child");

    // Layout 1: anchor at y = 10..30 -> Above has 10 px (< 30), so Below wins
    // (y = 30) and is remembered.
    let y1 = run.offset(child_id).dy;
    assert!((y1 - 30.0).abs() < 0.5, "layout 1 chooses Below: y={y1}");

    // Query dry baseline at a tiny area (height 40) where neither side fits
    // and the tie goes to Above. This must NOT overwrite `memory` to Above.
    let _ = run.dry_baseline(
        layout_id,
        BoxConstraints::tight(Size::new(400.0, 40.0)),
        TextBaseline::Alphabetic,
    );

    // Layout 2: move anchor to y = 35..55 -> Above has 35 px (only 5 px to
    // spare, below the 16 px hysteresis). Because `memory` must still hold
    // Below, layout 2 stays Below (y = 55) rather than flipping to Above (y = 5).
    run.update::<RenderCustomSingleChildLayoutBox>(layout_id, |box_ro| {
        let _ = box_ro.set_delegate(delegate_for(35.0));
    });
    run.relayout();
    let y2 = run.offset(child_id).dy;
    assert!(
        (y2 - 55.0).abs() < 0.5,
        "dry baseline query must not overwrite remembered side Below: y={y2}"
    );
}
