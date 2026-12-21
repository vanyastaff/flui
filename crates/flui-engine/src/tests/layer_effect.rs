//! Public capture witnesses for target-aware layer traversal.

use crate::headless::HeadlessRenderer;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{
    BackdropFilterLayer, BackdropGroupKey, FollowerLayer, Layer, LayerLink, LayerTree, LeaderLayer,
    OffsetLayer, OpacityLayer, PictureLayer, ShaderMaskLayer, TransformLayer,
};
use flui_painting::{
    Canvas,
    paint::BlendMode,
    paint::Paint,
    paint::Shader,
    paint::{ImageFilter, TileMode},
    styling::Color,
};

mod backdrop_chain;
mod backdrop_rotation;
mod backdrop_transform;
mod radial_circles;
mod reflected_shapes;

const SIDE: u32 = 64;
fn picture(rect: Rect<f64>, color: Color) -> Layer {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color).with_anti_alias(false));
    Layer::from(PictureLayer::new(canvas.finish()))
}
fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}
fn expect_pixel(bytes: &[u8], at: (u32, u32), expected: [u8; 4]) {
    let actual = pixel(bytes, at.0, at.1);
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(&a, b)| a.abs_diff(b) <= 2),
        "{at:?}: {actual:?} versus {expected:?}"
    );
}
fn capture(renderer: &HeadlessRenderer, tree: &LayerTree) -> Vec<u8> {
    renderer
        .render_layer_tree(tree, (SIDE, SIDE))
        .expect("public layer capture")
}
// Named diagnostics complement the pixel oracles without replacing them.
fn dump_named(name: &str, rgba: &[u8]) {
    #[cfg(feature = "testing")]
    crate::tests::readback_dump::dump_rgba_png(name, SIDE, SIDE, rgba);
    #[cfg(not(feature = "testing"))]
    let _ = (name, rgba);
}

fn mask_modes_and_tail(renderer: &HeadlessRenderer) {
    for (mode, shader, child, expected) in [
        (
            BlendMode::DstIn,
            Color::rgba(255, 255, 255, 128),
            true,
            [255, 127, 127, 255],
        ),
        (BlendMode::Src, Color::BLUE, false, [0, 0, 255, 255]),
        (BlendMode::Clear, Color::WHITE, true, [255; 4]),
    ] {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        let masked = tree.push_child(
            tree.root(),
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(shader),
                mode,
                Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
            )),
        );
        if child {
            tree.push_child(
                masked,
                picture(Rect::from_xywh(8.0, 8.0, 32.0, 32.0), Color::RED),
            );
        }
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(48.0, 48.0, 8.0, 8.0), Color::GREEN),
        );
        let bytes = capture(renderer, &tree);
        expect_pixel(&bytes, (16, 16), expected);
        expect_pixel(&bytes, (4, 4), [255; 4]);
        expect_pixel(&bytes, (51, 51), [0, 255, 0, 255]);
    }
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let outer = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::WHITE),
            BlendMode::DstIn,
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
        )),
    );
    let inner = tree.push_child(
        outer,
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::TRANSPARENT),
            BlendMode::DstIn,
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
        )),
    );
    tree.push_child(
        inner,
        picture(Rect::from_xywh(8.0, 8.0, 32.0, 32.0), Color::RED),
    );
    expect_pixel(&capture(renderer, &tree), (16, 16), [255; 4]);
}
fn followers_resolve_and_hide(renderer: &HeadlessRenderer) {
    for linked in [true, false] {
        let link = LayerLink::new();
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        if linked {
            let branch = tree.push_child(
                tree.root(),
                Layer::from(OffsetLayer::new(Offset::new(40.0, 4.0))),
            );
            tree.push_child(
                branch,
                Layer::from(LeaderLayer::with_offset(
                    link,
                    Size::new(8.0, 8.0),
                    Offset::new(2.0, 2.0),
                )),
            );
        }
        let branch = tree.push_child(
            tree.root(),
            Layer::from(OffsetLayer::new(Offset::new(4.0, 40.0))),
        );
        let follower = tree.push_child(
            branch,
            Layer::from(
                FollowerLayer::new(link)
                    .with_size(Size::new(8.0, 8.0))
                    .with_show_when_unlinked(false),
            ),
        );
        tree.push_child(
            follower,
            picture(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED),
        );
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(52.0, 52.0, 8.0, 8.0), Color::GREEN),
        );
        let bytes = capture(renderer, &tree);
        expect_pixel(
            &bytes,
            (44, 8),
            if linked { [255, 0, 0, 255] } else { [255; 4] },
        );
        expect_pixel(&bytes, (6, 42), [255; 4]);
        expect_pixel(&bytes, (55, 55), [0, 255, 0, 255]);
    }
}
/// A leader under a scale of 2 at (8, 8) sits at (16, 16) on screen, and its
/// follower's 8x8 content is drawn 16x16 there. A translation-only follower
/// would cover (8, 8)-(16, 16) instead.
fn followers_take_the_leaders_scale(renderer: &HeadlessRenderer) {
    let link = LayerLink::new();
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let scaled = tree.push_child(
        tree.root(),
        Layer::from(TransformLayer::at_rest(Matrix4::scaling(2.0, 2.0, 1.0))),
    );
    tree.push_child(
        scaled,
        Layer::from(LeaderLayer::with_offset(
            link,
            Size::new(8.0, 8.0),
            Offset::new(8.0, 8.0),
        )),
    );
    let follower = tree.push_child(
        tree.root(),
        Layer::from(FollowerLayer::new(link).with_size(Size::new(8.0, 8.0))),
    );
    tree.push_child(
        follower,
        picture(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED),
    );
    let bytes = capture(renderer, &tree);
    expect_pixel(&bytes, (18, 18), [255, 0, 0, 255]);
    expect_pixel(&bytes, (29, 29), [255, 0, 0, 255]);
    expect_pixel(&bytes, (10, 10), [255; 4]);
}
/// A follower under a scale of 7 undoes it: its 8x8 content lands on the
/// unscaled leader at (14, 14) at its own size. The resolved transform must
/// keep the affine shape the painter admits, which a general inverse of a
/// scale of 7 does not.
fn followers_under_a_scaled_parent_paint(renderer: &HeadlessRenderer) {
    let link = LayerLink::new();
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(
        tree.root(),
        Layer::from(LeaderLayer::with_offset(
            link,
            Size::new(8.0, 8.0),
            Offset::new(14.0, 14.0),
        )),
    );
    let scaled = tree.push_child(
        tree.root(),
        Layer::from(TransformLayer::at_rest(Matrix4::scaling(7.0, 7.0, 1.0))),
    );
    let follower = tree.push_child(
        scaled,
        Layer::from(FollowerLayer::new(link).with_size(Size::new(8.0, 8.0))),
    );
    tree.push_child(
        follower,
        picture(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED),
    );
    let bytes = capture(renderer, &tree);
    expect_pixel(&bytes, (18, 18), [255, 0, 0, 255]);
    expect_pixel(&bytes, (10, 10), [255; 4]);
    expect_pixel(&bytes, (26, 26), [255; 4]);
}
fn nested_backdrop_reads_child_and_keeps_tail(renderer: &HeadlessRenderer) {
    let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN));
    let group = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::WHITE),
            BlendMode::DstIn,
            Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
        )),
    );
    tree.push_child(
        group,
        picture(Rect::from_xywh(8.0, 8.0, 24.0, 48.0), Color::BLACK),
    );
    tree.push_child(
        group,
        picture(Rect::from_xywh(32.0, 8.0, 24.0, 48.0), Color::WHITE),
    );
    tree.push_child(
        group,
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur(3.0),
            BlendMode::SrcOver,
            Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
        )),
    );
    tree.push_child(
        group,
        picture(Rect::from_xywh(12.0, 12.0, 6.0, 6.0), Color::RED),
    );
    let bytes = capture(renderer, &tree);
    let fringe = pixel(&bytes, 31, 32);
    assert!(
        fringe[0] > 15
            && fringe[0] < 240
            && fringe[0].abs_diff(fringe[1]) <= 2
            && fringe[0].abs_diff(fringe[2]) <= 2,
        "isolated black/white backdrop produces gray, got {fringe:?}"
    );
    expect_pixel(&bytes, (14, 14), [255, 0, 0, 255]);
    expect_pixel(&bytes, (4, 32), [0, 255, 0, 255]);
}
fn anisotropic_backdrop_halo(renderer: &HeadlessRenderer) {
    for (sigma_x, sigma_y, halo, unchanged) in [
        (4.0, 0.0, (25, 31), (31, 25)),
        (0.0, 4.0, (31, 25), (25, 31)),
    ] {
        let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLACK));
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(30.0, 30.0, 4.0, 4.0), Color::WHITE),
        );
        tree.push_child(
            tree.root(),
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur_directional(sigma_x, sigma_y),
                BlendMode::SrcOver,
                Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
            )),
        );
        let bytes = capture(renderer, &tree);
        let blurred = pixel(&bytes, halo.0, halo.1);
        assert!(
            blurred[0] > 5,
            "directional halo missing for ({sigma_x},{sigma_y}): {blurred:?}"
        );
        expect_pixel(&bytes, unchanged, [0, 0, 0, 255]);
    }
    // A transparent child target has its white strip at attachment x=0. Its first four columns
    // are white. Src replaces that original paint with the blur, making the
    // missing samples beyond the attachment edge observable rather than hidden
    // behind the original opaque paint by SrcOver.
    let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLACK));
    let child = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::WHITE),
            BlendMode::DstIn,
            Rect::from_xywh(0.0, 8.0, 48.0, 48.0),
        )),
    );
    tree.push_child(
        child,
        picture(Rect::from_xywh(0.0, 8.0, 4.0, 48.0), Color::WHITE),
    );
    tree.push_child(
        child,
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur_directional(4.0, 0.0),
            BlendMode::Src,
            Rect::from_xywh(0.0, 8.0, 48.0, 48.0),
        )),
    );
    let bytes = capture(renderer, &tree);
    // The shipped Gaussian weighs its taps by the kernel sigma and is
    // normalized over `kernel_radius` integer taps. At the first texel only
    // offsets 0..3 read white; negative offsets read transparent decal.
    // Clamping would also count every negative tap.
    let kernel_sigma = ImageFilter::blur_kernel_sigma(4.0);
    let weight = |i: i32| (-0.5 * f64::from(i * i) / (kernel_sigma * kernel_sigma)).exp();
    let radius = i32::try_from(crate::record::effects::kernel_radius(4.0)).expect("a small radius");
    let total: f64 = (-radius..=radius).map(weight).sum();
    let included: f64 = (0..=3).map(weight).sum();
    let expected = (255.0 * included / total).round() as u8;
    expect_pixel(&bytes, (0, 32), [expected, expected, expected, 255]);
    expect_pixel(&bytes, (52, 32), [0, 0, 0, 255]);
}

fn rotated_nonconstant_mask_shaders(renderer: &HeadlessRenderer) {
    let colors = vec![Color::RED, Color::BLUE];
    for shader in [
        Shader::RadialGradient {
            center: Offset::new(20.0, 24.0),
            radius: 32.0,
            colors: colors.clone(),
            stops: None,
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        Shader::SweepGradient {
            center: Offset::new(24.0, 24.0),
            colors,
            stops: None,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
        },
    ] {
        let build = |matrix| {
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(matrix)));
            let masked = tree.push_child(
                tree.root(),
                Layer::from(ShaderMaskLayer::new(
                    shader.clone(),
                    BlendMode::Src,
                    Rect::from_xywh(8.0, 8.0, 48.0, 48.0),
                )),
            );
            tree.push_child(
                masked,
                picture(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), Color::WHITE),
            );
            tree
        };
        let original = capture(renderer, &build(Matrix4::IDENTITY));
        let matrix =
            Matrix4::translation(64.0, 0.0, 0.0) * Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
        let rotated = capture(renderer, &build(matrix));
        assert_ne!(
            pixel(&original, 16, 20),
            pixel(&original, 40, 36),
            "nonconstant shader witness"
        );
        for (x, y) in [(16, 20), (40, 36), (24, 40)] {
            expect_pixel(&rotated, (x, y), pixel(&original, y, 63 - x));
        }
    }
}

fn fractional_dpr_clip_and_mask(renderer: &HeadlessRenderer) {
    for dpr in [1.0, 1.5, 2.0] {
        let matrix = Matrix4::scaling(dpr, dpr, 1.0) * Matrix4::translation(0.25, 0.5, 0.0);
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(matrix)));
        let clip = tree.push_child(
            tree.root(),
            Layer::from(flui_layer::ClipRectLayer::hard_edge(Rect::from_xywh(
                8.25, 8.25, 16.0, 16.0,
            ))),
        );
        let mask = tree.push_child(
            clip,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::rgba(255, 255, 255, 128)),
                BlendMode::DstIn,
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            )),
        );
        tree.push_child(
            mask,
            picture(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), Color::BLUE),
        );
        let bytes = capture(renderer, &tree);
        expect_pixel(
            &bytes,
            ((16.5 * dpr) as u32, (16.5 * dpr) as u32),
            [127, 127, 255, 255],
        );
        expect_pixel(&bytes, ((4.5 * dpr) as u32, (16.5 * dpr) as u32), [255; 4]);
        expect_pixel(&bytes, ((28.5 * dpr) as u32, (16.5 * dpr) as u32), [255; 4]);
    }
}
fn partial_mask_matches_public_capture(renderer: &HeadlessRenderer) {
    use crate::frame::damage::FramePlan;
    let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN));
    let mask = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::rgba(255, 255, 255, 128)),
            BlendMode::DstIn,
            Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        )),
    );
    tree.push_child(
        mask,
        picture(Rect::from_xywh(16.0, 16.0, 32.0, 32.0), Color::RED),
    );
    let full = capture(renderer, &tree);
    let scene = flui_layer::Scene::new(tree);
    let mut retained = renderer
        .retained_capture((SIDE, SIDE))
        .expect("retained capture");
    retained.mark_full_repaint();
    retained.render_scene(&scene).expect("direct first frame");
    retained.mark_dirty(Rect::from_xywh(0.0, 0.0, 1.0, 1.0));
    retained.render_scene(&scene).expect("seed retained target");
    assert_eq!(retained.last_plan(), Some(FramePlan::RetainedFull));
    let before = retained.read_rgba().expect("seed readback");
    retained.mark_dirty(Rect::from_xywh(20.0, 20.0, 4.0, 4.0));
    retained.render_scene(&scene).expect("partial mask replay");
    assert!(matches!(
        retained.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    let partial = retained.read_rgba().expect("partial readback");
    expect_pixel(&partial, (40, 40), pixel(&before, 40, 40));
    assert!(
        partial.iter().zip(&full).all(|(&a, &b)| a.abs_diff(b) <= 2),
        "retained partial equals public full capture"
    );
}

fn nested_mask_failure_recovers(renderer: &HeadlessRenderer) {
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let mask = tree.push_child(
        tree.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::solid(Color::WHITE),
            BlendMode::DstIn,
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
        )),
    );
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        flui_painting::paint::TextureId::new(99999),
        Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
        None,
        flui_painting::paint::FilterQuality::None,
        1.0,
    );
    tree.push_child(mask, Layer::from(PictureLayer::new(canvas.finish())));
    tree.push_child(
        tree.root(),
        picture(Rect::from_xywh(40.0, 40.0, 16.0, 16.0), Color::GREEN),
    );
    // The missing texture is the masked list's own fault: the list is left
    // out, the mask composites nothing, and the sibling after the mask draws
    // (ADR-0463 §1).
    let frame = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("a masked list that faults leaves the frame drawn");
    expect_pixel(&frame, (16, 16), [255; 4]);
    expect_pixel(&frame, (48, 48), [0, 255, 0, 255]);
    let next = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN));
    expect_pixel(&capture(renderer, &next), (16, 16), [0, 255, 0, 255]);
}

fn backdrop_dpr_and_offset_preserve_pixels(renderer: &HeadlessRenderer) {
    let build = |device_space: bool| {
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(if device_space {
            Matrix4::IDENTITY
        } else {
            Matrix4::scaling(2.0, 2.0, 1.0) * Matrix4::translation(3.0, 5.0, 0.0)
        })));
        // Root black covers the frame independently of the transformed subgroup.
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(-64.0, -64.0, 128.0, 128.0), Color::BLACK),
        );
        tree.push_child(
            tree.root(),
            picture(
                if device_space {
                    Rect::from_xywh(34.0, 38.0, 4.0, 4.0)
                } else {
                    Rect::from_xywh(14.0, 14.0, 2.0, 2.0)
                },
                Color::WHITE,
            ),
        );
        tree.push_child(
            tree.root(),
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(if device_space { 4.0 } else { 2.0 }),
                BlendMode::SrcOver,
                if device_space {
                    Rect::from_xywh(22.0, 26.0, 32.0, 32.0)
                } else {
                    Rect::from_xywh(8.0, 8.0, 16.0, 16.0)
                },
            )),
        );
        tree
    };
    let actual = capture(renderer, &build(false));
    let expected = capture(renderer, &build(true));
    assert!(
        pixel(&actual, 30, 39)[0] > 2,
        "DPR blur produces a physical halo"
    );
    assert!(
        actual
            .iter()
            .zip(&expected)
            .all(|(&a, &b)| a.abs_diff(b) <= 2),
        "DPR2 plus offset matches independently baked device geometry and sigma"
    );
}
fn competing_effect_errors_and_limits_recover(renderer: &HeadlessRenderer) {
    let valid = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN));
    let linear = |tile_mode, colors, stops| {
        Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(8.0, 0.0),
            colors,
            stops,
            tile_mode,
        )
    };
    let radial = |focal, focal_radius| {
        Shader::radial_gradient(
            Offset::new(4.0, 4.0),
            4.0,
            vec![Color::RED, Color::BLUE],
            None,
            TileMode::Clamp,
            focal,
            focal_radius,
        )
    };
    let cases = [
        ("non-finite backdrop sigma", None),
        (
            "image mask",
            Some(Shader::Image(flui_painting::paint::ImageShader::new(
                TileMode::Clamp,
                TileMode::Clamp,
            ))),
        ),
        (
            "coincident focal radial mask",
            Some(radial(Some(Offset::new(4.0, 4.0)), Some(4.0))),
        ),
        ("negative focal radius mask", Some(radial(None, Some(-1.0)))),
        (
            "NaN radial center",
            Some(Shader::radial_gradient(
                Offset::new(f64::NAN, 4.0),
                4.0,
                vec![Color::RED, Color::BLUE],
                None,
                TileMode::Clamp,
                None,
                None,
            )),
        ),
        (
            "unrepresentable radial radius",
            Some(Shader::radial_gradient(
                Offset::new(4.0, 4.0),
                1e100,
                vec![Color::RED, Color::BLUE],
                None,
                TileMode::Clamp,
                None,
                None,
            )),
        ),
        (
            "empty gradient mask",
            Some(linear(TileMode::Clamp, vec![], None)),
        ),
        (
            "nonfinite mask stops",
            Some(linear(
                TileMode::Clamp,
                vec![Color::RED, Color::BLUE],
                Some(vec![0.0, f64::NAN]),
            )),
        ),
        (
            "decreasing mask stops",
            Some(linear(
                TileMode::Clamp,
                vec![Color::RED, Color::BLUE],
                Some(vec![1.0, 0.0]),
            )),
        ),
        // A fill refuses these as well: the mask admits by the fill's rule.
        (
            "mask stops other than one per colour",
            Some(linear(
                TileMode::Clamp,
                vec![Color::RED, Color::RED],
                Some(vec![0.0]),
            )),
        ),
        (
            "sweep span that collapses in f32",
            Some(Shader::sweep_gradient(
                Offset::new(4.0, 4.0),
                vec![Color::RED, Color::BLUE],
                None,
                TileMode::Clamp,
                3.0,
                3.0 + 1e-8,
            )),
        ),
    ];
    for (case, shader) in cases {
        let shader_error = shader.is_some();
        for missing_first in [false, true] {
            let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
            let mut canvas = Canvas::new();
            canvas.draw_texture(
                flui_painting::paint::TextureId::new(99999),
                Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
                None,
                flui_painting::paint::FilterQuality::None,
                1.0,
            );
            let missing = Layer::from(PictureLayer::new(canvas.finish()));
            let unsupported = if let Some(shader) = &shader {
                Layer::from(ShaderMaskLayer::new(
                    shader.clone(),
                    BlendMode::DstIn,
                    Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
                ))
            } else {
                // Every image filter runs as a backdrop (ADR-0468); one whose
                // length is not finite stays refused.
                Layer::from(BackdropFilterLayer::new(
                    ImageFilter::blur(f64::NAN),
                    BlendMode::SrcOver,
                    Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
                ))
            };
            let pair = if missing_first {
                [missing, unsupported]
            } else {
                [unsupported, missing]
            };
            for layer in pair {
                tree.push_child(tree.root(), layer);
            }
            // The missing texture and the refused backdrop are their layers'
            // own faults, left out in either order; a mask shader the engine
            // cannot lower is the frame's (ADR-0463 §2), whichever came first.
            let result = renderer.render_layer_tree(&tree, (SIDE, SIDE));
            if shader_error {
                assert!(
                    matches!(result, Err(crate::Error::UnsupportedMaskShader)),
                    "the mask fails the frame, case={case}, missing_first={missing_first}: {:?}",
                    result.as_ref().map(Vec::len)
                );
            } else {
                let frame = result.unwrap_or_else(|error| {
                    panic!("both layers are left out, missing_first={missing_first}: {error:?}")
                });
                expect_pixel(&frame, (12, 12), [255; 4]);
            }
            expect_pixel(&capture(renderer, &valid), (16, 16), [0, 255, 0, 255]);
        }
    }
    // Existing normalization remains usable: one-color gradients,
    // clamp-normalized duplicates and zero focal radius.
    for shader in [
        linear(TileMode::Clamp, vec![Color::RED], None),
        linear(
            TileMode::Clamp,
            vec![Color::RED; 3],
            Some(vec![-2.0, -1.0, 2.0]),
        ),
        Shader::radial_gradient(
            Offset::new(12.0, 12.0),
            4.0,
            vec![Color::RED],
            None,
            TileMode::Clamp,
            None,
            Some(0.0),
        ),
    ] {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        tree.push_child(
            tree.root(),
            Layer::from(ShaderMaskLayer::new(
                shader,
                BlendMode::Src,
                Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
            )),
        );
        expect_pixel(&capture(renderer, &tree), (12, 12), [255, 0, 0, 255]);
    }
    // Non-constant Repeat, Mirror, and focal radial ShaderMaskLayers match direct paint.
    for shader in [
        Shader::linear_gradient(
            Offset::new(8.0, 8.0),
            Offset::new(12.0, 8.0),
            vec![Color::RED, Color::GREEN, Color::BLUE],
            None,
            TileMode::Repeat,
        ),
        Shader::sweep_gradient(
            Offset::new(16.0, 16.0),
            vec![Color::RED, Color::GREEN, Color::BLUE],
            None,
            TileMode::Mirror,
            0.0,
            std::f64::consts::FRAC_PI_2,
        ),
        Shader::radial_gradient(
            Offset::new(16.0, 16.0),
            8.0,
            vec![Color::RED, Color::GREEN, Color::BLUE],
            None,
            TileMode::Clamp,
            Some(Offset::new(13.0, 16.0)),
            Some(1.0),
        ),
    ] {
        let mask_rect = Rect::from_xywh(8.0, 8.0, 16.0, 16.0);
        let mut masked = LayerTree::new(Layer::from(OffsetLayer::zero()));
        masked.push_child(
            masked.root(),
            Layer::from(ShaderMaskLayer::new(
                shader.clone(),
                BlendMode::Src,
                mask_rect,
            )),
        );
        let mut direct = LayerTree::new(Layer::from(OffsetLayer::zero()));
        let mut cv = Canvas::new();
        cv.draw_rect(
            mask_rect,
            &Paint::fill(Color::WHITE)
                .with_anti_alias(false)
                .with_shader(shader),
        );
        direct.push_child(direct.root(), Layer::from(PictureLayer::new(cv.finish())));
        let actual = capture(renderer, &masked);
        let expected = capture(renderer, &direct);
        // Sample (22, 18) rather than (21, 18) for the non-constant witness:
        // x = 21.5 is 9.5 + 3 * 4.0, an exact integer period of the 8..12 Repeat ramp.
        assert_ne!(
            pixel(&expected, 9, 12),
            pixel(&expected, 22, 18),
            "non-constant multi-stop shader mask witness"
        );
        for at in [(9, 12), (15, 16), (21, 18), (22, 18)] {
            expect_pixel(&actual, at, pixel(&expected, at.0, at.1));
        }
    }
    let mut enormous = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::scaling(
        1e40, 1e40, 1.0,
    ))));
    enormous.push_child(
        enormous.root(),
        Layer::from(ShaderMaskLayer::new(
            Shader::linear_gradient(
                Offset::ZERO,
                Offset::new(4e-39, 0.0),
                vec![Color::RED, Color::BLUE],
                None,
                TileMode::Clamp,
            ),
            BlendMode::Src,
            Rect::from_xywh(0.0, 0.0, 4e-39, 4e-39),
        )),
    );
    // The mask's gradient is packed when the mask closes, after its subtree
    // recorded: an error raised there stays the frame's (ADR-0463 §2).
    assert!(
        matches!(
            renderer.render_layer_tree(&enormous, (SIDE, SIDE)),
            Err(crate::Error::InvalidGeometry(
                crate::GeometryError::Unrepresentable { .. }
            ))
        ),
        "finite device bounds do not admit an infinite packed gradient transform"
    );
    expect_pixel(&capture(renderer, &valid), (16, 16), [0, 255, 0, 255]);
    let mut deep = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let mut parent = deep.root();
    for _ in 0..65 {
        parent = deep.push_child(
            parent,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::WHITE),
                BlendMode::DstIn,
                Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
            )),
        );
    }
    deep.push_child(
        parent,
        picture(Rect::from_xywh(8.0, 8.0, 8.0, 8.0), Color::RED),
    );
    assert!(matches!(
        renderer.render_layer_tree(&deep, (SIDE, SIDE)),
        Err(crate::Error::PreparedResourceLimit {
            resource: "effect nesting",
            requested: 65,
            limit: 64
        })
    ));
    expect_pixel(&capture(renderer, &valid), (16, 16), [0, 255, 0, 255]);
    let mut huge = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLACK));
    huge.push_child(
        huge.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur(1_000_000.0),
            BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        )),
    );
    // A huge sigma halves its input until its pass reads a bounded kernel,
    // so it draws inside the frame's sampling budget.
    let drawn = renderer
        .render_layer_tree(&huge, (SIDE, SIDE))
        .expect("a huge sigma draws through its halvings");
    expect_pixel(&drawn, (32, 32), [0, 0, 0, 255]);
    expect_pixel(&capture(renderer, &valid), (16, 16), [0, 255, 0, 255]);
    // A Clamp sigma of 80 is past what the pyramid draws, so it blurs over a
    // halved input and ends reduced, and the composite reads that smaller
    // output at its scale: over a black half and a white half it draws
    // the clamped Gaussian the CPU sums, within two levels but for four
    // pixels at each edge, where a bilinear read of the halved output holds
    // its edge texel. A read of its nearest texel would step by eight pixels.
    assert_eq!(
        ImageFilter::desired_kawase_levels(80.0, 80.0, TileMode::Clamp),
        None,
        "precondition: sigma 80 takes the halved Gaussian"
    );
    let shade = |column: i32| if column >= 32 { 255.0 } else { 0.0 };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::BLACK).with_anti_alias(false),
    );
    canvas.draw_rect(
        Rect::from_xywh(32.0, 0.0, 32.0, 64.0),
        &Paint::fill(Color::WHITE).with_anti_alias(false),
    );
    let mut halves = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
    halves.push_child(
        halves.root(),
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur_with_tile_mode(80.0, 80.0, TileMode::Clamp),
            BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        )),
    );
    let drawn = capture(renderer, &halves);
    let kernel_sigma = ImageFilter::blur_kernel_sigma(80.0);
    let reach = 3 * 82;
    for x in 0..64 {
        let (mut sum, mut weights) = (0.0, 0.0);
        for k in -reach..=reach {
            let weight = (-0.5 * f64::from(k * k) / (kernel_sigma * kernel_sigma)).exp();
            sum += weight * shade((x + k).clamp(0, 63));
            weights += weight;
        }
        let expected = sum / weights;
        let actual = pixel(&drawn, x.unsigned_abs(), 32);
        assert!(
            (f64::from(actual[0]) - expected).abs() <= if (4..60).contains(&x) { 2.0 } else { 6.0 },
            "column {x}: the halved backdrop blur draws {actual:?} where the clamped Gaussian is {expected:.1}"
        );
    }
}
fn arbitrary_affine_terminal_shader_matches_direct_paint(renderer: &HeadlessRenderer) {
    let colors = vec![Color::RED, Color::BLUE];
    let shaders = [
        Shader::LinearGradient {
            from: Offset::new(8.0, 8.0),
            to: Offset::new(40.0, 40.0),
            colors: colors.clone(),
            stops: None,
            tile_mode: TileMode::Clamp,
        },
        Shader::RadialGradient {
            center: Offset::new(20.0, 24.0),
            radius: 32.0,
            colors: colors.clone(),
            stops: None,
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        Shader::SweepGradient {
            center: Offset::new(24.0, 24.0),
            colors,
            stops: None,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
        },
    ];
    for (kind, shader) in shaders.into_iter().enumerate() {
        let matrix = Matrix4::translation(32.0, 32.0, 0.0)
            * Matrix4::rotation_z(std::f64::consts::FRAC_PI_4)
            * Matrix4::scaling(1.2, 0.8, 1.0)
            * Matrix4::translation(-24.0, -24.0, 0.0);
        let mut direct = LayerTree::new(Layer::from(TransformLayer::at_rest(matrix)));
        let mut canvas = Canvas::new();
        let mut paint = Paint::fill(Color::WHITE).with_anti_alias(false);
        paint.shader = Some(shader.clone());
        canvas.draw_rect(Rect::from_xywh(8.0, 8.0, 32.0, 32.0), &paint);
        direct.push_child(
            direct.root(),
            Layer::from(PictureLayer::new(canvas.finish())),
        );
        let mut masked = LayerTree::new(Layer::from(TransformLayer::at_rest(matrix)));
        masked.push_child(
            masked.root(),
            Layer::from(ShaderMaskLayer::new(
                shader,
                BlendMode::Src,
                Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
            )),
        );
        let expected = capture(renderer, &direct);
        let actual = capture(renderer, &masked);
        dump_named(&format!("layer-affine-{kind}-direct"), &expected);
        dump_named(&format!("layer-affine-{kind}-mask"), &actual);
        assert_ne!(
            pixel(&expected, 28, 28),
            pixel(&expected, 38, 34),
            "nonconstant affine witness"
        );
        for at in [(28, 28), (38, 34), (30, 36)] {
            expect_pixel(&actual, at, pixel(&expected, at.0, at.1));
        }
    }
}

fn partial_backdrop_reconstructs_halo_before_later_sibling(renderer: &HeadlessRenderer) {
    use crate::frame::damage::FramePlan;
    let build = |color| {
        let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLACK));
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(26.0, 30.0, 4.0, 4.0), color),
        );
        for x in [28.0, 38.0] {
            tree.push_child(
                tree.root(),
                Layer::from(BackdropFilterLayer::new(
                    ImageFilter::blur(3.0),
                    BlendMode::SrcOver,
                    Rect::from_xywh(x, 20.0, 12.0, 24.0),
                )),
            );
        }
        // This final red sibling is outside the original 4x4 damage but inside
        // a filter's sampling halo and output. Retained red must not be sampled
        // as if it had already painted before either backdrop operation.
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(32.0, 28.0, 4.0, 8.0), Color::RED),
        );
        tree
    };
    let before = flui_layer::Scene::new(build(Color::WHITE));
    let after_tree = build(Color::BLUE);
    let full = capture(renderer, &after_tree);
    let after = flui_layer::Scene::new(after_tree);
    let mut retained = renderer
        .retained_capture((SIDE, SIDE))
        .expect("retained backdrop capture");
    retained.mark_full_repaint();
    retained
        .render_scene(&before)
        .expect("first backdrop frame");
    retained.mark_dirty(Rect::from_xywh(0.0, 0.0, 1.0, 1.0));
    retained
        .render_scene(&before)
        .expect("seed backdrop retained target");
    assert_eq!(retained.last_plan(), Some(FramePlan::RetainedFull));
    let baseline = retained.read_rgba().expect("before halo readback");
    assert_ne!(
        pixel(&baseline, 30, 31),
        pixel(&full, 30, 31),
        "changed preceding paint affects backdrop output"
    );
    retained.mark_dirty(Rect::from_xywh(26.0, 30.0, 4.0, 4.0));
    retained
        .render_scene(&after)
        .expect("partial backdrop dependency replay");
    let Some(FramePlan::RetainedPartial(_)) = retained.last_plan() else {
        panic!(
            "backdrop fixture must remain partial, got {:?}",
            retained.last_plan()
        )
    };
    let partial = retained.read_rgba().expect("partial halo readback");
    dump_named("layer-backdrop-full", &full);
    dump_named("layer-backdrop-partial", &partial);
    expect_pixel(&partial, (33, 31), [255, 0, 0, 255]);
    let stale = partial
        .as_chunks::<4>()
        .0
        .iter()
        .zip(full.as_chunks::<4>().0)
        .enumerate()
        .find(|(_, (a, b))| a.iter().zip(*b).any(|(&a, &b)| a.abs_diff(b) > 2));
    assert!(
        stale.is_none(),
        "expanded partial backdrop differs from full at {stale:?}"
    );
}

fn gradient_scale_and_large_origin_preserve_device_pixels(renderer: &HeadlessRenderer) {
    let shader = |kind: u8, origin: f64, extent: f64, constant: bool| {
        let colors = if constant {
            vec![Color::BLUE, Color::BLUE]
        } else {
            vec![Color::RED, Color::BLUE]
        };
        match kind {
            0 => Shader::LinearGradient {
                from: Offset::new(origin, 0.0),
                to: Offset::new(origin + extent, extent),
                colors,
                stops: None,
                tile_mode: TileMode::Clamp,
            },
            1 => Shader::RadialGradient {
                center: Offset::new(origin + extent * 0.25, extent * 0.375),
                radius: extent,
                colors,
                stops: None,
                tile_mode: TileMode::Clamp,
                focal: None,
                focal_radius: None,
            },
            _ => Shader::SweepGradient {
                center: Offset::new(origin + extent * 0.25, extent * 0.375),
                colors,
                stops: None,
                tile_mode: TileMode::Clamp,
                start_angle: 0.0,
                end_angle: std::f64::consts::TAU,
            },
        }
    };
    for kind in 0..3 {
        let rounded = |local: bool| {
            let extent = if local { 1000.0 } else { 10.0 };
            let radius = if local { 200.0 } else { 2.0 };
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(if local {
                Matrix4::scaling(0.01, 0.01, 1.0)
            } else {
                Matrix4::IDENTITY
            })));
            let mut canvas = Canvas::new();
            let mut paint = Paint::fill(Color::BLUE);
            paint.shader = Some(shader(kind, 0.0, extent, true));
            canvas.draw_rrect(
                flui_foundation::geometry::RRect::from_rect_circular(
                    Rect::from_xywh(0.0, 0.0, extent, extent),
                    radius,
                ),
                &paint,
            );
            tree.push_child(tree.root(), Layer::from(PictureLayer::new(canvas.finish())));
            capture(renderer, &tree)
        };
        let baked = rounded(false);
        let scaled = rounded(true);
        dump_named(&format!("layer-rounded-{kind}-baked"), &baked);
        dump_named(&format!("layer-rounded-{kind}-scaled"), &scaled);
        let corner = pixel(&baked, 0, 0);
        assert!(
            corner[0] < 240 && corner[0] > 5,
            "kind {kind}: physical rounded corner has partial AA coverage: {corner:?}"
        );
        expect_pixel(&scaled, (0, 0), corner);
        expect_pixel(&scaled, (5, 5), [0, 0, 255, 255]);

        let translated = |origin: f64| {
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(
                Matrix4::translation(-origin, 0.0, 0.0),
            )));
            let mut canvas = Canvas::new();
            let mut paint = Paint::fill(Color::WHITE).with_anti_alias(false);
            paint.shader = Some(shader(kind, origin, 32.0, false));
            canvas.draw_rect(Rect::from_xywh(origin, 0.0, 32.0, 32.0), &paint);
            tree.push_child(tree.root(), Layer::from(PictureLayer::new(canvas.finish())));
            capture(renderer, &tree)
        };
        let baked = translated(0.0);
        let rebased = translated(1_000_000_000.0);
        dump_named(&format!("layer-origin-{kind}-baked"), &baked);
        dump_named(&format!("layer-origin-{kind}-rebased"), &rebased);
        assert_ne!(
            pixel(&baked, 8, 8),
            pixel(&baked, 20, 12),
            "kind {kind}: nonconstant large-origin shader witness"
        );
        for at in [(8, 8), (20, 12), (12, 24)] {
            expect_pixel(&rebased, at, pixel(&baked, at.0, at.1));
        }
        expect_pixel(&rebased, (40, 16), [255; 4]);
    }
}

fn nested_half_alpha_masks_each_apply_once(renderer: &HeadlessRenderer) {
    let bounds = Rect::from_xywh(8.0, 8.0, 32.0, 32.0);
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let mut parent = tree.root();
    for _ in 0..2 {
        parent = tree.push_child(
            parent,
            Layer::from(ShaderMaskLayer::new(
                Shader::solid(Color::rgba(255, 255, 255, 128)),
                BlendMode::DstIn,
                bounds,
            )),
        );
    }
    tree.push_child(parent, picture(bounds, Color::RED));
    let bytes = capture(renderer, &tree);
    dump_named("layer-nested-half-masks", &bytes);
    // Both independent masks attenuate the finished child once: (128/255)^2.
    // Skipping either one instead produces pink with green/blue near 127.
    expect_pixel(&bytes, (16, 16), [255, 191, 191, 255]);
    expect_pixel(&bytes, (4, 16), [255; 4]);
}
fn reused_capture_tracks_moving_and_removed_leader(renderer: &HeadlessRenderer) {
    let link = LayerLink::new();
    let build = |leader_x: Option<f64>| {
        let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
        if let Some(x) = leader_x {
            let branch = tree.push_child(
                tree.root(),
                Layer::from(OffsetLayer::new(Offset::new(x, 4.0))),
            );
            tree.push_child(
                branch,
                Layer::from(LeaderLayer::with_offset(
                    link,
                    Size::new(8.0, 8.0),
                    Offset::new(2.0, 2.0),
                )),
            );
        }
        let branch = tree.push_child(
            tree.root(),
            Layer::from(OffsetLayer::new(Offset::new(4.0, 40.0))),
        );
        let follower = tree.push_child(
            branch,
            Layer::from(
                FollowerLayer::new(link)
                    .with_size(Size::new(8.0, 8.0))
                    .with_show_when_unlinked(false),
            ),
        );
        tree.push_child(
            follower,
            picture(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Color::RED),
        );
        tree.push_child(
            tree.root(),
            picture(Rect::from_xywh(52.0, 52.0, 8.0, 8.0), Color::GREEN),
        );
        tree
    };
    // Same renderer cache and link identity, independent successive scenes.
    let first = capture(renderer, &build(Some(40.0)));
    dump_named("layer-leader-before", &first);
    expect_pixel(&first, (44, 8), [255, 0, 0, 255]);
    expect_pixel(&first, (16, 8), [255; 4]);
    let moved = capture(renderer, &build(Some(12.0)));
    dump_named("layer-leader-moved", &moved);
    expect_pixel(&moved, (44, 8), [255; 4]);
    expect_pixel(&moved, (16, 8), [255, 0, 0, 255]);
    let removed = capture(renderer, &build(None));
    dump_named("layer-leader-removed", &removed);
    expect_pixel(&removed, (44, 8), [255; 4]);
    expect_pixel(&removed, (16, 8), [255; 4]);
    expect_pixel(&removed, (6, 42), [255; 4]);
    expect_pixel(&removed, (55, 55), [0, 255, 0, 255]);
}

fn ordinary_and_advanced_gradient_numeric_refusals_recover(renderer: &HeadlessRenderer) {
    let colors = vec![Color::RED, Color::BLUE];
    let linear = |from, stops| Shader::LinearGradient {
        from,
        to: Offset::new(32.0, 32.0),
        colors: colors.clone(),
        stops,
        tile_mode: TileMode::Clamp,
    };
    let radial = |center, radius| Shader::RadialGradient {
        center,
        radius,
        colors: colors.clone(),
        stops: None,
        tile_mode: TileMode::Clamp,
        focal: None,
        focal_radius: None,
    };
    let sweep = |start_angle, end_angle| Shader::SweepGradient {
        center: Offset::new(16.0, 16.0),
        colors: colors.clone(),
        stops: None,
        tile_mode: TileMode::Clamp,
        start_angle,
        end_angle,
    };
    // A non-finite shader value never reaches the engine: the canvas omits the
    // draw at record (ADR-0306 §4), so the frame draws without it.
    let non_finite = [
        (
            "NaN linear endpoint",
            linear(Offset::new(f64::NAN, 0.0), None),
        ),
        (
            "NaN radial centre",
            radial(Offset::new(16.0, f64::NAN), 16.0),
        ),
        ("NaN sweep angle", sweep(f64::NAN, std::f64::consts::TAU)),
        ("NaN stop", linear(Offset::ZERO, Some(vec![0.0, f64::NAN]))),
    ];
    for (name, shader) in non_finite {
        let mut canvas = Canvas::new();
        let mut paint = Paint::fill(Color::WHITE).with_anti_alias(false);
        paint.shader = Some(shader);
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), &paint);
        canvas.draw_rect(
            Rect::from_xywh(32.0, 32.0, 32.0, 32.0),
            &Paint::fill(Color::GREEN),
        );
        let list = canvas.finish();
        assert_eq!(list.refused().geometry, 1, "{name}: counted at record");
        let tree = LayerTree::new(Layer::from(PictureLayer::new(list)));
        let frame = capture(renderer, &tree);
        expect_pixel(&frame, (48, 48), [0, 255, 0, 255]);
        expect_pixel(&frame, (16, 16), [255; 4]);
    }
    // Finite but unrepresentable or inconsistent values are the engine's
    // typed refusal, a geometry fault of the list that holds them.
    let invalid = [
        (
            "unrepresentable radius",
            radial(Offset::new(16.0, 16.0), 1e100),
        ),
        ("negative radius", radial(Offset::new(16.0, 16.0), -1.0)),
        ("unrepresentable sweep span", sweep(-3e38, 3e38)),
        (
            "unrepresentable linear parameter",
            Shader::LinearGradient {
                from: Offset::new(0.0, 0.0),
                to: Offset::new(1e300, 1e300),
                colors: colors.clone(),
                stops: None,
                tile_mode: TileMode::Clamp,
            },
        ),
        (
            "radial squared distance overflows",
            radial(Offset::new(1e30, 0.0), 1e30),
        ),
        (
            "decreasing effective stops",
            linear(Offset::ZERO, Some(vec![0.8, 0.2])),
        ),
    ];
    let valid = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN));
    let mut failed = Vec::new();
    for (name, shader) in invalid {
        for mode in [BlendMode::SrcOver, BlendMode::Multiply] {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut canvas = Canvas::new();
                let mut paint = Paint::fill(Color::WHITE)
                    .with_anti_alias(false)
                    .with_blend_mode(mode);
                paint.shader = Some(shader.clone());
                canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 32.0), &paint);
                // The list is refused and left out alone; the next sibling
                // draws (ADR-0463 §1).
                let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
                tree.push_child(tree.root(), Layer::from(PictureLayer::new(canvas.finish())));
                tree.push_child(
                    tree.root(),
                    picture(Rect::from_xywh(32.0, 32.0, 32.0, 32.0), Color::GREEN),
                );
                let frame = renderer
                    .render_layer_tree(&tree, (SIDE, SIDE))
                    .unwrap_or_else(|error| panic!("{name}, {mode:?}: frame refused: {error:?}"));
                expect_pixel(&frame, (16, 16), [255; 4]);
                expect_pixel(&frame, (48, 48), [0, 255, 0, 255]);
                expect_pixel(&capture(renderer, &valid), (16, 16), [0, 255, 0, 255]);
            }));
            if outcome.is_err() {
                failed.push(format!("{name}, {mode:?}"));
            }
        }
    }
    assert!(
        failed.is_empty(),
        "numeric refusal/recovery rows: {failed:?}"
    );
}

fn large_sweep_phase_preserves_pixels(renderer: &HeadlessRenderer) {
    let colors = vec![Color::RED, Color::BLUE];
    let sweep = |start_angle, end_angle| Shader::SweepGradient {
        center: Offset::new(16.0, 16.0),
        colors: colors.clone(),
        stops: None,
        tile_mode: TileMode::Clamp,
        start_angle,
        end_angle,
    };
    // Compare large phases against independently equivalent small phases.
    // A one-radian span can collapse; a 64-radian span can survive but
    // lose its wrapped phase during f32 subtraction in the fragment shader.
    for span in [64.0, 1.0] {
        for mode in [BlendMode::SrcOver, BlendMode::Multiply] {
            for masked in [false, true] {
                let build = |phase| {
                    let shader = sweep(phase, phase + span);
                    let bounds = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
                    let mut tree = LayerTree::new(picture(
                        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                        Color::WHITE,
                    ));
                    if masked {
                        let group = tree.push_child(
                            tree.root(),
                            Layer::from(ShaderMaskLayer::new(shader, mode, bounds)),
                        );
                        tree.push_child(group, picture(bounds, Color::WHITE));
                    } else {
                        let mut canvas = Canvas::new();
                        let paint = Paint::fill(Color::WHITE)
                            .with_anti_alias(false)
                            .with_blend_mode(mode)
                            .with_shader(shader);
                        canvas.draw_rect(bounds, &paint);
                        tree.push_child(
                            tree.root(),
                            Layer::from(PictureLayer::new(canvas.finish())),
                        );
                    }
                    tree
                };
                let expected = capture(renderer, &build(1e9_f64.rem_euclid(std::f64::consts::TAU)));
                let actual = capture(renderer, &build(1e9));
                // Sample away from the centre, phase seam and shape edges.
                for at in [(28, 18), (20, 28), (8, 20)] {
                    expect_pixel(&actual, at, pixel(&expected, at.0, at.1));
                }
            }
        }
    }
}

fn distant_linear_projection_preserves_pixels(renderer: &HeadlessRenderer) {
    let colors = vec![Color::RED, Color::BLUE];
    for delta in [32.0, 64.0] {
        for mode in [BlendMode::SrcOver, BlendMode::Multiply] {
            for masked in [false, true] {
                let build = |distant: bool| {
                    let (from, to) = if distant {
                        (
                            Offset::new(1e9, -1e9),
                            Offset::new(1e9 + delta, -1e9 + delta),
                        )
                    } else {
                        (Offset::ZERO, Offset::new(delta, delta))
                    };
                    let shader = Shader::LinearGradient {
                        from,
                        to,
                        colors: colors.clone(),
                        stops: None,
                        tile_mode: TileMode::Clamp,
                    };
                    let bounds = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
                    let mut tree = LayerTree::new(picture(
                        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                        Color::WHITE,
                    ));
                    if masked {
                        let group = tree.push_child(
                            tree.root(),
                            Layer::from(ShaderMaskLayer::new(shader, mode, bounds)),
                        );
                        tree.push_child(group, picture(bounds, Color::WHITE));
                    } else {
                        let mut canvas = Canvas::new();
                        let paint = Paint::fill(Color::WHITE)
                            .with_anti_alias(false)
                            .with_blend_mode(mode)
                            .with_shader(shader);
                        canvas.draw_rect(bounds, &paint);
                        tree.push_child(
                            tree.root(),
                            Layer::from(PictureLayer::new(canvas.finish())),
                        );
                    }
                    tree
                };
                let expected = capture(renderer, &build(false));
                let actual = capture(renderer, &build(true));
                assert_ne!(
                    pixel(&expected, 16, 16),
                    [255, 0, 0, 255],
                    "nondegenerate linear projection witness"
                );
                for at in [(16, 16), (8, 20), (24, 12)] {
                    expect_pixel(&actual, at, pixel(&expected, at.0, at.1));
                }
            }
        }
    }
}

// An acquired resize image and the painter viewport can momentarily differ.
// Use patterned attachment pixels, not a uniform clear, to detect accidental
// NDC stretching of a backdrop copied from nonzero attachment coordinates.
#[cfg(feature = "testing")]
fn backdrop_resize_attachment_coordinates(_renderer: &HeadlessRenderer) {
    use std::sync::Arc;
    let (device, queue) =
        crate::tests::support::test_device_and_queue("backdrop resize attachment");
    // One blur, and a two-step chain whose second step reads what the first
    // wrote: neither copies a texel past the backing (ADR-0468 §2).
    let swap_red_and_blue = flui_painting::paint::ColorMatrix::new([
        0.0, 0.0, 1.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, 0.0, //
        1.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, 0.0,
    ]);
    let chains = [
        ImageFilter::blur_directional(2.0, 0.0),
        ImageFilter::Compose(vec![
            ImageFilter::Matrix(swap_red_and_blue),
            ImageFilter::blur_directional(2.0, 0.0),
        ]),
    ];
    for (filter, (extent, mode)) in chains.iter().flat_map(|filter| {
        [
            (32_u32, BlendMode::Src),
            (96, BlendMode::Src),
            (32, BlendMode::Multiply),
            (96, BlendMode::Multiply),
            (32, BlendMode::Plus),
            (96, BlendMode::Plus),
        ]
        .map(|case| (filter, case))
    }) {
        let target = || {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("backdrop resize target"),
                size: wgpu::Extent3d {
                    width: extent,
                    height: extent,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let mut seed = Vec::new();
        for _vertical in 0..extent {
            for horizontal in 0..extent {
                seed.extend_from_slice(if (11..15).contains(&horizontal) {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 0, 255, 255]
                });
            }
        }
        let mut painter = crate::painter::FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (64, 64),
        );
        let render = |painter: &mut crate::painter::FramePainter,
                      texture: &wgpu::Texture,
                      bounds: Rect<f64>| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &seed,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(extent * 4),
                    rows_per_image: Some(extent),
                },
                wgpu::Extent3d {
                    width: extent,
                    height: extent,
                    depth_or_array_layers: 1,
                },
            );
            painter.begin_frame().expect("begin resized backdrop");
            painter
                .record_backdrop_filter(bounds, filter, mode, None)
                .expect("record resized backdrop");
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            painter
                .render(
                    crate::device::RenderTarget::sampleable(&view, texture),
                    &mut encoder,
                )
                .expect("render acquired resize attachment");
            painter
                .submit_encoder(encoder)
                .expect("submit resized backdrop");
            painter.finish_frame();
            crate::tests::support::readback_bytes(&device, &queue, texture, extent, extent)
        };
        let output = Rect::from_xywh(8.0, 8.0, 32.0, 32.0);
        let actual = render(&mut painter, &target(), output);
        let mut reference = crate::painter::FramePainter::beside(
            &painter,
            wgpu::TextureFormat::Rgba8Unorm,
            (extent, extent),
        );
        let expected = render(&mut reference, &target(), output);
        let mismatch = actual.iter().zip(&expected).position(|(a, b)| a != b);
        assert!(
            mismatch.is_none(),
            "{filter:?} over attachment {extent}, {mode:?}: first mismatched channel {mismatch:?}"
        );
        assert_ne!(actual, seed, "blur fixture must change stripe pixels");
        if mode == BlendMode::Src {
            // Row 12 of the output: past the blur's reach of a stripe edge it
            // shows the seed through the chain's colour step alone, and
            // beside the edge the blur mixes the two colours, which no colour
            // step does on its own.
            let texel = |bytes: &[u8], x: usize| {
                let at = (12 * extent as usize + x) * 4;
                [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
            };
            let coloured = |[r, g, b, a]: [u8; 4]| match filter {
                ImageFilter::Compose(_) => [b, g, r, a],
                _ => [r, g, b, a],
            };
            // Column 24 is past the reach of the stripe and of a 32-texel
            // backing's edge.
            assert_eq!(
                texel(&actual, 24),
                coloured(texel(&seed, 24)),
                "{filter:?} over attachment {extent}: the colour step alone far from an edge"
            );
            let mixed = texel(&actual, 10);
            assert!(
                mixed[0] > 16 && mixed[2] > 16,
                "{filter:?} over attachment {extent}: the blur mixes the stripes at {mixed:?}"
            );
        }
        if extent == 32 {
            assert_eq!(
                render(
                    &mut painter,
                    &target(),
                    Rect::from_xywh(40.0, 8.0, 8.0, 8.0)
                ),
                seed,
                "outside smaller backing is a no-op"
            );
        }
        if extent == 96 && mode == BlendMode::Src {
            let edge = render(
                &mut painter,
                &target(),
                Rect::from_xywh(56.0, 8.0, 16.0, 16.0),
            );
            let at = |x: usize| (12 * extent as usize + x) * 4;
            // The seed is opaque and a colour step keeps alpha: only the
            // transparent texels past the viewport lower it.
            assert!(
                edge[at(63) + 3] < 250,
                "{filter:?}: viewport edge supplies transparent blur halo, alpha {}",
                edge[at(63) + 3]
            );
            assert_eq!(
                &edge[at(64)..at(64) + 4],
                &seed[at(64)..at(64) + 4],
                "larger backing beyond viewport is untouched"
            );
        }
        painter.begin_frame().expect("begin view-only refusal");
        painter
            .record_backdrop_filter(output, filter, mode, None)
            .expect("record refusal");
        let texture = target();
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        assert!(matches!(
            painter.render_to_view(&view, &mut encoder),
            Err(crate::Error::CompositeBackdropUnavailable)
        ));
        painter.finish_frame();
        assert_eq!(
            render(&mut painter, &target(), output),
            expected,
            "same painter recovers after missing backing"
        );
    }
}

/// Grouped backdrop filters sample the backdrop captured at the group's first
/// read: a later pane does not blur an earlier pane's child. Ungrouped panes,
/// or panes in different groups, read the live surface and do.
fn grouped_backdrops_share_one_capture(renderer: &HeadlessRenderer) {
    let shared = BackdropGroupKey::new();
    for (case, first, second, offscreen, sees_first_child) in [
        ("ungrouped", None, None, false, true),
        (
            "same group",
            Some(shared.clone()),
            Some(shared.clone()),
            false,
            false,
        ),
        (
            "different groups",
            Some(BackdropGroupKey::new()),
            Some(BackdropGroupKey::new()),
            false,
            true,
        ),
        // A group never spans compositing surfaces: the root pane captures
        // the root surface, which already holds the offscreen pane's child.
        (
            "same group across surfaces",
            Some(shared.clone()),
            Some(shared),
            true,
            true,
        ),
    ] {
        let mut tree = LayerTree::new(picture(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::WHITE));
        let parent = if offscreen {
            tree.push_child(tree.root(), Layer::from(OpacityLayer::new(0.999)))
        } else {
            tree.root()
        };
        let pane = tree.push_child(
            parent,
            Layer::from(
                BackdropFilterLayer::new(
                    ImageFilter::blur(3.0),
                    BlendMode::SrcOver,
                    Rect::from_xywh(8.0, 8.0, 24.0, 48.0),
                )
                .with_group(first),
            ),
        );
        tree.push_child(
            pane,
            picture(Rect::from_xywh(8.0, 8.0, 24.0, 48.0), Color::rgb(0, 255, 0)),
        );
        tree.push_child(
            tree.root(),
            Layer::from(
                BackdropFilterLayer::new(
                    ImageFilter::blur(3.0),
                    BlendMode::SrcOver,
                    Rect::from_xywh(24.0, 8.0, 32.0, 48.0),
                )
                .with_group(second),
            ),
        );
        let bytes = capture(renderer, &tree);
        for at in [(28, 32), (34, 32)] {
            let sampled = pixel(&bytes, at.0, at.1);
            let tinted = i32::from(sampled[1]) - i32::from(sampled[0]) >= 20;
            assert_eq!(
                tinted, sees_first_child,
                "{case}: pixel {at:?} = {sampled:?}"
            );
        }
        if !sees_first_child {
            expect_pixel(&bytes, (34, 32), [255, 255, 255, 255]);
        }
        if !offscreen {
            expect_pixel(&bytes, (12, 32), [0, 255, 0, 255]);
        }
    }
}
#[test]
fn layer_effects_capture_as_specified() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Case = (&'static str, fn(&HeadlessRenderer));
    let rows: &[Case] = &[
        (
            "grouped backdrops share one capture",
            grouped_backdrops_share_one_capture,
        ),
        ("radial ordinary_focal", radial_circles::ordinary_focal),
        ("radial advanced_focal", radial_circles::advanced_focal),
        (
            "radial ordinary_initial_circle",
            radial_circles::ordinary_initial_circle,
        ),
        (
            "radial advanced_initial_circle",
            radial_circles::advanced_initial_circle,
        ),
        (
            "radial concentric_initial_radius",
            radial_circles::concentric_initial_radius,
        ),
        (
            "radial linear_circle_equation",
            radial_circles::linear_circle_equation,
        ),
        (
            "radial repeated_root_and_missing_cone",
            radial_circles::repeated_root_and_missing_cone,
        ),
        ("radial radial_tiling", radial_circles::radial_tiling),
        (
            "radial centered_defaults_and_zero_radius",
            radial_circles::centered_defaults_and_zero_radius,
        ),
        (
            "radial decoration_preserves_both_circles",
            radial_circles::decoration_preserves_both_circles,
        ),
        (
            "radial radial_refusal_and_next_frame",
            radial_circles::radial_refusal_and_next_frame,
        ),
        (
            "radial affine_cropped_radial",
            radial_circles::affine_cropped_radial,
        ),
        (
            "reflected shapes and scaled radii",
            reflected_shapes::reflected_shapes_and_scaled_radii_match_baked,
        ),
        (
            "quarter-turn backdrop axes",
            backdrop_rotation::quarter_turn_backdrops_match_baked_axes,
        ),
        (
            "backdrop chain equals layer chain",
            backdrop_chain::a_backdrop_chain_equals_the_layer_chain,
        ),
        (
            "blur after a magnifier",
            backdrop_chain::a_blur_after_a_magnifier_blurs_by_the_magnified_sigma,
        ),
        (
            "backdrop morphology under a turn",
            backdrop_chain::a_backdrop_morphology_under_a_turn_is_refused_like_a_blur,
        ),
        (
            "backdrop chain past its limits",
            backdrop_chain::a_backdrop_compose_past_the_step_limit_is_refused_before_planning,
        ),
        (
            "backdrop chain reads past the frame range",
            backdrop_chain::a_backdrop_chain_whose_reads_sum_past_the_frame_range_is_refused,
        ),
        (
            "backdrop chain reduces only its last blur",
            backdrop_chain::a_backdrop_chain_reduces_only_its_last_blur,
        ),
        (
            "moving steps on the backdrop",
            backdrop_chain::moving_steps_draw_on_the_backdrop_as_on_the_layer,
        ),
        (
            "flooding step after an empty transform",
            backdrop_chain::a_flooding_step_after_an_empty_transform_still_draws,
        ),
        (
            "magnified backdrop",
            backdrop_transform::magnified_backdrop_doubles_the_stripes_it_covers,
        ),
        (
            "turned backdrop",
            backdrop_transform::turned_backdrop_turns_the_stripes_it_covers,
        ),
        (
            "layer transform",
            backdrop_transform::layer_transform_moves_and_turns_its_content,
        ),
        #[cfg(feature = "testing")]
        (
            "backdrop resize attachment coordinates",
            backdrop_resize_attachment_coordinates,
        ),
        ("fractional DPR clip and mask", fractional_dpr_clip_and_mask),
        (
            "partial mask equals public capture",
            partial_mask_matches_public_capture,
        ),
        ("nested mask failure recovery", nested_mask_failure_recovers),
        (
            "backdrop DPR and offset",
            backdrop_dpr_and_offset_preserve_pixels,
        ),
        (
            "competing effect errors and limits",
            competing_effect_errors_and_limits_recover,
        ),
        (
            "arbitrary affine terminal shader",
            arbitrary_affine_terminal_shader_matches_direct_paint,
        ),
        (
            "partial backdrop halo and later sibling",
            partial_backdrop_reconstructs_halo_before_later_sibling,
        ),
        (
            "gradient scale and large origin",
            gradient_scale_and_large_origin_preserve_device_pixels,
        ),
        (
            "nested half-alpha masks each once",
            nested_half_alpha_masks_each_apply_once,
        ),
        (
            "moving and removed leader across cached captures",
            reused_capture_tracks_moving_and_removed_leader,
        ),
        (
            "ordinary and advanced gradient numeric recovery",
            ordinary_and_advanced_gradient_numeric_refusals_recover,
        ),
        ("large sweep phase", large_sweep_phase_preserves_pixels),
        (
            "distant linear projection",
            distant_linear_projection_preserves_pixels,
        ),
        ("mask modes and tail", mask_modes_and_tail),
        ("followers linked and hidden", followers_resolve_and_hide),
        (
            "followers take the leader's scale",
            followers_take_the_leaders_scale,
        ),
        (
            "followers under a scaled parent paint",
            followers_under_a_scaled_parent_paint,
        ),
        (
            "nested backdrop target and tail",
            nested_backdrop_reads_child_and_keeps_tail,
        ),
        ("anisotropic backdrop halo", anisotropic_backdrop_halo),
        (
            "rotated nonconstant mask shaders",
            rotated_nonconstant_mask_shaders,
        ),
    ];
    let failed: Vec<_> = rows
        .iter()
        .filter(|(_, row)| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row(&renderer))).is_err()
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "failed layer effect rows: {failed:?}");
}
