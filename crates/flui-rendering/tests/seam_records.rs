//! The records of the seams the pipeline computes (ADR-0406 §1): `Configuration`, `Layout`,
//! `Paint` and `Semantics`, as `flui_rendering::testing::seam` prints them.

use std::num::NonZeroU32;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::inspect::InspectId;
use flui_foundation::testing::seam::Record;
use flui_layer::LayerLink;
use flui_objects::{
    RenderColoredBox, RenderConstrainedBox, RenderFlex, RenderFollowerLayer, RenderLeaderLayer,
    RenderOpacity, RenderRepaintBoundary, RenderSemanticsAnnotations, RenderSizedBox,
    RenderSliverFixedExtentList, RenderSliverToBoxAdapter, RenderTexture, RenderViewport,
};
use flui_painting::paint::{
    BlendMode, ColorFilter, FilterQuality, Image, ImageRepeat, Paint, TextureId,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, DisplayList};
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::testing::seam::{self, OWED_FACTS};
use flui_rendering::testing::{
    FrameRun, ParentDataSeed, Probe as _, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_semantics::{
    AutoComplete, Current, HasPopup, Invalid, LiveSetting, SemanticsAction, SemanticsConfiguration,
    SemanticsRole, Toggled,
};

/// A column of a leader around a box, a follower of it, and a second pair on a link of its
/// own: four effect layers whose links the process mints. With `decoy`, a box stands before
/// them, for a test to remove.
fn linked(decoy: bool) -> TreeNode {
    let (first, second) = (LayerLink::new(), LayerLink::new());
    let column = box_node(Mounted::new(RenderFlex::column()));
    let column = if decoy {
        column.child(box_node(RenderSizedBox::fixed(1.0, 1.0)).label("decoy"))
    } else {
        column
    };
    column
        .child(
            box_node(Mounted::new(RenderLeaderLayer::new(first)))
                .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
        )
        .child(
            box_node(Mounted::new(RenderLeaderLayer::new(second)))
                .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
        )
        .child(
            box_node(Mounted::new(RenderFollowerLayer::new(second)))
                .child(box_node(RenderColoredBox::red(4.0, 4.0))),
        )
        .child(
            box_node(Mounted::new(RenderFollowerLayer::new(first)))
                .child(box_node(RenderColoredBox::red(4.0, 4.0))),
        )
}

/// The three records of a frame of `tree`.
fn records(run: &FrameRun) -> [String; 3] {
    let owner = run.owner();
    [
        seam::configuration(owner),
        seam::layout(owner),
        seam::paint(owner),
    ]
}

/// Two mounts of one tree print the same records, though the second minted other links and
/// other render ids: its owner held a render object the tree does not show, which took a slot
/// and left it, so every node after it has an id the first mount gave no node. A link reads
/// as the order it was met in: the followers stand in the reverse order of their leaders, and
/// the record says which follows which.
///
/// Fails if a record prints a link's raw identity or a render id, or if two links print alike.
#[test]
fn two_mounts_of_one_tree_print_the_same_records() {
    let first = RenderTester::mount(linked(false)).run_frame();
    // Links the second mount does not show, minted between the two.
    let _between = (LayerLink::new(), LayerLink::new(), LayerLink::new());
    let mut second = RenderTester::mount(linked(true)).run_frame();
    let decoy = second.id("decoy");
    assert_eq!(second.owner_mut().remove_render_object(decoy), 1);
    second.pump();
    let ids = |run: &FrameRun| {
        run.render_snapshot()
            .iter()
            .map(|node| node.id)
            .collect::<Vec<InspectId>>()
    };
    assert_eq!(ids(&first).len(), ids(&second).len());
    assert_ne!(
        ids(&first)[1..],
        ids(&second)[1..],
        "the second mount names its nodes by other ids"
    );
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
            (kinds[0], "LayerLink#1"),
            (kinds[0], "LayerLink#2"),
            (kinds[1], "LayerLink#2"),
            (kinds[1], "LayerLink#1"),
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

/// The `Layout` record holds what a node was asked, what it answered, where it stands and what
/// its layout computed beyond that, for a box and for a sliver, and none of what the tree
/// owes: a node marked for paint after the frame prints as it did.
///
/// Fails if the record keeps a dirty flag, drops a box's constraints or size or a sliver's
/// constraints or geometry, or if the tree reports a fact this test has not placed as laid out
/// or as owed. A layout builder's `needs_build` is held by flui-objects' harness
/// (`what_a_layout_computes_is_a_fact_of_the_node`).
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
            && lines[0].ends_with("  offset=@0,0  scroll_offset=0"),
        "a box prints its constraints, size, offset and what its layout computed: {}",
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

    // Every fact the tree reports of these nodes is either laid out or owed, never both: a
    // new fact the tree writes has to be placed, since `layout` prints every fact not owed.
    let laid_out = [
        "protocol",
        "constraints_min_width",
        "constraints_max_width",
        "constraints_min_height",
        "constraints_max_height",
        "size",
        "constraints",
        "geometry",
        "offset",
        "scroll_offset",
    ];
    let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
    let reported = snapshot
        .iter()
        .flat_map(|node| node.facts.iter().map(|fact| fact.name))
        .collect::<std::collections::BTreeSet<&str>>();
    for name in &reported {
        assert!(
            laid_out.contains(name) != OWED_FACTS.contains(name),
            "`{name}` is laid out or owed, and only one"
        );
    }
    for owed in ["needs_layout", "needs_paint"] {
        assert!(
            reported.contains(owed),
            "`{owed}` is a fact the tree reports"
        );
    }
    for owed in OWED_FACTS {
        assert!(!settled[1].contains(owed), "{}", settled[1]);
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
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderFlex::column()))
                .child(box_node(RenderColoredBox::red(10.0, 10.0)))
                .child(
                    box_node(Mounted::new(RenderOpacity::new(0.5))).child(
                        box_node(Mounted::new(RenderRepaintBoundary))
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
        seam::write_command(&mut record, 0, command);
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
/// Fails if an operation prints its image by `Debug` (8 192 bytes a line here), by its
/// address, or by its size alone.
#[test]
fn an_image_command_names_its_image_by_size_and_pixels() {
    let pixels = |shade: u8| {
        let mut data = vec![shade; 64 * 32 * 4];
        data[0] = 7;
        data
    };
    let lines = command_lines(&image_list(&Image::from_rgba8(64, 32, pixels(200))));
    let again = command_lines(&image_list(&Image::from_rgba8(64, 32, pixels(200))));
    let other = command_lines(&image_list(&Image::from_rgba8(64, 32, pixels(201))));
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
            line.contains(&format!("op: {op} {{ image: 64x32 #")),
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

/// A command that draws a `KTX 2.0` image names it by its size and a digest of its format and
/// blocks: equal blocks in another allocation print the same line, and one changed block or
/// the same blocks in another format print another.
///
/// Red-check: leave the blocks out of the digest and the changed block prints the same line;
/// leave the format out and the other format does.
/// ```diff
/// src/testing/seam.rs
/// -                    digest.write(level.bytes());
/// +                    let _ = level;
/// ```
/// ```diff
/// src/testing/seam.rs
/// -                digest.write_u32(ktx2.format().vk_format());
/// ```
#[test]
fn a_ktx2_image_command_names_its_image_by_size_format_and_blocks() {
    use flui_painting::paint::{Ktx2Format, Ktx2Image};

    let image = |format: Ktx2Format, block: u8| {
        let blocks = [block; 8].repeat(4);
        let encoded = Ktx2Image::encode(format, 8, 8, &[blocks]).expect("encodes");
        Image::from_ktx2_bytes(&encoded).expect("parses")
    };
    let lines = command_lines(&image_list(&image(Ktx2Format::Bc1RgbaUnorm, 1)));
    let again = command_lines(&image_list(&image(Ktx2Format::Bc1RgbaUnorm, 1)));
    let changed = command_lines(&image_list(&image(Ktx2Format::Bc1RgbaUnorm, 2)));
    let reformatted = command_lines(&image_list(&image(Ktx2Format::Bc1RgbaSrgb, 1)));
    assert_eq!(lines.len(), 6, "a line a command");
    assert_eq!(lines, again, "the same blocks are the same image");
    for (index, line) in lines.iter().enumerate() {
        assert!(line.contains("image: 8x8 #"), "{line}");
        assert_ne!(line, &changed[index], "another block is another image");
        assert_ne!(line, &reformatted[index], "another format is another image");
    }
}

/// A list drawing the textures of these ids, in order.
fn texture_list(ids: [u64; 3]) -> DisplayList {
    let dst = Rect::from_origin_size(Point::ZERO, Size::new(32.0, 32.0));
    let mut canvas = Canvas::new();
    for id in ids {
        canvas.draw_texture(TextureId::new(id), dst, None, FilterQuality::None, 1.0);
    }
    canvas.finish()
}

/// A command that draws a texture names it by the order the record met it in: a registry
/// mints a texture's id, so a window that registered a texture twice draws the same frame
/// under another number. Two commands of one texture still read as one.
///
/// Fails if a texture's id reaches the text, or if two textures print alike.
#[test]
fn a_texture_command_names_its_texture_by_where_it_was_met() {
    let lines = command_lines(&texture_list([41, 7, 41]));
    assert_eq!(lines, command_lines(&texture_list([3, 900, 3])));
    let named = lines
        .iter()
        .map(|line| {
            let texture = line.split("op: Texture { texture: ").nth(1);
            texture
                .and_then(|rest| rest.split(',').next())
                .unwrap_or(line)
        })
        .collect::<Vec<&str>>();
    assert_eq!(named, ["Texture#1", "Texture#2", "Texture#1"], "{lines:?}");
    assert!(
        lines[0].contains("filter_quality: None, opacity: 1.0 }"),
        "what stands beside the texture is still printed: {}",
        lines[0]
    );
}

/// A column of a leader and of boxes that show the textures of these ids, in order.
fn textured(ids: [u64; 3]) -> TreeNode {
    let column = box_node(Mounted::new(RenderFlex::column())).child(
        box_node(Mounted::new(RenderLeaderLayer::new(LayerLink::new())))
            .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
    );
    ids.into_iter().fold(column, |column, id| {
        column.child(
            box_node(Mounted::new(RenderConstrainedBox::new(
                BoxConstraints::tight(Size::new(8.0, 8.0)),
            )))
            .child(box_node(RenderTexture::new(
                TextureId::new(id),
                FilterQuality::None,
            ))),
        )
    })
}

/// A box that shows a texture names it by the order the record met it in, in the
/// `Configuration` record as in the commands it paints: two windows whose registries minted
/// other ids print one frame. Each record numbers by its own order, which this column, painted
/// in tree order, makes one. A texture numbers apart from a link.
///
/// Fails if a texture's id reaches a record, if two textures print alike, or if a texture and
/// a link share one numbering.
#[test]
fn a_texture_box_names_its_texture_by_where_it_was_met() {
    let first = RenderTester::mount(textured([41, 7, 41])).run_frame();
    let second = RenderTester::mount(textured([3, 900, 3])).run_frame();
    assert_eq!(records(&first), records(&second));

    // What follows `before` on each line that holds it, up to the next gap or comma.
    let named = |record: &str, before: &str| {
        record
            .lines()
            .filter_map(|line| line.split(before).nth(1))
            .filter_map(|rest| rest.split([' ', ',']).next())
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    let [configuration, _, paint] = records(&first);
    assert_eq!(
        named(&configuration, "  texture="),
        ["Texture#1", "Texture#2", "Texture#1"],
        "{configuration}"
    );
    assert_eq!(
        named(&configuration, "  link="),
        ["LayerLink#1"],
        "{configuration}"
    );
    assert_eq!(
        named(&paint, "op: Texture { texture: "),
        ["Texture#1", "Texture#2", "Texture#1"],
        "{paint}"
    );
}

/// The `Paint` record prints the content the last frame committed. A render object removed
/// since has no line, so the run it painted and the boundary it published are named as what
/// the tree no longer holds, and not by a line another node has.
///
/// Fails if a removed painter's run or a removed boundary's slot prints a line number.
#[test]
fn the_paint_record_says_what_the_tree_no_longer_holds() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderRepaintBoundary)).child(
            box_node(Mounted::new(RenderFlex::column()))
                .child(box_node(RenderColoredBox::red(10.0, 10.0)).label("painter"))
                .child(
                    box_node(Mounted::new(RenderRepaintBoundary))
                        .label("boundary")
                        .child(box_node(RenderColoredBox::red(6.0, 6.0))),
                ),
        ),
    )
    .run_frame();
    let (painter, boundary) = (run.id("painter"), run.id("boundary"));
    assert_eq!(run.owner_mut().remove_render_object(painter), 1);
    assert_eq!(run.owner_mut().remove_render_object(boundary), 2);
    let paint = seam::paint(run.owner());
    let outline = paint.lines().map(named).collect::<Vec<String>>();
    assert_eq!(
        outline,
        [
            "frame",
            "  Offset",
            "    slot 1",
            "boundary 1 RenderRepaintBoundary",
            "  chunk of no render object",
            "    Rect",
            "  slot of no boundary",
        ],
        "{paint}"
    );
}

/// What a layout computes beyond the geometry is a fact of its node: the `Layout` record prints
/// it and the `Configuration` record does not, so a layout that attached other children does
/// not read as a change of what the list was configured with.
///
/// Fails if the render tree does not report what a render object's layout wrote, or if the
/// object still describes it as part of its configuration.
#[test]
fn what_a_layout_computed_is_in_the_layout_record() {
    let mut list = sliver_node(RenderSliverFixedExtentList::new(10.0, 3));
    for index in 0..3 {
        list = list.child(
            box_node(RenderSizedBox::fixed(4.0, 4.0)).with_parent_data_seed(
                ParentDataSeed::SliverMultiBoxAdaptor(SliverMultiBoxAdaptorParentData::new(index)),
            ),
        );
    }
    let run =
        RenderTester::mount(box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(list))
            .run_frame();
    let [configuration, layout, _] = records(&run);
    let line = |record: &str| {
        record
            .lines()
            .find(|line| line.trim_start().starts_with("RenderSliverFixedExtentList"))
            .map(str::to_owned)
            .expect("the list has a line")
    };
    assert_eq!(
        line(&configuration),
        "  RenderSliverFixedExtentList  item_extent=10  item_count=3"
    );
    assert!(line(&layout).ends_with("  shown=3"), "{}", line(&layout));
}

/// A box whose description of its layout panics with a value its layout computed, beside a
/// configuration that does not.
#[derive(Debug)]
struct Unmeasurable {
    measured: u64,
}

impl flui_foundation::inspect::Inspect for Unmeasurable {
    fn kind(&self) -> &'static str {
        "Unmeasurable"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("width", &8.0_f64);
    }
}

impl flui_rendering::traits::RenderBox for Unmeasurable {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(8.0, 8.0)))
    }

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("measured", &self.measured);
        panic!("the layout of {} cannot be described", self.measured);
    }
}

/// A frame of one [`Unmeasurable`] box that measured `measured`.
fn unmeasurable(measured: u64) -> flui_rendering::testing::FrameRun {
    RenderTester::mount(box_node(Unmeasurable { measured }))
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_frame()
}

/// A render object whose description of its layout panics loses only what it had not written:
/// the node keeps the facts the tree wrote before it and the configuration its `inspect`
/// writes after it, and records the panic as a fact.
///
/// Fails if the hook runs before the tree's own facts, or if one containment holds the tree's
/// facts and the object's `inspect`.
#[test]
fn a_panic_describing_a_layout_costs_only_what_it_had_not_written() {
    let run = unmeasurable(1);
    let snapshot = flui_rendering::testing::inspect::render_snapshot(run.owner());
    let node = snapshot
        .find_by_kind("Unmeasurable")
        .unique()
        .expect("one box");
    assert_eq!(
        node.fact_as::<&str>(flui_foundation::inspect::INSPECT_FAILED),
        Ok("the layout of 1 cannot be described")
    );
    assert_eq!(node.fact_as::<bool>("needs_paint"), Ok(false));
    assert_eq!(node.fact_as::<u64>("measured"), Ok(1));
    assert_eq!(node.get::<f64>("width"), Ok(8.0));
}

/// A panic describing a layout is the `Layout` record's, which prints its message; the
/// `Configuration` record names the failure alone, so two boxes of one configuration whose
/// layouts differ and whose descriptions of them panic with that difference part at `Layout`.
///
/// Fails if the `Configuration` record prints the message, which would name it as the seam
/// two such frames part at.
#[test]
fn a_panic_describing_a_layout_is_not_blamed_on_the_configuration() {
    let (one, two) = (unmeasurable(1), unmeasurable(2));
    assert_eq!(
        seam::configuration(one.owner()),
        "Unmeasurable  inspect_failed  width=8\n"
    );
    assert_eq!(
        seam::configuration(one.owner()),
        seam::configuration(two.owner())
    );
    let layout = seam::layout(one.owner());
    assert!(
        layout.contains("inspect_failed=\"the layout of 1 cannot be described\""),
        "{layout}"
    );
    assert_ne!(layout, seam::layout(two.owner()));
}

/// What a parent-data view sets is the child's configuration: two rows that differ only in a
/// child's flex factor part at the `Configuration` record, on that child's line, and a child
/// whose parent data its parent created by default prints none.
///
/// Fails if the parent data is in no record, where the two rows read alike until `Layout`, or
/// if a defaulted child prints the fields no view set.
#[test]
fn a_parent_data_view_s_setting_is_in_the_configuration_record() {
    use flui_rendering::parent_data::FlexParentData;

    let row = |flex: i32| {
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderFlex::row()))
                .child(
                    box_node(RenderSizedBox::fixed(8.0, 8.0))
                        .with_flex_parent_data(FlexParentData::flexible(flex)),
                )
                .child(box_node(RenderSizedBox::fixed(8.0, 8.0))),
        )
        .with_constraints(BoxConstraints::tight(Size::new(100.0, 20.0)))
        .run_frame();
        seam::configuration(run.owner())
    };
    let one = row(1);
    let lines: Vec<&str> = one.lines().collect();
    assert_eq!(
        lines[1..],
        [
            "  RenderSizedBox  width=8  height=8  parent.flex=1  parent.fit=Tight",
            "  RenderSizedBox  width=8  height=8",
        ],
        "{one}"
    );
    assert_ne!(one, row(2));
}

/// A box whose own description panics after writing its width.
#[derive(Debug)]
struct Unprintable;

impl flui_foundation::inspect::Inspect for Unprintable {
    fn kind(&self) -> &'static str {
        "Unprintable"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("width", &8.0_f64);
        panic!("the box cannot describe itself");
    }
}

impl flui_rendering::traits::RenderBox for Unprintable {
    type Arity = flui_foundation::Leaf;
    type ParentData = flui_rendering::parent_data::BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut flui_rendering::context::BoxLayoutContext<
            '_,
            flui_foundation::Leaf,
            Self::ParentData,
        >,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constraints().constrain(Size::new(8.0, 8.0)))
    }
}

/// A child whose own description panics still describes what its parent-data view set: the
/// object and its parent data are different code, so the configuration line keeps both and
/// records the panic after them.
///
/// Fails if one containment holds the object's `inspect` and its parent data's, so the panic
/// costs the `parent.` fields.
#[test]
fn a_panic_describing_a_child_keeps_what_its_parent_data_view_set() {
    use flui_rendering::parent_data::FlexParentData;

    let run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(box_node(Unprintable).with_flex_parent_data(FlexParentData::flexible(1))),
    )
    .with_constraints(BoxConstraints::tight(Size::new(100.0, 20.0)))
    .run_frame();
    let configuration = seam::configuration(run.owner());
    assert_eq!(
        configuration.lines().nth(1),
        Some(
            "  Unprintable  width=8  parent.flex=1  parent.fit=Tight  \
             inspect_failed=\"the box cannot describe itself\""
        ),
        "{configuration}"
    );
}

/// Every parent data type a view writes names what it writes `parent.<name>`, so a child's own
/// field never shares its name, and writes nothing a view left unset: its default writes nothing
/// at all, nor does the parent data no view writes (a list child's slot, an offset).
///
/// Fails if a type writes a field under another name, or writes an unset one.
#[test]
fn parent_data_describes_what_a_view_set_under_parent_names() {
    use std::num::NonZeroU32;

    use flui_foundation::inspect::{Fields, Inspect};
    use flui_foundation::testing::seam::{Kept, Names};
    use flui_rendering::parent_data::{
        BoxParentData, FlexParentData, HorizontalInsets, MultiChildLayoutParentData, ParentData,
        SliverCrossAxisAllocation, SliverCrossAxisParentData, SliverPhysicalParentData,
        StackParentData, TableCellParentData, TableCellVerticalAlignment,
    };

    struct Described(Box<dyn ParentData>);
    impl Inspect for Described {
        fn kind(&self) -> &'static str {
            "ParentData"
        }
        fn inspect(&self, out: &mut Fields<'_>) {
            self.0.inspect(out);
        }
    }
    let set: Vec<Box<dyn ParentData>> = vec![
        Box::new(FlexParentData::flexible(2)),
        Box::new(StackParentData::new().with_top(4.0).with_right(6.0)),
        Box::new(
            StackParentData::new()
                .with_bottom(1.0)
                .with_left(2.0)
                .with_width(3.0)
                .with_height(5.0),
        ),
        Box::new(
            StackParentData::new().with_horizontal(HorizontalInsets::Directional {
                start: Some(7.0),
                end: Some(8.0),
            }),
        ),
        Box::new(MultiChildLayoutParentData::zero().with_id("title".to_owned())),
        Box::new(SliverCrossAxisParentData::new(
            SliverCrossAxisAllocation::Content,
        )),
        Box::new(SliverCrossAxisParentData::new(
            SliverCrossAxisAllocation::Flex(NonZeroU32::new(3).expect("3 is not zero")),
        )),
        Box::new(TableCellParentData::new(
            0,
            0,
            TableCellVerticalAlignment::Middle,
        )),
    ];
    let defaults: Vec<Box<dyn ParentData>> = vec![
        Box::new(BoxParentData::default()),
        Box::new(FlexParentData::default()),
        Box::new(StackParentData::default()),
        Box::new(MultiChildLayoutParentData::default()),
        Box::new(SliverPhysicalParentData::default()),
        Box::new(TableCellParentData::default()),
        Box::new(SliverCrossAxisParentData::default()),
        Box::new(SliverMultiBoxAdaptorParentData::new(3)),
    ];
    let described = set
        .into_iter()
        .chain(defaults)
        .map(Described)
        .collect::<Vec<_>>();
    let mut record = Record::new();
    for data in &described {
        record.node(0, data, Kept::kind().fields(Names::All));
    }
    assert_eq!(
        record.finish(),
        concat!(
            "ParentData  parent.flex=2  parent.fit=Tight\n",
            "ParentData  parent.top=4  parent.right=6\n",
            "ParentData  parent.bottom=1  parent.left=2  parent.width=3  parent.height=5\n",
            "ParentData  parent.start=7  parent.end=8\n",
            "ParentData  parent.id=\"title\"\n",
            "ParentData  parent.allocation=Content\n",
            "ParentData  parent.allocation=Flex  parent.flex=3\n",
            "ParentData  parent.vertical_alignment=Middle\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
            "ParentData\n",
        )
    );
}

/// The line of a semantics node at `rect` that says `said` and nothing else.
fn semantics_line(indent: &str, rect: &str, said: &[(&str, &str)]) -> String {
    const SILENT: &[(&str, &str)] = &[
        ("clips_children", "false"),
        ("popup_page", "false"),
        ("role", "none"),
        ("label", "none"),
        ("value", "none"),
        ("hint", "none"),
        ("identifier", "none"),
        ("heading_level", "none"),
        ("text_direction", "none"),
        ("toggled", "none"),
        ("selected", "none"),
        ("expanded", "none"),
        ("enabled", "none"),
        ("read_only", "none"),
        ("focusable", "none"),
        ("focused", "none"),
        ("hidden", "none"),
        ("modal", "none"),
        ("required", "none"),
        ("busy", "none"),
        ("scopes_route", "none"),
        ("names_route", "none"),
        ("invalid", "none"),
        ("current", "none"),
        ("has_popup", "none"),
        ("auto_complete", "none"),
        ("orientation", "none"),
        ("live_region", "none"),
        ("live_atomic", "none"),
        ("position_in_set", "none"),
        ("size_of_set", "none"),
        ("level", "none"),
        ("row_index", "none"),
        ("sort_direction", "none"),
        ("multiselectable", "none"),
        ("tooltip", "none"),
        ("placeholder", "none"),
        ("fallback_label", "none"),
        ("keyboard_shortcut", "none"),
        ("language", "none"),
        ("words_language", "none"),
        ("url", "none"),
        ("role_description", "none"),
        ("native_view", "none"),
        ("scroll_position", "none"),
        ("scroll_axis_direction", "none"),
        ("scroll_extent_min", "none"),
        ("scroll_extent_max", "none"),
        ("index_origin", "none"),
        ("focus_node", "none"),
        ("blocks_previous_siblings", "false"),
        ("makes_document_selections", "false"),
        ("actions", "[]"),
        ("custom_actions", "[]"),
    ];
    let mut line = format!("{indent}SemanticsNode  rect={rect}  reveal_rect={rect}");
    for (name, silent) in SILENT {
        let value = said
            .iter()
            .find(|(said, _)| said == name)
            .map_or(silent, |(_, value)| value);
        line.extend(["  ", name, "=", value]);
    }
    line
}

/// A semantics node's line says what its configuration tells assistive technology (its role,
/// names, states, live region, place in a set, the actions and the custom actions it offers)
/// and where it is, in window coordinates, and the nodes stand in their children's order under
/// their parent; no line prints an id the semantics owner minted. A node that blocks user
/// actions prints none, though its configuration declares one. Without semantics the pipeline
/// holds no record.
///
/// Fails if a field is left out, printed under another's name or with another's value, if an
/// action the node does not offer is printed, or if the nodes are out of order.
#[test]
fn the_semantics_record_says_what_a_node_announces() {
    let mut announced = SemanticsConfiguration::new();
    announced.set_role(SemanticsRole::Button);
    announced.set_label("Save");
    announced.set_value("draft");
    announced.set_hint("stores the draft");
    announced.set_tooltip("Save the draft");
    announced.set_placeholder("untitled");
    announced.set_toggled(Some(Toggled::On));
    announced.set_selected(true);
    announced.set_expanded(false);
    announced.set_invalid(Invalid::Grammar);
    announced.set_current(Current::Page);
    announced.set_has_popup(HasPopup::Menu);
    announced.set_auto_complete(AutoComplete::List);
    announced.set_live_region(LiveSetting::Polite);
    announced.set_identifier("save");
    announced.set_role_description("save button");
    announced.set_keyboard_shortcut("Ctrl+S");
    announced.set_language("en");
    announced.set_url("https://example.com/save");
    announced.set_text_direction(TextDirection::Rtl);
    announced.set_position_in_set(3);
    announced.set_level(NonZeroU32::new(2).expect("2 is nonzero"));
    announced.set_multiselectable(true);
    announced.add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
    announced.add_custom_action(
        "Archive",
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
    let mut blocked = SemanticsConfiguration::new();
    blocked.set_label("Blocked");
    blocked.add_action(
        SemanticsAction::Click,
        flui_semantics::SemanticsActionHandler::new(|_| {}),
    );
    let annotated = || {
        let node = |config: &SemanticsConfiguration, blocks: bool| {
            box_node(Mounted::new(
                RenderSemanticsAnnotations::from_configuration(config.clone())
                    .with_container(true)
                    .with_block_user_actions(blocks),
            ))
            .child(box_node(RenderSizedBox::fixed(20.0, 10.0)))
        };
        box_node(Mounted::new(RenderFlex::column()))
            .child(node(&announced, false))
            .child(node(&blocked, true))
    };
    let run = RenderTester::mount(annotated())
        .with_semantics_enabled()
        .run_to_semantics();
    let record = seam::semantics(run.pipeline()).expect("semantics are on");
    // A blocked node offers none of the actions its configuration declares.
    let expected = [
        semantics_line("", "0,0 20x600", &[]),
        semantics_line(
            "  ",
            "0,0 20x10",
            &[
                ("role", "button"),
                ("label", "\"Save\""),
                ("value", "\"draft\""),
                ("hint", "\"stores the draft\""),
                ("identifier", "\"save\""),
                ("text_direction", "Rtl"),
                ("toggled", "On"),
                ("selected", "true"),
                ("expanded", "false"),
                ("invalid", "Grammar"),
                ("current", "Page"),
                ("has_popup", "Menu"),
                ("auto_complete", "List"),
                ("live_region", "Polite"),
                ("position_in_set", "3"),
                ("level", "2"),
                ("multiselectable", "true"),
                ("tooltip", "\"Save the draft\""),
                ("placeholder", "\"untitled\""),
                ("keyboard_shortcut", "\"Ctrl+S\""),
                ("language", "\"en\""),
                ("url", "\"https://example.com/save\""),
                ("role_description", "\"save button\""),
                ("index_origin", "Authored"),
                ("actions", "[click, customAction]"),
                ("custom_actions", "[\"Archive\"]"),
            ],
        ),
        semantics_line("  ", "0,10 20x10", &[("label", "\"Blocked\"")]),
    ];
    assert_eq!(record.lines().collect::<Vec<&str>>(), expected);
    assert_eq!(
        seam::semantics(RenderTester::mount(annotated()).run_frame().owner()),
        None,
        "a pipeline with semantics off"
    );
}

/// A 3D command says what its scene holds: one changed camera, light, mesh or card prints another
/// record, and an equal scene built anew prints the same one.
///
/// Red-check:
///
/// ```diff
/// src/testing/seam.rs
/// -            write_spatial(record, depth + 1, spatial);
/// ```
#[test]
fn a_3d_command_says_what_its_scene_holds() {
    use flui_painting::paint::{
        FragmentProgram, FragmentShader, Image, ImageShader, ImageSlot, TileMode,
    };
    use flui_painting::scene3d::{
        AlphaMode, Camera3d, Card3d, CardScene3d, DirectionalLight3d, EnvironmentLight3d,
        EnvironmentMap, MaterialMap, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d, SurfaceContent,
        TextureWrap,
    };
    use std::sync::Arc;

    let dst = Rect::from_origin_size(Point::ZERO, Size::new(32.0, 32.0));
    let image = |shade: u8| Image::solid_color(8, 4, Color::rgb(shade, 0, 0));
    let picture = |side: f64, background: Color| {
        let mut canvas = Canvas::new();
        let place = Rect::from_origin_size(Point::ZERO, Size::new(side, side));
        canvas.draw_rect(place, &Paint::fill(Color::RED));
        SurfaceContent::try_picture(Arc::new(canvas.finish()), background).expect("a flat picture")
    };
    let light = |intensity| DirectionalLight3d::new([0.0, -1.0, 0.0], [1.0; 3], intensity);
    let scene = |change: &dyn Fn(Scene3d) -> Scene3d, dress: &dyn Fn(&mut MeshInstance3d)| {
        let mut mesh =
            MeshInstance3d::new(Mesh3d::cube(1.0), PbrMaterial::default(), Matrix4::IDENTITY);
        mesh.material.base_color_texture = Some(picture(4.0, Color::WHITE));
        mesh.material.metallic_roughness_texture = Some(image(1));
        mesh.material.normal_texture = Some(image(1));
        mesh.material.emissive_texture = Some(image(1));
        mesh.material.occlusion_texture = Some(image(1));
        dress(&mut mesh);
        let mut sky = EnvironmentLight3d::default();
        sky.reflection = Some(EnvironmentMap::try_from_equirect(&image(1)).expect("a map"));
        let scene = Scene3d::new(Camera3d::default())
            .with_lights(vec![light(1.0)])
            .with_environment(sky)
            .with_instance(mesh);
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(dst, change(scene));
        command_lines(&canvas.finish())
    };
    let kept = scene(&|scene| scene, &|_| ());
    assert_eq!(scene(&|scene| scene, &|_| ()), kept);

    type Change = fn(Scene3d) -> Scene3d;
    let of_scene: [(&str, Change); 4] = [
        ("camera", |scene| {
            scene.with_camera(Camera3d::default().with_eye([0.0, 0.0, 5.0]))
        }),
        ("samples", |scene| scene.with_msaa_samples(1)),
        ("clear colour", |scene| scene.with_clear_color(Color::RED)),
        ("light", |scene| {
            scene.with_lights(vec![DirectionalLight3d::new(
                [0.0, -1.0, 0.0],
                [1.0; 3],
                2.0,
            )])
        }),
    ];
    for (what, change) in of_scene {
        let other = scene(&change, &|_| ());
        assert_eq!(parted(&kept, &other), 1, "the {what}: {other:#?}");
    }
    let reflected = |shade: u8| {
        let mut sky = EnvironmentLight3d::default();
        sky.reflection = Some(EnvironmentMap::try_from_equirect(&image(shade)).expect("a map"));
        scene(&|scene| scene.with_environment(sky.clone()), &|_| ())
    };
    assert_eq!(parted(&kept, &reflected(1)), 0);
    assert_eq!(parted(&kept, &reflected(200)), 1, "what surfaces reflect");

    type Dress<'a> = &'a dyn Fn(&mut MeshInstance3d);
    let of_mesh: [(&str, Dress<'_>); 21] = [
        ("mesh", &|mesh| mesh.mesh = Mesh3d::cube(2.0)),
        ("place", &|mesh| mesh.transform = Matrix4::rotation_y(0.5)),
        ("colour", &|mesh| mesh.material.base_color[0] = 0.125),
        ("metallic", &|mesh| mesh.material.metallic = 0.125),
        ("roughness", &|mesh| mesh.material.roughness = 0.125),
        ("emissive", &|mesh| mesh.material.emissive[0] = 0.125),
        ("normal scale", &|mesh| mesh.material.normal_scale = 0.125),
        ("occlusion", &|mesh| {
            mesh.material.occlusion_strength = 0.125;
        }),
        ("alpha", &|mesh| {
            mesh.material.alpha_mode = AlphaMode::Cutout { cutoff: 0.5 };
        }),
        ("wrap", &|mesh| {
            mesh.material.wrap = [Some(TextureWrap::Clamp), None];
        }),
        ("pixelated", &|mesh| mesh.material.pixelated ^= true),
        ("second coordinates", &|mesh| {
            mesh.material.second_uvs = [MaterialMap::Normal].into_iter().collect();
        }),
        ("light", &|mesh| mesh.material.unlit ^= true),
        ("sides", &|mesh| mesh.material.double_sided ^= true),
        ("metallic map", &|mesh| {
            mesh.material.metallic_roughness_texture = Some(image(2));
        }),
        ("normal map", &|mesh| {
            mesh.material.normal_texture = Some(image(2));
        }),
        ("emissive map", &|mesh| {
            mesh.material.emissive_texture = Some(image(2));
        }),
        ("occlusion map", &|mesh| {
            mesh.material.occlusion_texture = Some(image(2));
        }),
        ("picture", &|mesh| {
            mesh.material.base_color_texture = Some(picture(5.0, Color::WHITE));
        }),
        ("background", &|mesh| {
            mesh.material.base_color_texture = Some(picture(4.0, Color::RED));
        }),
        ("surface size", &|mesh| mesh.material.surface_size = (8, 8)),
    ];
    for (what, dress) in of_mesh {
        let other = scene(&|scene| scene, dress);
        assert_eq!(parted(&kept, &other), 1, "the {what}: {other:#?}");
    }

    let program = |red: &str| {
        let source = format!(
            "fn flui_fragment(at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {{ return vec4({red}); }}"
        );
        let program = FragmentProgram::try_new("glow", source, 0).expect("a program");
        FragmentShader::try_new(program, Vec::new()).expect("a shader")
    };
    let cards = |distance: f64, dress: &dyn Fn(&mut Card3d)| {
        let list = Arc::new(Canvas::new().finish());
        let mut card =
            Card3d::try_from_picture(list, 16.0, 8.0, Matrix4::IDENTITY).expect("a flat card");
        card.content = picture(4.0, Color::WHITE);
        card.custom_shader = Some(program("0.5"));
        dress(&mut card);
        let mut canvas = Canvas::new();
        let group = CardScene3d::new().with_perspective_distance(distance);
        canvas.draw_card_scene3d(dst, group.with_card(card));
        command_lines(&canvas.finish())
    };
    let kept = cards(600.0, &|_| ());
    assert_eq!(cards(600.0, &|_| ()), kept);
    assert_eq!(parted(&kept, &cards(500.0, &|_| ())), 1, "the perspective");
    type DressCard<'a> = &'a dyn Fn(&mut Card3d);
    let of_card: [(&str, DressCard<'_>); 5] = [
        ("width", &|card| card.width = 17.0),
        ("opacity", &|card| card.opacity = 0.5),
        ("picture", &|card| card.content = picture(5.0, Color::WHITE)),
        ("background", &|card| {
            card.content = picture(4.0, Color::RED);
        }),
        ("source", &|card| card.custom_shader = Some(program("0.7"))),
    ];
    for (what, dress) in of_card {
        let other = cards(600.0, dress);
        assert_eq!(parted(&kept, &other), 1, "the {what}: {other:#?}");
    }

    let sampling = |shade: u8, tiled: TileMode| {
        let image = Image::from_rgba8(32, 32, vec![shade; 32 * 32 * 4]);
        let shader = program("0.5")
            .try_image(
                ImageSlot::SLOT_0,
                ImageShader::from_image(image, tiled, tiled),
            )
            .expect("a slot");
        cards(600.0, &|card| card.custom_shader = Some(shader.clone()))
    };
    let kept = sampling(9, TileMode::Clamp);
    assert_eq!(
        parted(&kept, &sampling(8, TileMode::Clamp)),
        1,
        "a sampled image"
    );
    assert_eq!(
        parted(&kept, &sampling(9, TileMode::Repeat)),
        1,
        "its tiling"
    );
    let longest = kept.iter().map(String::len).max();
    assert!(
        longest < Some(1_000),
        "an image is named, not printed: {longest:?}"
    );
}

/// How many lines of two records of one length differ.
fn parted(ours: &[String], theirs: &[String]) -> usize {
    assert_eq!(ours.len(), theirs.len());
    ours.iter()
        .zip(theirs)
        .filter(|(ours, theirs)| ours != theirs)
        .count()
}
