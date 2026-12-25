//! A group composited once with a mode and an alpha: what the parts inside it blend with, what the
//! group blends with, the target it is drawn in, and two groups that mask one picture by the alpha
//! of another (ADR-0447 §3, §4, §7).

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect};
use flui_layer::{
    ClipRectLayer, GroupComposite, Layer, LayerId, LayerTree, OffsetLayer, OpacityLayer,
    PictureLayer,
};
use flui_painting::paint::{BlendMode, Clip, Paint};
use flui_painting::{Canvas, styling::Color};

use super::support::{renderer_or_skip, test_device_and_queue};
use crate::headless::HeadlessRenderer;
use crate::painter::FramePainter;

const SIDE: u32 = 64;

const PAGE: Color = Color::rgba(200, 160, 100, 255);
const FIRST: Color = Color::rgba(240, 100, 60, 255);
const SECOND: Color = Color::rgba(80, 200, 220, 255);

/// Where [`FIRST`] stands alone, where [`SECOND`] covers it, and where neither is.
const ALONE: (u32, u32) = (20, 20);
const OVER: (u32, u32) = (30, 30);
const BARE: (u32, u32) = (50, 12);

struct Node(Layer, Vec<Node>);

fn picture(rect: Rect<f64>, paint: &Paint) -> Node {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, paint);
    Node(PictureLayer::new(canvas.finish()).into(), Vec::new())
}

fn filled(rect: Rect<f64>, color: Color) -> Node {
    picture(rect, &Paint::fill(color))
}

/// [`FIRST`] from 16 to 36 and [`SECOND`] over it from 26 to 46.
fn boxes() -> Vec<Node> {
    vec![
        filled(Rect::from_ltrb(16.0, 16.0, 36.0, 36.0), FIRST),
        filled(Rect::from_ltrb(26.0, 26.0, 46.0, 46.0), SECOND),
    ]
}

fn group(composite: GroupComposite, children: Vec<Node>) -> Node {
    Node(
        OpacityLayer::group(composite, Offset::ZERO).into(),
        children,
    )
}

/// What a blend group states: a target of its own, whatever its alpha and mode.
fn blend_group(alpha: f64, mode: BlendMode, children: Vec<Node>) -> Node {
    group(GroupComposite::new(alpha, mode).isolated(), children)
}

/// What a mask over the box `within` records: the clip, the isolated group, and the mask in
/// `DstIn` after the content.
fn masked(within: Rect<f64>, content: Vec<Node>, mask: Vec<Node>) -> Node {
    let mut inside = content;
    inside.push(group(GroupComposite::new(1.0, BlendMode::DstIn), mask));
    Node(
        ClipRectLayer::new(within, Clip::HardEdge).into(),
        vec![blend_group(1.0, BlendMode::SrcOver, inside)],
    )
}

fn push(tree: &mut LayerTree, parent: LayerId, node: Node) {
    let id = tree.push_child(parent, node.0);
    for child in node.1 {
        push(tree, id, child);
    }
}

/// `node` over an opaque [`PAGE`]: the frame and its render passes.
fn drawn(renderer: &HeadlessRenderer, node: Node) -> (Vec<u8>, u64) {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let root = tree.root();
    let side = f64::from(SIDE);
    push(
        &mut tree,
        root,
        filled(Rect::from_ltrb(0.0, 0.0, side, side), PAGE),
    );
    push(&mut tree, root, node);
    let shown = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("the frame draws");
    (shown, renderer.last_counters().gpu.render_passes)
}

fn pixel(shown: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
    let at = ((y * SIDE + x) * 4) as usize;
    [shown[at], shown[at + 1], shown[at + 2], shown[at + 3]]
}

fn channels(color: Color) -> [f64; 3] {
    let [red, green, blue, _] = color.to_rgba8();
    [red, green, blue].map(f64::from)
}

fn multiplied(a: Color, b: Color) -> [f64; 3] {
    let (a, b) = (channels(a), channels(b));
    std::array::from_fn(|at| a[at] * b[at] / 255.0)
}

fn halfway(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|at| f64::midpoint(a[at], b[at]))
}

#[track_caller]
fn assert_shows(shown: &[u8], at: (u32, u32), expected: [f64; 3], what: &str) {
    let found = pixel(shown, at);
    let near = (0..3).all(|channel| (f64::from(found[channel]) - expected[channel]).abs() <= 1.5);
    assert!(
        near && found[3] == 255,
        "{what} at {at:?}: {found:?}, not {expected:?}"
    );
}

/// The group is one picture to what is behind it: where its parts overlap, the page is multiplied by
/// the part on top alone.
#[test]
fn a_blend_group_blends_as_a_whole_with_what_is_behind_it() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (shown, _) = drawn(&renderer, blend_group(1.0, BlendMode::Multiply, boxes()));
    assert_shows(&shown, ALONE, multiplied(FIRST, PAGE), "the first box");
    assert_shows(&shown, OVER, multiplied(SECOND, PAGE), "the second over it");
    assert_shows(&shown, BARE, channels(PAGE), "the page");
}

/// An alpha and a mode are one composite: halfway from the page to the group's opaque result, for the
/// passes of the group without the alpha.
#[test]
fn a_half_transparent_blend_group_composites_once_against_the_page() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (_, opaque) = drawn(&renderer, blend_group(1.0, BlendMode::Multiply, boxes()));
    let (shown, passes) = drawn(&renderer, blend_group(0.5, BlendMode::Multiply, boxes()));
    assert_eq!(passes, opaque, "the alpha is part of the one composite");
    let page = channels(PAGE);
    for (at, part) in [(ALONE, FIRST), (OVER, SECOND)] {
        let expected = halfway(page, multiplied(part, PAGE));
        assert_shows(&shown, at, expected, "half of the group");
    }
}

/// A part that multiplies reads what its group holds and not the page: over nothing it is itself, and
/// over a part before it their product. Without the group it multiplies the page.
#[test]
fn children_of_a_blend_group_do_not_blend_with_the_backdrop() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let parts = || {
        let multiply = Paint::fill(SECOND).with_blend_mode(BlendMode::Multiply);
        vec![
            filled(Rect::from_ltrb(16.0, 16.0, 36.0, 36.0), FIRST),
            picture(Rect::from_ltrb(26.0, 26.0, 46.0, 46.0), &multiply),
        ]
    };
    let beside = (42, 42);
    let (shown, _) = drawn(&renderer, blend_group(1.0, BlendMode::SrcOver, parts()));
    assert_shows(&shown, beside, channels(SECOND), "over nothing");
    assert_shows(
        &shown,
        OVER,
        multiplied(SECOND, FIRST),
        "over the first box",
    );

    let (shown, _) = drawn(&renderer, group(GroupComposite::IDENTITY, parts()));
    assert_shows(&shown, beside, multiplied(SECOND, PAGE), "with no group");
}

/// The group blends with the nearest target around it: what a faded parent holds, and nothing where
/// that is empty.
#[test]
fn a_blend_group_inside_a_faded_parent_blends_with_the_parents_group() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let under = filled(Rect::from_ltrb(16.0, 16.0, 36.0, 36.0), FIRST);
    let over = blend_group(
        1.0,
        BlendMode::Multiply,
        vec![filled(Rect::from_ltrb(26.0, 26.0, 46.0, 46.0), SECOND)],
    );
    let faded = GroupComposite::new(0.5, BlendMode::SrcOver);
    let (shown, _) = drawn(&renderer, group(faded, vec![under, over]));
    let page = channels(PAGE);
    assert_shows(
        &shown,
        OVER,
        halfway(page, multiplied(SECOND, FIRST)),
        "over the parent's box",
    );
    assert_shows(
        &shown,
        (42, 42),
        halfway(page, channels(SECOND)),
        "over nothing of the parent's",
    );
}

/// `DstIn` keeps the destination by the source's alpha, so a group at alpha 0 erases, with content in
/// it or none. No reader of the composite may drop it for being transparent or empty.
#[test]
fn a_dst_in_group_at_alpha_zero_erases_what_is_under_it() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    for (case, alpha, content) in [
        ("transparent", 0.0, boxes()),
        ("transparent and empty", 0.0, Vec::new()),
        ("empty", 1.0, Vec::new()),
    ] {
        let mut inside = boxes();
        inside.push(blend_group(alpha, BlendMode::DstIn, content));
        let (shown, _) = drawn(&renderer, blend_group(1.0, BlendMode::SrcOver, inside));
        for at in [ALONE, OVER, BARE] {
            assert_shows(&shown, at, channels(PAGE), case);
        }
    }
}

/// An isolated group draws into a target of its own where the same group without the isolation is
/// drawn into the page: at alpha 1, and with parts that do not touch at an alpha the engine can give
/// to each of them. The pixels are the same.
#[test]
fn an_isolated_group_opens_a_target() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let apart = || {
        vec![
            filled(Rect::from_ltrb(8.0, 8.0, 20.0, 20.0), FIRST),
            filled(Rect::from_ltrb(40.0, 40.0, 52.0, 52.0), SECOND),
        ]
    };
    for alpha in [1.0, 0.5] {
        let composite = GroupComposite::new(alpha, BlendMode::SrcOver);
        let (plain, in_place) = drawn(&renderer, group(composite, apart()));
        let (shown, isolated) = drawn(&renderer, group(composite.isolated(), apart()));
        assert!(
            isolated > in_place,
            "at {alpha}: {isolated} passes against {in_place}"
        );
        let apart = plain.iter().zip(&shown).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(apart <= Some(1), "at {alpha}: {apart:?} apart");
    }
}

/// A group over a small subtree is drawn into a target of that subtree's footprint, and one whose mode
/// changes the page where the group is empty into a target of the clip.
#[test]
fn a_group_takes_the_footprint_of_its_content_and_a_destructive_one_its_clip() {
    let Some(_) = renderer_or_skip() else {
        return;
    };
    let (device, queue) = test_device_and_queue("group regions");
    let clip = Rect::from_ltrb(4.0, 4.0, 60.0, 60.0);
    let footprint = Rect::from_ltrb(16.0, 20.0, 26.0, 28.0);
    for (mode, region) in [
        (BlendMode::SrcOver, footprint),
        (BlendMode::Multiply, footprint),
        (BlendMode::DstIn, clip),
        (BlendMode::Clear, clip),
    ] {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (SIDE, SIDE),
        );
        painter.begin_frame().expect("a frame");
        painter.save();
        painter.clip_rect(clip, Clip::HardEdge);
        painter.save_group(None, GroupComposite::new(1.0, mode).isolated());
        painter.draw_rect(footprint, &Paint::fill(FIRST).with_anti_alias(false));
        painter.restore_layer();
        painter.restore();
        assert_eq!(painter.queued_group_regions(), [region], "{mode:?}");
    }
}

/// Each pixel of the content is multiplied by the mask's alpha there, whatever the mask's colour, and
/// a pixel the mask does not draw is gone.
#[test]
fn a_mask_multiplies_its_content_by_the_masks_alpha() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let within = Rect::from_ltrb(16.0, 16.0, 46.0, 46.0);
    let content = || vec![filled(within, FIRST)];
    let mask = vec![
        filled(Rect::from_ltrb(16.0, 16.0, 26.0, 46.0), SECOND),
        filled(
            Rect::from_ltrb(26.0, 16.0, 36.0, 46.0),
            Color::BLACK.with_alpha(128),
        ),
    ];
    let (shown, _) = drawn(&renderer, masked(within, content(), mask));
    let page = channels(PAGE);
    assert_shows(&shown, (20, 30), channels(FIRST), "under an opaque mask");
    assert_shows(
        &shown,
        (30, 30),
        halfway(page, channels(FIRST)),
        "under half of one",
    );
    assert_shows(&shown, (40, 30), page, "beside the mask");
}

/// Where the mask draws nothing, the half covered edge pixels of the content go with the rest of it,
/// at every fraction the box can stand at.
#[test]
fn a_mask_at_a_fractional_offset_leaves_no_edge() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    for fraction in [0.25, 0.5, 0.75] {
        let within = Rect::from_xywh(16.0 + fraction, 16.0 + fraction, 20.0, 20.0);
        // The top left quarter of the box.
        let mask = vec![filled(
            Rect::from_xywh(16.0 + fraction, 16.0 + fraction, 10.0, 10.0),
            Color::BLACK,
        )];
        let (shown, _) = drawn(&renderer, masked(within, vec![filled(within, FIRST)], mask));
        assert_shows(&shown, (20, 20), channels(FIRST), "under the mask");
        for along in 16..38 {
            for at in [
                (35, along),
                (36, along),
                (37, along),
                (along, 35),
                (along, 36),
                (along, 37),
            ] {
                assert_shows(&shown, at, channels(PAGE), "an edge beside the mask");
            }
        }
    }
}

/// A mask that draws nothing hides its content whole.
#[test]
fn an_empty_mask_hides_its_content() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let within = Rect::from_ltrb(16.0, 16.0, 46.0, 46.0);
    let (shown, _) = drawn(&renderer, masked(within, boxes(), Vec::new()));
    for at in [ALONE, OVER, BARE, (45, 45)] {
        assert_shows(&shown, at, channels(PAGE), "under an empty mask");
    }
}

/// Neither the content nor the mask shows past the mask's box, and the group the mask is composited in
/// erases nothing there.
#[test]
fn a_mask_clips_to_its_box() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let within = Rect::from_ltrb(16.0, 16.0, 40.0, 40.0);
    let spilling = Rect::from_ltrb(4.0, 4.0, 60.0, 60.0);
    let mask = vec![filled(spilling, SECOND)];
    let (shown, _) = drawn(
        &renderer,
        masked(within, vec![filled(spilling, FIRST)], mask),
    );
    for inside in [(16, 16), (39, 39)] {
        assert_shows(&shown, inside, channels(FIRST), "in the box");
    }
    for outside in [(15, 16), (16, 15), (40, 39), (39, 40), (8, 8)] {
        assert_shows(&shown, outside, channels(PAGE), "past the box");
    }
}
