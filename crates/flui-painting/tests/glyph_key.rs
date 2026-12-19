//! What a glyph key holds of the size and the colour it is drawn at: the
//! size rounded to `GlyphKey::SIZE_STEP` (ADR-0416 §5), and a foreground
//! only for a colour glyph a `COLR` paint or `SVG ` glyph of which reads one
//! (ADR-0413 §2, ADR-0476 §3).

use std::sync::Arc;

use flui_painting::glyphs::{
    ColorImage, FaceKey, FontBytes, FontRasterizer, FontRegistry, GlyphContent, GlyphKey,
    GlyphRasterizer, SubpixelBin, Synthesis,
};
use flui_painting::styling::Color;
use flui_painting::testing::{
    SbixStrike, SvgDocument, colrv1_foreground_font, colrv1_gradient_font, colrv1_large_font,
    colrv1_variable_font, sbix_strike_font, sbix_strikes_font, svg_glyph_font,
    svg_glyph_font_over_colr,
};

const FACE: FaceKey = FaceKey {
    blob_id: 7,
    index: 0,
};

/// A face whose `SVG ` table draws glyph 1, the square, in `currentColor`,
/// and refuses glyph 2 for its filter.
fn svg_font() -> Vec<u8> {
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="glyph1" x="50" y="-800" width="800" height="800" fill="currentColor"/><g id="glyph2"><filter id="f"/><rect width="10" height="10"/></g></svg>"#;
    svg_glyph_font(&[SvgDocument::plain(1..=2, text)], &[])
}

/// A face whose glyph 1 is both `colrv1_large_font`'s red square of 3.2 em
/// and an `SVG ` square of one em filled with `fill`.
fn svg_over_colr(fill: &str) -> Vec<u8> {
    let text = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="glyph1" x="50" y="-800" width="800" height="800" fill="{fill}"/></svg>"#
    );
    svg_glyph_font_over_colr(&[SvgDocument::plain(1..=1, &text)])
}

/// A key's size is the nearest quarter pixel, a half step away from zero;
/// a size under half a step, of either sign, is `0.0`, which the rasterizer
/// refuses, so a glyph that small draws nothing, as it inked nothing at its
/// exact size. `-0.0` is `0.0` bit for bit; a size that is not finite is
/// kept.
pub(crate) fn a_key_rounds_its_size_to_the_step_and_a_size_under_half_a_step_draws_nothing() {
    // (asked, held)
    let rows: [(f32, f32); 12] = [
        (16.0, 16.0),
        (48.0, 48.0),
        (28.125, 28.25),
        (28.1, 28.0),
        (17.7, 17.75),
        (0.3, 0.25),
        (0.125, 0.25),
        (0.124, 0.0),
        (0.001, 0.0),
        (-0.1, 0.0),
        (-0.125, -0.25),
        (-3.3, -3.25),
    ];
    let mut failed = Vec::new();
    for (asked, held) in rows {
        let key = GlyphKey::new(FACE, 1, asked, SubpixelBin::Zero);
        if key.size().to_bits() != held.to_bits()
            || GlyphKey::rounded_size(asked).to_bits() != held.to_bits()
        {
            failed.push(format!("{asked}: held {}, want {held}", key.size()));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    assert_eq!(
        GlyphKey::new(FACE, 1, -0.0, SubpixelBin::Zero),
        GlyphKey::new(FACE, 1, 0.0, SubpixelBin::Zero),
        "-0.0 keys as 0.0"
    );
    assert!(GlyphKey::rounded_size(f32::NAN).is_nan(), "NaN is kept");
    assert_eq!(GlyphKey::rounded_size(f32::INFINITY), f32::INFINITY);

    let mut rasterizer = FontRasterizer::new();
    rasterizer
        .fonts_mut()
        .register_face(FACE, Arc::new(colrv1_gradient_font()) as FontBytes)
        .expect("the generated font is a face");
    assert!(
        rasterizer
            .rasterize(GlyphKey::new(FACE, 1, 0.1, SubpixelBin::Zero))
            .is_none(),
        "a glyph under half a step draws nothing"
    );
    assert!(
        rasterizer
            .rasterize(GlyphKey::new(FACE, 1, 0.3, SubpixelBin::Zero))
            .is_some(),
        "a glyph of one step draws"
    );
}

/// `FontRegistry::color_glyph_foreground` keys the text's colour, made
/// opaque, on a glyph a colour form of which reads it: a `COLR` paint of
/// `CPAL` index `0xFFFF`, an `SVG ` glyph painting `currentColor`, the
/// latter also under a `COLR` paint of palette colours, which the rasterizer
/// gives way to where it draws nothing. It leaves every other key as it was:
/// a face without either table, a `COLR` glyph painting palette colours
/// only, with or without an `SVG ` glyph of fixed colours, a glyph of a
/// `COLR` face that has no colour paint, an `SVG ` glyph drawn as its
/// outline, a face the registry does not hold.
pub(crate) fn only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it() {
    let faces = [
        (1, colrv1_foreground_font()),
        (2, colrv1_gradient_font()),
        (3, sbix_strike_font(8, 1, 1, &[255, 0, 0, 255])),
        (5, svg_font()),
        (6, svg_over_colr("currentColor")),
        (7, svg_over_colr("#00f")),
    ]
    .map(|(blob_id, bytes)| (FaceKey { blob_id, index: 0 }, bytes));
    let mut registry = FontRegistry::new();
    for (face, bytes) in &faces {
        registry
            .register_face(*face, Arc::new(bytes.clone()) as FontBytes)
            .expect("the generated font is a face");
    }
    let [
        foreground,
        gradient,
        strike,
        svg,
        current_over_colr,
        fixed_over_colr,
    ] = faces.map(|(face, _)| face);
    let unheld = FaceKey {
        blob_id: 4,
        index: 0,
    };
    let translucent = Color::rgba(10, 20, 30, 128);
    // (row, face, glyph, foreground the key holds)
    let rows: [(&str, FaceKey, u16, Option<[u8; 4]>); 9] = [
        (
            "an SVG glyph painting currentColor",
            svg,
            1,
            Some([10, 20, 30, 255]),
        ),
        ("an SVG glyph drawn as its outline", svg, 2, None),
        (
            "an SVG glyph painting currentColor under a COLR paint of the palette",
            current_over_colr,
            1,
            Some([10, 20, 30, 255]),
        ),
        (
            "an SVG glyph of a fixed colour under a COLR paint of the palette",
            fixed_over_colr,
            1,
            None,
        ),
        (
            "a COLR glyph painting the foreground",
            foreground,
            1,
            Some([10, 20, 30, 255]),
        ),
        (
            "a COLR glyph painting palette colours only",
            gradient,
            1,
            None,
        ),
        (
            "a glyph of a COLR face without colour paint",
            foreground,
            2,
            None,
        ),
        ("a face without COLR", strike, 1, None),
        ("a face the registry does not hold", unheld, 1, None),
    ];
    let mut failed = Vec::new();
    for (row, face, glyph, want) in rows {
        let key = GlyphKey::new(face, glyph, 32.0, SubpixelBin::Zero);
        // Twice: the second answer comes from what the first found.
        for pass in ["first", "second"] {
            let keyed = registry.color_glyph_foreground(key, translucent);
            if keyed.foreground() != want
                || keyed.with_foreground([0; 4]) != key.with_foreground([0; 4])
            {
                failed.push(format!(
                    "{row}, {pass} ask: foreground {:?}, want {want:?}",
                    keyed.foreground()
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `FontRegistry::is_color_glyph` names the glyphs the rasterizer draws in
/// colour: a `COLR` glyph, an `SVG ` glyph the subset reads and a colour
/// bitmap glyph, not an outline glyph of a `COLR` face, an `SVG ` glyph the
/// subset refuses, nor a glyph of a face the registry does not hold.
pub(crate) fn the_face_names_its_color_glyphs() {
    let faces = [
        (1, colrv1_gradient_font()),
        (
            2,
            sbix_strike_font(8, 16, 16, &[255, 0, 0, 255].repeat(256)),
        ),
        (4, svg_font()),
    ]
    .map(|(blob_id, bytes)| (FaceKey { blob_id, index: 0 }, bytes));
    let mut registry = FontRegistry::new();
    for (face, bytes) in &faces {
        registry
            .register_face(*face, Arc::new(bytes.clone()) as FontBytes)
            .expect("the generated font is a face");
    }
    let [colr, strike, svg] = faces.map(|(face, _)| face);
    let unheld = FaceKey {
        blob_id: 3,
        index: 0,
    };
    // (row, face, glyph, whether it draws in colour)
    let rows: [(&str, FaceKey, u16, bool); 6] = [
        ("a COLR glyph", colr, 1, true),
        ("a COLR face's outline glyph", colr, 2, false),
        ("an SVG glyph", svg, 1, true),
        ("an SVG glyph the subset refuses", svg, 2, false),
        ("a bitmap glyph", strike, 1, true),
        ("a face the registry does not hold", unheld, 1, false),
    ];
    let mut failed = Vec::new();
    for (row, face, glyph, want) in rows {
        // Twice: the second answer comes from what the first found.
        for pass in ["first", "second"] {
            let got = registry.is_color_glyph(face, glyph);
            if got != want {
                failed.push(format!("{row}, {pass} ask: {got}, want {want}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `FontRasterizer::color_image` finds, without drawing it, the box the
/// raster of the same key lies in: from the strike the size picks and its
/// own origin offset, from the paint at the key's variation instance and
/// under its synthetic skew, at each subpixel offset. Where the `COLR`
/// paint is wider than the compositor draws it answers `Oversized`, and
/// the raster is the glyph's outline, not a colour image.
pub(crate) fn a_color_image_lies_where_its_raster_lies() {
    // Three strikes, each its own size and origin offset: a box from the
    // wrong strike lies elsewhere.
    let texels: [(u16, (i16, i16), Vec<u8>); 3] =
        [(16, (0, 0)), (32, (3, -2)), (64, (-5, 4))].map(|(ppem, origin)| {
            let side = usize::from(ppem);
            (ppem, origin, [255, 0, 0, 255].repeat(side * side))
        });
    let strikes: Vec<SbixStrike<'_>> = texels
        .iter()
        .map(|(ppem, origin, rgba)| SbixStrike {
            ppem: *ppem,
            width: u32::from(*ppem),
            height: u32::from(*ppem),
            origin: *origin,
            rgba,
        })
        .collect();
    let faces = [
        (1, colrv1_gradient_font()),
        (2, sbix_strikes_font(&strikes)),
        (3, colrv1_variable_font()),
        (4, colrv1_large_font()),
        (5, svg_font()),
    ]
    .map(|(blob_id, bytes)| (FaceKey { blob_id, index: 0 }, bytes));
    let mut raster = FontRasterizer::new();
    for (face, bytes) in &faces {
        raster
            .fonts_mut()
            .register_face(*face, Arc::new(bytes.clone()) as FontBytes)
            .expect("the generated font is a face");
    }
    let [colr, strikes, variable, large, svg] = faces.map(|(face, _)| face);
    let variable_glyph = 1;
    let heavy = raster
        .fonts_mut()
        .intern_variation(&[0x4000])
        .expect("one axis interns");
    let italic = Synthesis {
        embolden_weight: 0,
        skew_degrees: 14,
    };
    let key = |face, glyph, size, bin| GlyphKey::new(face, glyph, size, bin);
    let rows: [(&str, GlyphKey); 15] = [
        ("SVG at 32 px", key(svg, 1, 32.0, SubpixelBin::Zero)),
        ("SVG at 128 px", key(svg, 1, 128.0, SubpixelBin::Two)),
        (
            "SVG at 128 px, synthetic italic",
            key(svg, 1, 128.0, SubpixelBin::One).with_synthesis(italic),
        ),
        ("COLR at 32 px", key(colr, 1, 32.0, SubpixelBin::Zero)),
        ("COLR at 128 px", key(colr, 1, 128.0, SubpixelBin::Two)),
        (
            "COLR at 128 px, synthetic italic",
            key(colr, 1, 128.0, SubpixelBin::One).with_synthesis(italic),
        ),
        ("strikes at 12 px", key(strikes, 1, 12.0, SubpixelBin::Zero)),
        ("strikes at 24 px", key(strikes, 1, 24.0, SubpixelBin::Zero)),
        ("strikes at 40 px", key(strikes, 1, 40.0, SubpixelBin::Zero)),
        (
            "strikes at 100 px",
            key(strikes, 1, 100.0, SubpixelBin::Zero),
        ),
        (
            "variable COLR at its default",
            key(variable, variable_glyph, 128.0, SubpixelBin::Zero),
        ),
        (
            "variable COLR at its heaviest",
            key(variable, variable_glyph, 128.0, SubpixelBin::Zero).with_variation(Some(heavy)),
        ),
        (
            "variable COLR at its heaviest, synthetic italic",
            key(variable, variable_glyph, 128.0, SubpixelBin::Three)
                .with_variation(Some(heavy))
                .with_synthesis(italic),
        ),
        (
            "large COLR at 140 px",
            key(large, 1, 140.0, SubpixelBin::Zero),
        ),
        (
            "large COLR at 256 px",
            key(large, 1, 256.0, SubpixelBin::Zero),
        ),
    ];
    let mut failed = Vec::new();
    let mut boxes = Vec::new();
    for (row, key) in rows {
        let found = raster.color_image(key);
        let image = raster.rasterize(key).expect("every row rasterizes");
        let drawn = (image.content() == GlyphContent::Color).then(|| ColorImage::Image {
            left: image.left(),
            top: image.top(),
            width: image.width(),
            height: image.height(),
        });
        match (found, drawn) {
            (
                Some(ColorImage::Oversized {
                    width,
                    height,
                    max_axis,
                }),
                None,
            ) if width.max(height) > max_axis => {}
            (found, drawn) if found == drawn && found.is_some() => {}
            (found, drawn) => failed.push(format!("{row}: found {found:?}, drew {drawn:?}")),
        }
        boxes.push((row, found));
    }
    // What the rows are for: each case moves the box.
    let at = |row: &str| {
        boxes
            .iter()
            .find(|(name, _)| *name == row)
            .and_then(|(_, found)| *found)
    };
    for (one, other) in [
        ("SVG at 128 px", "SVG at 128 px, synthetic italic"),
        ("COLR at 128 px", "COLR at 128 px, synthetic italic"),
        ("strikes at 24 px", "strikes at 40 px"),
        (
            "variable COLR at its default",
            "variable COLR at its heaviest",
        ),
    ] {
        if at(one) == at(other) {
            failed.push(format!("precondition: {one} and {other} lie alike"));
        }
    }
    if !matches!(
        at("large COLR at 256 px"),
        Some(ColorImage::Oversized { .. })
    ) {
        failed.push("precondition: the large glyph is oversized at 256 px".to_owned());
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
