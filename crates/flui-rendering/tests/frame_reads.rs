//! The typed reads of a frame of a render tree: `RenderReads` on every run of a `RenderTester`,
//! and `FrameRun`'s draw list. `flui_testing`'s `Frame` makes the same reads of a window's frame
//! through the same selection.

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_objects::{RenderColoredBox, RenderOpacity, RenderPadding};
use flui_painting::DrawOp;
use flui_rendering::testing::{Probe, RenderObjectCount, RenderReads, RenderTester, box_node};

/// How many render objects a read of one found.
fn found(count: RenderObjectCount) -> usize {
    count.found
}

/// A padding of 10 over a row of two swatches, the second under another padding of 5.
fn two_swatches() -> RenderTester {
    RenderTester::mount(
        box_node(RenderPadding::all(10.0)).child(
            box_node(flui_objects::RenderFlex::row())
                .child(box_node(RenderColoredBox::red(50.0, 40.0)).label("first"))
                .child(
                    box_node(RenderPadding::all(5.0))
                        .label("inner")
                        .child(box_node(RenderColoredBox::red(20.0, 30.0)).label("second")),
                ),
        ),
    )
    .with_size(Size::new(200.0, 100.0))
}

#[test]
fn a_read_of_one_takes_exactly_one_render_object_of_its_type() {
    let run = two_swatches().run_layout();

    assert_eq!(
        run.only::<RenderColoredBox>().map_err(found),
        Err(2),
        "two swatches are not one"
    );
    assert_eq!(
        run.only::<RenderOpacity>().map_err(found),
        Err(0),
        "none is not one"
    );
    let row = run
        .only::<flui_objects::RenderFlex>()
        .expect("the tree holds one row");
    assert_eq!(row.offset, Offset::new(10.0, 10.0));
    assert_eq!(
        row.rect(),
        Some(Rect::from_origin_size(
            Point::new(10.0, 10.0),
            Size::new(180.0, 80.0)
        ))
    );
}

#[test]
fn every_render_object_of_a_type_is_read_in_tree_order_and_placed_in_the_root() {
    let run = two_swatches().run_layout();

    let swatches = run.render_all::<RenderColoredBox>();
    assert_eq!(
        swatches
            .iter()
            .map(|swatch| swatch.render)
            .collect::<Vec<_>>(),
        [run.id("first"), run.id("second")]
    );
    assert_eq!(
        swatches
            .iter()
            .map(|swatch| swatch.rect().expect("a laid-out box"))
            .collect::<Vec<Rect>>(),
        [
            Rect::from_origin_size(Point::new(10.0, 10.0), Size::new(50.0, 40.0)),
            // The row starts at (10, 10), the inner padding after the first swatch, and its
            // child 5 inside it.
            Rect::from_origin_size(Point::new(65.0, 15.0), Size::new(20.0, 30.0)),
        ]
    );

    let paddings = run.read_all::<RenderPadding, f64>(|padding| padding.padding().left);
    assert_eq!(
        paddings
            .iter()
            .map(|(geometry, left)| (geometry.render, *left))
            .collect::<Vec<_>>(),
        [(run.root(), 10.0), (run.id("inner"), 5.0)]
    );
}

#[test]
fn a_read_at_a_node_selects_at_and_under_it() {
    let run = two_swatches().run_layout();
    let inner = run.id("inner");

    assert_eq!(
        run.geometry::<RenderColoredBox>(inner)
            .map(|geometry| geometry.render)
            .map_err(found),
        Ok(run.id("second")),
        "one swatch stands under the inner padding"
    );
    assert_eq!(
        run.read::<RenderPadding, f64>(inner, |padding| padding.padding().top)
            .map_err(found),
        Ok(5.0),
        "the node itself is read, not the padding above it"
    );
    assert_eq!(
        run.geometry::<RenderColoredBox>(run.root())
            .map(|geometry| geometry.render)
            .map_err(found),
        Err(2)
    );
    assert_eq!(
        run.read::<RenderPadding, f64>(run.id("second"), |padding| padding.padding().top)
            .map_err(found),
        Err(0),
        "a node's ancestors are not under it"
    );
}

/// The rectangles a list draws, each mapped into the root by its command's transform.
fn rects(list: &flui_rendering::testing::DrawList) -> Vec<Rect> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(command.transform.transform_rect(rect)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_frames_draw_list_places_each_command_in_the_root_and_selects_by_painter() {
    let run = two_swatches().run_frame();
    let first = Rect::from_origin_size(Point::new(10.0, 10.0), Size::new(50.0, 40.0));
    let second = Rect::from_origin_size(Point::new(65.0, 15.0), Size::new(20.0, 30.0));

    assert_eq!(rects(&run.draw_list()), [first, second]);
    assert_eq!(
        rects(&run.draw_commands(run.id("inner"))),
        [second],
        "what the inner padding and its child painted, without its sibling"
    );
    assert_eq!(rects(&run.draw_commands(run.id("first"))), [first]);
}

#[test]
fn a_frame_that_paints_nothing_has_an_empty_draw_list() {
    let run = RenderTester::mount(box_node(RenderPadding::all(10.0)))
        .with_size(Size::new(40.0, 40.0))
        .run_frame();

    assert!(run.draw_list().is_empty());
    assert!(run.draw_commands(run.root()).is_empty());
}
