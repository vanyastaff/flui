//! The records of the seams the pipeline computes (ADR-0406 §1): `Configuration`, `Layout` and
//! `Paint`, as `flui_rendering::testing::record` prints them.

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::testing::record::Record;
use flui_layer::LayerLink;
use flui_objects::{
    RenderColoredBox, RenderFlex, RenderFollowerLayer, RenderLeaderLayer, RenderOpacity,
    RenderRepaintBoundary, RenderSizedBox, RenderSliverToBoxAdapter, RenderViewport,
};
use flui_painting::paint::{BlendMode, ColorFilter, Image, ImageRepeat};
use flui_painting::styling::Color;
use flui_painting::{Canvas, DisplayList};
use flui_rendering::constraints::AxisDirection;
use flui_rendering::testing::record::{self, LAYOUT_FACTS};
use flui_rendering::testing::{
    FrameRun, Probe as _, RenderTester, TreeNode, box_node, sliver_node,
};

/// A column of a leader around a box, a follower of it, and a second pair on a link of its
/// own: four effect layers whose links the process mints.
fn linked() -> TreeNode {
    let (first, second) = (LayerLink::new(), LayerLink::new());
    box_node(RenderFlex::column())
        .child(
            box_node(RenderLeaderLayer::new(first))
                .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
        )
        .child(
            box_node(RenderLeaderLayer::new(second))
                .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
        )
        .child(
            box_node(RenderFollowerLayer::new(second))
                .child(box_node(RenderColoredBox::red(4.0, 4.0))),
        )
        .child(
            box_node(RenderFollowerLayer::new(first))
                .child(box_node(RenderColoredBox::red(4.0, 4.0))),
        )
}

/// The three records of a frame of `tree`.
fn records(run: &FrameRun) -> [String; 3] {
    let owner = run.owner();
    [
        record::configuration(owner),
        record::layout(owner),
        record::paint(owner),
    ]
}

/// Two mounts of one tree print the same records, though the second minted other links and
/// other render ids, and a link reads as the order it was met in: the followers stand in the
/// reverse order of their leaders, and the record says which follows which.
///
/// Fails if a record prints a link's raw identity or a render id, or if two links print alike.
#[test]
fn two_mounts_of_one_tree_print_the_same_records() {
    let first = RenderTester::mount(linked()).run_frame();
    // Links and a tree the second mount does not show, minted between the two.
    let _between = (LayerLink::new(), LayerLink::new(), LayerLink::new());
    let _other = RenderTester::mount(box_node(RenderSizedBox::fixed(1.0, 1.0))).run_frame();
    let second = RenderTester::mount(linked()).run_frame();
    assert_eq!(records(&first), records(&second));

    // Each line that names a link, as its kind and the link.
    let links = |record: &str| {
        record
            .lines()
            .filter_map(|line| {
                let kind = line.split_whitespace().next()?;
                let link = line.split("link=").nth(1)?.split_whitespace().next()?;
                Some((kind.to_owned(), link.to_owned()))
            })
            .collect::<Vec<(String, String)>>()
    };
    let named = |kinds: [&str; 2]| {
        [
            (kinds[0], "#1"),
            (kinds[0], "#2"),
            (kinds[1], "#2"),
            (kinds[1], "#1"),
        ]
        .map(|(kind, link)| (kind.to_owned(), link.to_owned()))
    };
    let [configuration, _, paint] = records(&first);
    assert_eq!(
        links(&configuration),
        named(["RenderLeaderLayer", "RenderFollowerLayer"]),
        "each render object names its link by the order the record met it in:\n{configuration}"
    );
    assert_eq!(
        links(&paint),
        named(["Leader", "Follower"]),
        "each effect names its link by the order the record met it in:\n{paint}"
    );
}

/// The `Layout` record holds what a node was asked, what it answered and where it stands, for
/// a box and for a sliver, and none of what the tree owes: a node marked for paint after the
/// frame prints as it did.
///
/// Fails if the record keeps a dirty flag, drops a box's constraints or size or a sliver's
/// constraints or geometry, or if the tree reports a fact the record's list has not placed.
#[test]
fn the_layout_record_holds_what_was_laid_out_and_nothing_owed() {
    let mut run = RenderTester::mount(
        box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .child(box_node(RenderSizedBox::fixed(40.0, 30.0)).label("box")),
        ),
    )
    .run_frame();
    let settled = records(&run);
    let lines = settled[1].lines().collect::<Vec<&str>>();
    assert_eq!(lines.len(), 3, "a line a node:\n{}", settled[1]);
    assert!(
        lines[0].starts_with("RenderViewport<")
            && lines[0].contains(">  protocol=\"Box\"  constraints_min_width=")
            && lines[0].contains("  size=")
            && lines[0].ends_with("  offset=@0,0"),
        "a box prints its constraints, size and offset: {}",
        lines[0]
    );
    assert!(
        lines[1].starts_with(
            "  RenderSliverToBoxAdapter  protocol=\"Sliver\"  constraints=SliverConstraints {"
        ) && lines[1].contains("  geometry=SliverGeometry {"),
        "a sliver prints its constraints and geometry: {}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("    RenderSizedBox  protocol=\"Box\"")
            && lines[2].contains("  size=800x30"),
        "{}",
        lines[2]
    );

    // Every fact the tree reports is one the record placed: laid out, or owed.
    let owed = ["needs_layout", "needs_paint", "needs_semantics"];
    let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
    for node in snapshot.iter() {
        for fact in &node.facts {
            assert!(
                LAYOUT_FACTS.contains(&fact.name) != owed.contains(&fact.name),
                "the fact `{}` of {} is in neither list, or in both",
                fact.name,
                node.kind
            );
        }
    }

    let sized = run.id("box");
    run.owner_mut().mark_needs_paint(sized);
    assert_eq!(
        records(&run),
        settled,
        "a node that owes a paint is the node it was"
    );
}

/// `line` cut to what names it: a command to the operation it draws, an effect to its kind.
fn named(line: &str) -> String {
    let (indent, rest) = line.split_at(line.len() - line.trim_start().len());
    let name = match rest.strip_prefix("DrawCommand {") {
        Some(command) => command
            .split("op: ")
            .nth(1)
            .and_then(|op| op.split_whitespace().next()),
        // A field is parted from the kind by two spaces.
        None => rest.split("  ").next(),
    };
    format!("{indent}{}", name.unwrap_or_default())
}

/// The `Paint` record lists the boundaries in tree order, each by the line its render object
/// has in the other two records, and under each its content in paint order: an effect with
/// what sits under it indented, a paint run by the line of its painter, a child boundary by
/// its line.
///
/// Fails if a boundary or a run is named by anything but its line, if the entries leave paint
/// order, or if what an effect covers is not indented under it.
#[test]
fn the_paint_record_names_boundaries_and_runs_by_their_lines() {
    let run = RenderTester::mount(
        box_node(RenderRepaintBoundary::new()).child(
            box_node(RenderFlex::column())
                .child(box_node(RenderColoredBox::red(10.0, 10.0)))
                .child(
                    box_node(RenderOpacity::new(0.5)).child(
                        box_node(RenderRepaintBoundary::new())
                            .child(box_node(RenderColoredBox::red(6.0, 6.0))),
                    ),
                ),
        ),
    )
    .run_frame();
    let [configuration, _, paint] = records(&run);
    let kinds = configuration
        .lines()
        .map(|line| line.split_whitespace().next().unwrap_or_default())
        .collect::<Vec<&str>>();
    assert_eq!(
        kinds,
        [
            "RenderRepaintBoundary",
            "RenderFlex",
            "RenderColoredBox",
            "RenderOpacity",
            "RenderRepaintBoundary",
            "RenderColoredBox",
        ]
    );
    let outline = paint.lines().map(named).collect::<Vec<String>>();
    assert_eq!(
        outline,
        [
            "frame",
            "  Offset",
            "    slot 1",
            "boundary 1 RenderRepaintBoundary",
            "  chunk 3",
            "    Rect",
            "  Opacity",
            "    slot 5",
            "boundary 5 RenderRepaintBoundary",
            "  chunk 6",
            "    Rect",
        ],
        "{paint}"
    );
}

/// A list drawing one image with each operation that takes one.
fn image_list(image: &Image) -> DisplayList {
    let dst = Rect::from_origin_size(Point::ZERO, Size::new(32.0, 32.0));
    let mut canvas = Canvas::new();
    canvas.draw_image(image.clone(), dst, None);
    canvas.draw_image_region(
        image.clone(),
        Rect::from_origin_size(Point::ZERO, Size::new(2.0, 2.0)),
        dst,
        None,
    );
    canvas.draw_image_repeat(image.clone(), dst, ImageRepeat::Repeat, None);
    canvas.draw_image_nine_slice(
        image.clone(),
        Rect::from_origin_size(Point::new(1.0, 1.0), Size::new(2.0, 2.0)),
        dst,
        None,
    );
    canvas.draw_image_filtered(
        image.clone(),
        dst,
        ColorFilter::Mode {
            color: Color::rgb(0, 0, 255),
            blend_mode: BlendMode::SrcIn,
        },
        None,
    );
    canvas.draw_atlas(
        image.clone(),
        vec![Rect::from_origin_size(Point::ZERO, Size::new(2.0, 2.0))],
        vec![Matrix4::IDENTITY],
        None,
        BlendMode::SrcOver,
        None,
    );
    canvas.finish()
}

/// The lines `write_command` prints for `list`.
fn command_lines(list: &DisplayList) -> Vec<String> {
    let mut record = Record::new();
    for command in list {
        record::write_command(&mut record, 0, command);
    }
    record
        .finish()
        .lines()
        .map(str::to_owned)
        .collect::<Vec<String>>()
}

/// A command that draws an image names it by its size and a digest of its pixels, for each of
/// the six operations that take one: the same pixels in another allocation print the same
/// line, one changed pixel prints another, and no line carries the pixels themselves.
///
/// Fails if an operation prints its image by `Debug` (16 384 bytes a line here), by its
/// address, or by its size alone.
#[test]
fn an_image_command_names_its_image_by_size_and_pixels() {
    let pixels = |shade: u8| {
        let mut data = vec![shade; 64 * 64 * 4];
        data[0] = 7;
        data
    };
    let lines = command_lines(&image_list(&Image::from_rgba8(64, 64, pixels(200))));
    let again = command_lines(&image_list(&Image::from_rgba8(64, 64, pixels(200))));
    let other = command_lines(&image_list(&Image::from_rgba8(64, 64, pixels(201))));
    assert_eq!(lines.len(), 6, "a line a command");
    assert_eq!(lines, again, "the same pixels are the same image");
    for (index, line) in lines.iter().enumerate() {
        let op = [
            "Image",
            "ImageRegion",
            "ImageRepeat",
            "ImageNineSlice",
            "ImageFiltered",
            "Atlas",
        ][index];
        assert!(
            line.contains(&format!("op: {op} {{ image: 64x64 #")),
            "{op} names its image by size and digest: {line}"
        );
        assert!(
            line.len() < 1_000,
            "{op} prints no pixel: {} bytes",
            line.len()
        );
        assert_ne!(line, &other[index], "{op}: another pixel is another image");
    }
    // What stands beside the image is still printed: the region, the filter, the sprites.
    assert!(
        lines[1].contains("region: ImageRegionPlacement {"),
        "{}",
        lines[1]
    );
    assert!(lines[2].contains("repeat: Repeat"), "{}", lines[2]);
    assert!(lines[3].contains("center_slice: "), "{}", lines[3]);
    assert!(lines[4].contains("filter: Mode {"), "{}", lines[4]);
    assert!(
        lines[5].contains("sprites: [") && lines[5].contains("blend_mode: SrcOver"),
        "{}",
        lines[5]
    );
}
