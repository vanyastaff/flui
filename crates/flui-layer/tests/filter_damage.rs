//! What a patch damages of a foreground filter: the kernel its lengths draw under the maps above
//! them, and no more than its clips where nothing else bounds its output (ADR-0447 §5, §6).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{
    BoundaryContent, ClipRectLayer, Closure, ColorFilterLayer, ContentBuilder, ContentVersion,
    DamageRect, DamageRegion, EffectLayer, GroupComposite, ImageFilterLayer, Layer, OpacityLayer,
    SceneNodeId, SceneOwner, TransformLayer, read_closure,
};
use flui_painting::paint::{
    BlendMode, BlurKernel, Clip, ColorFilter, ColorMatrix, FilterLength, FragmentProgram,
    ImageFilter, TileMode,
};
use flui_painting::styling::Color;

use crate::scene_cull::address;
use crate::scene_damage::{SURFACE, chunk, covered, covering, place, publish, shown};

const BOX: Rect<f64> = Rect::from_ltrb(100.0, 100.0, 140.0, 120.0);

fn image(filter: ImageFilter) -> EffectLayer {
    EffectLayer::from(ImageFilterLayer::new(filter))
}

fn clip(rect: Rect<f64>) -> EffectLayer {
    EffectLayer::from(ClipRectLayer::new(rect, Clip::HardEdge))
}

fn tiled_blur(edges: TileMode) -> ImageFilter {
    let sigma = FilterLength::new(4.0);
    ImageFilter::blur_with_tile_mode(sigma, sigma, edges)
}

/// Pushes `effects`, outermost first, over a red `rect` of a new version, and pops them.
fn under(
    writer: &mut flui_layer::SceneWriter<'_>,
    content: &mut ContentBuilder,
    (owner, effects): (u32, &[EffectLayer]),
    rect: Rect<f64>,
) {
    let version = writer.next_content_version().expect("a version");
    for (ordinal, effect) in (0_u32..).zip(effects) {
        content.push_effect(effect.clone(), RenderId::new(owner as usize), ordinal);
    }
    content.chunk(chunk(owner, version, rect));
    for _ in effects {
        content.pop_effect();
    }
}

/// A boundary of `effects` over [`BOX`], slotted under `map` in the root's content, and a second one
/// of a bare `beside`.
fn scene(
    map: Matrix4,
    effects: &[EffectLayer],
    beside: Rect<f64>,
) -> (SceneOwner, [SceneNodeId; 2]) {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let nodes = [writer.mint_node(), writer.mint_node()];
    for (node, effects, rect) in [(nodes[0], effects, BOX), (nodes[1], &[][..], beside)] {
        let mut content = BoundaryContent::builder();
        under(&mut writer, &mut content, (1, effects), rect);
        writer.push(publish(node, content.finish()));
    }
    let mut top = BoundaryContent::builder();
    top.push_effect(
        EffectLayer::from(TransformLayer::at_rest(map)),
        RenderId::new(9),
        0,
    );
    top.slot(nodes[0]);
    top.pop_effect();
    top.slot(nodes[1]);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("two boundaries");
    (owner, nodes)
}

/// The damage of the boundary `node` painted again, with `effects` over `rect`.
fn repainted(
    owner: &mut SceneOwner,
    node: SceneNodeId,
    effects: &[EffectLayer],
    rect: Rect<f64>,
) -> DamageRegion {
    let mut writer = owner.writer();
    let mut content = BoundaryContent::builder();
    under(&mut writer, &mut content, (1, effects), rect);
    writer.push(publish(node, content.finish()));
    owner.apply(SURFACE).expect("a repaint");
    owner.patch_damage()
}

fn pixels(rect: Rect<f64>) -> DamageRect {
    covering(rect.left(), rect.top(), rect.right(), rect.bottom())
}

/// The box around the rects of `damage`.
fn bounds(damage: &[DamageRect]) -> DamageRect {
    damage
        .iter()
        .copied()
        .reduce(DamageRect::union)
        .expect("some damage")
}

/// The maps a boundary under them scales, turns and shears its filter by, each keeping what a
/// filter of [`BOX`] draws on the surface.
fn maps() -> [(&'static str, Matrix4); 8] {
    let at = |map: Matrix4| Matrix4::translation(300.0, 250.0, 0.0) * map * centred();
    let scaled = |x, y| at(Matrix4::scaling(x, y, 1.0));
    [
        ("a quarter", scaled(0.25, 0.25)),
        ("one", scaled(1.0, 1.0)),
        ("four", scaled(4.0, 4.0)),
        ("uneven", scaled(3.0, 0.5)),
        ("a turn", at(Matrix4::rotation_z(0.7))),
        (
            "a quarter turn",
            at(Matrix4::rotation_z(std::f64::consts::FRAC_PI_2)),
        ),
        ("a shear", at(Matrix4::skew_2d(0.6, 0.0))),
        (
            "a turned uneven scale",
            at(Matrix4::rotation_z(0.7) * Matrix4::scaling(3.0, 0.5, 1.0)),
        ),
    ]
}

/// Moves the centre of [`BOX`] to the origin.
fn centred() -> Matrix4 {
    Matrix4::translation(-120.0, -110.0, 0.0)
}

/// A walk of the rects at the edge of a boundary's bound comes to the boundary where its filter
/// shows, the reach the renderer's kernels have under the map above it less what a blur off the device's
/// axes reads past five sigma, which weighs under a level, though the bound it stores
/// knows no map above it; and steps over it past what that bound says there.
#[test]
fn a_stored_bound_covers_a_blur_under_any_map_above_it() {
    let blur = ImageFilter::blur_directional(FilterLength::new(6.0), FilterLength::new(2.0));
    let magnifier = ImageFilter::try_magnify(BOX.center(), 1.5).expect("a finite magnifier");
    for (filter_of, filter, blurred) in [
        ("a blur", blur.clone(), Some(([6.0, 2.0], 1.0))),
        (
            "a dilation",
            ImageFilter::dilate(FilterLength::new(5.0)),
            None,
        ),
        (
            "a blur, then a magnifier",
            ImageFilter::Compose(vec![blur.clone(), magnifier.clone()]),
            Some(([6.0, 2.0], 1.5)),
        ),
        (
            "a magnifier, then a blur",
            ImageFilter::Compose(vec![magnifier, blur]),
            Some(([6.0, 2.0], 1.5)),
        ),
    ] {
        for (map_of, map) in maps() {
            let layer = Layer::from(ImageFilterLayer::new(filter.clone()));
            let Closure::Bounded { writes, .. } =
                read_closure(&layer, &map, map.transform_rect(&BOX))
            else {
                panic!("{filter_of} under {map_of} has a bound");
            };
            let (owner, _) = scene(map, &[image(filter.clone())], BOX);
            // The slot the root's content holds under its transform.
            let slot = address(owner.current().root(), 1);
            let stepped_over = |rect| owner.current().subtree_cull(rect).missed(slot);
            let [across, down] = blurred.map_or([0.0; 2], |(sigma, enlarged)| {
                past_five_sigma(sigma, enlarged, &map)
            });
            for edge in along(writes.inflate(-1.0 - across, -1.0 - down)) {
                assert_eq!(
                    stepped_over(edge),
                    0,
                    "{filter_of} under {map_of}: it draws {writes:?}, and {edge:?} is left out"
                );
            }
            let reach = filter.local_reach().expect("a filter a length bounds");
            let [x, y] = reach.lengths();
            let grown = BOX.scale_from_center(reach.magnification()).inflate(x, y);
            // Past its device pixels, what a pixel of a turned box reaches and the rounding outward.
            let stored = map.transform_rect(&grown).expand(reach.pixels() + 4.0);
            for edge in along(stored) {
                assert_eq!(
                    stepped_over(edge),
                    1,
                    "{filter_of} under {map_of}: its bound ends at {stored:?}, before {edge:?}"
                );
            }
        }
    }
}

/// How far along each device axis a blur of `sigma` under `map` reads past five sigma and a pixel,
/// where no axis holds its kernel, in a chain with a magnifier that draws `enlarged` times larger.
fn past_five_sigma(sigma: [f64; 2], enlarged: f64, map: &Matrix4) -> [f64; 2] {
    let drawn = ImageFilter::device_sigma(sigma.map(FilterLength::new), map);
    let kernel = BlurKernel::of(drawn);
    if kernel.line().is_none() {
        return [0.0; 2];
    }
    [0, 1].map(|axis| {
        let shown = ImageFilter::BLUR_REACH_PER_SIGMA * drawn.lengths()[axis];
        enlarged * (kernel.reach()[axis] - shown) - 1.0
    })
}

/// The four strips a pixel wide just outside the sides of `rect`.
fn along(rect: Rect<f64>) -> [Rect<f64>; 4] {
    let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    [
        Rect::from_ltrb(left - 1.0, top, left, bottom),
        Rect::from_ltrb(right, top, right + 1.0, bottom),
        Rect::from_ltrb(left, top - 1.0, right, top),
        Rect::from_ltrb(left, bottom, right, bottom + 1.0),
    ]
}

/// A program draws over the device box around its input (ADR-0467 §2), which under a turn holds
/// pixels the box of its input does not: a clip in the content that misses the input keeps what the
/// program draws in it.
#[test]
fn a_clip_that_misses_a_programs_input_keeps_what_it_draws_under_a_turn() {
    let program = FragmentProgram::try_new(
        "still",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0); }",
        0,
    )
    .expect("a valid program");
    let filter = ImageFilter::try_program(program.shader(), 0.0, 0.0).expect("no reach");
    let map = Matrix4::translation(300.0, 250.0, 0.0)
        * Matrix4::rotation_z(std::f64::consts::FRAC_PI_4)
        * centred();
    // Beside the box's right edge, inside the upright box around it once turned.
    let shut = Rect::from_ltrb(142.0, 100.0, 146.0, 104.0);
    let drawn = map.transform_rect(&BOX);
    let seen = map.transform_rect(&shut).intersect(&drawn);
    assert!(
        seen.is_some_and(|seen| seen.width() > 1.0 && seen.height() > 1.0),
        "the clip shows some of the box around the turned input"
    );
    let (mut owner, [filtered, _]) = scene(map, &[clip(shut), image(filter)], BOX);
    let mut writer = owner.writer();
    writer.push(place(filtered, 0.0, 0.25));
    owner.apply(SURFACE).expect("the boundary moves");
    let damage = shown(owner.patch_damage());
    assert!(
        covered(&damage, pixels(map.transform_rect(&shut))),
        "{damage:?}"
    );
}

/// A blur whose tile mode is not `Decal` draws everywhere its clips allow, and so does an effect that
/// colours transparent pixels: the damage of a move, and of a repaint, is the clip at each placement.
#[test]
fn a_tiled_blurs_footprint_is_what_its_clips_allow() {
    let shut = Rect::from_ltrb(50.0, 60.0, 250.0, 300.0);
    for effect in filling() {
        let effects = [clip(shut), effect.clone()];
        let (mut owner, [filled, _]) = scene(Matrix4::IDENTITY, &effects, BOX);
        let damage = repainted(&mut owner, filled, &effects, BOX);
        assert_eq!(shown(damage), [pixels(shut)], "{effect:?} repaints");
        let mut writer = owner.writer();
        writer.push(place(filled, 400.0, 100.0));
        owner.apply(SURFACE).expect("the boundary moves");
        let damage = shown(owner.patch_damage());
        for placed in [shut, shut.translate_offset(Offset::new(400.0, 100.0))] {
            assert!(covered(&damage, pixels(placed)), "{effect:?}: {damage:?}");
        }
        assert_eq!(
            bounds(&damage),
            covering(50.0, 60.0, 650.0, 400.0),
            "{effect:?}: no more than the two clips and what lies between"
        );
    }
}

/// The effects whose output only a clip bounds.
fn filling() -> Vec<EffectLayer> {
    let mut opaque = *ColorMatrix::identity().values();
    opaque[19] = 0.2;
    let tint = ColorFilter::Mode {
        color: Color::BLUE,
        blend_mode: BlendMode::Src,
    };
    let mut filling = vec![
        EffectLayer::from(ColorFilterLayer::new(tint)),
        image(ImageFilter::Matrix(ColorMatrix::new(opaque))),
        EffectLayer::from(OpacityLayer::group(
            GroupComposite::new(1.0, BlendMode::DstIn),
            Offset::ZERO,
        )),
        image(ImageFilter::Compose(vec![
            ImageFilter::blur(FilterLength::new(2.0)),
            ImageFilter::Matrix(ColorMatrix::new(opaque)),
        ])),
    ];
    filling.extend(
        [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror].map(|edges| image(tiled_blur(edges))),
    );
    filling
}

/// A repaint beside `effect` under a clip damages the pixels it draws alone.
fn a_repaint_beside_stays_its_own(effects: &[EffectLayer]) {
    let shut = Rect::from_ltrb(50.0, 60.0, 250.0, 300.0);
    let beside = Rect::from_ltrb(400.0, 400.0, 420.0, 410.0);
    for effect in effects {
        let (mut owner, [_, plain]) =
            scene(Matrix4::IDENTITY, &[clip(shut), effect.clone()], beside);
        let damage = repainted(&mut owner, plain, &[], beside);
        assert_eq!(shown(damage), [pixels(beside)], "{effect:?}");
    }
}

/// One tinted icon does not make every partial frame of the window a full one.
#[test]
fn damage_beside_a_clipped_tint_stays_partial() {
    a_repaint_beside_stays_its_own(&filling()[..3]);
    // Nor does one under no clip: outside the damage a tint writes nothing. Nor over some of what a
    // tint takes, since each pixel it draws comes from its own.
    let apart = Rect::from_ltrb(400.0, 400.0, 420.0, 410.0);
    let over = Rect::from_ltrb(130.0, 110.0, 150.0, 130.0);
    for effect in &filling()[..3] {
        for beside in [apart, over] {
            let (mut owner, [_, plain]) =
                scene(Matrix4::IDENTITY, std::slice::from_ref(effect), beside);
            let damage = repainted(&mut owner, plain, &[], beside);
            assert_eq!(shown(damage), [pixels(beside)], "{effect:?} under no clip");
        }
    }
}

/// Nor does a blur that smears or tiles its input across its clip.
#[test]
fn damage_beside_a_clipped_tiled_blur_stays_partial() {
    a_repaint_beside_stays_its_own(&filling()[3..]);
}

/// Each pixel a tiled blur draws may read any of its input, so damage that meets its clip takes the
/// whole of it; under no clip that is the surface.
#[test]
fn damage_that_meets_a_tiled_blur_takes_its_clips() {
    let shut = Rect::from_ltrb(50.0, 60.0, 250.0, 300.0);
    let across = Rect::from_ltrb(240.0, 290.0, 270.0, 310.0);
    let bounded = image(ImageFilter::blur(FilterLength::new(4.0)));
    for edges in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
        let blur = image(tiled_blur(edges));
        // Over a blur with a bound of its own, which reads what the damage meets, the clip still
        // bounds the tiled one.
        for effects in [
            vec![clip(shut), blur.clone()],
            vec![clip(shut), blur.clone(), bounded.clone()],
        ] {
            let (mut owner, [_, plain]) = scene(Matrix4::IDENTITY, &effects, across);
            let damage = shown(repainted(&mut owner, plain, &[], across));
            assert!(covered(&damage, pixels(shut)), "{effects:?}: {damage:?}");
            assert_eq!(
                bounds(&damage),
                covering(50.0, 60.0, 270.0, 310.0),
                "{effects:?}"
            );
        }
        let (mut owner, [_, plain]) = scene(Matrix4::IDENTITY, &[blur], across);
        assert!(
            matches!(
                repainted(&mut owner, plain, &[], across),
                DamageRegion::Full(_)
            ),
            "{edges:?} under no clip"
        );
    }
    // A blur with a bound takes what it reads, wherever its clip ends.
    let (mut owner, [_, plain]) = scene(Matrix4::IDENTITY, &[clip(shut), bounded], across);
    let damage = shown(repainted(&mut owner, plain, &[], across));
    assert_eq!(damage, [pixels(across)], "a blur whose halo is not met");
}

/// A mask multiplies its content inside its clip, so a repaint of the content damages what the
/// content draws there and one of the mask the clip: neither takes a pixel past the box.
#[test]
fn a_repaint_inside_a_mask_damages_the_masks_box_alone() {
    let within = Rect::from_ltrb(50.0, 60.0, 250.0, 300.0);
    // Past the box on the left.
    let content = Rect::from_ltrb(20.0, 100.0, 90.0, 140.0);
    let shape = Rect::from_ltrb(60.0, 80.0, 120.0, 200.0);
    let group = |composite| EffectLayer::from(OpacityLayer::group(composite, Offset::ZERO));
    let mask = [
        clip(within),
        group(GroupComposite::IDENTITY.isolated()),
        group(GroupComposite::new(1.0, BlendMode::DstIn)),
    ];
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let [masked, drawn, shaping] = std::array::from_fn(|_| writer.mint_node());
    let content_of = |writer: &mut flui_layer::SceneWriter<'_>, node, rect| {
        let mut content = BoundaryContent::builder();
        under(writer, &mut content, (2, &[]), rect);
        writer.push(publish(node, content.finish()));
    };
    content_of(&mut writer, drawn, content);
    content_of(&mut writer, shaping, shape);
    let mut picture = BoundaryContent::builder();
    for (ordinal, effect) in (0_u32..).zip(&mask) {
        if ordinal == 2 {
            picture.slot(drawn);
        }
        picture.push_effect(effect.clone(), RenderId::new(1), ordinal);
    }
    picture.slot(shaping);
    for _ in &mask {
        picture.pop_effect();
    }
    writer.push(publish(masked, picture.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(masked);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a mask");

    for (node, rect, damaged) in [
        (drawn, content, Rect::from_ltrb(50.0, 100.0, 90.0, 140.0)),
        (shaping, shape, within),
    ] {
        content_of(&mut owner.writer(), node, rect);
        owner.apply(SURFACE).expect("a repaint");
        let damage = shown(owner.patch_damage());
        assert_eq!(bounds(&damage), pixels(damaged), "{rect:?}: {damage:?}");
    }
}

/// A chunk that changes under a filter that leaves every pixel as it was damages its own place, as
/// under no filter; under a blur, which draws a group, all of the group's content.
#[test]
fn a_filter_that_changes_nothing_widens_no_damage() {
    let far = Rect::from_ltrb(500.0, 400.0, 540.0, 420.0);
    let show = |owner: &mut SceneOwner, filter: &ImageFilter, still: ContentVersion, rect| {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let changed = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.push_effect(image(filter.clone()), RenderId::new(1), 0);
        content.chunk(chunk(2, still, far));
        content.chunk(chunk(3, changed, rect));
        content.pop_effect();
        writer.push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("a repaint");
        shown(owner.patch_damage())
    };
    let nothing = FilterLength::ZERO;
    for (name, filter, own) in [
        ("a blur of nothing", ImageFilter::blur(nothing), true),
        ("a dilation of nothing", ImageFilter::dilate(nothing), true),
        ("a blur", ImageFilter::blur(FilterLength::new(2.0)), false),
    ] {
        let mut owner = SceneOwner::new();
        let still = owner.writer().next_content_version().expect("a version");
        let _ = show(&mut owner, &filter, still, BOX);
        let damage = show(&mut owner, &filter, still, BOX);
        assert_eq!(bounds(&damage) == pixels(BOX), own, "{name}: {damage:?}");
        assert_eq!(covered(&damage, pixels(far)), !own, "{name}: {damage:?}");
    }
}
