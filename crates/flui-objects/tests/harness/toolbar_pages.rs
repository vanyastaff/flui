//! Rows of `RenderToolbarPages` (`crates/flui-objects/src/layout/toolbar_pages.rs`): items fill
//! pages of one row greedily, a later page starts after the back button and keeps room for the
//! next button only, every shown child is laid out at the tallest child's height, a divider
//! stands between each two shown neighbours, and a right-to-left toolbar mirrors its page. A
//! child the page does not show is neither painted, hit nor published, and the dry layout and
//! the report agree with the layout.
//!
//! Every child is a semantics container that publishes its label around a coloured box, so one
//! child is seen by paint, hits and semantics. The toolbar stands at the root's origin, so its
//! coordinates are the root's.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_objects::{
    RenderColoredBox, RenderSemanticsAnnotations, RenderToolbarPages, ToolbarDivider,
    ToolbarPagesReport,
};
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_semantics::SemanticsConfiguration;

use super::annotated;

/// The divider's colour, which no child paints.
const LINE: Color = Color::rgb(0, 0, 250);

/// A child labelled `label` around a `width` × `height` box labelled `<label>_box`.
fn child(label: &'static str, width: f64, height: f64) -> TreeNode {
    let mut configuration = SemanticsConfiguration::new();
    configuration.set_label(label);
    let inner: &'static str = Box::leak(format!("{label}_box").into_boxed_str());
    annotated(RenderSemanticsAnnotations::from_configuration(configuration).with_container(true))
        .label(label)
        .child(box_node(RenderColoredBox::red(width, height)).label(inner))
}

/// A toolbar of a 10-wide back button, `items` (label, width) 20 high and a 12-wide next button,
/// the next button 30 high, with a 1-wide divider.
fn toolbar(report: &ToolbarPagesReport, page: usize, items: &[(&'static str, f64)]) -> TreeNode {
    let mut node = box_node(
        RenderToolbarPages::new(report.clone())
            .with_page(page)
            .with_divider(ToolbarDivider {
                color: LINE,
                width: 1.0,
            }),
    )
    .child(child("back", 10.0, 20.0));
    for &(label, width) in items {
        node = node.child(child(label, width, 20.0));
    }
    node.child(child("next", 12.0, 30.0))
}

fn tester(report: &ToolbarPagesReport, page: usize, items: &[(&'static str, f64)]) -> RenderTester {
    RenderTester::mount(toolbar(report, page, items))
        .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
}

fn mount(report: &ToolbarPagesReport, page: usize, items: &[(&'static str, f64)]) -> FrameRun {
    tester(report, page, items).run_frame()
}

/// The labels the semantics tree publishes for page `page` of `items`, sorted.
fn announced(page: usize, items: &[(&'static str, f64)]) -> Vec<String> {
    let run = tester(&ToolbarPagesReport::new(), page, items)
        .with_semantics_enabled()
        .run_to_semantics();
    let mut labels = run
        .semantics_owner()
        .expect("semantics enabled")
        .tree()
        .iter()
        .filter_map(|(_, node)| node.label().map(ToString::to_string))
        .collect::<Vec<String>>();
    labels.sort();
    labels
}

/// The rectangles drawn in the divider's colour, left to right.
fn dividers(run: &FrameRun) -> Vec<Rect> {
    let mut rects = run.draw_list().rects_of(LINE);
    rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
    rects
}

const FIVE: &[(&str, f64)] = &[
    ("a", 40.0),
    ("b", 40.0),
    ("c", 40.0),
    ("d", 30.0),
    ("e", 30.0),
];

/// Five items in 100 beside a 12-wide next button: a and b fill the first page (40 + 1 + 40,
/// and c would pass 100 − 13), c and d the second after the back button (11 + 40 + 1 + 30 + 13
/// = 95), and e the third. Counting the back button twice, as Flutter 3.50.2 does, would leave
/// d off the second page (106 > 100). Every child shown is 30 high, the next button's height.
pub(crate) fn harness_toolbar_pages_fill_each_page_and_step_between_them() {
    let report = ToolbarPagesReport::new();
    assert_eq!(report.page_count(), None, "nothing is laid out yet");
    let mut run = mount(&report, 0, FIVE);
    let root = run.root();
    assert_eq!(report.page_count(), Some(3));
    assert_eq!(report.page(), Some(0));
    assert_eq!(run.box_geometry(root), Size::new(94.0, 30.0));
    assert_eq!(
        run.dry_layout(root, BoxConstraints::new(0.0, 100.0, 0.0, 100.0)),
        Size::new(94.0, 30.0)
    );
    assert_eq!(run.offset(run.id("b")), Offset::new(41.0, 0.0));
    assert_eq!(run.offset(run.id("next")), Offset::new(82.0, 0.0));
    assert_eq!(run.box_geometry(run.id("a")), Size::new(40.0, 30.0));
    assert_eq!(announced(0, FIVE), ["a", "b", "next"]);
    assert_eq!(
        dividers(&run),
        [
            Rect::from_ltwh(40.0, 0.0, 1.0, 30.0),
            Rect::from_ltwh(81.0, 0.0, 1.0, 30.0)
        ]
    );
    assert_eq!(run.hit_first(85.0, 25.0), Some(run.id("next_box")));
    assert_eq!(
        run.render_snapshot()
            .find_by_kind("RenderToolbarPages")
            .unique()
            .expect("one toolbar")
            .fact_as::<u64>("page_count"),
        Ok(3),
        "the page count is a fact of the node"
    );

    update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| object.set_page(1));
    run.pump();
    assert_eq!(report.page(), Some(1));
    assert_eq!(run.box_geometry(root), Size::new(95.0, 30.0));
    assert_eq!(run.offset(run.id("back")), Offset::ZERO);
    assert_eq!(run.offset(run.id("c")), Offset::new(11.0, 0.0));
    assert_eq!(run.offset(run.id("d")), Offset::new(52.0, 0.0));
    assert_eq!(run.offset(run.id("next")), Offset::new(83.0, 0.0));
    assert_eq!(announced(1, FIVE), ["back", "c", "d", "next"]);
    assert_eq!(
        dividers(&run),
        [
            Rect::from_ltwh(10.0, 0.0, 1.0, 30.0),
            Rect::from_ltwh(51.0, 0.0, 1.0, 30.0),
            Rect::from_ltwh(82.0, 0.0, 1.0, 30.0)
        ]
    );
    assert_eq!(
        run.hit_first(5.0, 10.0),
        Some(run.id("back_box")),
        "the back button answers where the first item stood"
    );
    assert_eq!(
        run.hit_first(45.0, 10.0),
        Some(run.id("c_box")),
        "an item of another page is not hit where it was left"
    );

    update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| object.set_page(7));
    run.pump();
    assert_eq!(
        report.page(),
        Some(2),
        "a page past the last shows the last"
    );
    assert_eq!(run.box_geometry(root), Size::new(41.0, 30.0));
    assert_eq!(run.offset(run.id("e")), Offset::new(11.0, 0.0));
    assert_eq!(announced(7, FIVE), ["back", "e"]);
    assert_eq!(dividers(&run), [Rect::from_ltwh(10.0, 0.0, 1.0, 30.0)]);

    update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| object.set_page(0));
    run.pump();
    assert_eq!(
        run.hit_first(60.0, 10.0),
        Some(run.id("b_box")),
        "d, left at 52 by the second page and later in the child list, is not hit over b"
    );
}

/// Items that fit without a next button keep no room for one. 40, 40 and 5 fill 87 on one
/// page. On a later page c, d and e close the toolbar at 11 + 40 + 1 + 40 + 1 + 5 = 98, where
/// d keeping room for the next button (52 + 40 + 13 = 105) would have put d and e on a third
/// page. The last item keeps none either: 300 wide on the second page, it takes the 89 left
/// after the back button. At its maximum intrinsic width a toolbar shows one page, whatever
/// order its sums add fractional widths in.
pub(crate) fn harness_toolbar_pages_keep_no_room_for_a_button_the_rest_does_not_need() {
    let report = ToolbarPagesReport::new();
    let narrow = &[("a", 40.0), ("b", 40.0), ("c", 5.0)];
    let run = RenderTester::mount(toolbar(&report, 0, narrow))
        .with_constraints(BoxConstraints::new(0.0, 87.0, 0.0, 100.0))
        .run_frame();
    assert_eq!(report.page_count(), Some(1));
    assert_eq!(run.box_geometry(run.root()), Size::new(87.0, 30.0));

    let report = ToolbarPagesReport::new();
    let run = mount(
        &report,
        1,
        &[
            ("a", 40.0),
            ("b", 40.0),
            ("c", 40.0),
            ("d", 40.0),
            ("e", 5.0),
        ],
    );
    assert_eq!(report.page_count(), Some(2));
    assert_eq!(run.offset(run.id("e")), Offset::new(93.0, 0.0));
    assert_eq!(run.box_geometry(run.root()), Size::new(98.0, 30.0));

    let report = ToolbarPagesReport::new();
    let run = mount(&report, 1, &[("a", 40.0), ("wide", 300.0)]);
    assert_eq!(report.page_count(), Some(2));
    assert_eq!(run.box_geometry(run.id("wide")).width, 89.0);

    let report = ToolbarPagesReport::new();
    let fractional = box_node(RenderToolbarPages::new(report.clone()).with_divider(
        ToolbarDivider {
            color: LINE,
            width: 2.0 / 3.0,
        },
    ))
    .child(child("back", 10.0, 20.0))
    .child(child("a", 68.042, 20.0))
    .child(child("b", 37.421, 20.0))
    .child(child("next", 12.0, 20.0));
    let mut run = RenderTester::mount(fractional)
        .with_constraints(BoxConstraints::new(0.0, 100.0, 0.0, 100.0))
        .run_frame();
    let widest = run.max_intrinsic_width(run.root(), 100.0);
    let run = RenderTester::mount(
        box_node(
            RenderToolbarPages::new(report.clone()).with_divider(ToolbarDivider {
                color: LINE,
                width: 2.0 / 3.0,
            }),
        )
        .child(child("back", 10.0, 20.0))
        .child(child("a", 68.042, 20.0))
        .child(child("b", 37.421, 20.0))
        .child(child("next", 12.0, 20.0)),
    )
    .with_constraints(BoxConstraints::new(0.0, widest, 0.0, 100.0))
    .run_frame();
    assert_eq!(report.page_count(), Some(1), "one page at {widest}");
    assert_eq!(run.box_geometry(run.root()).width, widest);
}

/// A room narrower than the next button and its divider: the first item stays on the first
/// page at no width, the toolbar is as wide as the room and clips the next button, which
/// answers no touch past the toolbar's edge.
pub(crate) fn harness_toolbar_pages_clip_a_page_wider_than_its_room() {
    let report = ToolbarPagesReport::new();
    let run = RenderTester::mount(toolbar(&report, 0, &[("a", 40.0), ("b", 20.0)]))
        .with_constraints(BoxConstraints::new(0.0, 10.0, 0.0, 100.0))
        .run_frame();
    assert_eq!(
        report.page_count(),
        Some(2),
        "a is not moved off the first page"
    );
    assert_eq!(run.box_geometry(run.id("a")).width, 0.0);
    assert_eq!(run.box_geometry(run.root()), Size::new(10.0, 30.0));
    assert!(
        run.structure().iter().any(|layer| layer.contains("Clip")),
        "the page is clipped to the toolbar: {:?}",
        run.structure()
    );
    assert_eq!(run.hit_first(5.0, 10.0), Some(run.id("next_box")));
    assert_eq!(run.hit_first(12.0, 10.0), None);
}

/// A tight height lays every child out at it, so a button answers a touch over the whole row;
/// a divider that is not a positive finite number draws nothing and keeps no room; a change of
/// the divider's colour repaints it, a change of its width moves the items.
pub(crate) fn harness_toolbar_pages_fill_their_height_and_hold_their_divider() {
    let report = ToolbarPagesReport::new();
    let mut run = RenderTester::mount(toolbar(&report, 1, FIVE))
        .with_constraints(BoxConstraints::new(0.0, 100.0, 44.0, 44.0))
        .run_frame();
    let root = run.root();
    assert_eq!(run.box_geometry(run.id("c")), Size::new(40.0, 44.0));
    assert_eq!(run.hit_first(5.0, 40.0), Some(run.id("back_box")));

    const GREY: Color = Color::rgb(0, 250, 0);
    update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| {
        object.set_divider(ToolbarDivider {
            color: GREY,
            width: 1.0,
        })
    });
    run.pump();
    assert_eq!(run.draw_list().rects_of(GREY).len(), 3);
    assert_eq!(run.offset(run.id("c")), Offset::new(11.0, 0.0));

    for width in [f64::NAN, f64::INFINITY, -1.0, 3.0] {
        update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| {
            object.set_divider(ToolbarDivider { color: GREY, width })
        });
        run.pump();
        let drawn = run.draw_list().rects_of(GREY).len();
        let c = run.offset(run.id("c")).dx;
        if width == 3.0 {
            assert_eq!((drawn, c), (2, 13.0), "a 3-wide divider, d moved on by it");
        } else {
            assert_eq!((drawn, c), (0, 10.0), "no divider for a width of {width}");
        }
    }
}

/// Everything fits: one page, no button, a divider only between items; the last item keeps no
/// room for a next button, so 49 + 1 + 50 fills 100 exactly. The hidden next button still sets
/// the height, 30, so a toolbar keeps its height whichever page shows.
pub(crate) fn harness_toolbar_pages_show_no_button_when_one_page_holds_every_item() {
    let report = ToolbarPagesReport::new();
    let run = mount(&report, 0, &[("a", 49.0), ("b", 50.0)]);
    assert_eq!(report.page_count(), Some(1));
    assert_eq!(run.box_geometry(run.root()), Size::new(100.0, 30.0));
    assert_eq!(announced(0, &[("a", 49.0), ("b", 50.0)]), ["a", "b"]);
    assert_eq!(dividers(&run), [Rect::from_ltwh(49.0, 0.0, 1.0, 30.0)]);
    let painted = run.draw_list().rects_of(Color::RED);
    assert_eq!(painted.len(), 2, "only the items paint: {painted:?}");
}

/// An item wider than its page's room is laid out in the room left rather than pushed onto a
/// page of its own forever: the first takes 100 − 13 beside the next button.
pub(crate) fn harness_toolbar_pages_fit_an_item_wider_than_its_page() {
    let report = ToolbarPagesReport::new();
    let run = mount(&report, 0, &[("wide", 300.0), ("b", 20.0)]);
    assert_eq!(report.page_count(), Some(2));
    assert_eq!(run.box_geometry(run.id("wide")).width, 87.0);
    assert_eq!(run.offset(run.id("next")), Offset::new(88.0, 0.0));
}

/// A right-to-left toolbar mirrors its page: the back button on the right, the next button on
/// the left, dividers beside them.
pub(crate) fn harness_toolbar_pages_mirror_a_right_to_left_page() {
    let report = ToolbarPagesReport::new();
    let mut run = mount(&report, 1, FIVE);
    let root = run.root();
    update_render_object::<RenderToolbarPages>(run.owner_mut(), root, |object| {
        object.set_text_direction(TextDirection::Rtl)
    });
    run.pump();
    assert_eq!(run.box_geometry(root), Size::new(95.0, 30.0));
    assert_eq!(run.offset(run.id("back")), Offset::new(85.0, 0.0));
    assert_eq!(run.offset(run.id("c")), Offset::new(44.0, 0.0));
    assert_eq!(run.offset(run.id("next")), Offset::ZERO);
    assert_eq!(
        dividers(&run),
        [
            Rect::from_ltwh(12.0, 0.0, 1.0, 30.0),
            Rect::from_ltwh(43.0, 0.0, 1.0, 30.0),
            Rect::from_ltwh(84.0, 0.0, 1.0, 30.0)
        ]
    );
    assert_eq!(run.hit_first(90.0, 10.0), Some(run.id("back_box")));
}

/// The intrinsics: the narrowest is the widest item between the two buttons (10 + 1 + 40 + 1 +
/// 12), and no more than every item on one page, which two items 40 and 5 wide need (46); the widest
/// every item on one page with its dividers, the height the tallest child's.
pub(crate) fn harness_toolbar_pages_report_their_intrinsics() {
    let report = ToolbarPagesReport::new();
    let mut run = mount(&report, 0, FIVE);
    let root = run.root();
    assert_eq!(run.min_intrinsic_width(root, 100.0), 64.0);
    assert_eq!(run.max_intrinsic_width(root, 100.0), 184.0);
    assert_eq!(run.max_intrinsic_height(root, 100.0), 30.0);
    assert_eq!(run.min_intrinsic_height(root, 100.0), 30.0);
    let mut two = mount(&report, 0, &[("a", 40.0), ("b", 5.0)]);
    let root = two.root();
    assert_eq!(two.min_intrinsic_width(root, 100.0), 46.0);
    assert_eq!(two.max_intrinsic_width(root, 100.0), 46.0);
}
