//! A text style's paint attributes reach the display list: span
//! backgrounds, the shadows spans cast and their blur (ADR-0309).

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect};
use flui_painting::styling::{Color, Shadow};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{
    BlurSigma, Canvas, DamageExtent, DisplayList, DrawOp, FontCollection, Invalidation,
    ShapedParagraph, TextContext, TextPainter,
};

/// What one recorded op paints, in the order a paragraph records them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Painted {
    Background(Color),
    Shadow(Color),
    Text,
}

fn base() -> TextStyle {
    TextStyle::default().with_font_size(20.0)
}

fn laid_out(fonts: &FontCollection, painter: TextPainter, max_width: f64) -> TextPainter {
    let mut painter = painter.with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, max_width)
        .expect("valid fixture lays out");
    painter
}

fn painted(painter: &TextPainter) -> DisplayList {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas.finish()
}

fn sequence(list: &DisplayList) -> Vec<Painted> {
    list.iter()
        .map(|command| match &command.op {
            DrawOp::Rect { paint, .. } => Painted::Background(paint.color),
            DrawOp::ParagraphShadow { color, .. } => Painted::Shadow(*color),
            DrawOp::Paragraph { .. } => Painted::Text,
            other => panic!("a paragraph records only its own ops, found {other:?}"),
        })
        .collect::<Vec<Painted>>()
}

fn text_paragraph(list: &DisplayList) -> Arc<ShapedParagraph> {
    list.iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a laid-out painter records its paragraph")
}

/// Each recorded shadow: its glyphs, offset and sigma.
fn shadows(list: &DisplayList) -> Vec<(Arc<ShapedParagraph>, Offset<f64>, BlurSigma)> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::ParagraphShadow {
                paragraph,
                offset,
                sigma,
                ..
            } => Some((Arc::clone(paragraph), *offset, *sigma)),
            _ => None,
        })
        .collect::<Vec<(Arc<ShapedParagraph>, Offset<f64>, BlurSigma)>>()
}

fn backgrounds(list: &DisplayList) -> Vec<Rect<f64>> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect::<Vec<Rect<f64>>>()
}

/// Every glyph's pen position, run by run.
fn pens(paragraph: &ShapedParagraph) -> Vec<f32> {
    paragraph
        .runs()
        .flat_map(|run| run.glyphs().iter().map(|glyph| glyph.x))
        .collect::<Vec<f32>>()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-3
}

/// A shadowed span, a span differing from it only in paint (so the two
/// share a glyph run) and a coloured span: each span's background fills its
/// own glyphs, and each shadow carries exactly the glyphs of the span that
/// casts it, in list order, before the glyphs themselves.
pub(crate) fn span_shadows_and_backgrounds_reach_the_display_list() {
    let fonts = FontCollection::new();
    let near = Shadow::new(Color::RED, Offset::new(2.0, 3.0), 4.0);
    let sharp = Shadow::new(Color::BLUE, Offset::new(-1.0, 0.0), 0.0);
    let cast = TextStyle {
        background_color: Some(Color::YELLOW),
        shadows: Some([near, sharp].into()),
        ..base()
    };
    let paint_only = TextStyle {
        background_color: Some(Color::GREEN),
        ..base()
    };
    let text = TextSpan::new("")
        .with_child(TextSpan::styled("AB", cast))
        .with_child(TextSpan::styled("CD", paint_only))
        .with_child(TextSpan::styled("EF", base().with_color(Color::BLUE)));
    let painter = laid_out(&fonts, TextPainter::new().with_text(text), 400.0);
    let list = painted(&painter);
    let list_again = painted(&painter);
    assert!(
        Arc::ptr_eq(&shadows(&list)[0].0, &shadows(&list_again)[0].0),
        "repeated paint() of a laid-out shadowed painter must reuse its cached silhouette Arc"
    );

    assert_eq!(
        sequence(&list),
        [
            Painted::Background(Color::YELLOW),
            Painted::Background(Color::GREEN),
            Painted::Shadow(Color::RED),
            Painted::Shadow(Color::BLUE),
            Painted::Text,
        ],
        "backgrounds, then each shadow in list order, then the glyphs"
    );

    let glyphs = pens(&text_paragraph(&list));
    assert_eq!(glyphs.len(), 6, "one glyph per letter: {glyphs:?}");
    let recorded = shadows(&list);
    let (silhouette, offset, sigma) = &recorded[0];
    assert_eq!(
        pens(silhouette),
        glyphs[..2],
        "the shadow carries the shadowed span's glyphs, where they are painted"
    );
    assert!(
        Arc::ptr_eq(silhouette, &recorded[1].0),
        "one silhouette serves every shadow of a list"
    );
    assert_eq!(
        *offset,
        Offset::new(2.0, 3.0),
        "the shadow is offset from the text"
    );
    assert_eq!(Some(*sigma), BlurSigma::from_blur_radius(4.0));
    assert_eq!(recorded[1].1, Offset::new(-1.0, 0.0));
    assert_eq!(
        recorded[1].2,
        BlurSigma::ZERO,
        "a zero blur radius is sharp"
    );
    assert!(
        silhouette
            .runs()
            .all(|run| run.glyphs().iter().all(|glyph| glyph.id != 0)),
        "the silhouette keeps the glyphs it was shaped with"
    );

    let rects = backgrounds(&list);
    assert_eq!(rects.len(), 2, "one box per span background: {rects:?}");
    let (yellow, green) = (rects[0], rects[1]);
    assert!(
        close(yellow.left(), 0.0) && close(yellow.right(), f64::from(glyphs[2])),
        "the yellow box spans `AB`: {yellow:?}, pens {glyphs:?}"
    );
    assert!(
        close(green.left(), yellow.right()) && close(green.right(), f64::from(glyphs[4])),
        "the green box spans `CD`: {green:?}, pens {glyphs:?}"
    );
    assert!(
        close(yellow.top(), 0.0) && close(yellow.bottom(), painter.height()),
        "a background is as tall as its line: {yellow:?}, height {}",
        painter.height()
    );
}

/// An ellipsis takes the style of the span it follows: it casts that span's
/// shadow and sits on its background.
pub(crate) fn an_ellipsis_takes_its_spans_shadow_and_background() {
    let fonts = FontCollection::new();
    let shadowed = TextStyle {
        background_color: Some(Color::YELLOW),
        shadows: Some([Shadow::new(Color::RED, Offset::new(1.0, 1.0), 0.0)].into()),
        ..base()
    };
    let text = TextSpan::new("")
        .with_child(TextSpan::styled("Plain ", base()))
        .with_child(TextSpan::styled(
            "words that wrap onto more lines than one",
            shadowed,
        ));
    let painter = laid_out(
        &fonts,
        TextPainter::new()
            .with_text(text)
            .with_max_lines(Some(1))
            .with_ellipsis(Some("\u{2026}".to_owned())),
        180.0,
    );
    assert!(painter.did_exceed_max_lines(), "the fixture is ellipsized");
    let list = painted(&painter);
    let glyphs = pens(&text_paragraph(&list));
    let ellipsis = *glyphs.last().expect("the line paints glyphs");
    let recorded = shadows(&list);
    assert_eq!(recorded.len(), 1);
    let cast = pens(&recorded[0].0);
    assert_eq!(
        cast.last(),
        Some(&ellipsis),
        "the ellipsis casts the shadow of the span it follows: shadow {cast:?}, text {glyphs:?}"
    );
    let reach = backgrounds(&list)
        .iter()
        .map(Rect::right)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        reach > f64::from(ellipsis) + 1.0,
        "the background runs under the ellipsis: ends at {reach}, ellipsis at {ellipsis}"
    );
}

/// Adding, changing or clearing a shadow or a background, on the root span
/// or on a child, keeps the measured layout: the painter repaints without
/// laying out, and the new paint shows.
pub(crate) fn a_shadow_only_change_repaints_without_relayout() {
    let fonts = FontCollection::new();
    let red = Shadow::new(Color::RED, Offset::new(1.0, 1.0), 2.0);
    let yellow = TextStyle {
        background_color: Some(Color::YELLOW),
        ..base()
    };
    let root = |style: TextStyle| TextSpan::styled("Shadow", style);
    let child =
        |style: TextStyle| TextSpan::new("Text ").with_child(TextSpan::styled("Shadow", style));
    for (tree, wrap) in [
        ("root", &root as &dyn Fn(TextStyle) -> TextSpan),
        ("child", &child),
    ] {
        let mut painter = laid_out(&fonts, TextPainter::new().with_text(wrap(base())), 400.0);
        let measured = text_paragraph(&painted(&painter));
        let steps: [(TextStyle, &[Painted]); 4] = [
            (
                base().with_shadow(red),
                &[Painted::Shadow(Color::RED), Painted::Text],
            ),
            (
                yellow.clone().with_shadow(red.with_color(Color::BLUE)),
                &[
                    Painted::Background(Color::YELLOW),
                    Painted::Shadow(Color::BLUE),
                    Painted::Text,
                ],
            ),
            (
                yellow.clone(),
                &[Painted::Background(Color::YELLOW), Painted::Text],
            ),
            (base(), &[Painted::Text]),
        ];
        for (index, (style, expected)) in steps.into_iter().enumerate() {
            assert_eq!(
                painter.set_text(Some(wrap(style).into())),
                Invalidation::Paint,
                "{tree} step {index}"
            );
            let list = painted(&painter);
            assert_eq!(sequence(&list), expected, "{tree} step {index}");
            assert!(
                Arc::ptr_eq(&text_paragraph(&list), &measured),
                "{tree} step {index} paints the paragraph it measured"
            );
        }
    }
}

/// A transparent shadow, a non-finite blur or offset are dropped; a blur
/// wider than [`BlurSigma::MAX`] is clamped; the other shadows and the text
/// still paint.
pub(crate) fn refused_shadows_are_dropped_and_the_rest_painted() {
    let fonts = FontCollection::new();
    let at = Offset::new(1.0, 1.0);
    let list = vec![
        Shadow::new(Color::TRANSPARENT, at, 1.0),
        Shadow::new(Color::RED, at, f64::NAN),
        Shadow::new(Color::RED, at, f64::INFINITY),
        Shadow::new(Color::RED, Offset::new(f64::NAN, 0.0), 1.0),
        Shadow::new(Color::RED, Offset::new(0.0, f64::INFINITY), 1.0),
        Shadow::new(Color::GREEN, at, 1e9),
        Shadow::new(Color::BLUE, at, 2.0),
    ];
    let text = TextSpan::styled(
        "Refused",
        TextStyle {
            shadows: Some(list.into()),
            ..base()
        },
    );
    let painter = laid_out(&fonts, TextPainter::new().with_text(text), 400.0);
    let recorded = painted(&painter);
    assert_eq!(
        sequence(&recorded),
        [
            Painted::Shadow(Color::GREEN),
            Painted::Shadow(Color::BLUE),
            Painted::Text,
        ]
    );
    let sigmas = shadows(&recorded)
        .iter()
        .map(|(_, _, sigma)| *sigma)
        .collect::<Vec<BlurSigma>>();
    assert_eq!(
        sigmas,
        [
            BlurSigma::MAX,
            BlurSigma::from_blur_radius(2.0).expect("finite radius")
        ]
    );
}

/// A span with a shadow and no glyph to cast it keeps no later span from casting its own.
pub(crate) fn a_span_without_a_glyph_leaves_the_next_its_shadow() {
    let at = Offset::new(1.0, 1.0);
    let text = TextSpan::styled("Above", base())
        .with_child(TextSpan::styled(
            "\n",
            base().with_shadow(Shadow::new(Color::RED, at, 1.0)),
        ))
        .with_child(TextSpan::styled(
            "Below",
            base().with_shadow(Shadow::new(Color::GREEN, at, 1.0)),
        ));
    let painter = laid_out(
        &FontCollection::new(),
        TextPainter::new().with_text(text),
        400.0,
    );
    assert_eq!(
        sequence(&painted(&painter)),
        [Painted::Shadow(Color::GREEN), Painted::Text]
    );
}

/// A shadow's blur radius converts to a sigma as Flutter's does, bounded to
/// [`BlurSigma::MAX`]; a non-finite radius has none.
pub(crate) fn blur_sigma_converts_and_bounds_a_blur_radius() {
    let radii: [(f64, Option<f32>); 9] = [
        (0.0, Some(0.0)),
        (-3.0, Some(0.0)),
        (1.0, Some(1.077_35)),
        (4.0, Some(2.809_4)),
        (1e9, Some(128.0)),
        (f64::MAX, Some(128.0)),
        (f64::NAN, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
    ];
    for (radius, expected) in radii {
        let sigma = BlurSigma::from_blur_radius(radius).map(BlurSigma::get);
        match (sigma, expected) {
            (Some(sigma), Some(expected)) => assert!(
                (sigma - expected).abs() < 1e-4,
                "radius {radius}: sigma {sigma}, expected {expected}"
            ),
            (sigma, expected) => assert_eq!(sigma, expected, "radius {radius}"),
        }
    }
    let sigmas: [(f64, bool); 7] = [
        (0.0, true),
        (2.5, true),
        (128.0, true),
        (128.001, false),
        (-1e-9, false),
        (f64::NAN, false),
        (f64::INFINITY, false),
    ];
    for (sigma, accepted) in sigmas {
        assert_eq!(
            BlurSigma::try_new(sigma).is_some(),
            accepted,
            "sigma {sigma}"
        );
    }
}

/// A shadow's damage covers its glyphs' ink at its offset, grown by three sigmas and the
/// pixel its edge is smoothed over; a sharp shadow's is the ink at its offset alone.
pub(crate) fn a_text_shadow_extent_covers_its_blur() {
    let fonts = FontCollection::new();
    let text = TextSpan::styled("Hgjpqy", base().with_font_size(40.0).with_height(0.5));
    let painter = laid_out(&fonts, TextPainter::new().with_text(text), 400.0);
    let glyphs = text_paragraph(&painted(&painter));
    let ink = glyphs
        .ink_bounds()
        .expect("the bundled face gives glyph bounds");
    let offset = Offset::new(5.0, 7.0);
    for radius in [0.0, 10.0] {
        let sigma = BlurSigma::from_blur_radius(radius).expect("finite radius");
        let mut canvas = Canvas::new();
        canvas.draw_paragraph_shadow(&glyphs, offset, Color::RED, sigma);
        let extent = canvas
            .finish()
            .damage_extent()
            .expect("a shadow changes pixels");
        let DamageExtent::Bounded { rect, spread } = extent else {
            panic!("a shadow's damage is bounded: {extent:?}");
        };
        let size = glyphs.size();
        let layout = Rect::from_xywh(offset.dx, offset.dy, size.width, size.height);
        assert!(
            rect.contains_rect(&ink.translate_offset(offset)) && rect.contains_rect(&layout),
            "radius {radius}: {rect:?} covers the ink {ink:?} at {offset:?}"
        );
        let reach = if radius == 0.0 {
            0.0
        } else {
            3.0 * f64::from(sigma.get()) + 1.0
        };
        assert_eq!(spread, reach, "radius {radius}");
    }
    let mut canvas = Canvas::new();
    canvas.draw_paragraph_shadow(
        &glyphs,
        Offset::new(f64::NAN, 0.0),
        Color::RED,
        BlurSigma::ZERO,
    );
    assert!(
        canvas.finish().damage_extent().is_none(),
        "a non-finite offset records nothing"
    );
}

/// The bold a run paints on a face that lacks its weight: the bundled
/// Roboto, which has only Regular, is emboldened from SemiBold up by the
/// weight it lacks (none at Medium, 200 at SemiBold, 500 at Black), and a
/// face with a `wght` axis reaches every weight through
/// its instance and is never emboldened.
pub(crate) fn synthetic_bold_adds_the_weight_the_face_lacks() {
    use flui_painting::glyphs::Synthesis;
    use flui_painting::typography::FontWeight;

    let fonts = FontCollection::new();
    fonts
        .register_font(include_bytes!("../assets/fonts/probe-variable-wght.ttf"))
        .expect("the generated variable face loads");
    let added = |family: Option<&str>, text: &str, weight: FontWeight| -> Vec<u16> {
        let style = TextStyle {
            font_family: family.map(Into::into),
            font_weight: Some(weight),
            ..base()
        };
        let painter = laid_out(
            &fonts,
            TextPainter::new().with_text(TextSpan::styled(text, style)),
            f64::INFINITY,
        );
        text_paragraph(&painted(&painter))
            .runs()
            .map(|run| run.synthesis().embolden_weight)
            .collect::<Vec<u16>>()
    };
    for (weight, expected) in [
        (FontWeight::W400, 0),
        (FontWeight::W500, 0),
        (FontWeight::W600, 200),
        (FontWeight::W700, Synthesis::FULL_EMBOLDEN_WEIGHT),
        (FontWeight::W900, 500),
    ] {
        assert_eq!(
            added(None, "Hamburg", weight),
            [expected],
            "Roboto Regular asked for {weight:?}"
        );
    }
    for weight in [FontWeight::W600, FontWeight::W900] {
        assert_eq!(
            added(Some("FLUI Probe Variable"), "AA", weight),
            [0],
            "the variable face asked for {weight:?}"
        );
    }
}

/// A run painted with synthetic bold advances each cluster by the width its
/// outline grows, so emboldened glyphs keep the face's side bearings; over
/// spans that set their own letter spacing the growth adds to it, and the
/// optional ligatures the face forms at the requested weight's spacing stay
/// formed.
pub(crate) fn synthetic_bold_advances_each_cluster_by_its_growth() {
    use flui_painting::glyphs::Synthesis;
    use flui_painting::typography::{FontFeature, FontWeight, OpenTypeTag};

    let fonts = FontCollection::new();
    let size = 20.0_f32;
    let span = |text: &str, weight: FontWeight, spacing: Option<f64>| {
        TextSpan::styled(
            text,
            TextStyle {
                font_weight: Some(weight),
                letter_spacing: spacing,
                ..base()
            },
        )
    };
    let width = |spans: Vec<TextSpan>| {
        laid_out(
            &fonts,
            TextPainter::new().with_text(TextSpan::with_children(spans)),
            f64::INFINITY,
        )
        .width()
    };
    let grown = |embolden_weight: u16| {
        f64::from(
            Synthesis {
                embolden_weight,
                skew_degrees: 0,
            }
            .embolden_width(size),
        )
    };
    // "Hamburg" is seven clusters: one span, then two spans of one run with
    // their own spacing.
    for (weight, added) in [
        (FontWeight::W500, 0),
        (FontWeight::W600, 200),
        (FontWeight::W700, Synthesis::FULL_EMBOLDEN_WEIGHT),
        (FontWeight::W900, 500),
    ] {
        let expected = 7.0 * grown(added);
        let one = width(vec![span("Hamburg", weight, None)])
            - width(vec![span("Hamburg", FontWeight::W400, None)]);
        let two = width(vec![
            span("Ham", weight, None),
            span("burg", weight, Some(1.5)),
        ]) - width(vec![
            span("Ham", FontWeight::W400, None),
            span("burg", FontWeight::W400, Some(1.5)),
        ]);
        for (case, measured) in [("one span", one), ("two spans", two)] {
            assert!(
                (measured - expected).abs() < 0.01,
                "{weight:?}, {case}: synthetic bold widens the line by {measured} px, \
                 not seven clusters of {} px",
                grown(added)
            );
        }
    }
    let glyphs = |weight: FontWeight| {
        let painter = laid_out(
            &fonts,
            TextPainter::new().with_text(TextSpan::with_children(vec![span("fi", weight, None)])),
            f64::INFINITY,
        );
        text_paragraph(&painted(&painter))
            .runs()
            .map(|run| run.glyphs().len())
            .sum::<usize>()
    };
    assert_eq!(glyphs(FontWeight::W400), 1, "Roboto forms the fi ligature");
    assert_eq!(
        glyphs(FontWeight::W700),
        1,
        "the bold's advance keeps the fi ligature"
    );
    let no_liga = TextSpan::with_children(vec![TextSpan::new("fi")]).with_style(
        TextStyle {
            font_weight: Some(FontWeight::W700),
            ..base()
        }
        .with_font_feature(FontFeature::disable(OpenTypeTag::new(*b"liga"))),
    );
    let painter = laid_out(&fonts, TextPainter::new().with_text(no_liga), f64::INFINITY);
    assert_eq!(
        text_paragraph(&painted(&painter))
            .runs()
            .map(|run| run.glyphs().len())
            .sum::<usize>(),
        2,
        "a style's own liga=0 outranks the ligatures the bold's advance keeps"
    );

    // The paragraph's own style (the root span's) supplies the weight and
    // spacing of children that set none.
    let rooted = |weight: FontWeight| {
        width(vec![
            TextSpan::with_children(vec![TextSpan::new("Ham"), TextSpan::new("burg")]).with_style(
                TextStyle {
                    font_weight: Some(weight),
                    letter_spacing: Some(1.5),
                    ..base()
                },
            ),
        ])
    };
    let measured = rooted(FontWeight::W700) - rooted(FontWeight::W400);
    let expected = 7.0 * grown(Synthesis::FULL_EMBOLDEN_WEIGHT);
    assert!(
        (measured - expected).abs() < 0.01,
        "a root style's bold widens the line by {measured} px, not {expected}"
    );

    // Spans of different weights that fontique draws from one instance share
    // a Parley run; each is widened and painted by its own weight.
    let regular = width(vec![span("Hamburg", FontWeight::W400, None)]);
    for (first, second, added) in [
        (FontWeight::W600, FontWeight::W400, 3.0 * grown(200)),
        (FontWeight::W400, FontWeight::W600, 4.0 * grown(200)),
        (
            FontWeight::W700,
            FontWeight::W900,
            3.0 * grown(Synthesis::FULL_EMBOLDEN_WEIGHT) + 4.0 * grown(500),
        ),
    ] {
        let spans = || vec![span("Ham", first, None), span("burg", second, None)];
        let measured = width(spans()) - regular;
        assert!(
            (measured - added).abs() < 0.01,
            "{first:?} then {second:?} widens the line by {measured} px, not {added}"
        );
        let painter = laid_out(
            &fonts,
            TextPainter::new().with_text(TextSpan::with_children(spans())),
            f64::INFINITY,
        );
        let painted_weights: Vec<u16> = text_paragraph(&painted(&painter))
            .runs()
            .map(|run| run.synthesis().embolden_weight)
            .collect();
        let expected: Vec<u16> = [first, second]
            .into_iter()
            .map(|weight| Synthesis::embolden_weight_for(f32::from(weight.value()), 400.0))
            .collect();
        assert_eq!(
            painted_weights, expected,
            "{first:?} then {second:?} paints each span emboldened by its own weight"
        );
    }
}

/// A face whose `OS/2` weight class is not a CSS weight (here 0) has no
/// weight to compare, so a bold style on it is not emboldened: read as 0 it
/// would lack the capped 600 and paint at twice the Bold growth.
pub(crate) fn a_face_with_no_css_weight_class_is_not_emboldened() {
    use flui_painting::typography::FontWeight;

    let mut bytes = include_bytes!("../assets/fonts/probe-sans-400.ttf").to_vec();
    set_weight_class(&mut bytes, 0);
    let fonts = FontCollection::new();
    fonts
        .register_font(bytes)
        .expect("the probe face with a patched weight class loads");
    let style = TextStyle {
        font_family: Some("FLUI Probe Sans".into()),
        font_weight: Some(FontWeight::W700),
        ..base()
    };
    let painter = laid_out(
        &fonts,
        TextPainter::new().with_text(TextSpan::styled("A", style)),
        f64::INFINITY,
    );
    let paragraph = text_paragraph(&painted(&painter));
    let runs = paragraph
        .runs()
        .map(|run| run.synthesis().embolden_weight)
        .collect::<Vec<u16>>();
    assert_eq!(runs, [0], "a bold style on a face of weight class 0");
}

/// Writes `class` into the `OS/2` table's `usWeightClass` (offset 4) of the
/// single-face font `bytes`.
fn set_weight_class(bytes: &mut [u8], class: u16) {
    let read_u16 = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let tables = usize::from(read_u16(4));
    let os2 = (0..tables)
        .map(|index| 12 + 16 * index)
        .find(|&record| &bytes[record..record + 4] == b"OS/2")
        .map(|record| {
            u32::from_be_bytes([
                bytes[record + 8],
                bytes[record + 9],
                bytes[record + 10],
                bytes[record + 11],
            ])
        })
        .expect("the probe face has an OS/2 table");
    let at = usize::try_from(os2).expect("a table offset fits usize") + 4;
    bytes[at..at + 2].copy_from_slice(&class.to_be_bytes());
}
