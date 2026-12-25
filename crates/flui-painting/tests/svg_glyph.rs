//! An `SVG ` glyph read by the bounded subset interpreter into the colour
//! glyph canvas, its colour resolved at the raster, and a glyph that uses
//! more drawn as its outline (ADR-0476).

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_painting::glyphs::{
    ColorImage, FaceKey, FontBytes, FontRasterizer, FontRegistry, GlyphContent, GlyphImage,
    GlyphKey, GlyphRasterizer, SubpixelBin,
};
use flui_painting::styling::Color;
use flui_painting::testing::{
    SbixStrike, SvgDocument, colrv1_gradient_font, sbix_strike_font, svg_glyph_font,
    svg_glyph_font_over_colr, svg_glyph_font_over_strike, svg_paths_font,
};

pub(crate) const FACE: FaceKey = FaceKey {
    blob_id: 41,
    index: 0,
};

/// The square glyph 1's outline covers, (50,0)..(850,800) in font units,
/// as an SVG rect: y runs down.
pub(crate) const SQUARE: &str = r#"x="50" y="-800" width="800" height="800""#;

/// `body` inside the root element of an SVG document.
pub(crate) fn document(body: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#)
}

/// A rasterizer holding `font` as [`FACE`].
pub(crate) fn rasterizer(font: Vec<u8>) -> FontRasterizer {
    let mut raster = FontRasterizer::new();
    raster
        .fonts_mut()
        .register_face(FACE, Arc::new(font) as FontBytes)
        .expect("the generated font is a face");
    raster
}

/// Glyph `glyph` of `font` drawn at `size` pixels with the subpixel offset
/// zero.
pub(crate) fn draw(raster: &mut FontRasterizer, glyph: u16, size: f32) -> GlyphImage {
    raster
        .rasterize(GlyphKey::new(FACE, glyph, size, SubpixelBin::Zero))
        .expect("the glyph rasterizes")
}

/// The RGBA texel at the centre of a colour image; `None` for another
/// content.
pub(crate) fn centre(image: &GlyphImage) -> Option<[u8; 4]> {
    (image.content() == GlyphContent::Color)
        .then(|| texel(image, image.width() / 2, image.height() / 2))
}

/// The RGBA texel at column `x`, row `y` of a colour image.
pub(crate) fn texel(image: &GlyphImage, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width() + x) * 4) as usize;
    let data = image.data();
    [data[at], data[at + 1], data[at + 2], data[at + 3]]
}

/// A `<use>` whose target is reached through `depth` references in all: a
/// chain of `depth - 1` `<use>` elements ending at a rect of `rect`
/// attributes.
pub(crate) fn reference_chain(depth: usize, rect: &str) -> String {
    let mut out = format!(r#"<defs><rect id="u0" {rect}/>"#);
    for level in 1..depth {
        write!(out, r##"<use id="u{level}" href="#u{}"/>"##, level - 1)
            .expect("a String takes every write");
    }
    write!(out, r##"</defs><use href="#u{}"/>"##, depth - 1).expect("a String takes every write");
    out
}

/// `inner` inside `depth` groups, each clipped by a clip path of the em
/// square.
pub(crate) fn nested_clips(depth: usize, inner: &str) -> String {
    let mut out = String::new();
    for level in 0..depth {
        write!(
            out,
            r#"<clipPath id="c{level}"><rect x="0" y="-1000" width="1000" height="1000"/></clipPath><g clip-path="url(#c{level})">"#
        )
        .expect("a String takes every write");
    }
    out.push_str(inner);
    out.push_str(&"</g>".repeat(depth));
    out
}

/// Whether `got` is `want` within `tolerance` in every channel.
pub(crate) fn near(got: [u8; 4], want: [u8; 4], tolerance: u8) -> bool {
    got.iter()
        .zip(want)
        .all(|(got, want)| got.abs_diff(want) <= tolerance)
}

/// A glyph of paths, a gradient, a clip and group opacity draws what its
/// reference draws, within 2/255 per channel: the square filled by a
/// left-to-right red-to-blue gradient matches the `COLR` rendering of the
/// same square and gradient (`colrv1_gradient_font`) texel for texel at two
/// subpixel offsets; a red and a blue rect drawn in a group at opacity 0.5
/// and clipped to the em's left half are the image's whole box, red at half
/// alpha left of x = 250 units and blue at half alpha right of it, where
/// opacity applied to each rect instead of the group would mix the blue
/// over the red.
pub(crate) fn an_svg_glyph_matches_its_reference() {
    let gradient = document(&format!(
        r##"<defs><linearGradient id="ramp" gradientUnits="userSpaceOnUse" x1="50" y1="0" x2="850" y2="0"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient></defs><rect id="glyph1" {SQUARE} fill="url(#ramp)"/>"##
    ));
    let group = document(
        r##"<g id="glyph2"><clipPath id="left"><rect x="0" y="-1000" width="500" height="1000"/></clipPath><g clip-path="url(#left)" opacity="0.5"><rect x="0" y="-1000" width="1000" height="1000" fill="#f00"/><rect x="250" y="-1000" width="750" height="1000" fill="#00f"/></g></g>"##,
    );
    let mut svg = rasterizer(svg_glyph_font(
        &[
            SvgDocument::plain(1..=1, &gradient),
            SvgDocument::gzip(2..=2, &group),
        ],
        &[],
    ));
    let mut colr = rasterizer(colrv1_gradient_font());
    let mut failed = Vec::new();

    for bin in [SubpixelBin::Zero, SubpixelBin::Two] {
        let key = GlyphKey::new(FACE, 1, 48.0, bin);
        let drawn = svg.rasterize(key).expect("the SVG glyph rasterizes");
        let reference = colr.rasterize(key).expect("the COLR glyph rasterizes");
        let placed = |image: &GlyphImage| {
            (
                image.content(),
                image.left(),
                image.top(),
                image.width(),
                image.height(),
            )
        };
        if placed(&drawn) != placed(&reference) || drawn.content() != GlyphContent::Color {
            failed.push(format!(
                "gradient at {bin:?}: drew {:?}, reference {:?}",
                placed(&drawn),
                placed(&reference)
            ));
            continue;
        }
        let worst = drawn
            .data()
            .iter()
            .zip(reference.data())
            .map(|(got, want)| got.abs_diff(*want))
            .max()
            .unwrap_or(0);
        if worst > 2 {
            failed.push(format!("gradient at {bin:?}: a channel off by {worst}"));
        }
    }

    // 20 pixels per em: x = 250 units is column 5, and the clip ends at 10.
    let image = draw(&mut svg, 2, 20.0);
    if image.content() != GlyphContent::Color || (image.width(), image.height()) != (10, 20) {
        failed.push(format!(
            "group: {:?} {}x{} at ({}, {})",
            image.content(),
            image.width(),
            image.height(),
            image.left(),
            image.top()
        ));
    } else {
        for y in 0..20 {
            for (x, want) in [
                (1, [255, 0, 0, 128]),
                (3, [255, 0, 0, 128]),
                (6, [0, 0, 255, 128]),
                (8, [0, 0, 255, 128]),
            ] {
                let got = texel(&image, x, y);
                if !near(got, want, 2) {
                    failed.push(format!("group at ({x}, {y}): {got:?}, want {want:?}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The arcs of a path in a glyph draw the circle they are parts of, whether each flag stands
/// apart or packed, however the radii are given: ones far too small are scaled up until they reach,
/// and an arc between equal ends draws nothing.
pub(crate) fn an_arc_in_an_svg_glyph_draws_its_circle() {
    let circle = document(r##"<circle id="glyph1" cx="450" cy="-400" r="400" fill="#f00"/>"##);
    let of = |shape: &str| {
        let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=1, shape)], &[]));
        draw(&mut raster, 1, 48.0)
    };
    let expected = of(&circle);
    for data in [
        "M50 -400A400 400 0 0 1 850 -400A400 400 0 0 1 50 -400z",
        "M50-400a400 400 0 01800 0 400 400 0 01-800 0z",
        "M450 0a400 400 0 11.001 0z",
        "M50 -400a4e-3 4e-3 45 0 1 800 0 1 1 0 0 1 -800 0z",
        "M50 -400a4e-7 4e-7 45 0 1 800 0 1 1 0 0 1 -800 0z",
        "M50 -400a9 9 0 1 1 0 0A400 400 0 0 1 850 -400A400 400 0 0 1 50 -400z",
    ] {
        let drawn = of(&document(&format!(
            r##"<path id="glyph1" fill="#f00" d="{data}"/>"##
        )));
        assert_eq!(
            (
                drawn.content(),
                drawn.left(),
                drawn.top(),
                drawn.width(),
                drawn.height()
            ),
            (
                expected.content(),
                expected.left(),
                expected.top(),
                expected.width(),
                expected.height()
            ),
            "{data}"
        );
        let worst = drawn
            .data()
            .iter()
            .zip(expected.data())
            .map(|(got, want)| got.abs_diff(*want))
            .max();
        assert!(worst <= Some(2), "{data}: a channel off by {worst:?}");
    }
}

/// A glyph painting `currentColor` takes the colour of the run that draws
/// it: the key carries the run's colour, and the raster resolves it, so one
/// converted glyph draws red for a red run and blue for a blue one.
pub(crate) fn current_color_follows_the_run() {
    let text = document(&format!(
        r#"<rect id="glyph1" {SQUARE} fill="currentColor"/>"#
    ));
    let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=1, &text)], &[]));
    let mut failed = Vec::new();
    for (run, color, want) in [
        ("red", Color::rgba(255, 0, 0, 255), [255, 0, 0, 255]),
        ("blue", Color::rgba(0, 0, 255, 255), [0, 0, 255, 255]),
    ] {
        let key = GlyphKey::new(FACE, 1, 32.0, SubpixelBin::Zero);
        let keyed = raster.fonts_mut().color_glyph_foreground(key, color);
        if keyed.foreground() != Some(want) {
            failed.push(format!(
                "{run}: the key holds {:?}, want {want:?}",
                keyed.foreground()
            ));
        }
        let image = raster.rasterize(keyed).expect("the glyph rasterizes");
        let centre = (image.content() == GlyphContent::Color)
            .then(|| texel(&image, image.width() / 2, image.height() / 2));
        if centre != Some(want) {
            failed.push(format!("{run}: the centre is {centre:?}, want {want:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A face with both a `COLR` paint and an `SVG ` glyph draws the `COLR`
/// paint where it fits and the `SVG ` glyph where it does not: its red
/// square of 3.2 em fits at 32 px and is too large at 256 px, where the SVG
/// square painting `currentColor` draws instead, in the run's colour, since
/// the key carries it at every size.
pub(crate) fn a_colr_paint_too_large_gives_way_to_the_svg_glyph_in_the_runs_colour() {
    let text = document(&format!(
        r#"<rect id="glyph1" {SQUARE} fill="currentColor"/>"#
    ));
    let mut raster = rasterizer(svg_glyph_font_over_colr(&[SvgDocument::plain(
        1..=1,
        &text,
    )]));
    let blue = Color::rgba(0, 0, 255, 255);
    let mut failed = Vec::new();
    // (size, the colour drawn)
    for (size, want) in [(32.0, [255, 0, 0, 255]), (256.0, [0, 0, 255, 255])] {
        let key = GlyphKey::new(FACE, 1, size, SubpixelBin::Zero);
        let keyed = raster.fonts_mut().color_glyph_foreground(key, blue);
        let found = raster.color_image(keyed);
        let image = raster.rasterize(keyed).expect("the glyph rasterizes");
        let drawn = centre(&image);
        if keyed.foreground() != Some([0, 0, 255, 255])
            || !matches!(found, Some(ColorImage::Image { .. }))
            || drawn != Some(want)
        {
            failed.push(format!(
                "{size} px: the key holds {:?}, found {found:?}, the centre is {drawn:?}, want {want:?}",
                keyed.foreground()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// `var(--color1, #0f0)` takes entry 1 of the face's first `CPAL` palette,
/// with its alpha, and its fallback where the face has no palette or the
/// palette no such entry.
pub(crate) fn a_palette_variable_takes_its_entry_or_fallback() {
    let text = document(&format!(
        r#"<rect id="glyph1" {SQUARE} fill="var(--color1, #0f0)"/>"#
    ));
    let documents = [SvgDocument::plain(1..=1, &text)];
    // (row, the palette's entries, the colour drawn)
    let rows = [
        (
            "a palette with entry 1",
            vec![[255, 255, 0, 255], [0, 0, 255, 255]],
            [0, 0, 255, 255],
        ),
        (
            "a palette of one entry",
            vec![[255, 255, 0, 255]],
            [0, 255, 0, 255],
        ),
        ("no palette", vec![], [0, 255, 0, 255]),
    ];
    let mut failed = Vec::new();
    for (row, palette, want) in rows {
        let mut raster = rasterizer(svg_glyph_font(&documents, &palette));
        let image = draw(&mut raster, 1, 32.0);
        let centre = (image.content() == GlyphContent::Color)
            .then(|| texel(&image, image.width() / 2, image.height() / 2));
        if centre != Some(want) {
            failed.push(format!("{row}: the centre is {centre:?}, want {want:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Two glyphs of one document: the one that uses a filter draws its
/// outline, and its neighbour in the same document draws in colour.
pub(crate) fn one_glyphs_refusal_leaves_its_neighbours() {
    let text = document(&format!(
        r##"<g id="glyph1"><filter id="f"/><rect {SQUARE} fill="#f00"/></g><rect id="glyph2" x="0" y="-500" width="500" height="500" fill="#00f"/>"##
    ));
    let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=2, &text)], &[]));
    let refused = draw(&mut raster, 1, 32.0);
    let neighbour = draw(&mut raster, 2, 32.0);
    let mut failed = Vec::new();
    if refused.content() != GlyphContent::Mask || refused.width() == 0 {
        failed.push(format!("glyph 1 drew {:?}", refused.content()));
    }
    let centre = (neighbour.content() == GlyphContent::Color)
        .then(|| texel(&neighbour, neighbour.width() / 2, neighbour.height() / 2));
    if centre != Some([0, 0, 255, 255]) {
        failed.push(format!("glyph 2's centre is {centre:?}, want blue"));
    }
    let colour = [1, 2].map(|glyph| raster.fonts_mut().is_color_glyph(FACE, glyph));
    if colour != [false, true] {
        failed.push(format!("is_color_glyph answers {colour:?}"));
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A refused glyph is read once: a hundred draws of it at four sizes count
/// one refusal, as its cache entry keeps it from being read again.
pub(crate) fn a_refused_svg_glyph_is_read_once() {
    let text = document(&format!(
        r##"<g id="glyph1"><filter id="f"/><rect {SQUARE} fill="#f00"/></g>"##
    ));
    let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=1, &text)], &[]));
    for draw_index in 0..100_u16 {
        let size = 16.0 + f32::from(draw_index % 4) * 8.0;
        let image = draw(&mut raster, 1, size);
        assert_eq!(image.content(), GlyphContent::Mask, "draw {draw_index}");
    }
    assert_eq!(raster.take_svg_glyphs_drawn_as_fallback(), 1);
    assert_eq!(
        raster.take_svg_glyphs_drawn_as_fallback(),
        0,
        "a read takes the count"
    );
}

/// The glyphs of `family`'s `'A'`, laid out from `fonts` and placed a
/// quarter pixel right of the origin, keyed by a registry holding the run's
/// face, with that registry.
fn placed_quarter_right(
    font: Vec<u8>,
    family: &str,
) -> (Vec<flui_painting::glyphs::PlacedGlyph>, FontRegistry) {
    use flui_foundation::TextDirection;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{Canvas, DrawOp, FontCollection, TextContext, TextPainter};

    let fonts = FontCollection::new();
    fonts
        .register_font(font)
        .expect("the generated font registers");
    let mut context = TextContext::new(&fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(
            "A",
            TextStyle::new()
                .with_font_family(family)
                .with_font_size(32.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut context, 0.0, f64::INFINITY)
        .expect("the paragraph lays out");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, flui_foundation::geometry::Offset::ZERO);
    let list = canvas.finish();
    let paragraph = list
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("paint records the paragraph");
    let run = paragraph.runs().next().expect("the paragraph has a run");
    let mut registry = FontRegistry::new();
    let key = registry
        .prepare_run(&run)
        .expect("the run's face registers");
    let placed = run
        .placed_glyphs(key, (0.0, 0.0), (0.25, 0.0), 1.0)
        .collect::<Vec<flui_painting::glyphs::PlacedGlyph>>();
    (placed, registry)
}

/// A face with both an `SVG ` glyph and a bitmap strike draws the SVG glyph,
/// which places its paint at the key's subpixel offset, so its glyphs keep
/// their subpixel bins; a face with a strike alone draws the bitmap, which
/// ignores the offset, so its glyphs are binned at zero.
pub(crate) fn a_vector_colour_glyph_keeps_its_subpixel_offset() {
    let text = document(&format!(r##"<rect id="glyph1" {SQUARE} fill="#f00"/>"##));
    let green = [0, 255, 0, 255].repeat(32 * 32);
    let strike = SbixStrike {
        ppem: 32,
        width: 32,
        height: 32,
        origin: (0, 0),
        rgba: &green,
    };
    let rows = [
        (
            "SVG over a strike",
            svg_glyph_font_over_strike(&[SvgDocument::plain(1..=1, &text)], strike),
            "SvgTest",
            SubpixelBin::One,
            [255, 0, 0, 255],
        ),
        (
            "a strike alone",
            sbix_strike_font(32, 32, 32, &green),
            "SbixTest",
            SubpixelBin::Zero,
            [0, 255, 0, 255],
        ),
    ];
    let mut failed = Vec::new();
    for (row, font, family, want_bin, want_colour) in rows {
        let (placed, registry) = placed_quarter_right(font, family);
        let Some(glyph) = placed.first() else {
            failed.push(format!("{row}: no glyph placed"));
            continue;
        };
        if glyph.key.x_bin() != want_bin {
            failed.push(format!(
                "{row}: binned {:?}, want {want_bin:?}",
                glyph.key.x_bin()
            ));
        }
        let mut raster = FontRasterizer::with_fonts(registry);
        let image = raster.rasterize(glyph.key).expect("the glyph rasterizes");
        let centre = (image.content() == GlyphContent::Color)
            .then(|| texel(&image, image.width() / 2, image.height() / 2));
        if centre != Some(want_colour) {
            failed.push(format!(
                "{row}: the centre is {centre:?}, want {want_colour:?}"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A glyph of 1 000 paths takes about as long to convert as ten of 100, the best of seven turns of
/// each: the two are as long, so a busy machine slows both alike. Work quadratic in the paths would
/// take ten times as long. How long a conversion takes is the `svg_glyph_convert` bench's to say
/// (ADR-0476).
pub(crate) fn an_svg_glyph_converts_in_time_linear_in_its_paths() {
    let few = Arc::new(svg_paths_font(100)) as FontBytes;
    let many = Arc::new(svg_paths_font(1_000)) as FontBytes;
    let mut turns = [(few, 10, Duration::MAX), (many, 1, Duration::MAX)];
    for _ in 0..7 {
        for (font, conversions, best) in &mut turns {
            let mut registries: Vec<_> = (0..*conversions).map(|_| FontRegistry::new()).collect();
            for registry in &mut registries {
                registry
                    .register_face(FACE, Arc::clone(font))
                    .expect("the generated font is a face");
            }
            let started = Instant::now();
            let convert = registries
                .iter_mut()
                .all(|registry| registry.is_color_glyph(FACE, 1));
            *best = (*best).min(started.elapsed());
            assert!(convert, "the glyph converts");
        }
    }
    let [(_, _, few), (_, _, many)] = turns;
    eprintln!("ten of 100 paths took {few:?}, one of 1 000 {many:?}");
    assert!(
        many < few * 4,
        "ten of 100 paths took {few:?}, one of 1 000 {many:?}"
    );
}
