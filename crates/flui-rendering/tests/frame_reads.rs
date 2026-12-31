//! The typed reads of a frame of a render tree: `RenderReads` on every run of a `RenderTester`,
//! and `FrameRun`'s draw list. `flui_testing`'s `Frame` makes the same reads of a window's frame
//! through the same selection.

use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use flui_objects::{RenderColoredBox, RenderOpacity, RenderPadding};
use flui_painting::DrawOp;
use flui_rendering::layout::Mounted;
use flui_rendering::testing::{Probe, RenderObjectCount, RenderReads, RenderTester, box_node};

/// How many render objects a read of one found.
fn found(count: RenderObjectCount) -> usize {
    count.found
}

/// A padding of 10 over a row of two swatches, the second under another padding of 5.
fn two_swatches() -> RenderTester {
    RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(10.0))).child(
            box_node(Mounted::new(flui_objects::RenderFlex::row()))
                .child(box_node(RenderColoredBox::red(50.0, 40.0)).label("first"))
                .child(
                    box_node(Mounted::new(RenderPadding::all(5.0)))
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
        run.only::<Mounted<RenderOpacity>>().map_err(found),
        Err(0),
        "none is not one"
    );
    let row = run
        .only::<flui_rendering::layout::Mounted<flui_objects::RenderFlex>>()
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

    let paddings = run
        .read_all::<Mounted<RenderPadding>, f64>(|padding| padding.configuration().padding().left);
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
        run.read::<Mounted<RenderPadding>, f64>(inner, |padding| padding
            .configuration()
            .padding()
            .top)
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
        run.read::<Mounted<RenderPadding>, f64>(run.id("second"), |padding| padding
            .configuration()
            .padding()
            .top)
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
    let run = RenderTester::mount(box_node(Mounted::new(RenderPadding::all(10.0))))
        .with_size(Size::new(40.0, 40.0))
        .run_frame();

    assert!(run.draw_list().is_empty());
    assert!(run.draw_commands(run.root()).is_empty());
}

/// A list's selectors answer for the commands that are not shapes: a clip is counted, and a
/// fill of the canvas has a colour as a rectangle's paint has.
///
/// Fails if `clips`, `count` or `position` answers otherwise than by the commands, or `colors` leaves out a command that names its
/// colour in the command and not in a paint, or `rects_of` answers with a rectangle of another
/// colour or leaves out the one painted so.
#[test]
fn a_draw_list_counts_clips_and_reads_the_colour_of_a_fill() {
    use flui_foundation::generation::Generation;
    use flui_layer::{Layer, LayerNode, LayerTree, OffsetLayer, PictureLayer, SceneVersion};
    use flui_painting::Canvas;
    use flui_painting::paint::{BlendMode, Paint};
    use flui_painting::styling::{
        Border, BorderSide, BorderStyle, BoxDecoration, Color, DecorationPaintOptions,
    };
    use flui_rendering::testing::DrawList;

    let mut canvas = Canvas::new();
    let frame = Rect::from_origin_size(Point::ZERO, Size::new(10.0, 10.0));
    canvas.clip_rect(frame);
    canvas.clip_rect(frame);
    canvas.draw_rect(frame, &Paint::fill(Color::RED));
    canvas.draw_color(Color::BLUE, BlendMode::SrcOver);
    let side = |color| Some(BorderSide::new(color, 2.0, BorderStyle::Solid));
    BoxDecoration::new()
        .set_border(Some(Border {
            top: side(Color::GREEN),
            right: None,
            bottom: None,
            left: side(Color::RED),
        }))
        .paint(
            &mut canvas,
            frame,
            DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    let mut tree = LayerTree::new(Layer::Offset(OffsetLayer::zero()));
    let root = tree.root();
    tree.push_child(
        root,
        LayerNode::new(Layer::Picture(PictureLayer::new(canvas.finish())))
            .with_render(flui_foundation::RenderId::new_gen(1, Generation::FIRST)),
    );
    let version = SceneVersion::from_tree(&tree);
    let list = flui_rendering::testing::frame::scene_commands(&version, version.root(), |_| true)
        .into_iter()
        .collect::<DrawList>();

    assert_eq!(
        list.len(),
        5,
        "two clips, the rectangle, the fill and a border"
    );
    assert_eq!(list.clips(), 2);
    assert_eq!(
        list.count(|op| !matches!(op, DrawOp::ClipRect { .. })),
        3,
        "the rectangle, the fill and the border"
    );
    assert_eq!(
        list.position(|op| matches!(op, DrawOp::Color { .. })),
        Some(3)
    );
    assert_eq!(
        list.colors(),
        [Color::RED, Color::BLUE, Color::RED, Color::GREEN],
        "of the border the left and the top side, which are there"
    );
    assert_eq!(list.rects_of(Color::RED), [frame]);
    assert_eq!(
        list.rects_of(Color::BLUE),
        [],
        "a fill of the canvas is no rectangle, and no rectangle is blue"
    );
}
