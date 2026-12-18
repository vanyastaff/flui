//! What a glyph key holds of the size and the colour it is drawn at: the
//! size rounded to `GlyphKey::SIZE_STEP` (ADR-0416 §5), and a foreground
//! only for a `COLR` glyph whose paint reads one (ADR-0413 §2).

use std::sync::Arc;

use flui_painting::glyphs::{
    FaceKey, FontBytes, FontRasterizer, FontRegistry, GlyphKey, GlyphRasterizer, SubpixelBin,
};
use flui_painting::styling::Color;
use flui_painting::testing::{colrv1_foreground_font, colrv1_gradient_font, sbix_strike_font};

const FACE: FaceKey = FaceKey {
    blob_id: 7,
    index: 0,
};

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

/// `FontRegistry::colr_foreground` keys the text's colour, made opaque, on a
/// `COLR` glyph whose paint reads `CPAL` index `0xFFFF`, and leaves every
/// other key as it was: a face without `COLR`, a `COLR` glyph painting
/// palette colours only, a glyph of a `COLR` face that has no colour paint,
/// a face the registry does not hold.
pub(crate) fn only_a_glyph_whose_colour_paint_reads_the_foreground_is_keyed_with_it() {
    let faces = [
        (1, colrv1_foreground_font()),
        (2, colrv1_gradient_font()),
        (3, sbix_strike_font(8, 1, 1, &[255, 0, 0, 255])),
    ]
    .map(|(blob_id, bytes)| (FaceKey { blob_id, index: 0 }, bytes));
    let mut registry = FontRegistry::new();
    for (face, bytes) in &faces {
        registry
            .register_face(*face, Arc::new(bytes.clone()) as FontBytes)
            .expect("the generated font is a face");
    }
    let [foreground, gradient, strike] = faces.map(|(face, _)| face);
    let unheld = FaceKey {
        blob_id: 4,
        index: 0,
    };
    let translucent = Color::rgba(10, 20, 30, 128);
    // (row, face, glyph, foreground the key holds)
    let rows: [(&str, FaceKey, u16, Option<[u8; 4]>); 5] = [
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
            let keyed = registry.colr_foreground(key, translucent);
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

/// `FontRegistry::colour_glyph` names the glyphs the rasterizer draws in
/// colour, with the box their image can ink in ems from the pen, y down: a
/// `COLR` glyph without a clip box by its face's `head` box, (0, 0) to
/// (900, 800) units of 1000; a bitmap by its strike, 16 texels at 8 ppem from
/// the baseline up, from the outline's left bearing of 50 units as `sbix`
/// places it. An outline glyph and a face the registry does not hold are not
/// colour glyphs.
pub(crate) fn the_face_names_its_colour_glyphs_and_the_box_their_image_inks() {
    let faces = [
        (1, colrv1_gradient_font()),
        (
            2,
            sbix_strike_font(8, 16, 16, &[255, 0, 0, 255].repeat(256)),
        ),
    ]
    .map(|(blob_id, bytes)| (FaceKey { blob_id, index: 0 }, bytes));
    let mut registry = FontRegistry::new();
    for (face, bytes) in &faces {
        registry
            .register_face(*face, Arc::new(bytes.clone()) as FontBytes)
            .expect("the generated font is a face");
    }
    let [colr, strike] = faces.map(|(face, _)| face);
    let unheld = FaceKey {
        blob_id: 3,
        index: 0,
    };
    /// A colour glyph's answer: the ink box it holds, `None` where the face
    /// states none.
    type Colour = Option<[f32; 4]>;
    // (row, face, glyph, the colour glyph the registry names)
    let rows: [(&str, FaceKey, u16, Option<Colour>); 4] = [
        ("a COLR glyph", colr, 1, Some(Some([0.0, -0.8, 0.9, 0.0]))),
        ("a COLR face's outline glyph", colr, 2, None),
        (
            "a bitmap glyph",
            strike,
            1,
            Some(Some([0.05, -2.0, 2.05, 0.0])),
        ),
        ("a face the registry does not hold", unheld, 1, None),
    ];
    let mut failed = Vec::new();
    for (row, face, glyph, want) in rows {
        // Twice: the second answer comes from what the first found.
        for pass in ["first", "second"] {
            let got = registry
                .colour_glyph(face, glyph)
                .map(|colour| colour.ink_ems);
            let close = match (got, want) {
                (Some(Some(got)), Some(Some(want))) => got
                    .iter()
                    .zip(want)
                    .all(|(got, want)| (got - want).abs() < 1e-4),
                (got, want) => got == want,
            };
            if !close {
                failed.push(format!("{row}, {pass} ask: {got:?}, want {want:?}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
