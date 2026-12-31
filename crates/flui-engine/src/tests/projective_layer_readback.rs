//! Readback evidence that a transform layer turned about X or Y draws on the
//! GPU (ADR-0437): with a camera, through an offscreen composited by a
//! projective resample; without one, flattened onto the plane.
//!
//! The expected geometry comes from `Matrix4::project_plane_point`, the
//! projection hit testing uses, not from the engine's own homography.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::{Scene, SceneBuilder, TransformLayer};
use flui_painting::{Canvas, paint::Paint, styling::Color};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;
/// Where the card's centre lands on the surface, flat or turned.
const CENTRE: (f64, f64) = (200.0, 150.0);

/// A solid red card of `width` x `height` at the layer's origin.
fn card(width: f64, height: f64) -> flui_painting::DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, width, height),
        &Paint::fill(Color::RED),
    );
    canvas.finish()
}

/// The card's matrix: `turn` about its centre under a camera `distance` away
/// (none for `None`), the centre placed at [`CENTRE`], as `Transform3d`
/// composes it about a centred alignment.
fn turned(turn: Matrix4, distance: Option<f64>, width: f64, height: f64) -> Matrix4 {
    let mut camera = Matrix4::identity();
    if let Some(distance) = distance {
        camera.m[11] = -1.0 / distance;
    }
    Matrix4::translation(CENTRE.0, CENTRE.1, 0.0)
        * camera
        * turn
        * Matrix4::translation(-width / 2.0, -height / 2.0, 0.0)
}

fn scene(matrix: Matrix4, width: f64, height: f64) -> Scene {
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(matrix));
    builder.add_picture(card(width, height));
    builder.build()
}

fn is_red(pixels: &[u8], x: u32, y: u32) -> bool {
    let index = ((y * WIDTH + x) * 4) as usize;
    let [red, green, blue] = [pixels[index], pixels[index + 1], pixels[index + 2]];
    red > 200 && green < 64 && blue < 64
}

fn is_white(pixels: &[u8], x: u32, y: u32) -> bool {
    let index = ((y * WIDTH + x) * 4) as usize;
    pixels[index..index + 3].iter().all(|&value| value > 245)
}

/// How many pixels of column `x` are red.
fn red_in_column(pixels: &[u8], x: u32) -> u32 {
    (0..HEIGHT).filter(|&y| is_red(pixels, x, y)).count() as u32
}

/// The card's projected height at surface column `x`, from its projected
/// corners: the top and bottom edges stay straight lines under projection.
fn projected_height(corners: [(f64, f64); 4], x: f64) -> f64 {
    let [top_left, top_right, bottom_right, bottom_left] = corners;
    let along = |a: (f64, f64), b: (f64, f64)| a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0);
    along(bottom_left, bottom_right) - along(top_left, top_right)
}

fn render(renderer: &crate::headless::HeadlessRenderer, scene: &Scene) -> Vec<u8> {
    renderer
        .render_scene(scene, (WIDTH, HEIGHT))
        .expect("a frame holding a turned transform layer records")
}

/// A 200 x 100 card turned 55 degrees about Y under a camera 800 px away
/// draws as the camera shows it: its near (left) edge column is taller than
/// its far one, each by the projected height, and where the flat card would
/// stand but the turned one does not, nothing is drawn.
#[test]
fn a_card_turned_under_a_camera_draws_its_near_edge_taller() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (width, height) = (200.0, 100.0);
    let matrix = turned(
        Matrix4::rotation_y(55.0_f64.to_radians()),
        Some(800.0),
        width,
        height,
    );
    let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)].map(|(x, y)| {
        matrix
            .project_plane_point(x, y)
            .expect("every corner is in front of the camera")
    });
    let pixels = render(&renderer, &scene(matrix, width, height));

    let near_x = corners[0].0.ceil() + 3.0;
    let far_x = corners[1].0.floor() - 3.0;
    let near = red_in_column(&pixels, near_x as u32);
    let far = red_in_column(&pixels, far_x as u32);
    let expected_near = projected_height(corners, near_x + 0.5);
    let expected_far = projected_height(corners, far_x + 0.5);
    assert!(
        (f64::from(near) - expected_near).abs() <= 2.0,
        "near column {near_x}: {near} red pixels, {expected_near:.1} expected"
    );
    assert!(
        (f64::from(far) - expected_far).abs() <= 2.0,
        "far column {far_x}: {far} red pixels, {expected_far:.1} expected"
    );
    assert!(
        near > far + 15,
        "the near edge ({near}) is drawn taller than the far one ({far})"
    );
    // The flat card spans x 100..300 and y 100..200.
    assert!(
        is_white(&pixels, 115, 150),
        "left of the turned card, inside the flat one, nothing is drawn"
    );
    assert!(
        is_white(&pixels, 285, 150),
        "right of the turned card, inside the flat one, nothing is drawn"
    );
    let top_at_near = corners[0].1
        + (corners[1].1 - corners[0].1) * (near_x - corners[0].0) / (corners[1].0 - corners[0].0);
    assert!(
        top_at_near < 97.0,
        "the near edge reaches above the flat card"
    );
    assert!(
        is_red(&pixels, near_x as u32, 98),
        "above the flat card, inside the turned one's near edge, the card is drawn"
    );
}

/// A card turned 60 degrees about X with no camera is the flat card at half
/// its height (cos 60): its z terms are dropped, not refused.
#[test]
fn a_card_turned_about_x_without_a_camera_draws_at_its_cosine() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (width, height) = (200.0, 100.0);
    let matrix = turned(
        Matrix4::rotation_x(60.0_f64.to_radians()),
        None,
        width,
        height,
    );
    let pixels = render(&renderer, &scene(matrix, width, height));
    let column = red_in_column(&pixels, 200);
    assert!(
        column.abs_diff(50) <= 1,
        "the card is drawn {column} px tall, half of 100"
    );
    assert!(is_red(&pixels, 200, 140) && is_red(&pixels, 105, 150));
    assert!(is_white(&pixels, 200, 115) && is_white(&pixels, 200, 185));
}

/// A card wider than twice the camera distance turned far enough to put its
/// near part behind the camera records: the part in front draws, cut where
/// it crosses the camera plane, and the rest of the frame draws beside it.
#[test]
fn a_card_crossing_the_camera_plane_draws_its_front_part() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (width, height) = (400.0, 100.0);
    let distance = 100.0;
    let turn = 80.0_f64.to_radians();
    // The left edge, 200 px from the centre, is past d / sin(80) ~ 101.5.
    assert!(width / 2.0 > distance / turn.sin());
    let matrix = turned(Matrix4::rotation_y(turn), Some(distance), width, height);
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(matrix));
    builder.add_picture(card(width, height));
    builder.pop();
    let mut beside = Canvas::new();
    beside.draw_rect(
        Rect::from_xywh(360.0, 260.0, 30.0, 30.0),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    builder.add_picture(beside.finish());
    let pixels = render(&renderer, &builder.build());

    let far_edge = matrix
        .project_plane_point(width, height / 2.0)
        .expect("the far edge is in front of the camera");
    assert!(
        is_red(&pixels, (far_edge.0 - 4.0) as u32, 150),
        "inside the far edge ({:.1}) the card is drawn",
        far_edge.0
    );
    assert!(
        is_white(&pixels, (far_edge.0 + 4.0) as u32, 150),
        "past the far edge nothing is drawn"
    );
    assert!(
        is_red(&pixels, 100, 150),
        "the front part nearing the camera plane fills the left of the surface"
    );
    let index = ((275 * WIDTH + 375) * 4) as usize;
    assert_eq!(
        &pixels[index..index + 3],
        &[0, 0, 255],
        "the picture beside the layer draws"
    );
}

/// A canvas transform with a perspective row draws nothing under it, and the
/// draws around it and the rest of the frame still record: the canvas refuses
/// the draw under it at record (ADR-0465 §2).
#[test]
fn a_canvas_transform_with_a_perspective_row_drops_only_its_draws() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let matrix = turned(
        Matrix4::rotation_y(55.0_f64.to_radians()),
        Some(800.0),
        200.0,
        100.0,
    );
    let mut canvas = Canvas::new();
    canvas.save();
    canvas.transform(matrix);
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
        &Paint::fill(Color::RED),
    );
    canvas.restore();
    canvas.draw_rect(
        Rect::from_xywh(10.0, 10.0, 40.0, 40.0),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = render(&renderer, &builder.build());
    assert!(is_white(&pixels, 200, 150), "the projected draw is dropped");
    let index = ((30 * WIDTH + 30) * 4) as usize;
    assert_eq!(
        &pixels[index..index + 3],
        &[0, 0, 255],
        "the draw beside it records"
    );
}

/// A save layer recorded under a perspective row opens unbounded, so its
/// region is the whole clip; it composites transparent `SrcOver` in place of
/// its `Src` mode, and the pixels under it keep what was drawn there
/// (ADR-0465 §2).
#[test]
fn a_save_layer_under_a_perspective_row_with_a_destructive_blend_leaves_its_clip() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT)),
        &Paint::fill(Color::RED),
    );
    canvas.save();
    canvas.transform(turned(
        Matrix4::rotation_y(55.0_f64.to_radians()),
        Some(800.0),
        200.0,
        100.0,
    ));
    canvas.save_layer_blend(None, flui_painting::paint::BlendMode::Src);
    canvas.restore();
    canvas.restore();
    assert_eq!(canvas.display_list().refused().perspective, 1);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = render(&renderer, &builder.build());
    for (x, y) in [(10, 10), (200, 150), (390, 290)] {
        assert!(is_red(&pixels, x, y), "({x}, {y}) keeps the red fill");
    }
}

/// A plane of lines one pixel wide, black and white in turn, that recedes from the camera is an
/// even grey wherever a pixel covers two lines or more, within half a line of one colour, and not a
/// pattern of light and dark bands: receding up the screen, across it and along its diagonal.
///
/// Red-check: read the projected picture through `ResampleFilter::Linear`, and the far lines
/// show bands.
/// ```diff
/// src/painter/projective.rs
/// -                filter: ResampleFilter::Mean,
/// +                filter: ResampleFilter::Linear,
/// ```
/// Red-check: take one column of samples in `mean_over_pixel`, and they show bands.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -        columns = samples_over(most);
/// +        columns = 1;
/// ```
/// Red-check: leave the grid unturned, and they show bands.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -        along_most = vec2<f32>(cos(angle), sin(angle));
/// +        along_most = vec2<f32>(1.0, 0.0);
/// ```
#[test]
fn a_receding_plane_of_thin_lines_fades_to_an_even_grey() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (width, height) = (300.0, 1200.0);
    for roll in [0.0_f64, 90.0, 45.0] {
        let matrix = turned(
            Matrix4::rotation_z(roll.to_radians()) * Matrix4::rotation_x(75.0_f64.to_radians()),
            Some(500.0),
            width,
            height,
        );
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, width, height),
            &Paint::fill(Color::BLACK),
        );
        for line in (0..1200).step_by(2) {
            canvas.draw_rect(
                Rect::from_xywh(0.0, f64::from(line), width, 1.0),
                &Paint::fill(Color::WHITE),
            );
        }
        let mut builder = SceneBuilder::new();
        builder.push_transform(TransformLayer::at_rest(matrix));
        builder.add_picture(canvas.finish());
        let pixels = render(&renderer, &builder.build());

        // Where each line crosses the middle of the plane, which it does at a right angle.
        let place_of = |line: f64| {
            matrix
                .project_plane_point(width / 2.0, line)
                .expect("the line is in front of the camera")
        };
        let mut judged = 0;
        // The lines nearer than that lie behind the camera.
        for line in 1..1000 {
            let ((x, y), next) = (place_of(f64::from(line)), place_of(f64::from(line + 1)));
            let covered = 1.0 / (next.0 - x).hypot(next.1 - y);
            let is_on_the_surface =
                (0.0..f64::from(WIDTH)).contains(&x) && (0.0..f64::from(HEIGHT)).contains(&y);
            if !(2.0..=7.0).contains(&covered) || !is_on_the_surface {
                continue;
            }
            let index = ((y as u32 * WIDTH + x as u32) * 4) as usize;
            let grey = f64::from(pixels[index]);
            // A mean over `covered` lines holds at most half a line more of one colour.
            let uneven = 128.0 / covered + 8.0;
            assert!(
                (grey - 127.5).abs() <= uneven,
                "rolled {roll}, ({x:.1}, {y:.1}) covers {covered:.1} lines and is {grey}"
            );
            judged += 1;
        }
        assert!(
            judged > 100,
            "rolled {roll}, only {judged} lines were judged"
        );
    }
}

/// A plane far from the camera shrinks both ways, and lines along the way it leans fade as evenly
/// as those across it, in every channel and with their alpha: opaque lines beside translucent ones.
///
/// Red-check: take one row of samples in `mean_over_pixel`.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -        rows = samples_over(least);
/// +        rows = 1;
/// ```
#[test]
fn a_far_plane_fades_evenly_across_its_lean() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (width, height) = (800.0, 800.0);
    // Three times the camera's distance behind the screen: a quarter of its size.
    let far = Matrix4::translation(0.0, 0.0, -1500.0) * Matrix4::rotation_x(20.0_f64.to_radians());
    let matrix = turned(far, Some(500.0), width, height);
    let mut canvas = Canvas::new();
    let (opaque, translucent) = (Color::rgba(0, 200, 255, 255), Color::rgba(255, 40, 0, 128));
    for line in 0..800 {
        let colour = if line % 2 == 0 { opaque } else { translucent };
        canvas.draw_rect(
            Rect::from_xywh(f64::from(line), 0.0, 1.0, height),
            &Paint::fill(colour),
        );
    }
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(matrix));
    builder.add_picture(canvas.finish());
    let pixels = render(&renderer, &builder.build());
    // Over the white surface the translucent line shows (255, 147, 127), so the mean of the two is
    // (127.5, 173.6, 191). Over four lines it is even within an eighth of what they differ by.
    let expected = [(127.5, 32.0), (173.6, 7.0), (191.0, 16.0)];
    // The plane spans about 100..300 by 55..245.
    for y in 80..220 {
        for x in 130..270 {
            let index = ((y * WIDTH + x) * 4) as usize;
            for (channel, (mean, uneven)) in expected.into_iter().enumerate() {
                let shown = f64::from(pixels[index + channel]);
                assert!(
                    (shown - mean).abs() <= uneven + 4.0,
                    "({x}, {y}).{channel} is {shown}"
                );
            }
        }
    }
}

/// A pixel the horizon or the camera plane crosses shows the part of the content its grid of samples
/// reaches, though its centre shows none: neither the centre alone nor its steps say what lies there,
/// since the shown points run off without a bound inside the one pixel.
///
/// Red-check: in `mean_over_pixel` return transparent where `centre.front` is false, and the
/// crossed pixel shows nothing.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// +    if (!centre.front) {
/// +        return vec4<f32>(0.0);
/// +    }
///      var along_most = vec2<f32>(1.0, 0.0);
/// ```
/// Red-check: leave `z` and `sway` out of the test that nothing the grid reaches is content.
/// ```diff
/// src/shaders/effects/resample.wgsl
/// -        let past = abs(centre.source - nearest) * (z - sway);
/// -        if (any(past > (abs(across) + abs(down)) * reach * z)) {
/// +        let past = abs(centre.source - nearest);
/// +        if (any(past > (abs(across) + abs(down)) * reach)) {
/// ```
#[test]
fn a_pixel_the_horizon_crosses_shows_what_its_samples_reach() {
    use crate::filters::{pass::filter_sampler, resample};
    use glam::{DMat3, DVec3};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let domain = std::sync::Arc::clone(renderer.context().domain());
    let device = std::sync::Arc::clone(domain.device());
    let queue = std::sync::Arc::clone(domain.queue());
    let mut resources = crate::resources::GpuResources::new(domain);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = resample::ResamplePipeline::new(
        crate::device::pipeline_device::PipelineSource::default().ahead(&device),
        format,
        &filter_sampler(&device),
    );
    let (width, height) = (160_u32, 32_u32);
    let white = resources
        .layer_texture_pool_mut()
        .acquire(width, height, format);
    queue.write_texture(
        white.texture().as_image_copy(),
        &vec![255; (width * height * 4) as usize],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    // Both maps show `(X, Y + 16 Z) / Z` for the offset `q` from the centre of the one pixel.
    let cases = [
        // `(16 qx, qy) / (1 - 2 qx)`: 16 texels a step at the centre, which shows x 0, and x 34.7
        // and 120 at the last two of its 16 columns.
        (
            DVec3::new(16.0, 0.0, -2.0),
            DVec3::new(0.0, 1.0, 0.0),
            1.0,
            Rect::from_ltrb(24.0, 0.0, 136.0, 32.0),
            2.0 / 16.0,
        ),
        // `(17600 qx, 1100 qy) / (1100 - 2000 qx)`: the centre lies nearer than the camera plane,
        // and the last of the four columns shows x 18.9.
        (
            DVec3::new(17600.0, 0.0, -2000.0),
            DVec3::new(0.0, 1100.0, 0.0),
            1100.0,
            Rect::from_ltrb(8.0, 0.0, 136.0, 32.0),
            1.0 / 4.0,
        ),
    ];
    for (x_axis, y_axis, depth, content, share) in cases {
        let map = DMat3::from_translation(glam::DVec2::new(0.0, 16.0))
            * DMat3::from_cols(x_axis, y_axis, DVec3::new(0.0, 0.0, depth))
            * DMat3::from_translation(glam::DVec2::splat(-0.5));
        let shown = resources.layer_texture_pool_mut().acquire(1, 1, format);
        let mut encoder =
            crate::device::encoder::FrameEncoder::new(&device, Some("horizon pixel test"));
        let draw = resample::draw(
            &resample::ResamplePlan {
                map,
                filter: resample::ResampleFilter::Mean,
                decal: content,
                source_size: (width, height),
                size: (1, 1),
            },
            None,
            &pipeline,
            resources.uniform_pool_mut(),
        );
        let target = crate::graph::PassTarget::pooled(&shown);
        draw.encode(white.view(), &target, &device, &mut encoder);
        queue.submit(encoder.finish());
        let texel =
            crate::tests::support::readback_texels(&device, &queue, shown.texture(), 1, 1, 4);
        let expected = (share * 255.0_f64).round();
        assert!(
            (f64::from(texel[0]) - expected).abs() <= 1.0,
            "a content of {content:?} shows {texel:?} for {expected}"
        );
    }
}
