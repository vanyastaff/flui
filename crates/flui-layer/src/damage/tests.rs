use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{RenderId, SlotKey};
use flui_painting::Canvas;
use flui_painting::paint::{
    BlendMode, BlurAxis, Clip, FilterLength, ImageFilter, ImageSampling, ImageTransform, Paint,
};
use flui_painting::styling::Color;

use super::{DamageMode, LayerDiffer};
use crate::{
    BackdropFilterLayer, ClipRectLayer, ContentToken, DamageRect, DamageRegion, FollowerLayer,
    FullReason, GroupComposite, Layer, LayerId, LayerLink, LayerNode, LeaderLayer, OffsetLayer,
    OpacityLayer, PictureLayer, ResyncReason, StampedTree, TransformLayer,
};

const SURFACE: (u32, u32) = (400, 400);
const ROOT: u64 = 1;

fn id(raw: u64) -> RenderId {
    RenderId::new(raw as usize)
}

fn picture(rect: Rect<f64>) -> Layer {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    Layer::from(PictureLayer::new(canvas.finish()))
}

fn full_fill() -> Layer {
    let mut canvas = Canvas::new();
    canvas.draw_color(Color::BLUE, BlendMode::SrcOver);
    Layer::from(PictureLayer::new(canvas.finish()))
}

/// A frame under construction: a stamped root, scaled by `dpr` as the paint
/// pass's root transform is, holding one small background picture.
struct Frame {
    tree: StampedTree,
}

impl Frame {
    fn new(dpr: f64, root_token: &ContentToken) -> Self {
        let root = LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
            dpr, dpr, 1.0,
        ))))
        .with_boundary(id(ROOT), root_token.clone());
        let mut tree = StampedTree::new(root);
        let root_id = tree.root();
        tree.push_child(root_id, picture(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        Self { tree }
    }

    fn root(&self) -> LayerId {
        self.tree.root()
    }

    /// A boundary child: a stamped `OffsetLayer` at `at` with one picture of
    /// `size` at its origin, as the paint pass rebases a boundary.
    fn boundary(
        &mut self,
        parent: LayerId,
        raw: u64,
        token: &ContentToken,
        at: Offset<f64>,
        size: Size<f64>,
    ) -> LayerId {
        self.boundary_id(parent, id(raw), token, at, size)
    }

    fn boundary_id(
        &mut self,
        parent: LayerId,
        render_id: RenderId,
        token: &ContentToken,
        at: Offset<f64>,
        size: Size<f64>,
    ) -> LayerId {
        let node = LayerNode::new(Layer::from(OffsetLayer::new(at)))
            .with_boundary(render_id, token.clone());
        let layer = self.tree.push_child(parent, node);
        self.tree.push_child(
            layer,
            picture(Rect::from_xywh(0.0, 0.0, size.width, size.height)),
        );
        layer
    }

    fn push(&mut self, parent: LayerId, layer: impl Into<Layer>) -> LayerId {
        self.tree.push_child(parent, layer.into())
    }

    fn scene(self) -> StampedTree {
        self.tree
    }
}

fn partial(region: DamageRegion) -> (u32, u32, u32, u32) {
    match region {
        DamageRegion::Region(region) => match region.rects() {
            [rect] => (rect.left(), rect.top(), rect.right(), rect.bottom()),
            rects => panic!("the differ reports one rect, got {rects:?}"),
        },
        other => panic!("expected a partial region, got {other:?}"),
    }
}

/// The damage rect a surface-pixel rect becomes.
fn covering(l: f64, t: f64, r: f64, b: f64) -> (u32, u32, u32, u32) {
    let rect = DamageRect::try_covering(Rect::from_ltrb(l, t, r, b), SURFACE)
        .expect("finite")
        .expect("on the surface");
    (rect.left(), rect.top(), rect.right(), rect.bottom())
}

fn one_boundary(root: &ContentToken, token: &ContentToken, at: Offset<f64>) -> StampedTree {
    let mut frame = Frame::new(1.0, root);
    let parent = frame.root();
    frame.boundary(parent, 2, token, at, Size::new(20.0, 20.0));
    frame.scene()
}

#[test]
fn first_frame_is_full() {
    let mut differ = LayerDiffer::default();
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    assert_eq!(
        differ.diff(
            &one_boundary(&root, &child, Offset::new(50.0, 50.0)),
            SURFACE
        ),
        DamageRegion::Full(FullReason::FirstFrame)
    );
    assert_eq!(differ.retained_boundaries(), 2);
}

#[test]
fn identical_tokens_are_unchanged() {
    let mut differ = LayerDiffer::default();
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    let at = Offset::new(50.0, 50.0);
    differ.diff(&one_boundary(&root, &child, at), SURFACE);
    // A freshly built tree with freshly recorded pictures: only the tokens
    // say the content is the same.
    assert_eq!(
        differ.diff(&one_boundary(&root, &child, at), SURFACE),
        DamageRegion::Unchanged
    );
}

/// The root carries the device pixel ratio; a region computed in logical
/// pixels would be half the size and in the wrong place.
#[test]
fn a_new_token_damages_that_boundary_in_physical_pixels() {
    let build = |child: &ContentToken, root: &ContentToken| {
        let mut frame = Frame::new(2.0, root);
        let parent = frame.root();
        frame.boundary(
            parent,
            2,
            child,
            Offset::new(50.0, 60.0),
            Size::new(20.0, 10.0),
        );
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    let root = ContentToken::mint();
    differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    let region = differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    assert_eq!(partial(region), covering(100.0, 120.0, 140.0, 140.0));
}

/// Two turns of 45° about Y, one inside the other, show a square at half its
/// width: each drops the depth its matrix gives (ADR-0437), where the product of
/// the two would leave none of it.
#[test]
fn a_boundary_under_nested_turns_is_damaged_where_it_is_drawn() {
    let turned = || TransformLayer::at_rest(Matrix4::rotation_y(std::f64::consts::FRAC_PI_4));
    let root = ContentToken::mint();
    let build = |child: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let outer = frame.push(parent, turned());
        let inner = frame.push(outer, turned());
        frame.boundary(
            inner,
            2,
            child,
            Offset::new(0.5, 60.0),
            Size::new(98.0, 10.0),
        );
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint()), SURFACE);
    let region = differ.diff(&build(&ContentToken::mint()), SURFACE);
    assert_eq!(partial(region), covering(0.25, 60.0, 49.25, 70.0));
}

/// A differ that damaged only the new bounds would leave the old position
/// showing the boundary's last frame.
#[test]
fn a_moved_boundary_damages_old_and_new() {
    let mut differ = LayerDiffer::default();
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    differ.diff(
        &one_boundary(&root, &child, Offset::new(10.0, 20.0)),
        SURFACE,
    );
    let region = differ.diff(
        &one_boundary(&root, &child, Offset::new(100.0, 20.0)),
        SURFACE,
    );
    assert_eq!(partial(region), covering(10.0, 20.0, 120.0, 40.0));
}

#[test]
fn removed_and_added_boundaries() {
    let mut differ = LayerDiffer::default();
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    differ.diff(
        &one_boundary(&root, &child, Offset::new(10.0, 20.0)),
        SURFACE,
    );

    // Removed: the old region.
    let empty = Frame::new(1.0, &root).scene();
    assert_eq!(
        partial(differ.diff(&empty, SURFACE)),
        covering(10.0, 20.0, 30.0, 40.0)
    );

    // Added: the new region.
    assert_eq!(
        partial(differ.diff(
            &one_boundary(&root, &child, Offset::new(200.0, 200.0)),
            SURFACE
        )),
        covering(200.0, 200.0, 220.0, 220.0)
    );
}

/// An effect above a boundary changes the pixels its content lands on while
/// the content itself, and its token, stay the same.
#[test]
fn an_ancestor_opacity_change_damages_nested_boundaries() {
    let build = |alpha: f64, outer: &ContentToken, inner: &ContentToken, root: &ContentToken| {
        let mut frame = Frame::new(1.0, root);
        let parent = frame.root();
        let opacity = frame.push(parent, OpacityLayer::new(alpha));
        let outer_id = frame.boundary(
            opacity,
            2,
            outer,
            Offset::new(0.0, 100.0),
            Size::new(10.0, 10.0),
        );
        frame.boundary(
            outer_id,
            3,
            inner,
            Offset::new(200.0, 0.0),
            Size::new(30.0, 30.0),
        );
        frame.scene()
    };
    let (root, outer, inner) = (
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    );
    let mut differ = LayerDiffer::default();
    differ.diff(&build(1.0, &outer, &inner, &root), SURFACE);
    let region = differ.diff(&build(0.5, &outer, &inner, &root), SURFACE);
    // The outer boundary's own picture and the nested one's, both under the
    // changed opacity; the root's own picture at the origin is not.
    assert_eq!(partial(region), covering(0.0, 100.0, 230.0, 130.0));
    assert_eq!(
        differ.diff(&build(0.5, &outer, &inner, &root), SURFACE),
        DamageRegion::Unchanged
    );
}

#[test]
fn clip_bounds_the_region() {
    let build = |token: &ContentToken, root: &ContentToken| {
        let mut frame = Frame::new(1.0, root);
        let parent = frame.root();
        let clip = frame.push(
            parent,
            ClipRectLayer::new(Rect::from_ltrb(0.0, 0.0, 60.0, 60.0), Clip::HardEdge),
        );
        frame.boundary(
            clip,
            2,
            token,
            Offset::new(50.0, 50.0),
            Size::new(100.0, 100.0),
        );
        frame.scene()
    };
    let root = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    let region = differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    assert_eq!(partial(region), covering(50.0, 50.0, 60.0, 60.0));
}

/// A full-canvas fill in a boundary reaches everything its clip allows, not
/// the (absent) layout bounds of the picture.
#[test]
fn unbounded_picture_takes_the_clip() {
    let build = |token: &ContentToken, root: &ContentToken| {
        let mut frame = Frame::new(1.0, root);
        let parent = frame.root();
        let clip = frame.push(
            parent,
            ClipRectLayer::new(Rect::from_ltrb(100.0, 100.0, 180.0, 150.0), Clip::HardEdge),
        );
        let boundary = frame.tree.push_child(
            clip,
            LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(120.0, 120.0))))
                .with_boundary(id(2), token.clone()),
        );
        frame.push(boundary, full_fill());
        frame.scene()
    };
    let root = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    let region = differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    assert_eq!(partial(region), covering(100.0, 100.0, 180.0, 150.0));
}

#[test]
fn unstamped_root_is_full() {
    let scene = || {
        let mut tree = StampedTree::new(Layer::from(OffsetLayer::zero()));
        let root = tree.root();
        tree.push_child(root, picture(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        tree
    };
    let mut differ = LayerDiffer::default();
    assert_eq!(
        differ.diff(&scene(), SURFACE),
        DamageRegion::Full(FullReason::FirstFrame)
    );
    assert_eq!(
        differ.diff(&scene(), SURFACE),
        DamageRegion::Full(FullReason::FirstFrame)
    );
    assert_eq!(differ.retained_boundaries(), 0);
}

#[test]
fn root_id_change_is_full() {
    let token = ContentToken::mint();
    let scene = |root_id: u64| {
        StampedTree::new(
            LayerNode::new(Layer::from(OffsetLayer::zero()))
                .with_boundary(id(root_id), token.clone()),
        )
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&scene(1), SURFACE);
    assert_eq!(differ.diff(&scene(1), SURFACE), DamageRegion::Unchanged);
    assert_eq!(
        differ.diff(&scene(9), SURFACE),
        DamageRegion::Full(FullReason::Resync(ResyncReason::Rebuilt))
    );
    // A root placement change (the device pixel ratio) is Full too.
    let root = ContentToken::mint();
    differ.diff(&Frame::new(1.0, &root).scene(), SURFACE);
    assert_eq!(
        differ.diff(&Frame::new(2.0, &root).scene(), SURFACE),
        DamageRegion::Full(FullReason::Resync(ResyncReason::Rebuilt))
    );
}

#[test]
fn size_change_is_full() {
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    let at = Offset::new(10.0, 10.0);
    let mut differ = LayerDiffer::default();
    differ.diff(&one_boundary(&root, &child, at), SURFACE);
    assert_eq!(
        differ.diff(&one_boundary(&root, &child, at), (401, 400)),
        DamageRegion::Full(FullReason::SurfaceChanged)
    );
}

/// Two overlapping sibling boundaries that swap paint order keep their
/// tokens and transforms; the swap still damages the one that moved, which
/// covers their overlap, so the one now on top is painted over the other. A boundary inserted before them shifts their
/// positions without changing their relative order and damages only itself.
#[test]
fn a_paint_order_swap_of_overlapping_siblings_damages_their_overlap() {
    let tokens = [
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    ];
    let build = |order: &[u64]| {
        let mut frame = Frame::new(1.0, &tokens[0]);
        let parent = frame.root();
        for &raw in order {
            let at = match raw {
                2 => Offset::new(100.0, 100.0),
                3 => Offset::new(120.0, 120.0),
                _ => Offset::new(300.0, 300.0),
            };
            frame.boundary(
                parent,
                raw,
                &tokens[raw as usize - 1],
                at,
                Size::new(40.0, 40.0),
            );
        }
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&[2, 3]), SURFACE);
    let (l, t, r, b) = partial(differ.diff(&build(&[3, 2]), SURFACE));
    let (overlap_l, overlap_t, overlap_r, overlap_b) = covering(120.0, 120.0, 140.0, 140.0);
    assert!(
        l <= overlap_l && t <= overlap_t && r >= overlap_r && b >= overlap_b,
        "the overlap the swap changes is damaged: {:?}",
        (l, t, r, b)
    );
    assert_eq!(
        partial(differ.diff(&build(&[4, 3, 2]), SURFACE)),
        covering(300.0, 300.0, 340.0, 340.0),
        "an insertion ahead of them damages only the new boundary"
    );
}

/// A shader mask composites over its whole bounds with its blend mode, so
/// under `Src` it replaces every pixel there, not only its children's ink: a
/// boundary holding one damages the mask's bounds.
#[test]
fn a_shader_mask_damages_its_whole_bounds() {
    let root = ContentToken::mint();
    let build = |token: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(100.0, 100.0))))
            .with_boundary(id(2), token.clone());
        let boundary = frame.tree.push_child(parent, node);
        let mask = frame.push(
            boundary,
            crate::ShaderMaskLayer::new(
                flui_painting::paint::Shader::solid(Color::WHITE),
                BlendMode::Src,
                Rect::from_xywh(0.0, 0.0, 80.0, 60.0),
            ),
        );
        frame.push(mask, picture(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint()), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&ContentToken::mint()), SURFACE)),
        covering(100.0, 100.0, 180.0, 160.0)
    );
}

/// An offscreen effect under a clip smaller than its bounds composites over
/// its whole bounds, past the clip: its damage is not clipped.
#[test]
fn a_shader_mask_under_a_clip_damages_its_unclipped_bounds() {
    let root = ContentToken::mint();
    let build = |token: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
            .with_boundary(id(2), token.clone());
        let boundary = frame.tree.push_child(parent, node);
        let clipped = frame.push(
            boundary,
            ClipRectLayer::hard_edge(Rect::from_xywh(130.0, 130.0, 20.0, 20.0)),
        );
        let mask = frame.push(
            clipped,
            crate::ShaderMaskLayer::new(
                flui_painting::paint::Shader::solid(Color::WHITE),
                BlendMode::SrcOver,
                Rect::from_xywh(100.0, 100.0, 80.0, 60.0),
            ),
        );
        frame.push(mask, picture(Rect::from_xywh(100.0, 100.0, 80.0, 60.0)));
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint()), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&ContentToken::mint()), SURFACE)),
        covering(100.0, 100.0, 180.0, 160.0)
    );
}

/// Damage that meets an unchanged foreground blur's footprint takes all of
/// it: a pixel of the blur is made from others, and a partial frame draws of
/// its input what the damage meets.
#[test]
fn damage_meeting_a_foreground_blur_takes_its_footprint() {
    let (root, blurred) = (ContentToken::mint(), ContentToken::mint());
    let build = |moving: &ContentToken, at: Offset<f64>| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
            .with_boundary(id(3), blurred.clone());
        let boundary = frame.tree.push_child(parent, node);
        let filter = frame.push(
            boundary,
            crate::ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(4.0))),
        );
        frame.push(filter, picture(Rect::from_xywh(100.0, 100.0, 50.0, 50.0)));
        frame.boundary(parent, 2, moving, at, Size::new(6.0, 6.0));
        frame.scene()
    };
    let moving = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&moving, Offset::new(300.0, 300.0)), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(300.0, 310.0)), SURFACE)),
        covering(300.0, 300.0, 306.0, 316.0),
        "damage away from the blur stays small"
    );
    differ.diff(&build(&moving, Offset::new(150.0, 120.0)), SURFACE);
    // The blur's footprint: its child grown by the reach of sigma 4,
    // `BlurAxis::reach`: one halving and 6 of its texels, 2 x 6 + 3 = 15.
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(150.0, 124.0)), SURFACE)),
        covering(85.0, 85.0, 165.0, 165.0)
    );
}

/// A foreground transform filter draws its children where the transform
/// sends them: moved 100 px right, a child over 100..150 shows over
/// 200..250, with half a source pixel of bilinear read and a pixel past it.
/// Damage there takes that
/// footprint; damage over the child's own place, which no longer shows it,
/// stays small.
#[test]
fn a_foreground_transforms_footprint_follows_its_moved_content() {
    let (root, moved) = (ContentToken::mint(), ContentToken::mint());
    let shift = ImageFilter::Transform {
        transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, 100.0, 0.0).expect("a translation"),
        sampling: ImageSampling::Linear,
    };
    let build = |moving: &ContentToken, at: Offset<f64>| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
            .with_boundary(id(3), moved.clone());
        let boundary = frame.tree.push_child(parent, node);
        let filter = frame.push(boundary, crate::ImageFilterLayer::new(shift.clone()));
        frame.push(filter, picture(Rect::from_xywh(100.0, 100.0, 50.0, 50.0)));
        frame.boundary(parent, 2, moving, at, Size::new(6.0, 6.0));
        frame.scene()
    };
    let moving = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&moving, Offset::new(120.0, 120.0)), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(120.0, 124.0)), SURFACE)),
        covering(120.0, 120.0, 126.0, 130.0),
        "damage over the child's own place stays small"
    );
    differ.diff(&build(&moving, Offset::new(220.0, 120.0)), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(220.0, 124.0)), SURFACE)),
        covering(198.5, 98.5, 251.5, 151.5)
    );
}

/// Under a shrinking transform a foreground blur narrows with what it blurs
/// (ADR-0447 §5): its footprint reaches the renderer's kernel of the shrunk
/// sigma, which is past three of those, and not that of the stated one.
#[test]
fn a_shrunk_blurs_footprint_reaches_the_renderers_kernel() {
    let (root, blurred) = (ContentToken::mint(), ContentToken::mint());
    let build = |moving: &ContentToken, at: Offset<f64>| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
            0.25, 0.25, 1.0,
        ))))
        .with_boundary(id(3), blurred.clone());
        let boundary = frame.tree.push_child(parent, node);
        let filter = frame.push(
            boundary,
            crate::ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(32.0))),
        );
        // Device rect (100, 100)-(150, 150).
        frame.push(filter, picture(Rect::from_xywh(400.0, 400.0, 200.0, 200.0)));
        frame.boundary(parent, 2, moving, at, Size::new(4.0, 4.0));
        frame.scene()
    };
    // A sigma of 8 on the surface: two halvings and 6 of their texels.
    let reach = BlurAxis::of(8.0).reach();
    assert_eq!(reach, 33.0);
    let moving = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&moving, Offset::new(178.0, 120.0)), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(178.0, 124.0)), SURFACE)),
        covering(100.0 - reach, 100.0 - reach, 150.0 + reach, 150.0 + reach)
    );
    differ.diff(&build(&moving, Offset::new(190.0, 120.0)), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&moving, Offset::new(190.0, 124.0)), SURFACE)),
        covering(190.0, 120.0, 194.0, 128.0),
        "damage past the shrunk kernel leaves the blur alone"
    );
}

/// A layer whose composite changes pixels its children never inked (an
/// opacity layer with a `Src` blend, a colour filter painting transparent
/// pixels) damages the whole surface when it changes.
#[test]
fn layers_that_paint_transparent_pixels_damage_everything() {
    let root = ContentToken::mint();
    let effects = [
        Layer::from(OpacityLayer::group(
            GroupComposite::new(1.0, BlendMode::Src),
            Offset::ZERO,
        )),
        Layer::from(crate::ColorFilterLayer::new(
            flui_painting::paint::ColorFilter::Mode {
                color: Color::BLUE,
                blend_mode: BlendMode::Src,
            },
        )),
    ];
    for effect in effects {
        let build = |token: &ContentToken| {
            let mut frame = Frame::new(1.0, &root);
            let parent = frame.root();
            let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                .with_boundary(id(2), token.clone());
            let boundary = frame.tree.push_child(parent, node);
            let layer = frame.push(boundary, effect.clone());
            frame.push(layer, picture(Rect::from_xywh(100.0, 100.0, 10.0, 10.0)));
            frame.scene()
        };
        // Each colours every pixel of the surface, since no clip holds it: its
        // own extent is the whole surface.
        let mut differ = LayerDiffer::default();
        differ.diff(&build(&ContentToken::mint()), SURFACE);
        assert_eq!(
            differ.diff(&build(&ContentToken::mint()), SURFACE),
            DamageRegion::Full(FullReason::AboveThreshold),
            "{effect:?}"
        );
    }
    // A colour filter that keeps transparent pixels transparent stays small.
    let build = |token: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
            .with_boundary(id(2), token.clone());
        let boundary = frame.tree.push_child(parent, node);
        let layer = frame.push(
            boundary,
            crate::ColorFilterLayer::new(flui_painting::paint::ColorFilter::Mode {
                color: Color::BLUE,
                blend_mode: BlendMode::SrcIn,
            }),
        );
        frame.push(layer, picture(Rect::from_xywh(100.0, 100.0, 10.0, 10.0)));
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint()), SURFACE);
    assert_eq!(
        partial(differ.diff(&build(&ContentToken::mint()), SURFACE)),
        covering(100.0, 100.0, 110.0, 110.0)
    );
}

/// A picture that draws an external texture (`Canvas::draw_texture`) keeps
/// its boundary's token while the texture's producer replaces the content
/// behind the same id: the texture's rect is damaged on every frame, the
/// rest of the boundary is not.
#[test]
fn a_pictures_texture_draw_is_damaged_every_frame() {
    let (root, card) = (ContentToken::mint(), ContentToken::mint());
    let build = || {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(OffsetLayer::new(Offset::new(100.0, 100.0))))
            .with_boundary(id(2), card.clone());
        let boundary = frame.tree.push_child(parent, node);
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
            &Paint::fill(Color::RED),
        );
        canvas.draw_texture(
            flui_painting::paint::TextureId::new(7),
            Rect::from_xywh(10.0, 20.0, 30.0, 40.0),
            None,
            flui_painting::paint::FilterQuality::None,
            1.0,
        );
        frame.push(boundary, PictureLayer::new(canvas.finish()));
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(), SURFACE);
    for _ in 0..2 {
        assert_eq!(
            partial(differ.diff(&build(), SURFACE)),
            covering(110.0, 120.0, 140.0, 160.0),
            "the texture's rect, and only it, is damaged under an unchanged token"
        );
    }
}

/// A shadow's blur is scaled with its path: a removed shadow under `scale(4, 0.25)` damages four
/// times its reach across and a quarter of it down.
#[test]
fn a_shadow_under_a_non_uniform_scale_damages_its_blur_along_each_axis() {
    let root = ContentToken::mint();
    let with_shadow = |shadow: bool, card: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(TransformLayer::at_rest(
            Matrix4::translation(100.0, 200.0, 0.0) * Matrix4::scaling(4.0, 0.25, 1.0),
        )))
        .with_boundary(id(2), card.clone());
        let boundary = frame.tree.push_child(parent, node);
        if shadow {
            let mut canvas = Canvas::new();
            canvas.draw_shadow(
                &flui_painting::paint::Path::rectangle(Rect::from_xywh(0.0, 0.0, 10.0, 40.0)),
                Color::BLACK,
                2.0,
            );
            frame.push(boundary, PictureLayer::new(canvas.finish()));
        }
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&with_shadow(true, &ContentToken::mint()), SURFACE);
    // 3.5 x 2 = 7 past the path on each side, scaled with it.
    assert_eq!(
        partial(differ.diff(&with_shadow(false, &ContentToken::mint()), SURFACE)),
        covering(72.0, 198.25, 168.0, 211.75)
    );
}

/// Lines of a width of the screen are as wide under a scale of 4 and of 1/4, so removed ones damage
/// half that width on every side of where they lay.
#[test]
fn lines_of_a_width_of_the_screen_damage_it_whatever_scales_them() {
    let root = ContentToken::mint();
    let with_lines = |shown: bool, card: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        let node = LayerNode::new(Layer::from(TransformLayer::at_rest(
            Matrix4::translation(100.0, 200.0, 0.0) * Matrix4::scaling(4.0, 0.25, 1.0),
        )))
        .with_boundary(id(2), card.clone());
        let boundary = frame.tree.push_child(parent, node);
        if shown {
            let mut lines = flui_painting::LineMesh::builder();
            lines.line([[0.0, 20.0], [10.0, 40.0]]);
            let mesh = lines.finish().expect("points within reach");
            let mut canvas = Canvas::new();
            canvas.draw_line_mesh(&mesh, flui_painting::LineWidth::Physical(6.0), Color::BLACK);
            frame.push(boundary, PictureLayer::new(canvas.finish()));
        }
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&with_lines(true, &ContentToken::mint()), SURFACE);
    assert_eq!(
        partial(differ.diff(&with_lines(false, &ContentToken::mint()), SURFACE)),
        covering(97.0, 202.0, 143.0, 213.0)
    );
}

/// A leader that moves carries its follower's content with it, while the
/// boundary holding the follower keeps its token.
#[test]
fn a_leader_move_damages_its_follower() {
    let link = LayerLink::new();
    let build = |leader_at: Offset<f64>, tokens: &[ContentToken; 3]| {
        let mut frame = Frame::new(1.0, &tokens[0]);
        let parent = frame.root();
        let leader_boundary = frame.boundary(parent, 2, &tokens[1], leader_at, Size::new(5.0, 5.0));
        frame.push(leader_boundary, LeaderLayer::new(link, Size::new(5.0, 5.0)));
        let follower_boundary =
            frame.boundary(parent, 3, &tokens[2], Offset::ZERO, Size::new(1.0, 1.0));
        let follower = frame.push(follower_boundary, FollowerLayer::new(link));
        frame.push(follower, picture(Rect::from_xywh(0.0, 0.0, 30.0, 30.0)));
        frame.scene()
    };
    let tokens = [
        ContentToken::mint(),
        ContentToken::mint(),
        ContentToken::mint(),
    ];
    let mut differ = LayerDiffer::default();
    differ.diff(&build(Offset::new(100.0, 100.0), &tokens), SURFACE);
    let moved = [tokens[0].clone(), ContentToken::mint(), tokens[2].clone()];
    let region = differ.diff(&build(Offset::new(200.0, 100.0), &moved), SURFACE);
    // Both follower positions (100..130 and 200..230), and the leader's
    // repainted boundary at both positions.
    assert_eq!(partial(region), covering(100.0, 100.0, 230.0, 130.0));
}

fn backdrop_scene(tokens: &[ContentToken; 2], changed_at: Offset<f64>) -> StampedTree {
    filtered_backdrop_scene(
        tokens,
        changed_at,
        ImageFilter::blur(FilterLength::new(2.0)),
    )
}

fn filtered_backdrop_scene(
    tokens: &[ContentToken; 2],
    changed_at: Offset<f64>,
    filter: ImageFilter,
) -> StampedTree {
    let mut frame = Frame::new(1.0, &tokens[0]);
    let parent = frame.root();
    frame.boundary(parent, 2, &tokens[1], changed_at, Size::new(20.0, 20.0));
    frame.push(
        parent,
        BackdropFilterLayer::new(
            filter,
            BlendMode::SrcOver,
            Rect::from_xywh(200.0, 200.0, 100.0, 100.0),
        ),
    );
    frame.scene()
}

#[test]
fn damage_meeting_a_backdrop_includes_the_backdrop() {
    let root = ContentToken::mint();
    let at = Offset::new(190.0, 190.0);
    let mut differ = LayerDiffer::default();
    differ.diff(
        &backdrop_scene(&[root.clone(), ContentToken::mint()], at),
        SURFACE,
    );
    let region = differ.diff(&backdrop_scene(&[root, ContentToken::mint()], at), SURFACE);
    // The backdrop's bounds and what its blur reads around them (its kernel's
    // radius of 7 and a pixel), which must be redrawn before it samples them.
    assert_eq!(partial(region), covering(190.0, 190.0, 308.0, 308.0));
}

#[test]
fn damage_disjoint_from_a_backdrop_does_not_expand() {
    let root = ContentToken::mint();
    // Further from the backdrop than its blur reads (its kernel's radius of 7
    // and a pixel).
    let at = Offset::new(10.0, 10.0);
    let mut differ = LayerDiffer::default();
    differ.diff(
        &backdrop_scene(&[root.clone(), ContentToken::mint()], at),
        SURFACE,
    );
    let region = differ.diff(&backdrop_scene(&[root, ContentToken::mint()], at), SURFACE);
    assert_eq!(partial(region), covering(10.0, 10.0, 30.0, 30.0));
}

/// Damage that meets one grouped backdrop filter takes the rect over every
/// member of its group: the far member is where the group captures.
#[test]
fn damage_meeting_one_grouped_backdrop_takes_the_whole_group() {
    let group = crate::BackdropGroupKey::new();
    let build = |tokens: &[ContentToken; 2]| {
        let mut frame = Frame::new(1.0, &tokens[0]);
        let parent = frame.root();
        for bounds in [
            Rect::from_xywh(330.0, 200.0, 50.0, 50.0),
            Rect::from_xywh(200.0, 200.0, 100.0, 100.0),
        ] {
            frame.push(
                parent,
                BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(2.0)),
                    BlendMode::SrcOver,
                    bounds,
                )
                .with_group(Some(group.clone())),
            );
        }
        frame.boundary(
            parent,
            2,
            &tokens[1],
            Offset::new(190.0, 190.0),
            Size::new(20.0, 20.0),
        );
        frame.scene()
    };
    let root = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&[root.clone(), ContentToken::mint()]), SURFACE);
    let region = differ.diff(&build(&[root, ContentToken::mint()]), SURFACE);
    assert_eq!(partial(region), covering(190.0, 190.0, 388.0, 308.0));
}

/// A member that leaves its group moves the group's capture to the member
/// left: the damage of the frame it leaves in takes that member too, closed
/// over the previous frame's groups as well as the current one's.
#[test]
fn a_member_leaving_its_group_damages_the_member_left() {
    let group = crate::BackdropGroupKey::new();
    let build = |tokens: &[ContentToken; 2], grouped: bool| {
        let mut frame = Frame::new(1.0, &tokens[0]);
        let parent = frame.root();
        let boundary = frame.boundary(parent, 2, &tokens[1], Offset::ZERO, Size::new(60.0, 60.0));
        frame.push(
            boundary,
            BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(2.0)),
                BlendMode::SrcOver,
                Rect::from_xywh(20.0, 20.0, 40.0, 40.0),
            )
            .with_group(grouped.then(|| group.clone())),
        );
        frame.push(
            parent,
            BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(2.0)),
                BlendMode::SrcOver,
                Rect::from_xywh(150.0, 20.0, 40.0, 40.0),
            )
            .with_group(Some(group.clone())),
        );
        frame.scene()
    };
    let root = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&[root.clone(), ContentToken::mint()], true), SURFACE);
    let region = differ.diff(&build(&[root, ContentToken::mint()], false), SURFACE);
    assert_eq!(partial(region), covering(0.0, 0.0, 198.0, 68.0));
}

#[test]
fn damage_over_threshold_is_full() {
    let root = ContentToken::mint();
    let build = |token: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        frame.boundary(parent, 2, token, Offset::ZERO, Size::new(300.0, 300.0));
        frame.scene()
    };
    let mut differ = LayerDiffer::new(DamageMode::On { full_above: 0.5 });
    differ.diff(&build(&ContentToken::mint()), SURFACE);
    assert_eq!(
        differ.diff(&build(&ContentToken::mint()), SURFACE),
        DamageRegion::Full(FullReason::AboveThreshold),
        "301x301 of 400x400 is over half the surface"
    );
    let mut lenient = LayerDiffer::new(DamageMode::On { full_above: 0.9 });
    lenient.diff(&build(&ContentToken::mint()), SURFACE);
    assert!(matches!(
        lenient.diff(&build(&ContentToken::mint()), SURFACE),
        DamageRegion::Region(_)
    ));
}

#[test]
fn off_retains_nothing_and_is_always_full() {
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    let at = Offset::new(10.0, 10.0);
    let mut differ = LayerDiffer::new(DamageMode::Off);
    for _ in 0..3 {
        assert_eq!(
            differ.diff(&one_boundary(&root, &child, at), SURFACE),
            DamageRegion::Full(FullReason::DamageOff)
        );
        assert_eq!(differ.retained_boundaries(), 0);
    }

    // Switching off releases what an on differ held; forgetting makes the
    // next diff full.
    let mut differ = LayerDiffer::default();
    differ.diff(&one_boundary(&root, &child, at), SURFACE);
    assert_eq!(differ.retained_boundaries(), 2);
    differ.forget();
    assert_eq!(
        differ.diff(&one_boundary(&root, &child, at), SURFACE),
        DamageRegion::Full(FullReason::FirstFrame)
    );
    differ.set_mode(DamageMode::Off);
    assert_eq!(differ.retained_boundaries(), 0);
}

#[test]
fn a_boundary_stamped_twice_is_full() {
    let root = ContentToken::mint();
    let child = ContentToken::mint();
    let build = || {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        frame.boundary(parent, 2, &child, Offset::ZERO, Size::new(5.0, 5.0));
        frame.boundary(
            parent,
            2,
            &child,
            Offset::new(50.0, 0.0),
            Size::new(5.0, 5.0),
        );
        frame.scene()
    };
    let mut differ = LayerDiffer::default();
    differ.diff(&build(), SURFACE);
    assert_eq!(
        differ.diff(&build(), SURFACE),
        DamageRegion::Full(FullReason::FirstFrame)
    );
}

/// A transform backdrop reads where its inverse sends its bounds: shrunk to
/// half about its centre, the backdrop over 200..300 shows 150..350, so a
/// change at 160..180 outside it repaints it and what it reads (a texel and a
/// pixel past 150..350), and a magnifier about the centre, which reads
/// 225..275, leaves the same change alone.
#[test]
fn damage_under_a_transform_backdrop_follows_what_it_reads() {
    let centre = Point::new(250.0, 250.0);
    let shrink = ImageFilter::Transform {
        transform: ImageTransform::try_scale_about(centre, 0.5, 0.5).expect("a valid scale"),
        sampling: ImageSampling::Linear,
    };
    let magnify = ImageFilter::try_magnify(centre, 2.0).expect("a valid scale");
    let at = Offset::new(160.0, 160.0);
    for (filter, expected) in [
        (shrink, covering(148.0, 148.0, 352.0, 352.0)),
        (magnify, covering(160.0, 160.0, 180.0, 180.0)),
    ] {
        let root = ContentToken::mint();
        let mut differ = LayerDiffer::default();
        differ.diff(
            &filtered_backdrop_scene(&[root.clone(), ContentToken::mint()], at, filter.clone()),
            SURFACE,
        );
        let region = differ.diff(
            &filtered_backdrop_scene(&[root, ContentToken::mint()], at, filter.clone()),
            SURFACE,
        );
        assert_eq!(partial(region), expected, "{filter:?}");
    }
}

/// Under a shearing ancestor a transform backdrop's reach is measured on the
/// surface, where the shear mixes its axes: bounds 50..100 under
/// `(x, y) -> (x + y, y)` cover 100..200 by 50..100, and a filter that shows
/// what lies 10 units down and right reads 20 px right of them, past the
/// local reach scaled by the longest axis (14 px). A change 17 px right of
/// them still repaints them and what they read.
#[test]
fn a_sheared_transform_backdrop_reads_on_the_surface() {
    let shift = ImageFilter::Transform {
        transform: ImageTransform::try_new(1.0, 0.0, 0.0, 1.0, -10.0, -10.0)
            .expect("a translation"),
        sampling: ImageSampling::Linear,
    };
    let mut shear = Matrix4::IDENTITY;
    shear.m[4] = 1.0;
    let build = |token: &ContentToken, root: &ContentToken| {
        let mut frame = Frame::new(1.0, root);
        let parent = frame.root();
        frame.boundary(
            parent,
            2,
            token,
            Offset::new(217.0, 105.0),
            Size::new(1.0, 1.0),
        );
        let sheared = frame.tree.push_child(
            parent,
            LayerNode::new(Layer::from(TransformLayer::at_rest(shear))),
        );
        frame.push(
            sheared,
            BackdropFilterLayer::new(
                shift.clone(),
                BlendMode::SrcOver,
                Rect::from_xywh(50.0, 50.0, 50.0, 50.0),
            ),
        );
        frame.scene()
    };
    let root = ContentToken::mint();
    let mut differ = LayerDiffer::default();
    differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    let region = differ.diff(&build(&ContentToken::mint(), &root), SURFACE);
    assert_eq!(partial(region), covering(78.0, 28.0, 222.0, 122.0));
}

/// Above `LINEAR_BOUNDARIES` (32), `LayerDiffer` promotes its boundary table to `SlotIndex`,
/// preserves full `RenderId` identity when two distinct IDs share a slot index, and reclaims
/// `> IDLE_BOUNDARY_CAP` (1024) record and slot buffers both when returning to a 36-boundary
/// screen (`> 32`) and when returning to a 2-boundary screen carrying a high-slot node.
#[test]
fn large_boundary_scenes_promote_to_slot_index_and_recover_after_burst() {
    let root = ContentToken::mint();
    let burst_tokens: Vec<ContentToken> = (0..1_100).map(|_| ContentToken::mint()).collect();

    let build_with_slot_base = |tokens: &[ContentToken], slot_base: u64| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        for (i, token) in tokens.iter().enumerate() {
            let x = (i % 10) as f64 * 20.0;
            let y = ((i / 10) % 10) as f64 * 20.0;
            frame.boundary(
                parent,
                slot_base + i as u64,
                token,
                Offset::new(x, y),
                Size::new(10.0, 10.0),
            );
        }
        frame.scene()
    };

    let mut differ = LayerDiffer::default();
    // Two consecutive burst frames (> 1024 records and slot > 20_000) grow both Frame buffers.
    assert_eq!(
        differ.diff(&build_with_slot_base(&burst_tokens, 20_000), SURFACE),
        DamageRegion::Full(FullReason::FirstFrame)
    );
    assert_eq!(
        differ.diff(&build_with_slot_base(&burst_tokens, 20_000), SURFACE),
        DamageRegion::Unchanged
    );
    assert_eq!(differ.retained_boundaries(), 1_101);
    assert!(
        differ.max_index_capacity() >= 21_100 && differ.max_records_capacity() > 1_024,
        "precondition: burst grew index ({}) and records ({}) past IDLE_BOUNDARY_CAP",
        differ.max_index_capacity(),
        differ.max_records_capacity(),
    );

    let mut updated = burst_tokens;
    updated[45] = ContentToken::mint();
    let region = differ.diff(&build_with_slot_base(&updated, 20_000), SURFACE);
    assert_eq!(partial(region), covering(100.0, 80.0, 110.0, 90.0));

    // Settle onto an ordinary 36-boundary screen (> LINEAR_BOUNDARIES = 32, compact slots 2..37):
    // both index and records capacities must drop back at or below IDLE_BOUNDARY_CAP (1024).
    let medium = &updated[..35];
    let _ = differ.diff(&build_with_slot_base(medium, 2), SURFACE);
    assert_eq!(differ.retained_boundaries(), 36);
    assert!(
        differ.max_index_capacity() <= 1_024,
        "post-burst >32-boundary screen leaked SlotIndex capacity: {}",
        differ.max_index_capacity(),
    );
    assert!(
        differ.max_records_capacity() <= 1_024,
        "post-burst screen leaked records capacity: {}",
        differ.max_records_capacity(),
    );
    assert_eq!(
        differ.diff(&build_with_slot_base(medium, 2), SURFACE),
        DamageRegion::Unchanged
    );

    // Return to a 2-boundary scene carrying a high slot (50_000): linear mode must drop SlotIndex
    // completely (`capacity == 0`) rather than re-growing `SlotIndex` to 50_001.
    let small = &updated[..1];
    let _ = differ.diff(&build_with_slot_base(small, 50_000), SURFACE);
    assert_eq!(differ.retained_boundaries(), 2);
    assert_eq!(
        differ.max_index_capacity(),
        0,
        "<=32-boundary scene must not allocate or retain SlotIndex"
    );
    assert_eq!(
        differ.diff(&build_with_slot_base(small, 50_000), SURFACE),
        DamageRegion::Unchanged
    );

    // Full RenderId identity: two distinct RenderIds sharing `.slot()` (from distinct seals)
    // must coexist without false duplicate-stamp resyncs in both linear and indexed scenes.
    let mut ledger_a = flui_foundation::generation::SealedGenSlots::lease().expect("seal a");
    let mut ledger_b = flui_foundation::generation::SealedGenSlots::lease().expect("seal b");
    let id_a: RenderId = ledger_a.mint_fresh().expect("slot 0");
    let id_b: RenderId = ledger_b.mint_fresh().expect("slot 0");
    assert_ne!(id_a, id_b);
    assert_eq!(id_a.slot(), id_b.slot());

    let build_same_slot_collision = |extra: usize, tok_a: &ContentToken, tok_b: &ContentToken| {
        let mut frame = Frame::new(1.0, &root);
        let parent = frame.root();
        frame.boundary_id(
            parent,
            id_a,
            tok_a,
            Offset::new(0.0, 0.0),
            Size::new(10.0, 10.0),
        );
        frame.boundary_id(
            parent,
            id_b,
            tok_b,
            Offset::new(20.0, 0.0),
            Size::new(10.0, 10.0),
        );
        for (k, tok) in updated.iter().take(extra).enumerate() {
            frame.boundary(
                parent,
                100 + k as u64,
                tok,
                Offset::new(40.0, 0.0),
                Size::new(10.0, 10.0),
            );
        }
        frame.scene()
    };

    for extra in [0_usize, 40] {
        let mut col_differ = LayerDiffer::default();
        let tok_a = ContentToken::mint();
        let tok_b = ContentToken::mint();
        assert_eq!(
            col_differ.diff(&build_same_slot_collision(extra, &tok_a, &tok_b), SURFACE),
            DamageRegion::Full(FullReason::FirstFrame)
        );
        assert_eq!(
            col_differ.diff(&build_same_slot_collision(extra, &tok_a, &tok_b), SURFACE),
            DamageRegion::Unchanged,
            "same-slot distinct RenderIds must not resync (extra={extra})"
        );
        let tok_b2 = ContentToken::mint();
        let dmg = col_differ.diff(&build_same_slot_collision(extra, &tok_a, &tok_b2), SURFACE);
        assert_eq!(partial(dmg), covering(20.0, 0.0, 30.0, 10.0));
    }
}
