//! `BoxDecoration` painter: draw order (shadows → background
//! → image → border), gradient resolution against the paint rect, and
//! rounded-rect hit testing.
//!
//! All assertions are sans-IO over the recorded display list — the
//! same contract the fragment paint model relies on.

use flui_foundation::geometry::{EdgeInsets, Offset, Point, RRect, Radius, Rect, Size};
use flui_painting::{BlurSigma, BorderBand, BoxShadowSide, BoxShape, EdgePlacement};
use flui_painting::{Canvas, DrawOp, styling::DecorationPaintOptions};
use flui_painting::{
    paint::{PaintStyle, TileMode},
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, ColorRamp, Gradient, GradientAlpha, GradientColorSpace, LinearGradient,
        RadialGradient, SweepGradient, TableBorder,
    },
};

fn rect100() -> Rect<f64> {
    Rect::from_ltrb(0.0, 0.0, 100.0, 50.0)
}

fn commands(decoration: &BoxDecoration) -> Vec<DrawOp> {
    commands_in(rect100(), decoration)
}

fn commands_in(rect: Rect<f64>, decoration: &BoxDecoration) -> Vec<DrawOp> {
    let mut canvas = Canvas::new();
    decoration.paint(
        &mut canvas,
        rect,
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    canvas.finish().iter().map(|c| c.op.clone()).collect()
}

fn hidden_uniform_border(shape: BoxShape) {
    let hidden = BorderSide::new(Color::RED, 5.0, BorderStyle::None);
    let decoration = BoxDecoration::new()
        .set_shape(shape)
        .set_border(Some(Border::all(hidden)));
    assert!(
        commands_in(square_rect(), &decoration).is_empty(),
        "{shape:?}"
    );
}

#[test]
pub(crate) fn hidden_uniform_rectangle_borders_do_not_paint() {
    hidden_uniform_border(BoxShape::Rectangle);
}

#[test]
pub(crate) fn hidden_uniform_circle_borders_do_not_paint() {
    hidden_uniform_border(BoxShape::Circle);
}

#[test]
pub(crate) fn hidden_table_borders_do_not_paint() {
    let hidden = BorderSide::new(Color::RED, 5.0, BorderStyle::None);
    let mut canvas = Canvas::new();
    TableBorder::all(hidden).paint(
        &mut canvas,
        rect100(),
        &[25.0],
        &[50.0],
        flui_foundation::geometry::DevicePixelRatio::ONE,
    );
    assert!(
        canvas.finish().is_empty(),
        "hidden interior and outer table borders"
    );
}

/// A line between rows runs between the outer sides, and there is none in a table that its sides
/// fill.
#[test]
pub(crate) fn a_line_between_rows_stays_inside_the_outer_sides() {
    let side = |width| BorderSide::new(Color::RED, width, BorderStyle::Solid);
    let border = TableBorder::symmetric(side(1.0), side(4.0));
    // The part of a side outside the table takes nothing from the line.
    let mut outside = border;
    outside.left = side(4.0).with_stroke_align(1.0);
    outside.right = side(4.0).with_stroke_align(0.5);
    for (border, width, expected) in [
        (border, 100.0, vec![(4.0, 96.0)]),
        (border, 8.0, vec![]),
        (border, 2.0, vec![]),
        (outside, 100.0, vec![(0.0, 98.0)]),
    ] {
        let mut canvas = Canvas::new();
        let rect = Rect::from_ltrb(0.0, 0.0, width, 50.0);
        let ratio = flui_foundation::geometry::DevicePixelRatio::ONE;
        border.paint(&mut canvas, rect, &[25.0], &[], ratio);
        let mut lines = Vec::new();
        for command in &canvas.finish() {
            if let DrawOp::Line { p1, p2, .. } = &command.op {
                lines.push((p1.x, p2.x));
            }
        }
        assert_eq!(lines, expected, "{width} wide");
    }
}

#[test]
pub(crate) fn hidden_edges_do_not_shorten_visible_neighboring_edges() {
    let decoration = BoxDecoration::new().set_border(Some(Border {
        top: Some(BorderSide::new(Color::RED, 10.0, BorderStyle::None)),
        bottom: Some(BorderSide::new(Color::BLUE, 12.0, BorderStyle::None)),
        left: Some(BorderSide::new(Color::GREEN, 3.0, BorderStyle::Solid)),
        right: None,
    }));
    let cmds = commands(&decoration);
    assert_eq!(cmds.len(), 1, "only the visible left side paints: {cmds:?}");
    match &cmds[0] {
        DrawOp::Rect { rect, paint } => {
            assert_eq!(*rect, Rect::from_ltrb(0.0, 0.0, 3.0, 50.0));
            assert_eq!(paint.color, Color::GREEN);
        }
        other => panic!("expected a full-height left strip, got {other:?}"),
    }
}

#[test]
pub(crate) fn paint_order_is_shadow_background_border() {
    let decoration = BoxDecoration::with_color(Color::WHITE)
        .set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            2.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![
            BoxShadow::new(Color::BLACK, Offset::new(0.0, 2.0), 4.0, 1.0).with_inset(false),
        ]));
    let cmds = commands(&decoration);
    assert_eq!(cmds.len(), 3, "shadow + background + border");
    assert!(
        matches!(
            cmds[0],
            DrawOp::BoxShadow {
                side: BoxShadowSide::Outer,
                ..
            }
        ),
        "shadows paint FIRST (behind everything)"
    );
    assert!(matches!(cmds[1], DrawOp::Rect { .. }));
    assert!(
        matches!(cmds[2], DrawOp::DRRect { .. }),
        "a uniform border strokes inside via an outer/inner pair, LAST"
    );
}

#[test]
pub(crate) fn hit_test_respects_rounded_corners() {
    let decoration =
        BoxDecoration::with_color(Color::RED).set_border_radius(Some(BorderRadius::circular(20.0)));
    let rect = rect100();

    // Center: inside.
    assert!(decoration.hit_test(rect, Offset::new(50.0, 25.0)));
    // The exact corner of the BOUNDING rect lies outside the rounded
    // shape (radius 20 cuts it off).
    assert!(!decoration.hit_test(rect, Offset::new(1.0, 1.0)));
    // Just inside the corner arc.
    assert!(decoration.hit_test(rect, Offset::new(20.0, 20.0)));
    // Outside the rect entirely.
    assert!(!decoration.hit_test(rect, Offset::new(150.0, 25.0)));
}

// ============================================================================
// `BoxShape::Circle`
// ============================================================================

/// A square rect (100x100) so the inscribed circle has a clean radius
/// (50) and center (50, 50).
fn square_rect() -> Rect<f64> {
    Rect::from_ltrb(0.0, 0.0, 100.0, 100.0)
}

#[test]
pub(crate) fn circular_hit_testing_preserves_finite_distance_ranges() {
    let decoration = BoxDecoration::new().set_shape(BoxShape::Circle);
    for radius in [
        1.0,
        2.0_f64.powi(600),
        2.0_f64.powi(-600),
        f64::MIN_POSITIVE,
    ] {
        let rect = Rect::from_ltrb(-radius, -radius, radius, radius);
        // These relative positions have fixed geometric meanings at every scale:
        // the center and half-radius diagonal are inside; the three-quarter
        // diagonal is outside the inscribed circle but inside the paint rect.
        for (position, expected) in [
            (Offset::new(0.0, 0.0), true),
            (Offset::new(radius * 0.5, radius * 0.5), true),
            (Offset::new(radius, 0.0), true),
            (Offset::new(radius * 0.75, radius * 0.75), false),
        ] {
            assert_eq!(
                decoration.hit_test(rect, position),
                expected,
                "radius {radius}, position {position:?}"
            );
        }
    }
}

#[test]
pub(crate) fn circle_uniform_border_is_a_stroked_circle_not_a_drrect() {
    let rect = square_rect(); // r = 50
    let decoration = BoxDecoration::with_color(Color::WHITE)
        .set_shape(BoxShape::Circle)
        .set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            4.0,
            BorderStyle::Solid,
        ))));
    let cmds = commands_in(rect, &decoration);

    assert_eq!(cmds.len(), 2, "background fill + stroked border");
    assert!(
        !cmds.iter().any(|c| matches!(c, DrawOp::DRRect { .. })),
        "a circular border must stroke a circle, not fill a drrect ring; commands: {cmds:?}"
    );
    match &cmds[1] {
        DrawOp::Circle {
            center,
            radius,
            paint,
            ..
        } => {
            assert_eq!(*center, Point::new(50.0, 50.0));
            // Inside-stroke convention (matching the rect/rrect
            // draw_drrect(outer, outer.inflate(-width)) path): the
            // stroke's OUTER edge lands on the fill radius (50), so the
            // stroke is centered at 50 - 4/2 = 48.
            assert_eq!(*radius, 48.0);
            assert_eq!(paint.style, PaintStyle::Stroke);
            assert_eq!(paint.stroke_width, 4.0);
            assert_eq!(paint.color, Color::BLACK);
        }
        other => panic!("expected a stroked DrawCircle border, got {other:?}"),
    }
}

/// A lerped decoration crossfades its images at constant coverage: at
/// `t = 0.25` it paints `a`'s image at 75% and adds `b`'s at 25% in a layer of
/// their own. A lone image fades in or out over the background, at its own
/// opacity times its share; the same image on both sides stays whole; a lerp
/// from a lerped decoration keeps the image that one was fading out; and
/// replacing the lerped decoration's image paints the new image alone.
#[test]
pub(crate) fn a_lerped_decoration_crossfades_its_images() {
    use flui_painting::paint::{BlendMode, Image};
    use flui_painting::styling::DecorationImage;

    let red = Image::solid_color(4, 4, Color::RED);
    let blue = Image::solid_color(4, 4, Color::BLUE);
    let green = Image::solid_color(4, 4, Color::GREEN);
    let with = |image: &Image| BoxDecoration::with_image(DecorationImage::new(image.clone()));
    // Each image the decoration paints, in order, with its opacity and blend.
    let painted = |decoration: &BoxDecoration| -> Vec<(Image, f32, BlendMode)> {
        commands(decoration)
            .into_iter()
            .filter_map(|op| match op {
                DrawOp::Image { image, paint, .. }
                | DrawOp::ImageRegion { image, paint, .. }
                | DrawOp::ImageRepeat { image, paint, .. } => Some((
                    image,
                    paint.as_ref().map_or(1.0, |paint| paint.color.opacity()),
                    paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode),
                )),
                _ => None,
            })
            .collect()
    };
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let layers = |decoration: &BoxDecoration| {
        commands(decoration)
            .iter()
            .filter(|op| matches!(op, DrawOp::SaveLayer { .. }))
            .count()
    };

    let crossfaded = BoxDecoration::lerp(&with(&red), &with(&blue), 0.25);
    let images = painted(&crossfaded);
    assert_eq!(images.len(), 2, "both images are painted: {images:?}");
    assert!(
        images[0].0 == red && near(images[0].1, 0.75) && images[0].2 == BlendMode::SrcOver,
        "a's image first, at 75%: {:?}",
        images[0]
    );
    assert!(
        images[1].0 == blue && near(images[1].1, 0.25) && images[1].2 == BlendMode::Plus,
        "b's image added to it, at 25%: {:?}",
        images[1]
    );
    assert_eq!(layers(&crossfaded), 1, "the blend has a layer of its own");

    let fading_in = painted(&BoxDecoration::lerp(
        &BoxDecoration::new(),
        &with(&red),
        0.25,
    ));
    assert!(
        fading_in.len() == 1 && near(fading_in[0].1, 0.25) && fading_in[0].2 == BlendMode::SrcOver,
        "a lone image fades in over the background: {fading_in:?}"
    );
    let half = BoxDecoration::with_image(DecorationImage::new(red.clone()).with_opacity(0.5));
    let fading_out = painted(&BoxDecoration::lerp(&half, &BoxDecoration::new(), 0.5));
    assert!(
        fading_out.len() == 1 && near(fading_out[0].1, 0.25),
        "a lone image fades out from its own opacity: {fading_out:?}"
    );

    let recolored = BoxDecoration::lerp(
        &with(&red).set_color(Some(Color::RED)),
        &with(&red).set_color(Some(Color::BLUE)),
        0.5,
    );
    let images = painted(&recolored);
    assert!(
        images.len() == 1 && near(images[0].1, 1.0) && layers(&recolored) == 0,
        "the same image on both sides stays whole: {images:?}"
    );

    let retargeted = BoxDecoration::lerp(&crossfaded, &with(&green), 0.5);
    let images = painted(&retargeted);
    let shares: Vec<(bool, bool, bool, f32)> = images
        .iter()
        .map(|(image, opacity, _)| (*image == red, *image == blue, *image == green, *opacity))
        .collect();
    assert!(
        images.len() == 3
            && images[0].0 == red
            && near(images[0].1, 0.375)
            && images[1].0 == blue
            && near(images[1].1, 0.125)
            && images[2].0 == green
            && near(images[2].1, 0.5),
        "a lerp from a blend keeps the image it was fading out: {shares:?}"
    );

    // Back to an image the blend still holds: its two shares are one layer.
    let returned = painted(&BoxDecoration::lerp(&crossfaded, &with(&red), 0.5));
    assert!(
        returned.len() == 2
            && returned[0].0 == red
            && near(returned[0].1, 0.875)
            && returned[1].0 == blue
            && near(returned[1].1, 0.125),
        "an image on both sides of a lerp is one layer: {returned:?}"
    );

    let circle = BoxDecoration::lerp(
        &with(&red).set_shape(BoxShape::Circle),
        &with(&blue).set_shape(BoxShape::Circle),
        0.5,
    );
    let scopes: Vec<&str> = commands_in(square_rect(), &circle)
        .iter()
        .filter_map(|op| match op {
            DrawOp::Save => Some("save"),
            DrawOp::ClipPath { .. } => Some("clip"),
            DrawOp::SaveLayer { .. } => Some("layer"),
            DrawOp::Image { .. } | DrawOp::ImageRegion { .. } | DrawOp::ImageRepeat { .. } => {
                Some("image")
            }
            DrawOp::RestoreLayer => Some("end layer"),
            DrawOp::Restore => Some("restore"),
            _ => None,
        })
        .collect();
    assert_eq!(
        scopes,
        [
            "save",
            "clip",
            "layer",
            "image",
            "image",
            "end layer",
            "restore"
        ],
        "a circle's blend sits in a layer inside its clip"
    );

    // The published image is b's at its share, also when the blend still holds
    // a's.
    assert!(
        crossfaded
            .image
            .as_ref()
            .is_some_and(|image| image.image == blue && (image.opacity - 0.25).abs() < 1e-9),
        "the published image is b's at 25%: {:?}",
        crossfaded.image.as_ref().map(|image| image.opacity)
    );
    let back_to_red = BoxDecoration::lerp(&crossfaded, &with(&red), 0.5);
    assert!(
        back_to_red
            .image
            .as_ref()
            .is_some_and(|image| image.image == red && (image.opacity - 0.875).abs() < 1e-9),
        "the published image is b's, merged with a's share of it"
    );

    // An endpoint whose layers are the target's keeps its blend as it is.
    let tinted = BoxDecoration::lerp(
        &crossfaded.clone().set_color(Some(Color::RED)),
        &crossfaded.clone().set_color(Some(Color::BLUE)),
        // A share where `0.75 * (1 - t) + 0.75 * t` rounds away from 0.75.
        0.002,
    );
    assert_eq!(
        tinted.image, crossfaded.image,
        "the same layers keep their image exactly"
    );
    assert_eq!(painted(&tinted), painted(&crossfaded), "and their blend");
    assert_eq!(
        BoxDecoration::lerp(&crossfaded, &crossfaded, 0.002),
        crossfaded,
        "a lerp between equal decorations is that decoration"
    );

    // A layer with no opacity is no layer.
    let invisible = BoxDecoration::with_image(DecorationImage::new(red.clone()).with_opacity(0.0));
    let images = painted(&BoxDecoration::lerp(&invisible, &with(&blue), 0.5));
    assert!(
        images.len() == 1
            && images[0].0 == blue
            && layers(&BoxDecoration::lerp(&invisible, &with(&blue), 0.5)) == 0,
        "an image with no opacity adds no layer: {images:?}"
    );

    // With no image on b's side, the published image is the strongest layer.
    let fading_blend = BoxDecoration::lerp(&crossfaded, &BoxDecoration::new(), 0.5);
    assert!(
        fading_blend
            .image
            .as_ref()
            .is_some_and(|image| image.image == red),
        "the strongest layer is published when b has no image"
    );

    // The strongest layer, not the first: blue leads a three-to-one blend.
    let blue_heavy = BoxDecoration::lerp(&with(&red), &with(&blue), 0.75);
    let fading_heavy = BoxDecoration::lerp(&blue_heavy, &BoxDecoration::new(), 0.5);
    assert!(
        fading_heavy
            .image
            .as_ref()
            .is_some_and(|image| image.image == blue),
        "the strongest layer, not the first, is published"
    );

    // A NaN `t` adds no layer rather than one of unknown opacity.
    let undefined = painted(&BoxDecoration::lerp(
        &with(&red),
        &BoxDecoration::new(),
        f64::NAN,
    ));
    assert!(
        undefined.is_empty(),
        "a NaN share paints no image: {undefined:?}"
    );

    // b publishes the same image as a blend but holds no blend: the two are
    // mixed, not taken as equal, so a's layers fade to half.
    let quarter_blue =
        BoxDecoration::with_image(DecorationImage::new(blue.clone()).with_opacity(0.25));
    let halved = painted(&BoxDecoration::lerp(&crossfaded, &quarter_blue, 0.5));
    assert!(
        halved.len() == 2 && halved[0].0 == red && near(halved[0].1, 0.375),
        "the same published image over a different blend is mixed: {halved:?}"
    );

    // A blend whose image was replaced is stale: an interior lerp toward the
    // same new image drops it, and writing the old published image back
    // paints that image alone.
    let mut stale = crossfaded.clone();
    stale.image = Some(Box::new(DecorationImage::new(green.clone())));
    let mut through = BoxDecoration::lerp(&stale, &with(&green), 0.3);
    through.image.clone_from(&crossfaded.image);
    assert_eq!(
        painted(&through).len(),
        1,
        "a stale blend does not come back through a lerp"
    );
    // Nor through a new gradient or an extrapolated endpoint: both drop it.
    assert_eq!(
        stale.clone().set_gradient(None),
        with(&green),
        "a new gradient drops a stale blend"
    );
    assert_eq!(
        BoxDecoration::lerp(&stale, &with(&blue), -1.0),
        with(&green),
        "an extrapolated endpoint drops a stale blend"
    );
    for (endpoint, t) in [
        (BoxDecoration::lerp(&stale, &with(&blue), 0.0), 0.0),
        (BoxDecoration::lerp(&with(&blue), &stale, 1.0), 1.0),
        (BoxDecoration::lerp(&with(&blue), &stale, 2.0), 2.0),
    ] {
        assert_eq!(
            endpoint,
            with(&green),
            "the endpoint at t = {t} drops a stale blend"
        );
    }
    // A live blend survives every endpoint.
    for t in [0.0, -1.0] {
        assert_eq!(
            BoxDecoration::lerp(&crossfaded, &with(&green), t),
            crossfaded,
            "the endpoint at t = {t} keeps a live blend"
        );
    }
    for t in [1.0, 2.0] {
        assert_eq!(
            BoxDecoration::lerp(&with(&green), &crossfaded, t),
            crossfaded,
            "the endpoint at t = {t} keeps a live blend"
        );
    }

    // b's image invisible and in no layer of a's: the strongest layer is
    // published instead.
    let unseen = BoxDecoration::with_image(DecorationImage::new(green.clone()).with_opacity(0.0));
    let toward_unseen = BoxDecoration::lerp(&crossfaded, &unseen, 0.5);
    assert!(
        toward_unseen
            .image
            .as_ref()
            .is_some_and(|image| image.image == red),
        "an invisible target leaves the strongest layer published"
    );

    // An opacity past one counts as one, as paint draws it, so the shares
    // still add up to full coverage.
    let overdriven = BoxDecoration::with_image(DecorationImage::new(red.clone()).with_opacity(2.0));
    let images = painted(&BoxDecoration::lerp(&overdriven, &with(&blue), 0.5));
    assert!(
        images.len() == 2 && near(images[0].1, 0.5) && near(images[1].1, 0.5),
        "an overdriven image takes its share of one: {images:?}"
    );

    // An infinite opacity counts as one, as paint draws it.
    let boundless =
        BoxDecoration::with_image(DecorationImage::new(red.clone()).with_opacity(f64::INFINITY));
    let images = painted(&BoxDecoration::lerp(&boundless, &BoxDecoration::new(), 0.5));
    assert!(
        images.len() == 1 && near(images[0].1, 0.5),
        "an infinite opacity fades as an opaque image: {images:?}"
    );

    // When b is itself a blend, the published image is b's own, not its last
    // layer: back_to_red publishes red, though blue is its last layer.
    let onto_blend = BoxDecoration::lerp(&with(&green), &back_to_red, 0.5);
    assert!(
        onto_blend
            .image
            .as_ref()
            .is_some_and(|image| image.image == red),
        "b's own published image is published: {:?}",
        onto_blend.image.as_ref().map(|image| image.opacity)
    );

    // Four images blended evenly, then lerped a little toward back_to_red:
    // six layers, b's own red among the weakest and blue weaker still, after
    // it. The cap keeps red, drops blue and the weakest of the four, and the
    // kept layers still cover the box.
    let even: Vec<Image> = [Color::GREEN, Color::BLACK, Color::WHITE, Color::TRANSPARENT]
        .iter()
        .map(|color| Image::solid_color(4, 4, *color))
        .collect();
    let mut four = with(&even[0]);
    for (index, image) in even.iter().enumerate().skip(1) {
        #[expect(clippy::cast_precision_loss, reason = "a share of four images")]
        let t = 1.0 / (index as f64 + 1.0);
        four = BoxDecoration::lerp(&four, &with(image), t);
    }
    let toward_red = BoxDecoration::lerp(&four, &back_to_red, 0.1);
    let kept = painted(&toward_red);
    let coverage: f32 = kept.iter().map(|(_, opacity, _)| opacity).sum();
    assert!(
        kept.len() == 4
            && kept.iter().any(|(image, _, _)| *image == red)
            && !kept.iter().any(|(image, _, _)| *image == blue)
            && (coverage - 1.0).abs() < 0.01
            && toward_red
                .image
                .as_ref()
                .is_some_and(|image| image.image == red),
        "b's own image kept and published, a later weaker layer dropped: {:?}",
        kept.iter()
            .map(|(_, opacity, _)| opacity)
            .collect::<Vec<_>>()
    );

    // A blend keeps its images when its gradient is replaced.
    let gradient = flui_painting::styling::Gradient::Linear(
        flui_painting::styling::LinearGradient::horizontal([Color::RED, Color::BLUE]),
    );
    let regraded = crossfaded.clone().set_gradient(Some(gradient));
    assert_eq!(
        painted(&regraded).len(),
        2,
        "the blend outlives a new gradient"
    );

    // Past four layers the weakest other one goes, the incoming image stays,
    // and the kept layers still cover the box.
    let colors = [
        Color::RED,
        Color::BLUE,
        Color::GREEN,
        Color::BLACK,
        Color::WHITE,
    ];
    let images: Vec<Image> = colors
        .iter()
        .map(|color| Image::solid_color(4, 4, *color))
        .collect();
    let mut chained = with(&images[0]);
    for (index, image) in images.iter().enumerate().skip(1) {
        let t = if index == images.len() - 1 { 0.1 } else { 0.5 };
        chained = BoxDecoration::lerp(&chained, &with(image), t);
    }
    let kept = painted(&chained);
    let coverage: f32 = kept.iter().map(|(_, opacity, _)| opacity).sum();
    assert!(
        kept.len() == 4
            && kept.iter().any(|(image, _, _)| *image == images[4])
            && (coverage - 1.0).abs() < 0.01,
        "four layers, the incoming one among them, still covering the box: {:?}",
        kept.iter()
            .map(|(_, opacity, _)| opacity)
            .collect::<Vec<_>>()
    );

    let mut replaced = crossfaded;
    replaced.image = Some(Box::new(DecorationImage::new(blue.clone())));
    let images = painted(&replaced);
    assert!(
        images.len() == 1 && images[0].0 == blue && near(images[0].1, 1.0),
        "a replaced image is painted alone: {images:?}"
    );
}

#[test]
pub(crate) fn inset_shadow_paints_inside_padding_box_below_border() {
    let rect = Rect::from_xywh(10.0, 20.0, 100.0, 60.0);
    let decoration = BoxDecoration::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(16.0)))
        .set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            6.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![
            BoxShadow::new(Color::BLACK, Offset::new(0.0, 4.0), 8.0, 0.0),
            BoxShadow::new(Color::BLACK, Offset::new(2.0, 3.0), 6.0, 1.0).with_inset(true),
        ]));
    let mut canvas = Canvas::new();
    decoration.paint(
        &mut canvas,
        rect,
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    let dl = canvas.finish();
    let cmds: Vec<_> = dl.iter().collect();
    assert_eq!(
        cmds.len(),
        4,
        "outer shadow + background + inset shadow + border"
    );
    assert!(matches!(
        cmds[0].op,
        DrawOp::BoxShadow {
            side: BoxShadowSide::Outer,
            ..
        }
    ));
    assert!(matches!(cmds[1].op, DrawOp::RRect { .. }));
    match cmds[2].op {
        DrawOp::BoxShadow {
            silhouette,
            offset,
            side: BoxShadowSide::Inset { spread, .. },
            ..
        } => {
            let padding_rrect = cmds[2].payload(*silhouette);
            assert_eq!(
                padding_rrect.rect,
                Rect::from_xywh(16.0, 26.0, 88.0, 48.0),
                "inset shadow silhouette must deflate by the 6px border to the padding edge"
            );
            assert_eq!(
                padding_rrect.top_left,
                flui_foundation::geometry::Radius::circular(10.0),
                "padding corner radius must deflate from 16px to 10px"
            );
            assert_eq!(*offset, Offset::new(2.0, 3.0));
            assert_eq!(*spread, 1.0);
        }
        other => panic!("expected an inset DrawOp::BoxShadow before border, got {other:?}"),
    }
    assert!(matches!(cmds[3].op, DrawOp::DRRect { .. }));
}

/// A silhouette drawn by itself is a shape, whose corners are fitted to its sides; the one a
/// border leaves is recorded with the corners of the border's hole
/// (`overlapping_radii_are_fitted_once_for_every_edge`).
#[test]
pub(crate) fn an_inset_silhouette_drawn_by_itself_is_fitted_to_its_sides() {
    let rect = Rect::from_ltrb(0.0, 0.0, 100.0, 40.0);
    let (round, square) = (Radius::circular(50.0), Radius::circular(0.0));
    let silhouette = RRect::from_rect_and_corners(rect, round, round, square, square);
    let mut canvas = Canvas::new();
    canvas.draw_box_shadow(
        silhouette,
        BoxShadowSide::inset(1.0),
        Offset::ZERO,
        flui_painting::BlurSigma::ZERO,
        Color::BLACK,
    );
    let list = canvas.finish();
    let commands: Vec<_> = list.iter().collect();
    let [command] = &commands[..] else {
        panic!("one shadow, not {}", commands.len());
    };
    let DrawOp::BoxShadow { silhouette, .. } = command.op else {
        panic!("a box shadow, not {:?}", command.op);
    };
    let recorded = command.payload(*silhouette);
    assert_eq!(recorded.rect, rect);
    assert_eq!(recorded.top_left, Radius::circular(40.0));
    assert_eq!(recorded.top_right, Radius::circular(40.0));
}

#[test]
pub(crate) fn decoration_image_filter_quality_propagates_to_display_list() {
    use flui_painting::paint::{FilterQuality, Image};
    use flui_painting::styling::DecorationImage;

    let image = Image::solid_color(4, 4, Color::BLUE);
    let default_dec = DecorationImage::new(image.clone());
    assert_eq!(default_dec.filter_quality, FilterQuality::Low);

    let recorded_quality = |decoration: &BoxDecoration| -> Vec<Option<FilterQuality>> {
        commands(decoration)
            .into_iter()
            .filter_map(|op| match op {
                DrawOp::ImageRegion { paint, .. } => Some(paint.map(|paint| paint.filter_quality)),
                _ => None,
            })
            .collect()
    };

    assert_eq!(
        recorded_quality(&BoxDecoration::with_image(default_dec)),
        vec![None],
        "default FilterQuality::Low at full opacity omits an extra Paint allocation"
    );

    for quality in [
        FilterQuality::None,
        FilterQuality::Medium,
        FilterQuality::High,
    ] {
        let dec = BoxDecoration::with_image(
            DecorationImage::new(image.clone()).with_filter_quality(quality),
        );
        assert_eq!(
            recorded_quality(&dec),
            vec![Some(quality)],
            "DecorationImage::with_filter_quality({quality:?}) reaches DrawOp::ImageRegion"
        );
    }

    // Two layers with distinct `filter_quality` stay distinct during `BoxDecoration::lerp`.
    let medium = BoxDecoration::with_image(
        DecorationImage::new(image.clone()).with_filter_quality(FilterQuality::Medium),
    );
    let high = BoxDecoration::with_image(
        DecorationImage::new(image).with_filter_quality(FilterQuality::High),
    );
    let blended = BoxDecoration::lerp(&medium, &high, 0.5);
    assert_eq!(
        recorded_quality(&blended),
        vec![Some(FilterQuality::Medium), Some(FilterQuality::High)],
        "lerp keeps distinct filter_quality layers apart"
    );
}

/// A circle's image is cut to the circle's own path, which a renderer clips where it stands as
/// it draws the circle's fill (ADR-0425 §4), and not to a rounded rectangle of the same bounds,
/// whose edges it fits to the device grid.
///
/// Red-check: clip with `clip_rrect` and no path clips.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -                    canvas.clip_path_with(
/// -                        &Path::circle(circle.center, circle.radius),
/// -                        ClipOp::Intersect,
/// -                        Clip::AntiAlias,
/// -                    );
/// +                    canvas.clip_rrect_with(circle_rrect(*circle), ClipOp::Intersect, Clip::AntiAlias);
/// ```
#[test]
pub(crate) fn a_circle_cuts_its_image_where_it_stands() {
    use flui_painting::paint::{ClipOp, Image};
    use flui_painting::styling::DecorationImage;

    let image = DecorationImage::new(Image::solid_color(4, 4, Color::RED));
    let mut canvas = Canvas::new();
    BoxDecoration::with_image(image)
        .set_shape(BoxShape::Circle)
        .paint(
            &mut canvas,
            Rect::from_xywh(10.5, 20.0, 60.0, 40.0),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    let list = canvas.finish();
    let cuts: Vec<_> = list
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::ClipPath { path, clip_op, .. } => {
                Some((command.payload(*path).oval_hint(), *clip_op))
            }
            DrawOp::ClipRRect { clip_op, .. } => Some((None, *clip_op)),
            _ => None,
        })
        .collect();
    assert_eq!(
        cuts,
        [(
            Some(Rect::from_xywh(20.5, 20.0, 40.0, 40.0)),
            ClipOp::Intersect
        )]
    );
}

/// One recorded box shadow.
#[derive(Debug, PartialEq)]
struct Cast {
    silhouette: RRect,
    side: BoxShadowSide,
    offset: Offset<f64>,
    sigma: BlurSigma,
    color: Color,
}

/// Every box shadow `decoration` records over `rect`, in paint order.
fn cast_in(rect: Rect<f64>, decoration: &BoxDecoration) -> Vec<Cast> {
    let mut canvas = Canvas::new();
    decoration.paint(
        &mut canvas,
        rect,
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    canvas
        .finish()
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::BoxShadow {
                silhouette,
                side,
                offset,
                sigma,
                color,
            } => Some(Cast {
                silhouette: *command.payload(*silhouette),
                side: *side,
                offset: *offset,
                sigma: *sigma,
                color: *color,
            }),
            _ => None,
        })
        .collect()
}

/// The outer and inner edge of the one ring `decoration` records over `rect`.
fn ring_in(rect: Rect<f64>, decoration: &BoxDecoration) -> (RRect, RRect) {
    let mut canvas = Canvas::new();
    decoration.paint(
        &mut canvas,
        rect,
        flui_foundation::geometry::DevicePixelRatio::ONE,
        DecorationPaintOptions::default(),
    );
    let list = canvas.finish();
    let rings: Vec<(RRect, RRect)> = list
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::DRRect { rrects, .. } => {
                let nested = command.payload(*rrects);
                Some((nested.outer, nested.inner))
            }
            _ => None,
        })
        .collect();
    let [ring] = rings[..] else {
        panic!("expected one ring, got {rings:?}");
    };
    ring
}

fn side(color: Color, width: f64) -> BorderSide {
    BorderSide::new(color, width, BorderStyle::Solid)
}

/// An outer shadow is recorded at its own offset and in its own colour, blurred
/// by the sigma its blur radius has in Flutter and Skia (0.57735 r + 0.5, none
/// for a radius of zero or below) and never lifted as an elevation, whatever
/// the box's shape. Without a blur a circle's is the circle at the offset and
/// no box shadow, which a renderer fits to the device grid (ADR-0425 §4).
///
/// Red-check: record `draw_shadow` with the blur radius as the elevation and no row casts a box
/// shadow.
/// ```diff
/// src/styling/box_shadow_paint.rs
/// -    canvas.draw_shadow_of(silhouette, side, shadow.offset, sigma, shadow.color);
/// +    canvas.draw_shadow(
/// +        &crate::paint::Path::from_rrect(silhouette),
/// +        shadow.color,
/// +        shadow.blur_radius.max(0.0),
/// +    );
/// ```
///
/// Red-check: record the circle's sharp shadow as a box shadow and its row finds no circle.
/// ```diff
/// src/styling/box_shadow_paint.rs
/// -        && side == BoxShadowSide::Outer
/// +        && side != BoxShadowSide::Outer
/// ```
#[test]
pub(crate) fn an_outer_shadow_keeps_its_offset_blur_and_color() {
    let rect = square_rect();
    let color = Color::rgba(10, 20, 30, 77);
    let shapes = [
        (
            "rectangle",
            BoxDecoration::new(),
            RRect::from_rect_circular(rect, 0.0),
        ),
        (
            "rounded rectangle",
            BoxDecoration::new().set_border_radius(Some(BorderRadius::circular(12.0))),
            RRect::from_rect_circular(rect, 12.0),
        ),
        (
            "circle",
            BoxDecoration::new().set_shape(BoxShape::Circle),
            RRect::from_rect_circular(rect, 50.0),
        ),
    ];
    for (shape, decoration, silhouette) in shapes {
        for (blur_radius, sigma) in [
            (0.0, 0.0),
            (-3.0, 0.0),
            (0.05, 0.05 * 0.577_35 + 0.5),
            (1.0, 0.577_35 + 0.5),
            (15.0, 15.0 * 0.577_35 + 0.5),
        ] {
            let offset = Offset::new(-3.0, 5.0);
            let decoration = decoration.clone().set_box_shadow(Some(vec![BoxShadow::new(
                color,
                offset,
                blur_radius,
                0.0,
            )]));
            if decoration.shape == BoxShape::Circle && sigma == 0.0 {
                let ops = commands_in(rect, &decoration);
                let [
                    DrawOp::Circle {
                        center,
                        radius,
                        paint,
                    },
                ] = &ops[..]
                else {
                    panic!("{shape}, blur radius {blur_radius}: one circle, got {ops:?}");
                };
                assert_eq!(
                    (*center, *radius, paint.color, paint.style),
                    (Point::new(47.0, 55.0), 50.0, color, PaintStyle::Fill),
                    "{shape}, blur radius {blur_radius}"
                );
                continue;
            }
            assert_eq!(
                cast_in(rect, &decoration),
                [Cast {
                    silhouette,
                    side: BoxShadowSide::Outer,
                    offset,
                    sigma: BlurSigma::try_new(sigma).expect("a sigma in range"),
                    color,
                }],
                "{shape}, blur radius {blur_radius}"
            );
            assert!(
                !commands_in(rect, &decoration)
                    .iter()
                    .any(|op| matches!(op, DrawOp::Shadow { .. })),
                "{shape}: a box shadow is no elevation"
            );
        }
    }
}

/// The spread moves a shadow's edges out and its corners with them by the outset-adjusted radius
/// of CSS Backgrounds 3: with `coverage` twice the smaller of `rx / width` and `ry / height`, a
/// radius of at most the spread grows by
/// `spread * (1 - (1 - r / spread)^3 * (1 - coverage^3))`, a wider one, or any corner of a
/// coverage past one, by the spread. So a square corner stays square and a round box, whose
/// coverage is one, casts the circle a `BoxShape::Circle` of its size casts. A negative spread
/// moves both in, a corner to square at least, and a box spread to nothing casts nothing.
///
/// Red-check: leave `coverage` out and the round box of 20 casts corners of 31.11.
/// ```diff
/// src/styling/box_shadow_paint.rs
/// -            let short = (1.0 - radius / spread).powi(3) * (1.0 - coverage.powi(3));
/// +            let short = (1.0 - radius / spread).powi(3);
/// ```
///
/// Red-check: grow the radii by `RRect::inflate` and the square corner comes out with the spread as
/// its radius.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -                CastShape::RRect(shadow_outset(&self.rrect(rect), spread))
/// +                CastShape::RRect(self.rrect(rect).inflate(spread))
/// ```
#[test]
pub(crate) fn a_shadow_spread_shapes_its_corners_by_the_css_curve() {
    let rect = square_rect();
    let spread_by = |rect: Rect<f64>, radii: BorderRadius, spread: f64| {
        cast_in(
            rect,
            &BoxDecoration::new()
                .set_border_radius(Some(radii))
                .set_box_shadow(Some(vec![BoxShadow::new(
                    Color::BLACK,
                    Offset::ZERO,
                    0.0,
                    spread,
                )])),
        )
    };
    let sized = |width: f64, height: f64| Rect::from_xywh(5.0, 7.0, width, height);
    let round = |radius: f64| Radius::circular(radius);
    for (what, rect, radius, spread, expected) in [
        ("a square corner", rect, round(0.0), 8.0, round(0.0)),
        (
            "a small corner",
            rect,
            round(1.0),
            8.0,
            round(3.640_667_875),
        ),
        ("half the spread", rect, round(4.0), 8.0, round(11.000_512)),
        ("the spread", rect, round(8.0), 8.0, round(16.0)),
        ("past the spread", rect, round(16.0), 8.0, round(24.0)),
        ("no spread", rect, round(16.0), 0.0, round(16.0)),
        ("moved in", rect, round(16.0), -6.0, round(10.0)),
        ("moved in to square", rect, round(4.0), -6.0, round(0.0)),
        (
            "an elliptical corner, each axis by itself",
            rect,
            Radius::new(4.0, 16.0),
            8.0,
            Radius::new(11.000_512, 24.0),
        ),
        (
            "a round box",
            sized(20.0, 20.0),
            round(10.0),
            30.0,
            round(40.0),
        ),
        (
            "an elliptical box",
            sized(60.0, 20.0),
            Radius::new(30.0, 10.0),
            40.0,
            Radius::new(70.0, 50.0),
        ),
        ("a pill", sized(200.0, 40.0), round(20.0), 10.0, round(30.0)),
        (
            "a pill spread past its radius",
            sized(200.0, 40.0),
            round(20.0),
            30.0,
            round(48.897_777_777_777_78),
        ),
    ] {
        let [cast] = &spread_by(rect, BorderRadius::all(radius), spread)[..] else {
            panic!("{what}: one shadow");
        };
        assert_eq!(cast.silhouette.rect, rect.inflate(spread, spread), "{what}");
        let silhouette = &cast.silhouette;
        for corner in [
            silhouette.top_left,
            silhouette.top_right,
            silhouette.bottom_right,
            silhouette.bottom_left,
        ] {
            assert!(
                (corner.x - expected.x).abs() < 1e-9 && (corner.y - expected.y).abs() < 1e-9,
                "{what}: {corner:?}, not {expected:?}"
            );
        }
    }
    // One corner past the middle of both its sides, the others square.
    let lone = BorderRadius::only(round(15.0), Radius::ZERO, Radius::ZERO, Radius::ZERO);
    let [cast] = &spread_by(sized(20.0, 20.0), lone, 30.0)[..] else {
        panic!("one shadow");
    };
    assert_eq!(
        (cast.silhouette.top_left, cast.silhouette.bottom_right),
        (round(45.0), Radius::ZERO),
        "a corner past the middle of its box"
    );
    // Fully rounded corners and `BoxShape::Circle` are one shape, and cast one shadow.
    let shadow = BoxShadow::new(Color::BLACK, Offset::new(3.0, -2.0), 6.0, 30.0);
    let box_shadow = |shape: BoxDecoration| {
        cast_in(sized(20.0, 20.0), &shape.set_box_shadow(Some(vec![shadow])))
    };
    let rounded = BoxDecoration::new().set_border_radius(Some(BorderRadius::circular(10.0)));
    assert_eq!(
        box_shadow(rounded),
        box_shadow(BoxDecoration::new().set_shape(BoxShape::Circle)),
        "a round box and a circle"
    );
    assert!(
        spread_by(rect, BorderRadius::all(Radius::ZERO), -50.0).is_empty(),
        "a box spread to nothing casts nothing"
    );
    // A circle stays a circle at any spread, one far past its radius included.
    for (spread, radius) in [(8.0, Some(58.0)), (200.0, Some(250.0)), (-60.0, None)] {
        let ring = |blur| {
            BoxDecoration::new()
                .set_shape(BoxShape::Circle)
                .set_box_shadow(Some(vec![BoxShadow::new(
                    Color::BLACK,
                    Offset::ZERO,
                    blur,
                    spread,
                )]))
        };
        let blurred: Vec<RRect> = cast_in(rect, &ring(2.0))
            .into_iter()
            .map(|cast| cast.silhouette)
            .collect();
        let expected: Vec<RRect> = radius
            .map(|radius| RRect::from_rect_circular(rect.inflate(spread, spread), radius))
            .into_iter()
            .collect();
        assert_eq!(blurred, expected, "a blurred circle, spread {spread}");
        let sharp: Vec<f64> = commands_in(rect, &ring(0.0))
            .iter()
            .map(|op| match op {
                DrawOp::Circle { radius, .. } => *radius,
                other => panic!("a sharp circle, spread {spread}: {other:?}"),
            })
            .collect();
        assert_eq!(
            sharp,
            Vec::from_iter(radius),
            "a sharp circle, spread {spread}"
        );
    }
}

/// Radii that overlap are fitted to the box once, and everything else is
/// derived from the fitted ones: the fill, the border's outer and inner edge,
/// the padding box an inset shadow is cast in, an outer shadow's spread and a
/// table's border.
///
/// Red-check: derive the edges from the radii as authored, without fitting them to the box.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -        authored.normalized()
/// +        authored
/// ```
#[test]
pub(crate) fn overlapping_radii_are_fitted_once_for_every_edge() {
    // A side of 40 holds one radius of 100 as 40, and 100 beside 50 as two
    // thirds and one third.
    let rect = Rect::from_ltrb(0.0, 0.0, 200.0, 40.0);
    let corners = |top: f64, bottom: f64| {
        BorderRadius::only(
            Radius::circular(top),
            Radius::circular(top),
            Radius::circular(bottom),
            Radius::circular(bottom),
        )
    };
    let near = |radius: Radius<f64>, x: f64, y: f64| {
        (radius.x - x).abs() < 1e-9 && (radius.y - y).abs() < 1e-9
    };
    let shadow =
        |inset: bool| BoxShadow::new(Color::BLACK, Offset::ZERO, 0.0, 4.0).with_inset(inset);
    for (authored, top, bottom) in [
        (corners(100.0, 0.0), 40.0, 0.0),
        (corners(100.0, 50.0), 80.0 / 3.0, 40.0 / 3.0),
    ] {
        let decoration = BoxDecoration::with_color(Color::WHITE)
            .set_border_radius(Some(authored))
            .set_border(Some(Border::all(BorderSide::new(
                Color::RED,
                2.0,
                BorderStyle::Solid,
            ))))
            .set_box_shadow(Some(vec![shadow(false), shadow(true)]));
        let (outer, inner) = ring_in(rect, &decoration);
        let inner_bottom = (bottom - 2.0_f64).max(0.0);
        assert!(
            near(outer.top_left, top, top) && near(outer.bottom_right, bottom, bottom),
            "{authored:?}: outer {outer:?}"
        );
        assert!(
            near(inner.top_left, top - 2.0, top - 2.0)
                && near(inner.bottom_right, inner_bottom, inner_bottom),
            "{authored:?}: inner {inner:?}"
        );
        let [outside, inside] = &cast_in(rect, &decoration)[..] else {
            panic!("an outer and an inset shadow");
        };
        assert!(
            near(outside.silhouette.top_left, top + 4.0, top + 4.0),
            "{authored:?}: outer shadow {outside:?}"
        );
        assert_eq!(inside.silhouette, inner, "{authored:?}: the padding box");

        let uneven = BoxDecoration::new()
            .set_border_radius(Some(authored))
            .set_border(Some(Border {
                top: Some(side(Color::RED, 4.0)),
                left: Some(side(Color::RED, 2.0)),
                right: None,
                bottom: None,
            }));
        let (_, inner) = ring_in(rect, &uneven);
        assert!(
            near(inner.top_left, top - 2.0, top - 4.0) && near(inner.top_right, top, top - 4.0),
            "{authored:?}: uneven inner {inner:?}"
        );

        let mut canvas = Canvas::new();
        let mut table = TableBorder::all(BorderSide::new(Color::RED, 2.0, BorderStyle::Solid));
        table.border_radius = authored;
        table.paint(
            &mut canvas,
            rect,
            &[],
            &[],
            flui_foundation::geometry::DevicePixelRatio::ONE,
        );
        let list = canvas.finish();
        let ring = list.iter().next().expect("the table's outer border");
        let DrawOp::DRRect { rrects, .. } = ring.op else {
            panic!("expected a ring, got {ring:?}");
        };
        assert!(
            near(ring.payload(*rrects).inner.top_left, top - 2.0, top - 2.0),
            "{authored:?}: the table's inner edge"
        );
    }
}

/// The bands `decoration` paints in `rect`.
fn bands_in(rect: Rect<f64>, decoration: &BoxDecoration) -> Vec<BorderBand> {
    let list = flui_painting::testing::record(|canvas| {
        decoration.paint(
            canvas,
            rect,
            flui_foundation::geometry::DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    });
    list.iter()
        .filter_map(|command| match command.op {
            DrawOp::Border { band } => Some(*command.payload(*band)),
            _ => None,
        })
        .collect()
}

/// The colours of the sides `widths` wide, which one without a width has none of.
fn shown(widths: [f64; 4], colors: [Color; 4]) -> [Color; 4] {
    [0, 1, 2, 3].map(|side| {
        if widths[side] > 0.0 {
            colors[side]
        } else {
            Color::TRANSPARENT
        }
    })
}

/// A circle's border whose sides differ in width or colour is one band about the circle, which a
/// renderer draws where it stands as it draws the circle's fill (ADR-0425 §4). An inset shadow is
/// cast in the band's hole, each corner a quarter ellipse about the centre less the sides beside
/// it, and none where the sides leave no hole.
///
/// Red-check: leave the band on the grid.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -    band.edges = edges;
/// ```
///
/// Red-check: cast the shadow in the whole circle.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -            Some(border) => border.inner_edge(&outer),
/// +            Some(_) => outer,
/// ```
#[test]
pub(crate) fn a_circle_border_of_sides_that_differ_is_one_band() {
    let rect = square_rect();
    for (widths, last) in [
        ([4.0, 2.0, 0.0, 10.0], Color::RED),
        ([4.0, 2.0, 0.0, 10.0], Color::BLUE),
        // A side past the centre at 50.
        ([4.0, 60.0, 2.0, 10.0], Color::RED),
        ([4.0, 60.0, 2.0, 10.0], Color::BLUE),
        // Sides that pass each other.
        ([70.0, 60.0, 32.0, 4.0], Color::BLUE),
        ([8.0; 4], Color::BLUE),
    ] {
        let [left, top, right, bottom] = widths;
        let decoration = BoxDecoration::new()
            .set_shape(BoxShape::Circle)
            .set_border(Some(Border {
                top: Some(side(Color::RED, top)),
                right: Some(side(Color::RED, right)),
                bottom: Some(side(last, bottom)),
                left: Some(side(Color::RED, left)),
            }))
            .set_box_shadow(Some(vec![BoxShadow::inner(
                Color::BLACK,
                Offset::ZERO,
                4.0,
                0.0,
            )]));
        let mut band = BorderBand::new(
            RRect::from_rect_circular(rect, 50.0),
            EdgeInsets::new(top, right, bottom, left),
            shown(widths, [Color::RED, Color::RED, Color::RED, last]),
        );
        band.edges = EdgePlacement::AsRecorded;
        assert_eq!(bands_in(rect, &decoration), [band]);
        let casts: Vec<RRect> = cast_in(rect, &decoration)
            .iter()
            .map(|cast| cast.silhouette)
            .collect();
        let reach = |width: f64| (50.0 - width).max(0.0);
        let hole = RRect::from_rect_and_corners(
            Rect::from_ltrb(left, top, 100.0 - right, 100.0 - bottom),
            Radius::new(reach(left), reach(top)),
            Radius::new(reach(right), reach(top)),
            Radius::new(reach(right), reach(bottom)),
            Radius::new(reach(left), reach(bottom)),
        );
        let expected = if left + right < 100.0 {
            vec![hole]
        } else {
            Vec::new()
        };
        assert_eq!(casts, expected, "{widths:?}");
    }
}

/// A border whose sides differ in colour is one band where two of them meet, which rounds its
/// corners, and rectangles where no two do. One that hides every side paints nothing.
#[test]
pub(crate) fn a_border_of_several_colors_is_one_band_where_its_sides_meet() {
    let rect = square_rect();
    let round = Some(BorderRadius::circular(20.0));
    let border = |[left, top, right, bottom]: [f64; 4]| Border {
        top: Some(side(Color::GREEN, top)),
        right: Some(side(Color::BLUE, right)),
        bottom: Some(side(Color::BLACK, bottom)),
        left: Some(side(Color::RED, left)),
    };
    let colors = [Color::RED, Color::GREEN, Color::BLUE, Color::BLACK];
    for (widths, radius) in [
        ([4.0, 2.0, 1.0, 8.0], None),
        ([4.0, 2.0, 1.0, 8.0], round),
        ([4.0, 0.0, 1.0, 0.0], round),
    ] {
        let [left, top, right, bottom] = widths;
        let decoration = BoxDecoration::new()
            .set_border(Some(border(widths)))
            .set_border_radius(radius);
        let outer = RRect::from_rect_circular(rect, if radius.is_some() { 20.0 } else { 0.0 });
        let insets = EdgeInsets::new(top, right, bottom, left);
        assert_eq!(
            bands_in(rect, &decoration),
            [BorderBand::new(outer, insets, shown(widths, colors))]
        );
        assert_eq!(commands_in(rect, &decoration).len(), 1);
    }

    let apart = BoxDecoration::new().set_border(Some(border([4.0, 0.0, 1.0, 0.0])));
    let drawn = commands_in(rect, &apart);
    assert!(
        matches!(drawn[..], [DrawOp::Rect { .. }, DrawOp::Rect { .. }]),
        "{drawn:?}"
    );
    for radius in [None, round] {
        let hidden = BoxDecoration::new()
            .set_border(Some(border([0.0; 4])))
            .set_border_radius(radius);
        assert!(commands_in(rect, &hidden).is_empty());
    }
}

/// The corners of a table's outer border are round whatever the colours of its sides.
#[test]
pub(crate) fn a_table_border_of_two_colors_has_round_corners() {
    let line = side(Color::RED, 2.0);
    let border = TableBorder::new(line, line, side(Color::BLUE, 2.0), line, line, line)
        .with_border_radius(BorderRadius::circular(12.0));
    let list = flui_painting::testing::record(|canvas| {
        border.paint(
            canvas,
            square_rect(),
            &[],
            &[],
            flui_foundation::geometry::DevicePixelRatio::ONE,
        );
    });
    let bands: Vec<BorderBand> = list
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::Border { band } => Some(*command.payload(*band)),
            _ => None,
        })
        .collect();
    assert_eq!(
        bands,
        [BorderBand::new(
            RRect::from_rect_circular(square_rect(), 12.0),
            EdgeInsets::all(2.0),
            [Color::RED, Color::RED, Color::RED, Color::BLUE],
        )]
    );
}

/// Whatever a decoration draws of its colour, gradient, borders and inset shadows lies in the
/// bounds it states before it is painted, which are the rect it is given moved out by what of its
/// border lies outside. An outer shadow, an image and a border side wider than the box leave them,
/// and such a decoration states none.
///
/// Fails against bounds stated of every decoration: a hidden box's outer shadow, or the border of
/// a box thinner than it, is then missing where it comes into view.
#[test]
pub(crate) fn a_decoration_stays_in_the_bounds_it_states() {
    let side = |width: f64| BorderSide::new(Color::RED, width, BorderStyle::Solid);
    let uneven = |left: f64, top: f64| Border {
        top: Some(side(top)),
        right: Some(BorderSide::new(Color::BLUE, 1.0, BorderStyle::Solid)),
        bottom: None,
        left: Some(side(left)),
    };
    // Each with the width it has outside the box.
    let borders = [
        (None, 0.0),
        (Some(Border::all(side(0.0))), 0.0),
        (Some(Border::all(side(3.0).with_stroke_align(1.0))), 3.0),
        (Some(Border::all(side(40.0))), 0.0),
        (Some(uneven(4.0, 9.0)), 0.0),
        (Some(uneven(90.0, 45.0)), 0.0),
    ];
    let radii = [
        None,
        Some(BorderRadius::circular(8.0)),
        Some(BorderRadius::circular(500.0)),
        Some(BorderRadius::elliptical(30.0, 2.0)),
    ];
    let inset = BoxShadow::inner(Color::BLACK, Offset::new(30.0, -40.0), 12.0, 5.0);
    let rect = Rect::from_ltrb(10.3, 20.7, 110.3, 70.7);
    for (border, outside) in borders {
        for radius in radii {
            for shape in [BoxShape::Rectangle, BoxShape::Circle] {
                for ratio in [1.0, 1.5, 3.0] {
                    let decoration = BoxDecoration::with_color(Color::GREEN)
                        .set_border(border)
                        .set_border_radius(radius.filter(|_| shape == BoxShape::Rectangle))
                        .set_box_shadow(Some(vec![inset]))
                        .set_shape(shape);
                    let ratio = flui_foundation::geometry::DevicePixelRatio::try_new(ratio)
                        .expect("a finite ratio");
                    let stated = decoration.ink_bounds(rect, ratio).expect("it states them");
                    let outside = if outside > 0.0 {
                        flui_foundation::geometry::resolve_stroke_width(outside, ratio).get()
                    } else {
                        0.0
                    };
                    assert_eq!(stated, rect.expand(outside), "{decoration:?}");
                    let list = |decoration: &BoxDecoration| {
                        flui_painting::testing::record(|canvas| {
                            let options = DecorationPaintOptions::default();
                            decoration.paint(canvas, rect, ratio, options);
                        })
                    };
                    let stays = |drawn: Rect<f64>| {
                        assert!(
                            stated.expand(1e-9).contains_rect(&drawn),
                            "{drawn:?}: {decoration:?} at {ratio:?}"
                        );
                    };
                    // The extent of a stroke is wider than its ink, which a ring's is told by.
                    let ring = list(&decoration)
                        .iter()
                        .find_map(|command| match command.op {
                            DrawOp::Circle {
                                center,
                                radius,
                                paint,
                            } if paint.style == PaintStyle::Stroke => {
                                let across = 2.0 * radius + paint.stroke_width;
                                Some(Rect::from_center_size(*center, Size::new(across, across)))
                            }
                            _ => None,
                        });
                    let rest = match ring {
                        Some(ring) => {
                            stays(ring);
                            list(&decoration.clone().set_border(None))
                        }
                        None => list(&decoration),
                    };
                    let drawn = rest
                        .damage_extent()
                        .and_then(flui_painting::DamageExtent::covering_rect);
                    stays(drawn.expect("it draws in a bounded place"));
                }
            }
        }
    }

    // A side as wide as the box fills it, whichever side it is.
    let whole = Rect::from_ltrb(10.0, 20.0, 110.0, 70.0);
    let none = Border::default;
    let full = [
        Border {
            left: Some(side(100.0)),
            ..none()
        },
        Border {
            right: Some(side(100.0)),
            ..none()
        },
        Border {
            top: Some(side(50.0)),
            ..none()
        },
        Border {
            bottom: Some(side(50.0)),
            ..none()
        },
    ];
    for border in full {
        let decoration = BoxDecoration::new().set_border(Some(border));
        let ratio = flui_foundation::geometry::DevicePixelRatio::ONE;
        let stated = decoration.ink_bounds(whole, ratio);
        assert_eq!(stated, Some(whole), "{decoration:?}");
    }

    let image = flui_painting::paint::Image::solid_color(4, 4, Color::RED);
    let outer = BoxShadow::new(Color::BLACK, Offset::ZERO, 0.0, 0.0);
    let leaving = [
        BoxDecoration::new().set_box_shadow(Some(vec![inset, outer])),
        BoxDecoration::with_image(flui_painting::styling::DecorationImage::new(image)),
        BoxDecoration::new().set_border(Some(uneven(101.0, 1.0))),
        BoxDecoration::new().set_border(Some(uneven(1.0, 51.0))),
        BoxDecoration::new().set_border(Some(Border {
            right: Some(side(101.0)),
            ..Border::default()
        })),
        BoxDecoration::new().set_border(Some(Border {
            bottom: Some(side(51.0)),
            ..Border::default()
        })),
    ];
    for decoration in leaving {
        let ratio = flui_foundation::geometry::DevicePixelRatio::ONE;
        assert_eq!(decoration.ink_bounds(rect, ratio), None, "{decoration:?}");
    }

    // A side thinner than a device pixel is drawn as wide as one, which a box half a unit wide
    // holds at 3 device pixels a unit and not at 1.
    let hair = BoxDecoration::new().set_border(Some(Border::all(side(0.1))));
    let narrow = Rect::from_ltrb(0.0, 0.0, 0.5, 0.5);
    for (ratio, stated) in [(1.0, None), (3.0, Some(narrow))] {
        let ratio =
            flui_foundation::geometry::DevicePixelRatio::try_new(ratio).expect("a finite ratio");
        assert_eq!(hair.ink_bounds(narrow, ratio), stated, "{ratio:?}");
    }
}

/// A decoration's gradient paints over an opaque paint, so the paint's alpha
/// leaves the gradient's colours as they are.
#[test]
pub(crate) fn a_decorations_gradient_paints_over_an_opaque_paint() {
    let decoration =
        BoxDecoration::new().set_gradient(Some(Gradient::Linear(LinearGradient::horizontal([
            Color::RED,
            Color::BLUE,
        ]))));
    let list = flui_painting::testing::record(|canvas| {
        decoration.paint(
            canvas,
            Rect::from_xywh(0.0, 0.0, 20.0, 10.0),
            flui_foundation::geometry::DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
    });
    let shaded: Vec<&DrawOp> = list
        .iter()
        .map(|command| command.op)
        .filter(|op| matches!(op, DrawOp::Rect { paint, .. } if paint.shader.is_some()))
        .collect();
    assert!(
        matches!(
            shaded.as_slice(),
            [DrawOp::Rect { paint, .. }] if paint.color.alpha_f32() == 1.0
        ),
        "{shaded:?}"
    );
}

/// The device pixels of a side `width` wide that lie outside the box and inside it, for each
/// alignment and ratio: both are whole, and of an odd width centred on the edge the extra pixel
/// lies inside.
const ALIGNED: [(f64, f64, f64, [f64; 2]); 14] = [
    // Ratio, width, alignment.
    (1.0, 4.0, 0.0, [0.0, 4.0]),
    (1.0, 4.0, 0.5, [2.0, 2.0]),
    (1.0, 4.0, 1.0, [4.0, 0.0]),
    (1.0, 1.0, 0.5, [0.0, 1.0]),
    (1.0, 3.0, 0.5, [1.0, 2.0]),
    (1.0, 4.0, 0.8, [3.0, 1.0]),
    (1.25, 4.0, 0.5, [2.0, 3.0]),
    (1.25, 1.0, 1.0, [1.0, 0.0]),
    (2.0, 1.0, 0.5, [1.0, 1.0]),
    (2.0, 0.25, 1.0, [1.0, 0.0]),
    // Past either end, and not a number.
    (1.0, 4.0, -3.0, [0.0, 4.0]),
    (1.0, 4.0, 7.0, [4.0, 0.0]),
    (1.0, 4.0, f64::INFINITY, [4.0, 0.0]),
    (1.0, 4.0, f64::NAN, [0.0, 4.0]),
];

/// A border's band stands where its sides' alignment puts it, under a radius, without one and on a
/// circle, and a child is inset by the part inside alone. A round corner grows and shrinks with
/// the edge it belongs to, a square one stays square.
///
/// Red-check: resolve every side as one inside the box.
/// ```diff
/// src/styling/resolved_border.rs
/// -                    outside: outside(width, side.stroke_align, ratio),
/// +                    outside: 0.0,
/// ```
#[test]
pub(crate) fn a_border_stands_where_its_alignment_says() {
    let rect = Rect::from_ltrb(20.0, 30.0, 120.0, 130.0);
    for (ratio, width, align, [outside, inside]) in ALIGNED {
        let label = format!("{width} at {align}, ratio {ratio}");
        let border = Border::all(side(Color::RED, width).with_stroke_align(align));
        let at =
            flui_foundation::geometry::DevicePixelRatio::try_new(ratio).expect("a finite ratio");
        let (outside, inside) = (outside / ratio, inside / ratio);
        let insets = border.resolve(at).insets();
        for inset in [insets.left, insets.top, insets.right, insets.bottom] {
            assert!((inset - inside).abs() < 1e-12, "{label}: {insets:?}");
        }
        let ops = |decoration: BoxDecoration| {
            let mut canvas = Canvas::new();
            decoration.paint(&mut canvas, rect, at, DecorationPaintOptions::default());
            canvas.finish()
        };
        for radius in [0.0, 16.0] {
            let list = ops(BoxDecoration::new()
                .set_border(Some(border))
                .set_border_radius(Some(BorderRadius::circular(radius))));
            let [ring] = &list.iter().collect::<Vec<_>>()[..] else {
                panic!("{label}: one ring");
            };
            let DrawOp::DRRect { rrects, .. } = ring.op else {
                panic!("{label}: a ring, not {ring:?}");
            };
            let ring = ring.payload(*rrects);
            for (edge, by) in [(ring.outer, outside), (ring.inner, -inside)] {
                let corner = if radius == 0.0 { 0.0 } else { radius + by };
                let expected = RRect::from_rect_circular(rect.expand(by), corner);
                for (drawn, expected) in [
                    (edge.rect.left(), expected.rect.left()),
                    (edge.rect.top(), expected.rect.top()),
                    (edge.rect.right(), expected.rect.right()),
                    (edge.rect.bottom(), expected.rect.bottom()),
                    (edge.top_left.x, expected.top_left.x),
                    (edge.bottom_right.y, expected.bottom_right.y),
                ] {
                    assert!((drawn - expected).abs() < 1e-9, "{label}: {edge:?}");
                }
            }
        }
        let list = ops(BoxDecoration::new()
            .set_shape(BoxShape::Circle)
            .set_border(Some(border)));
        let [stroke] = &list.iter().collect::<Vec<_>>()[..] else {
            panic!("{label}: one circle");
        };
        let DrawOp::Circle { radius, paint, .. } = stroke.op else {
            panic!("{label}: a circle, not {stroke:?}");
        };
        let half = paint.stroke_width / 2.0;
        assert!(
            (radius + half - (50.0 + outside)).abs() < 1e-9
                && (radius - half - (50.0 - inside)).abs() < 1e-9,
            "{label}: {radius} wide {half} each way"
        );
    }
}

/// Each side of an uneven border has its own alignment: the outer edge of its band is the box's
/// moved out by what of each side lies outside, round corners with it.
///
/// Red-check: paint the band from the box's own edge.
/// ```diff
/// src/styling/resolved_border.rs
/// -            self.outer_edge(shape),
/// +            *shape,
/// ```
///
/// Red-check: paint the rectangles of two sides apart from the box's own edge.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -    let rect = border.outer_edge(&shape).rect;
/// +    let rect = shape.rect;
/// ```
#[test]
pub(crate) fn each_side_of_a_border_has_its_own_alignment() {
    let rect = Rect::from_ltrb(20.0, 20.0, 120.0, 120.0);
    let sides = |last: Color| Border {
        top: Some(side(Color::RED, 6.0).with_stroke_align(0.5)),
        right: Some(side(Color::RED, 2.0)),
        bottom: Some(side(last, 4.0).with_stroke_align(0.25)),
        left: Some(side(Color::RED, 8.0).with_stroke_align(1.0)),
    };
    let around = Rect::from_ltrb(12.0, 17.0, 120.0, 121.0);
    let widths = EdgeInsets::new(6.0, 2.0, 4.0, 8.0);
    let mixed = sides(Color::BLUE);
    let colors = [Color::RED, Color::RED, Color::RED, Color::BLUE];
    assert_eq!(
        bands_in(rect, &BoxDecoration::new().set_border(Some(mixed))),
        [BorderBand::new(RRect::from_rect(around), widths, colors)]
    );
    let apart = Border {
        top: None,
        bottom: None,
        ..mixed
    };
    let drawn: Vec<Rect<f64>> = commands_in(rect, &BoxDecoration::new().set_border(Some(apart)))
        .iter()
        .map(|op| match op {
            DrawOp::Rect { rect, .. } => *rect,
            other => panic!("a side alone is a rectangle, not {other:?}"),
        })
        .collect();
    assert_eq!(
        drawn,
        [
            Rect::from_ltrb(12.0, 20.0, 20.0, 120.0),
            Rect::from_ltrb(118.0, 20.0, 120.0, 120.0),
        ]
    );

    let one = flui_foundation::geometry::DevicePixelRatio::ONE;
    let square = BoxDecoration::new().set_border(Some(sides(Color::RED)));
    assert_eq!(square.ink_bounds(rect, one), Some(around));
    let round = square.set_border_radius(Some(BorderRadius::circular(20.0)));
    assert_eq!(
        ring_in(rect, &round),
        (
            RRect::from_rect_and_corners(
                around,
                Radius::new(28.0, 23.0),
                Radius::new(20.0, 23.0),
                Radius::new(20.0, 21.0),
                Radius::new(28.0, 21.0),
            ),
            RRect::from_rect_and_corners(
                Rect::from_ltrb(20.0, 23.0, 118.0, 117.0),
                Radius::new(20.0, 17.0),
                Radius::new(18.0, 17.0),
                Radius::new(18.0, 17.0),
                Radius::new(20.0, 17.0),
            ),
        )
    );

    let mut band = BorderBand::new(
        RRect::from_rect_and_corners(
            around,
            Radius::new(58.0, 53.0),
            Radius::new(50.0, 53.0),
            Radius::new(50.0, 51.0),
            Radius::new(58.0, 51.0),
        ),
        widths,
        colors,
    );
    band.edges = EdgePlacement::AsRecorded;
    let round = BoxDecoration::new()
        .set_shape(BoxShape::Circle)
        .set_border(Some(mixed));
    assert_eq!(bands_in(rect, &round), [band]);
    // A gradient fills a circle whose bounds are fitted, and the band ends where it does.
    band.edges = EdgePlacement::DeviceGrid;
    let filled = round.set_gradient(Some(Gradient::Linear(LinearGradient::horizontal([
        Color::RED,
        Color::BLUE,
    ]))));
    assert_eq!(bands_in(rect, &filled), [band]);
}

/// The image of a rounded box is drawn within the box's own silhouette, antialiased as its fill
/// is, and what is painted after it is not. A square box's image needs no clip.
///
/// Red-check: draw the image to the whole rect.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -                    canvas.clip_rrect_with(*rrect, ClipOp::Intersect, Clip::AntiAlias);
/// ```
#[test]
pub(crate) fn a_rounded_box_cuts_its_image() {
    use flui_painting::paint::{Clip, ClipOp, Image};
    use flui_painting::styling::DecorationImage;

    #[derive(Debug, PartialEq)]
    enum Step {
        Save,
        Cut(RRect, ClipOp, Clip),
        Image,
        Restore,
        Border,
    }
    let rect = Rect::from_ltrb(10.0, 20.0, 70.0, 60.0);
    let steps = |radius: Option<BorderRadius>| -> Vec<Step> {
        let image = DecorationImage::new(Image::solid_color(4, 4, Color::RED));
        let decoration = BoxDecoration::with_image(image)
            .set_border_radius(radius)
            .set_border(Some(Border::all(side(Color::BLUE, 2.0))));
        let list = flui_painting::testing::record(|canvas| {
            decoration.paint(
                canvas,
                rect,
                flui_foundation::geometry::DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
        });
        list.iter()
            .map(|command| match command.op {
                DrawOp::Save => Step::Save,
                DrawOp::Restore => Step::Restore,
                DrawOp::ClipRRect {
                    rrect,
                    clip_op,
                    clip_behavior,
                } => Step::Cut(*command.payload(*rrect), *clip_op, *clip_behavior),
                DrawOp::DRRect { .. } => Step::Border,
                _ => Step::Image,
            })
            .collect()
    };
    // Radii taller than the box are the ones its fill is fitted to.
    for (radius, fitted) in [(8.0, 8.0), (90.0, 20.0)] {
        assert_eq!(
            steps(Some(BorderRadius::circular(radius))),
            [
                Step::Save,
                Step::Cut(
                    RRect::from_rect_circular(rect, fitted),
                    ClipOp::Intersect,
                    Clip::AntiAlias
                ),
                Step::Image,
                Step::Restore,
                Step::Border,
            ],
            "a radius of {radius}"
        );
    }
    for square in [
        None,
        Some(BorderRadius::ZERO),
        Some(BorderRadius::circular(-4.0)),
    ] {
        assert_eq!(steps(square), [Step::Image, Step::Border], "{square:?}");
    }
}

/// A border around a box may be wider than the box: all of it is drawn, and the bounds hold it.
///
/// Red-check: compare the whole width of a side with the box, and not the part inside.
/// ```diff
/// src/styling/box_decoration_paint.rs
/// -            let across = left.inside() <= rect.width() && right.inside() <= rect.width();
/// -            let down = top.inside() <= rect.height() && bottom.inside() <= rect.height();
/// +            let across = left.logical() <= rect.width() && right.logical() <= rect.width();
/// +            let down = top.logical() <= rect.height() && bottom.logical() <= rect.height();
/// ```
#[test]
pub(crate) fn a_border_around_a_small_box_may_be_wider_than_it() {
    let rect = Rect::from_ltrb(40.0, 40.0, 60.0, 60.0);
    let around = Border::all(side(Color::RED, 45.0).with_stroke_align(1.0));
    let decoration = BoxDecoration::new().set_border(Some(around));
    assert_eq!(
        decoration.ink_bounds(rect, flui_foundation::geometry::DevicePixelRatio::ONE),
        Some(rect.expand(45.0))
    );
    let circle = commands_in(rect, &decoration.set_shape(BoxShape::Circle));
    let [
        DrawOp::Circle {
            center,
            radius,
            paint,
        },
    ] = &circle[..]
    else {
        panic!("one circle, not {circle:?}");
    };
    assert_eq!(
        (*center, *radius, paint.stroke_width),
        (Point::new(50.0, 50.0), 32.5, 45.0)
    );
}

/// A side that grows from nothing, or shrinks to it, stays on its own side of the edge: a missing
/// side and one of no width have no place to move from.
///
/// Red-check: interpolate the alignment from that of a side without a width.
/// ```diff
/// src/styling/border.rs
/// -        let is_hidden = |side: &Self| side.width <= T::zero() || side.style.is_none();
/// +        let is_hidden = |_: &Self| false;
/// ```
#[test]
pub(crate) fn a_side_that_fades_in_keeps_its_alignment() {
    let around = side(Color::RED, 4.0).with_stroke_align(1.0);
    let with = Border {
        left: Some(around),
        ..Border::default()
    };
    let without = Border::default();
    let hairless = Border {
        left: Some(side(Color::RED, 0.0)),
        ..Border::default()
    };
    for (from, to) in [
        (without, with),
        (with, without),
        (hairless, with),
        (with, hairless),
    ] {
        let half = Border::lerp(from, to, 0.5).left.expect("a side");
        assert_eq!((half.width, half.stroke_align), (2.0, 1.0));
    }
    // Two sides with a width move from one place to the other.
    let inside = Border::all(side(Color::RED, 4.0));
    let half = Border::lerp(inside, with, 0.5).left.expect("a side");
    assert_eq!((half.width, half.stroke_align), (4.0, 0.5));
    // A side that is not drawn has no place, whatever its width says.
    let hidden = BorderSide::new(Color::RED, 4.0, BorderStyle::None);
    let around = side(Color::RED, 4.0).with_stroke_align(1.0);
    for (from, to) in [(hidden, around), (around, hidden)] {
        assert_eq!(BorderSide::lerp(from, to, 0.5).stroke_align, 1.0);
    }
    // A width alike on both sides is that width at every share of the way.
    for width in [1.3, 0.7, f64::INFINITY] {
        for share in [0.1, 0.3, 0.7, 0.9] {
            let (red, blue) = (side(Color::RED, width), side(Color::BLUE, width));
            assert_eq!(BorderSide::lerp(red, blue, share).width, width);
        }
    }
    // A share past either end is that end, and one that is not a number is inside.
    for (from, to, middle) in [
        (f64::INFINITY, f64::INFINITY, 1.0),
        (f64::NEG_INFINITY, f64::INFINITY, 0.5),
        (f64::NAN, 1.0, 0.5),
    ] {
        let at = |align| side(Color::RED, 4.0).with_stroke_align(align);
        let half = BorderSide::lerp(at(from), at(to), 0.5);
        assert_eq!(half.stroke_align, middle, "{from} to {to}");
    }
}

/// A side of a width below zero takes nothing from the hole, which stays in its box.
///
/// Red-check: move the hole out by the width.
/// ```diff
/// src/display_list/border_band.rs
/// -        EdgeInsets::new(top.max(0.0), right.max(0.0), bottom.max(0.0), left.max(0.0))
/// +        EdgeInsets::new(top, right, bottom, left)
/// ```
#[test]
pub(crate) fn a_side_below_zero_leaves_the_hole_in_its_box() {
    let outer = RRect::from_rect(square_rect());
    let colors = [Color::RED; 4];
    let hole =
        |left: f64| BorderBand::new(outer, EdgeInsets::new(4.0, 4.0, 4.0, left), colors).hole();
    assert_eq!(hole(-6.0), hole(0.0));
    assert_eq!(hole(0.0).expect("a hole").rect.left(), outer.rect.left());
}

/// A fill never goes out on its way to another: a colour takes on a gradient's colours, and a gradient
/// evens out into one colour before another kind comes out of it.
#[test]
pub(crate) fn a_fill_becomes_a_gradient_without_going_out() {
    let sheen = [Color::RED, Color::BLUE];
    let linear = Gradient::Linear(LinearGradient::horizontal(sheen));
    let sweep = Gradient::Sweep(SweepGradient::centered([Color::GREEN, Color::WHITE]));
    let plain = BoxDecoration::with_color(Color::GREEN);
    let of = |gradient: &Gradient| BoxDecoration::with_gradient(gradient.clone());
    let stops = |shown: &BoxDecoration| -> Vec<Color> {
        let gradient = shown.gradient.as_deref().expect("a gradient all the way");
        gradient
            .ramp()
            .stops()
            .iter()
            .map(|stop| stop.color)
            .collect()
    };
    let near = |a: Color, b: Color| {
        let (a, b) = (a.to_rgba8(), b.to_rgba8());
        std::iter::zip(a, b).all(|(a, b)| a.abs_diff(b) <= 2)
    };

    for t in [0.001, 0.25, 0.5, 0.75, 0.999] {
        let there = stops(&BoxDecoration::lerp(&plain, &of(&linear), t));
        let back = stops(&BoxDecoration::lerp(&of(&linear), &plain, 1.0 - t));
        for (n, (there, back)) in std::iter::zip(there, back).enumerate() {
            let wanted = Color::lerp(Color::GREEN, sheen[n], t);
            assert!(
                near(there, wanted) && near(back, wanted),
                "{t}: {there:?}, {back:?}"
            );
        }
        let between = BoxDecoration::lerp(&of(&linear), &of(&sweep), t);
        assert!(
            stops(&between).iter().all(|color| color.opacity() == 1.0),
            "{t}"
        );
    }

    let at = |t| BoxDecoration::lerp(&of(&linear), &of(&sweep), t);
    let (before, after) = (at(0.4999), at(0.5));
    assert!(matches!(
        before.gradient.as_deref(),
        Some(Gradient::Linear(_))
    ));
    assert!(matches!(
        after.gradient.as_deref(),
        Some(Gradient::Sweep(_))
    ));
    let one = stops(&after)[0];
    assert!(
        stops(&before)
            .into_iter()
            .chain(stops(&after))
            .all(|color| near(color, one))
    );

    // One that leaves some of the box bare goes out before the other comes in.
    let band = LinearGradient::horizontal(sheen).tile_mode(TileMode::Decal);
    let band = of(&Gradient::Linear(band));
    let half = BoxDecoration::lerp(&band, &of(&sweep), 0.5);
    assert!(
        stops(&half).iter().all(|color| color.opacity() == 0.0),
        "{half:?}"
    );

    // A ring of colors around the middle covers the box as any other.
    let ring = RadialGradient::centered(0.5, sheen).focal_radius(0.1);
    let half = BoxDecoration::lerp(&of(&Gradient::Radial(ring)), &of(&sweep), 0.5);
    assert!(stops(&half).iter().all(|color| color.opacity() == 1.0));

    // With no colour on the other side there is nothing to come out of.
    let alone = stops(&BoxDecoration::lerp(
        &BoxDecoration::new(),
        &of(&linear),
        0.5,
    ));
    assert!((alone[0].opacity() - 0.5).abs() < 0.01, "{alone:?}");
}

/// Two decorations blend evenly unless one thing about them switches or comes out of nothing.
#[test]
pub(crate) fn decorations_of_the_same_parts_blend_evenly() {
    let ramp = || ColorRamp::from([Color::RED, Color::BLUE]);
    let linear = |ramp: ColorRamp| LinearGradient::horizontal(ramp);
    let filled = |gradient| BoxDecoration::<f64>::with_gradient(gradient);
    let radial = || RadialGradient::centered(0.5, ramp());
    let side = BorderSide::new(Color::RED, 2.0, BorderStyle::Solid);
    let dashless = BorderSide::new(Color::RED, 2.0, BorderStyle::None);
    let edged = |border| BoxDecoration::new().set_border(Some(border));
    let shaded = |shadows| BoxDecoration::new().set_box_shadow(Some(shadows));
    let outer = BoxShadow::new(Color::BLACK, Offset::ZERO, 4.0, 1.0);
    let inner = BoxShadow::inner(Color::BLACK, Offset::ZERO, 4.0, 1.0);
    let color = BoxDecoration::with_color(Color::RED);
    let ring = Border::all(side);
    let open = Border { top: None, ..ring };
    let flat = || filled(Gradient::Linear(linear(ramp())));

    let unlike = [
        (
            "shape",
            color.clone(),
            color.clone().set_shape(BoxShape::Circle),
        ),
        ("color", color.clone(), BoxDecoration::new()),
        ("gradient", color.clone(), flat()),
        (
            "kind",
            flat(),
            filled(Gradient::Sweep(SweepGradient::centered(ramp()))),
        ),
        (
            "tiling",
            flat(),
            filled(Gradient::Linear(linear(ramp()).tile_mode(TileMode::Mirror))),
        ),
        (
            "color space",
            flat(),
            filled(Gradient::Linear(linear(
                ramp().in_color_space(GradientColorSpace::Srgb),
            ))),
        ),
        (
            "alpha",
            flat(),
            filled(Gradient::Linear(linear(
                ramp().in_alpha(GradientAlpha::Straight),
            ))),
        ),
        (
            "focal point",
            filled(Gradient::Radial(radial())),
            filled(Gradient::Radial(
                radial().focal(flui_painting::Alignment::TOP_LEFT),
            )),
        ),
        (
            "focal circle",
            filled(Gradient::Radial(radial())),
            filled(Gradient::Radial(radial().focal_radius(0.1))),
        ),
        ("border", edged(ring), BoxDecoration::new()),
        ("side", edged(ring), edged(open)),
        ("style", edged(ring), edged(Border::all(dashless))),
        (
            "place",
            edged(ring),
            edged(Border::all(side.with_stroke_align(1.0))),
        ),
        (
            "width",
            edged(ring),
            edged(Border::all(BorderSide::new(
                Color::RED,
                0.0,
                BorderStyle::Solid,
            ))),
        ),
        ("shadows", shaded(vec![outer]), shaded(vec![outer, outer])),
        (
            "side of a shadow",
            shaded(vec![outer, outer]),
            shaded(vec![outer, inner]),
        ),
    ];
    for (what, one, other) in &unlike {
        assert!(!one.blends_evenly_with(other), "{what}");
        assert!(!other.blends_evenly_with(one), "{what}, the other way");
        assert!(
            one.blends_evenly_with(one) && other.blends_evenly_with(other),
            "{what}"
        );
    }

    let thick = Border::all(BorderSide::new(Color::BLUE, 9.0, BorderStyle::Solid));
    let turned = Gradient::Linear(LinearGradient::vertical([Color::GREEN; 3]));
    let far = BoxShadow::new(Color::RED, Offset::new(9.0, 9.0), 0.0, 30.0);
    let rounded = color
        .clone()
        .set_border_radius(Some(BorderRadius::circular(4.0)));
    for (one, other) in [
        (color.clone(), BoxDecoration::with_color(Color::BLUE)),
        (color, rounded),
        (edged(ring), edged(thick)),
        (flat(), filled(turned)),
        (shaded(vec![outer]), shaded(vec![far])),
        (shaded(vec![]), BoxDecoration::new()),
    ] {
        assert!(one.blends_evenly_with(&other), "{one:?}, {other:?}");
    }
}

fn dashed(color: Color, width: f64) -> BorderSide {
    BorderSide::new(color, width, BorderStyle::Dashed)
}

/// A broken border takes the room a solid one does, is one line around a ring and a line a side
/// about square corners, and is whole where a side is solid.
#[test]
pub(crate) fn a_broken_border_is_a_line_in_the_middle_of_its_band() {
    let border = Border::all(dashed(Color::RED, 4.0));
    let square = BoxDecoration::new().set_border(Some(border));
    let one = flui_foundation::geometry::DevicePixelRatio::ONE;
    assert_eq!(border.resolve(one).insets(), EdgeInsets::all(4.0));
    assert_eq!(square.ink_bounds(rect100(), one), Some(rect100()));

    let lines: Vec<_> = commands(&square)
        .iter()
        .map(|op| match op {
            DrawOp::Line { p1, p2, paint } => (*p1, *p2, paint.dash_pattern.is_some()),
            other => panic!("a line, not {other:?}"),
        })
        .collect();
    let at = Point::new;
    assert_eq!(
        lines,
        [
            (at(0.0, 2.0), at(100.0, 2.0), true),
            (at(98.0, 4.0), at(98.0, 46.0), true),
            (at(100.0, 48.0), at(0.0, 48.0), true),
            (at(2.0, 46.0), at(2.0, 4.0), true),
        ]
    );

    let round = square
        .clone()
        .set_border_radius(Some(BorderRadius::circular(10.0)));
    let circle = square.set_shape(BoxShape::Circle);
    for ring in [round, circle] {
        let ops = commands(&ring);
        let [DrawOp::RRect { paint, .. } | DrawOp::Circle { paint, .. }] = &ops[..] else {
            panic!("one line, not {ops:?}")
        };
        assert!(paint.dash_pattern.is_some());
    }
}

/// Two styles that draw change places half way, and a side grows from nothing in its own style.
#[test]
pub(crate) fn a_broken_side_keeps_its_style_until_half_way() {
    let solid = BorderSide::new(Color::RED, 2.0, BorderStyle::Solid);
    let dashes = dashed(Color::BLUE, 4.0);
    let style = |from, to, t| BorderSide::lerp(from, to, t).style;
    assert_eq!(style(solid, dashes, 0.4), BorderStyle::Solid);
    assert_eq!(style(solid, dashes, 0.6), BorderStyle::Dashed);
    for nothing in [BorderSide::NONE, BorderSide::HAIRLINE] {
        for t in [0.1, 0.9] {
            assert_eq!(style(nothing, dashes, t), BorderStyle::Dashed);
            assert_eq!(style(dashes, nothing, t), BorderStyle::Dashed);
        }
    }
    let moved = BorderSide::lerp(solid, dashes, 0.4);
    assert_eq!(moved.width, 2.8);
}

/// The gradient of a border is laid over the box, in place of the colours of the sides, and leaves
/// no trace without a border.
#[test]
pub(crate) fn a_border_is_drawn_in_its_gradient() {
    let gradient = Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE]));
    let plain = BoxDecoration::new().set_border_gradient(Some(gradient));
    assert!(commands(&plain).is_empty());
    let sides = Border::new(
        Some(BorderSide::new(Color::GREEN, 2.0, BorderStyle::Solid)),
        Some(BorderSide::new(Color::WHITE, 3.0, BorderStyle::Solid)),
        None,
        None,
    );
    for shape in [BoxShape::Rectangle, BoxShape::Circle] {
        let ops = commands(&plain.clone().set_shape(shape).set_border(Some(sides)));
        let [DrawOp::DRRect { paint, .. } | DrawOp::Path { paint, .. }] = &ops[..] else {
            panic!("one ring, not {ops:?}")
        };
        assert_eq!(paint.color, Color::WHITE);
        let Some(flui_painting::paint::Shader::LinearGradient { from, to, .. }) = &paint.shader
        else {
            panic!("a gradient")
        };
        assert_eq!((from.dx, to.dx), (0.0, 100.0));
    }
}

/// A gradient of a border starts from the one colour of a border without one, stays as it is on a
/// border that grows from nothing, and comes half way over one of several colours.
#[test]
pub(crate) fn the_gradient_of_a_border_blends_with_a_colour() {
    let ring = |color| Border::all(BorderSide::new(color, 2.0, BorderStyle::Solid));
    let gradient = Gradient::Linear(LinearGradient::horizontal([Color::RED, Color::BLUE]));
    let shaded = BoxDecoration::<f64>::new()
        .set_border(Some(ring(Color::RED)))
        .set_border_gradient(Some(gradient.clone()));
    let between = |other: &BoxDecoration, t| {
        let there = BoxDecoration::lerp(other, &shaded, t).border_gradient;
        let back = BoxDecoration::lerp(&shaded, other, 1.0 - t).border_gradient;
        assert_eq!(there.is_some(), back.is_some(), "{t}");
        there.map(|gradient| *gradient)
    };
    let green = BoxDecoration::new().set_border(Some(ring(Color::GREEN)));
    let flat = Gradient::Linear(LinearGradient::horizontal([Color::GREEN; 2]));
    let expected = Gradient::lerp(&flat, &gradient, 0.25);
    assert_eq!(between(&green, 0.25), expected);

    assert_eq!(between(&BoxDecoration::new(), 0.25), Some(gradient.clone()));

    let mut two = ring(Color::GREEN);
    two.left = Some(BorderSide::new(Color::BLUE, 2.0, BorderStyle::Solid));
    let two = BoxDecoration::new().set_border(Some(two));
    assert_eq!(between(&two, 0.25), None);
    assert_eq!(between(&two, 0.75), Some(gradient));

    assert!(!shaded.blends_evenly_with(&green));
    assert!(shaded.blends_evenly_with(&shaded.clone().set_border(Some(ring(Color::BLUE)))));
}

/// A side of more dashes than a renderer lays out in one line is several, each of whole dashes.
#[test]
pub(crate) fn a_long_broken_side_is_drawn_in_parts() {
    let height = 100_000.0;
    let left = BorderSide::new(Color::RED, 1.0, BorderStyle::Dotted);
    let border = Border::new(None, None, None, Some(left));
    let decoration = BoxDecoration::new().set_border(Some(border));
    let ops = commands_in(Rect::from_ltrb(0.0, 0.0, 50.0, height), &decoration);
    let mut at = height;
    for op in &ops {
        let DrawOp::Line { p1, p2, paint } = op else {
            panic!("a line, not {op:?}")
        };
        let cycle = paint.dash_pattern.as_ref().expect("dots").cycle_length();
        assert_eq!(p1.y, at);
        at = p2.y;
        let dots = (p1.y - p2.y) / cycle;
        assert!(dots <= 2048.5, "{dots}");
        let is_last = at == 0.0;
        assert!(is_last || (dots - dots.round()).abs() < 1e-6, "{dots}");
    }
    assert_eq!((at, ops.len()), (0.0, 25));
    // A list has no longest length, and its picture has: past some hundreds of parts a side is whole.
    for height in [1e9, 1e300] {
        let ops = commands_in(Rect::from_ltrb(0.0, 0.0, 50.0, height), &decoration);
        let [DrawOp::Line { paint, .. }] = &ops[..] else {
            panic!("one line, not {} operations", ops.len())
        };
        assert!(paint.dash_pattern.is_none());
    }
}

/// Dashes of sides that lie on one another would be drawn over each other: the band is whole. A
/// single side is broken on a box of no more than its height.
#[test]
pub(crate) fn a_broken_border_needs_room_for_its_sides() {
    let thick = BoxDecoration::new().set_border(Some(Border::all(dashed(Color::RED, 30.0))));
    assert!(matches!(commands(&thick)[..], [DrawOp::DRRect { .. }]));
    let bottom = Border::new(None, None, Some(dashed(Color::RED, 1.0)), None);
    let divider = BoxDecoration::new().set_border(Some(bottom));
    let ops = commands_in(Rect::from_ltrb(0.0, 0.0, 100.0, 1.0), &divider);
    let [DrawOp::Line { paint, .. }] = &ops[..] else {
        panic!("one line, not {ops:?}")
    };
    assert!(paint.dash_pattern.is_some());
}
