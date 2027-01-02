//! Partial frames of a scene whose filters are bounded by their clips alone,
//! and of a filter whose kernel follows the map above it (ADR-0447 §5, §6),
//! drawn from the damage the scene owner publishes and compared with the same
//! version drawn in full.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipRRectLayer, ClipRectLayer, ColorFilterLayer,
    DamageRegion, EffectLayer, FullReason, GroupComposite, ImageFilterLayer, OpacityLayer,
    Placement, Scene, SceneNodeId, SceneOp, SceneOwner, SceneWriter, SurfaceKey, TransformLayer,
};
use flui_painting::paint::{
    BlendMode, Clip, ColorFilter, ColorLut, ColorMatrix, FilterLength, FragmentProgram,
    ImageFilter, Paint, Path, TileMode,
};
use flui_painting::{Canvas, styling::Color};

use super::support::{EventCounter, renderer_or_skip};
use crate::frame::damage::FramePlan;
use crate::{headless::HeadlessRenderer, tests::retained_capture::RetainedCapture};

const SIDE: u32 = 128;
const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);
/// What the filter's clip shows.
const CLIP: Rect<f64> = Rect::from_ltrb(8.0, 8.0, 72.0, 72.0);
/// Where the box over the page stands, clear of [`CLIP`].
const BESIDE: Rect<f64> = Rect::from_ltrb(96.0, 96.0, 112.0, 112.0);
/// The box under the filter, in its own node.
const ICON: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 12.0, 12.0);

/// A striped page, and on it a boundary whose filter draws one slotted box
/// inside [`CLIP`], and a box over the page.
struct Page {
    owner: SceneOwner,
    parts: Parts,
}

/// What a patch of a [`Page`] names.
struct Parts {
    stripes: Arc<Chunk>,
    filtered: SceneNodeId,
    icon: SceneNodeId,
    beside: SceneNodeId,
}

impl Parts {
    /// Queues the filtered boundary with `filter`, or with its box alone.
    fn filter(&self, writer: &mut SceneWriter<'_>, filter: Option<&EffectLayer>) {
        let mut content = BoundaryContent::builder();
        if let Some(filter) = filter {
            content.push_effect(filter.clone(), RenderId::new(2), 0);
        }
        content.slot(self.icon);
        if filter.is_some() {
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: self.filtered,
            content: Arc::new(content.finish()),
        });
    }

    /// Queues the root with the filtered boundary under [`CLIP`] and `map`.
    fn map(&self, writer: &mut SceneWriter<'_>, map: Matrix4) {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&self.stripes));
        for (ordinal, effect) in [
            (
                0,
                EffectLayer::from(ClipRectLayer::new(CLIP, Clip::HardEdge)),
            ),
            (1, EffectLayer::from(TransformLayer::at_rest(map))),
        ] {
            content.push_effect(effect, RenderId::new(3), ordinal);
        }
        content.slot(self.filtered);
        content.pop_effect();
        content.pop_effect();
        content.slot(self.beside);
        let node = writer.current().root();
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
    }

    fn place_icon(&self, writer: &mut SceneWriter<'_>, at: Offset<f64>) {
        writer.push(SceneOp::Place {
            node: self.icon,
            placement: Placement::try_new(at).expect("a finite offset"),
        });
    }

    /// Queues the box over the page as `rect` of `color`.
    fn fill_beside(&self, writer: &mut SceneWriter<'_>, rect: Rect<f64>, color: Color) {
        filled(writer, self.beside, rect, color);
    }
}

impl Page {
    fn new(filter: &EffectLayer, map: Matrix4) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let [filtered, icon, beside] = std::array::from_fn(|_| writer.mint_node());
        let mut canvas = Canvas::new();
        for y in (0..SIDE).step_by(8) {
            let color = if y % 16 == 0 {
                Color::GREEN
            } else {
                Color::WHITE
            };
            canvas.draw_rect(
                Rect::from_xywh(0.0, f64::from(y), f64::from(SIDE), 8.0),
                &Paint::fill(color),
            );
        }
        let version = writer.next_content_version().expect("a content version");
        let parts = Parts {
            stripes: Arc::new(Chunk::new(RenderId::new(1), 0, version, canvas.finish())),
            filtered,
            icon,
            beside,
        };
        filled(&mut writer, icon, ICON, Color::RED);
        parts.fill_beside(&mut writer, BESIDE, Color::RED);
        parts.filter(&mut writer, Some(filter));
        parts.map(&mut writer, map);
        parts.place_icon(&mut writer, Offset::new(30.0, 30.0));
        owner.apply(SURFACE).expect("the page applies");
        Self { owner, parts }
    }

    /// Applies the patch `change` queues.
    fn apply(&mut self, change: impl FnOnce(&Parts, &mut SceneWriter<'_>)) {
        change(&self.parts, &mut self.owner.writer());
        self.owner.apply(SURFACE).expect("the change applies");
    }

    /// Draws the page in full, then `change` as the partial frame its damage
    /// asks for: that frame's pixels, and those of a full one.
    fn partial_and_full(
        &mut self,
        renderer: &HeadlessRenderer,
        case: &str,
        change: impl FnOnce(&Parts, &mut SceneWriter<'_>),
    ) -> [Vec<u8>; 2] {
        let mut partial = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        self.draw(&mut partial, full());
        partial.mark_dirty(Rect::from_ltrb(127.0, 0.0, 128.0, 1.0));
        partial
            .render_scene(&Scene::from_version(self.owner.current().clone()))
            .expect("the warm-up renders");
        self.apply(change);
        let damage = self.owner.patch_damage();
        self.draw(&mut partial, damage);
        assert!(
            matches!(partial.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{case}: {damage:?} drew {:?}",
            partial.last_plan()
        );
        let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        self.draw(&mut whole, full());
        [&mut partial, &mut whole].map(|capture| capture.read_rgba().expect("readback"))
    }

    fn draw(&self, capture: &mut RetainedCapture, damage: DamageRegion) {
        capture.apply_damage(damage);
        capture
            .render_scene(&Scene::from_version(self.owner.current().clone()))
            .expect("the frame renders");
    }
}

/// Queues `node` with a `rect` of `color`.
fn filled(writer: &mut SceneWriter<'_>, node: SceneNodeId, rect: Rect<f64>, color: Color) {
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color));
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(9),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
}

fn full() -> DamageRegion {
    DamageRegion::Full(FullReason::FirstFrame)
}

fn image(filter: ImageFilter) -> EffectLayer {
    EffectLayer::from(ImageFilterLayer::new(filter))
}

fn blur(sigma: f64, edges: TileMode) -> EffectLayer {
    let sigma = FilterLength::new(sigma);
    image(ImageFilter::blur_with_tile_mode(sigma, sigma, edges))
}

fn group(composite: GroupComposite) -> EffectLayer {
    EffectLayer::from(OpacityLayer::group(composite, Offset::ZERO))
}

/// The effects a clip alone bounds: each writes every pixel its clip shows.
fn bounded_by_their_clip() -> [(&'static str, EffectLayer); 8] {
    // Identity plus an offset that turns transparent black into a half red.
    let mut offset = *ColorMatrix::identity().values();
    offset[4] = 1.0;
    offset[19] = 0.5;
    let half_red = || ImageFilter::Matrix(ColorMatrix::new(offset));
    // The alpha to its complement, so transparent black to black.
    let complement = std::array::from_fn(|at| match (at % 4, (at / 4) as u8) {
        (3, alpha) => 255 - alpha,
        (_, channel) => channel,
    });
    let table =
        || ImageFilter::ColorLut(ColorLut::try_from_1d_rgba8(complement).expect("a table of 256"));
    [
        (
            "a colour filter",
            EffectLayer::from(ColorFilterLayer::new(ColorFilter::Mode {
                color: Color::rgba(255, 0, 255, 128),
                blend_mode: BlendMode::SrcOver,
            })),
        ),
        (
            "a group that erases",
            group(GroupComposite::new(0.5, BlendMode::DstIn)),
        ),
        ("a colour matrix", image(half_red())),
        ("a colour table", image(table())),
        (
            "a matrix, then a table",
            image(ImageFilter::Compose(vec![half_red(), table()])),
        ),
        ("a clamped blur", blur(3.0, TileMode::Clamp)),
        ("a repeated blur", blur(3.0, TileMode::Repeat)),
        ("a mirrored blur", blur(3.0, TileMode::Mirror)),
    ]
}

/// The pixels of `a` and `b` that differ by more than `tolerance`.
fn differing(a: &[u8], b: &[u8], tolerance: u8) -> Vec<(u32, u32)> {
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * SIDE + x) * 4) as usize;
            (at..at + 4).any(|channel| a[channel].abs_diff(b[channel]) > tolerance)
        })
        .collect()
}

/// A change beside a filter that writes every pixel its clip shows is drawn by
/// a partial frame, and so is one whose damage cuts through what the filter
/// wrote: each leaves the pixels of a full frame.
#[test]
fn a_partial_frame_beside_a_tint_matches_a_full_frame() {
    // Over the corner of the clip.
    const ACROSS: Rect<f64> = Rect::from_ltrb(60.0, 60.0, 84.0, 84.0);
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let nothing = image(ImageFilter::Compose(Vec::new()));
    for (place, rect) in [("beside", BESIDE), ("across", ACROSS)] {
        let change = |parts: &Parts, writer: &mut SceneWriter<'_>| {
            parts.fill_beside(writer, rect, Color::rgba(0, 0, 255, 128));
        };
        let [unfiltered, _] =
            Page::new(&nothing, Matrix4::IDENTITY).partial_and_full(&renderer, place, change);
        for (case, filter) in bounded_by_their_clip() {
            let [partial, whole] =
                Page::new(&filter, Matrix4::IDENTITY).partial_and_full(&renderer, case, change);
            let stale = differing(&partial, &whole, 0);
            assert!(
                stale.is_empty(),
                "{case}, {place}: stale pixels at {stale:?}"
            );
            // The first and the last pixel the clip shows, away from the box.
            let written = differing(&whole, &unfiltered, 0);
            for corner in [(8, 8), (71, 71)] {
                assert!(
                    written.contains(&corner),
                    "{case}, {place}: it writes {corner:?}, where its box draws nothing"
                );
            }
        }
    }
}

/// A box moved under a filter that writes every pixel its clip shows leaves
/// nothing of its old place: the damage takes all the clip shows, since a
/// tiled blur's output reads its input's edge texels anywhere.
#[test]
fn a_moved_icon_under_a_clamp_blur_leaves_no_smear() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    for (case, filter) in bounded_by_their_clip() {
        let [partial, whole] = Page::new(&filter, Matrix4::IDENTITY).partial_and_full(
            &renderer,
            case,
            |parts, writer| parts.place_icon(writer, Offset::new(44.0, 18.0)),
        );
        let stale = differing(&partial, &whole, 1);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
    }
}

/// A map above a blurred boundary that grows its content grows the halo with
/// it, and the frame that changes the map redraws the halo it has now, though
/// the boundary's own content is as it was.
#[test]
fn a_scale_change_above_a_blurred_boundary_damages_the_new_halo() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let about = |scale: f64| {
        Matrix4::translation(36.0, 36.0, 0.0)
            * Matrix4::scaling(scale, scale, 1.0)
            * Matrix4::translation(-36.0, -36.0, 0.0)
    };
    for (from, to) in [(1.0, 2.0), (2.0, 1.0), (1.0, 0.5)] {
        let case = format!("from {from} to {to}");
        let blurred = blur(3.0, TileMode::Decal);
        let [partial, whole] =
            Page::new(&blurred, about(from)).partial_and_full(&renderer, &case, |parts, writer| {
                parts.map(writer, about(to));
            });
        let stale = differing(&partial, &whole, 1);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
    }
}

/// What a chunk of a case holds.
type Draw<'a> = &'a dyn Fn(&mut Canvas);

/// A program writes what the content under it shows and no pixel past a clip
/// inside the filter, for each way a draw is recorded, so the partial frame
/// that changes the program leaves none of the pixels the one before it wrote.
///
/// Red-check: answer what a backdrop filter reads in place of what it writes in `item_bounds`.
/// ```diff
/// src/painter/bounds.rs
/// -        DrawItem::Backdrop(op) => match reach {
/// -            Reach::Geometry => op.within_own_clips(),
/// -            Reach::Ink => op.written(),
/// -        }
/// -        .map_or(ContentBounds::Empty, rect_to_bounds),
/// +        DrawItem::Backdrop(_) => backdrop_reads(std::slice::from_ref(item)),
/// ```
#[test]
fn a_program_filter_draws_inside_the_clips_under_it() {
    const BOX: Rect<f64> = Rect::from_ltrb(30.0, 30.0, 42.0, 42.0);
    const INNER: Rect<f64> = Rect::from_ltrb(33.0, 34.0, 39.0, 38.0);
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let flat = |color: &str| {
        let source = format!(
            "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{ return {color}; }}"
        );
        let program = FragmentProgram::try_new("flat", source, 0).expect("a flat program is valid");
        image(ImageFilter::try_program(program.shader(), 0.0, 0.0).expect("a program of no reach"))
    };
    let [red, blue] = [
        flat("vec4<f32>(1.0, 0.0, 0.0, 1.0)"),
        flat("vec4<f32>(0.0, 0.0, 1.0, 1.0)"),
    ];
    let filled = Paint::fill(Color::GREEN);
    let mut triangle = Path::new();
    triangle.move_to(Point::new(30.0, 30.0));
    triangle.line_to(Point::new(42.0, 30.0));
    triangle.line_to(Point::new(36.0, 42.0));
    triangle.close();
    let boxed: Draw<'_> = &|canvas| canvas.draw_rect(BOX, &filled);
    let hard = EffectLayer::from(ClipRectLayer::new(INNER, Clip::HardEdge));
    let rounded = EffectLayer::from(ClipRRectLayer::new(
        RRect::from_rect_circular(INNER, 1.0),
        Clip::AntiAlias,
    ));
    let frosted = |tile_mode, shown| {
        let sigma = FilterLength::new(2.0);
        let blur = ImageFilter::blur_with_tile_mode(sigma, sigma, tile_mode);
        EffectLayer::from(BackdropFilterLayer::new(blur, BlendMode::SrcOver, shown))
    };
    let panel: Draw<'_> = &|canvas| canvas.draw_rect(INNER, &filled);
    let cases: [(&str, Vec<EffectLayer>, Draw<'_>); 11] = [
        ("a box", vec![hard.clone()], boxed),
        (
            "a box mixed with a copy of the backdrop",
            vec![hard.clone()],
            &|canvas| canvas.draw_rect(BOX, &filled.clone().with_blend_mode(BlendMode::Hue)),
        ),
        ("a path's shadow", vec![hard.clone()], &|canvas| {
            canvas.draw_shadow(&triangle, Color::BLACK, 4.0);
        }),
        ("a translucent group", vec![hard.clone()], &|canvas| {
            canvas.save_layer_opacity(None, 0.5);
            canvas.draw_rect(BOX, &filled);
            canvas.draw_rect(BOX, &filled);
            canvas.restore();
        }),
        (
            "a blur under a rounded clip",
            vec![
                rounded.clone(),
                image(ImageFilter::blur(FilterLength::new(1.0))),
            ],
            boxed,
        ),
        (
            "color filters under a rounded clip",
            vec![
                rounded,
                EffectLayer::from(ColorFilterLayer::new(ColorFilter::sepia())),
                EffectLayer::from(ColorFilterLayer::new(ColorFilter::linear_to_srgb_gamma())),
            ],
            boxed,
        ),
        (
            "a backdrop blur, which reads more than it writes",
            vec![frosted(TileMode::Clamp, INNER)],
            panel,
        ),
        (
            "a backdrop blur that reads all there is",
            vec![frosted(TileMode::Mirror, INNER)],
            panel,
        ),
        (
            "a backdrop blur a clip cuts",
            vec![hard.clone(), frosted(TileMode::Clamp, BOX)],
            boxed,
        ),
        (
            "a backdrop blur a clip cuts inside a translucent group",
            vec![
                EffectLayer::from(OpacityLayer::new(0.5)),
                hard,
                frosted(TileMode::Clamp, BOX),
            ],
            boxed,
        ),
        (
            "a backdrop blur in a translucent group",
            vec![
                EffectLayer::from(OpacityLayer::new(0.5)),
                frosted(TileMode::Clamp, INNER),
            ],
            panel,
        ),
    ];
    for (case, effects, draw) in cases {
        let mut page = Page::new(&red, Matrix4::IDENTITY);
        let version = page
            .owner
            .writer()
            .next_content_version()
            .expect("a content version");
        let mut canvas = Canvas::new();
        draw(&mut canvas);
        let chunk = Arc::new(Chunk::new(RenderId::new(9), 0, version, canvas.finish()));
        let clipped = |parts: &Parts, writer: &mut SceneWriter<'_>, program: &EffectLayer| {
            let mut content = BoundaryContent::builder();
            for (ordinal, effect) in (0..).zip([program].into_iter().chain(&effects)) {
                content.push_effect(effect.clone(), RenderId::new(2), ordinal);
            }
            content.chunk(Arc::clone(&chunk));
            for _ in 0..=effects.len() {
                content.pop_effect();
            }
            writer.push(SceneOp::Publish {
                node: parts.filtered,
                content: Arc::new(content.finish()),
            });
        };
        page.apply(|parts, writer| clipped(parts, writer, &red));
        let [partial, whole] = page.partial_and_full(&renderer, case, |parts, writer| {
            clipped(parts, writer, &blue);
        });
        let stale = differing(&partial, &whole, 0);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
        let blue: Vec<(u32, u32)> = (0..SIDE * SIDE)
            .map(|at| (at % SIDE, at / SIDE))
            .filter(|&(x, y)| {
                let at = ((y * SIDE + x) * 4) as usize;
                whole[at..at + 4] == [0, 0, 255, 255]
            })
            .collect();
        let shown: Vec<(u32, u32)> = (34..38)
            .flat_map(|y| (33..39).map(move |x| (x, y)))
            .collect();
        assert_eq!(
            blue, shown,
            "{case}: the program writes the pixels the clip shows"
        );
    }
}

/// A program's `uv` spans what is drawn under it: a backdrop filter there counts with the box it
/// writes, not with the wider one it reads.
///
/// Red-check: join `backdrop_reads` of the item to what `item_bounds` answers of a backdrop's
/// shape (`Reach::Geometry`).
/// ```diff
/// src/painter/bounds.rs
/// +        DrawItem::Backdrop(op) if matches!(reach, Reach::Geometry) => op
/// +            .within_own_clips()
/// +            .map_or(ContentBounds::Empty, rect_to_bounds)
/// +            .union(backdrop_reads(std::slice::from_ref(item))),
///          DrawItem::Backdrop(op) => match reach {
/// ```
#[test]
fn a_programs_uv_spans_the_panel_of_a_backdrop_filter() {
    const PANEL: Rect<f64> = Rect::from_ltrb(24.0, 28.0, 56.0, 44.0);
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let program = FragmentProgram::try_new(
        "uv",
        "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv, 1.0, 1.0);
        }",
        0,
    )
    .expect("a valid program");
    let program = ImageFilter::try_program(program.shader(), 0.0, 0.0).expect("no reach");
    let mut page = Page::new(&image(program.clone()), Matrix4::IDENTITY);
    let pixels = {
        let mut canvas = Canvas::new();
        canvas.draw_rect(PANEL, &Paint::fill(Color::GREEN));
        page.apply(|parts, writer| {
            let version = writer.next_content_version().expect("a content version");
            let chunk = Arc::new(Chunk::new(RenderId::new(9), 0, version, canvas.finish()));
            let mut content = BoundaryContent::builder();
            let frosted = BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(4.0)),
                BlendMode::SrcOver,
                PANEL,
            );
            content.push_effect(image(program), RenderId::new(2), 0);
            content.push_effect(EffectLayer::from(frosted), RenderId::new(2), 1);
            content.chunk(chunk);
            content.pop_effect();
            content.pop_effect();
            writer.push(SceneOp::Publish {
                node: parts.filtered,
                content: Arc::new(content.finish()),
            });
        });
        let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        page.draw(&mut whole, full());
        whole.read_rgba().expect("readback")
    };
    for (x, y) in [(24, 28), (40, 36), (55, 43)] {
        let at = ((y * SIDE + x) * 4) as usize;
        let uv = [
            (f64::from(x) + 0.5 - PANEL.left()) / PANEL.width(),
            (f64::from(y) + 0.5 - PANEL.top()) / PANEL.height(),
        ];
        for (channel, uv) in pixels[at..at + 2].iter().zip(uv) {
            let expected = uv * 255.0;
            assert!(
                (f64::from(*channel) - expected).abs() <= 1.0,
                "({x}, {y}): {channel}, expected {expected:.1}"
            );
        }
    }
}

/// A backdrop filter reads as far around its panel in a group of a group as in one: past the panel
/// there is nothing in the group, and the blur fades into it.
///
/// Red-check: leave the arm of `DrawItem::OpacityLayer` out of `backdrop_reads`, and the outer
/// target ends at the panel.
/// ```diff
/// src/painter/bounds.rs
/// -            DrawItem::OpacityLayer(layer) if layer.bounds != layer.content => {
/// -                return held.union(rect_to_bounds(layer.bounds));
/// -            }
/// ```
#[test]
fn a_backdrop_filter_reads_past_its_panel_however_deep_its_group_is() {
    const PANEL: Rect<f64> = Rect::from_ltrb(24.0, 28.0, 56.0, 44.0);
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let faded = |opacity| EffectLayer::from(OpacityLayer::new(opacity));
    let gray = || image(ImageFilter::matrix(ColorMatrix::grayscale()));
    for tile_mode in [TileMode::Clamp, TileMode::Decal, TileMode::Mirror] {
        let frame = |effects: Vec<EffectLayer>| {
            let mut page = Page::new(&gray(), Matrix4::IDENTITY);
            page.apply(|parts, writer| {
                let mut chunk = |id, color| {
                    let version = writer.next_content_version().expect("a content version");
                    let mut canvas = Canvas::new();
                    canvas.draw_rect(PANEL, &Paint::fill(color));
                    Arc::new(Chunk::new(RenderId::new(id), 0, version, canvas.finish()))
                };
                let under = chunk(9, Color::RED);
                let over = chunk(10, Color::TRANSPARENT);
                let sigma = FilterLength::new(4.0);
                let blur = ImageFilter::blur_with_tile_mode(sigma, sigma, tile_mode);
                let frosted = BackdropFilterLayer::new(blur, BlendMode::Src, PANEL);
                let mut content = BoundaryContent::builder();
                for (ordinal, effect) in (0..).zip(&effects) {
                    content.push_effect(effect.clone(), RenderId::new(2), ordinal);
                }
                content.chunk(under);
                content.push_effect(EffectLayer::from(frosted), RenderId::new(2), 7);
                content.chunk(over);
                for _ in 0..=effects.len() {
                    content.pop_effect();
                }
                writer.push(SceneOp::Publish {
                    node: parts.filtered,
                    content: Arc::new(content.finish()),
                });
            });
            let mut whole = renderer.retained_capture((SIDE, SIDE)).expect("capture");
            page.draw(&mut whole, full());
            whole.read_rgba().expect("readback")
        };
        for (case, [one, two]) in [
            (
                "a group in a group",
                [vec![faded(0.25)], vec![faded(0.5), faded(0.5)]],
            ),
            (
                "a group in a filter",
                [vec![faded(0.5), gray()], vec![gray(), faded(0.5)]],
            ),
        ] {
            let differs = differing(&frame(one), &frame(two), 3);
            assert!(
                differs.is_empty(),
                "{case}, {tile_mode:?}: other pixels at {differs:?}"
            );
        }
    }
}

/// A morphology drawn by the box around its kernel says so when it is
/// first drawn that way, not in each frame, and again after it was drawn as
/// stated or left the scene.
#[test]
fn a_kernel_that_is_not_exact_is_reported_once_for_its_layer() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let sheared = Matrix4::skew_2d(0.3, 0.0);
    let backdrop = EffectLayer::from(BackdropFilterLayer::new(
        ImageFilter::dilate(FilterLength::new(3.0)),
        BlendMode::SrcOver,
        CLIP,
    ));
    type Change<'a> = &'a dyn Fn(&Parts, &mut SceneWriter<'_>);
    for (case, filter) in [
        (
            "a subtree's dilation",
            image(ImageFilter::dilate(FilterLength::new(3.0))),
        ),
        ("a backdrop's dilation", backdrop),
    ] {
        let changes: [(&str, usize, Change<'_>); 5] = [
            ("sheared", 1, &|_, _| {}),
            ("upright", 1, &|parts, writer| {
                parts.map(writer, Matrix4::IDENTITY);
            }),
            ("sheared again", 2, &|parts, writer| {
                parts.map(writer, sheared);
            }),
            ("without the filter", 2, &|parts, writer| {
                parts.filter(writer, None);
            }),
            ("with the filter again", 3, &|parts, writer| {
                parts.filter(writer, Some(&filter));
            }),
        ];
        let said = Arc::new(AtomicUsize::new(0));
        let subscriber = EventCounter::new("filter_kernel_bounded", Arc::clone(&said));
        tracing::subscriber::with_default(subscriber, || {
            let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
            let mut page = Page::new(&filter, sheared);
            for (state, expected, change) in changes {
                page.apply(change);
                for _ in 0..3 {
                    page.draw(&mut capture, full());
                }
                assert_eq!(said.load(Ordering::Relaxed), expected, "{case}, {state}");
            }
            // Another scene on the target leaves nothing kept of the first.
            Page::new(&filter, Matrix4::IDENTITY).draw(&mut capture, full());
            assert_eq!(said.load(Ordering::Relaxed), 3, "{case}, another scene");
            page.draw(&mut capture, full());
            assert_eq!(said.load(Ordering::Relaxed), 4, "{case}, the first again");
        });
    }
}

/// A box moved under a blur that stands between two device pixels, as a scrolled row does, is
/// redrawn where it was and where it is with no edge at the damage: the partial frame's blur reads
/// what the full one's does.
#[test]
fn a_blurred_subtree_at_a_fractional_scroll_offset_repaints_without_an_edge() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let blurred = blur(4.0, TileMode::Decal);
    let scrolled = Matrix4::translation(3.4, 7.7, 0.0);
    let [partial, whole] = Page::new(&blurred, scrolled).partial_and_full(
        &renderer,
        "a scrolled blur",
        |parts, writer| parts.place_icon(writer, Offset::new(24.0, 18.0)),
    );
    let stale = differing(&partial, &whole, 0);
    assert!(stale.is_empty(), "stale pixels at {stale:?}");
}

/// A box moved under a streak that a turn takes off the device axes is redrawn with no edge at the
/// damage, in three tile modes: a partial frame's passes along the line read what a full one's do.
#[test]
fn a_box_moved_under_a_turned_streak_leaves_no_edge() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let turned = Matrix4::translation(30.0, 4.0, 0.0) * Matrix4::rotation_z(0.6);
    for (across, down) in [(9.0, 0.5), (2.0, 7.0)] {
        for edges in [TileMode::Decal, TileMode::Clamp, TileMode::Mirror] {
            let streak = image(ImageFilter::Blur {
                sigma_x: FilterLength::new(across),
                sigma_y: FilterLength::new(down),
                tile_mode: edges,
            });
            let [partial, whole] = Page::new(&streak, turned).partial_and_full(
                &renderer,
                "a turned streak",
                |parts, writer| parts.place_icon(writer, Offset::new(24.0, 18.0)),
            );
            let stale = differing(&partial, &whole, 0);
            assert!(
                stale.is_empty(),
                "{across} by {down}, {edges:?}: stale pixels at {stale:?}"
            );
        }
    }
}

/// An isolated group at full alpha is composited like any other: the damage cuts what it draws, and
/// where the damage crosses its content the partial frame has the pixels of a full one.
#[test]
fn a_partial_frame_inside_an_isolated_group_matches_a_full_frame() {
    // Across the box at (30, 30), and one over the page.
    const ACROSS: Rect<f64> = Rect::from_ltrb(36.0, 24.0, 60.0, 38.0);
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    for mode in [BlendMode::SrcOver, BlendMode::Multiply] {
        let isolated = group(GroupComposite::new(1.0, mode).isolated());
        let mut page = Page::new(&isolated, Matrix4::IDENTITY);
        let case = format!("an isolated group in {mode:?}");
        let [partial, whole] = page.partial_and_full(&renderer, &case, |parts, writer| {
            parts.fill_beside(writer, ACROSS, Color::rgba(0, 0, 255, 128));
        });
        let stale = differing(&partial, &whole, 0);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
    }
}

/// Under a mask the boxes of the content and of the mask change one at a time: each partial frame
/// leaves the pixels of a full one, in the clip and past it.
#[test]
fn a_repaint_inside_a_mask_presents_the_pixels_of_a_full_frame() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let isolated = group(GroupComposite::IDENTITY.isolated());
    let mut page = Page::new(&isolated, Matrix4::IDENTITY);
    // The content is the box; the mask stands in a node of its own.
    let mut shape = None;
    page.apply(|parts, writer| {
        let node = writer.mint_node();
        shape = Some(node);
        filled(
            writer,
            node,
            Rect::from_ltrb(20.0, 20.0, 36.0, 60.0),
            Color::BLACK,
        );
        let mut content = BoundaryContent::builder();
        content.push_effect(isolated.clone(), RenderId::new(2), 0);
        content.slot(parts.icon);
        let through = group(GroupComposite::new(1.0, BlendMode::DstIn));
        content.push_effect(through, RenderId::new(2), 1);
        content.slot(node);
        content.pop_effect();
        content.pop_effect();
        writer.push(SceneOp::Publish {
            node: parts.filtered,
            content: Arc::new(content.finish()),
        });
    });
    let shape = shape.expect("the mask was slotted");
    let mut before = None;
    for (case, node, rect, color) in [
        ("the content", page.parts.icon, ICON, Color::BLUE),
        (
            "the mask",
            shape,
            Rect::from_ltrb(34.0, 20.0, 60.0, 60.0),
            Color::BLACK.with_alpha(128),
        ),
        (
            "the content under it",
            page.parts.icon,
            Rect::from_ltrb(-4.0, 0.0, 20.0, 12.0),
            Color::RED,
        ),
    ] {
        let [partial, whole] = page.partial_and_full(&renderer, case, |_, writer| {
            filled(writer, node, rect, color);
        });
        let stale = differing(&partial, &whole, 0);
        assert!(stale.is_empty(), "{case}: stale pixels at {stale:?}");
        if let Some(before) = before.replace(whole.clone()) {
            let changed = differing(&whole, &before, 0);
            assert!(!changed.is_empty(), "{case}: the change shows");
        }
    }
}
