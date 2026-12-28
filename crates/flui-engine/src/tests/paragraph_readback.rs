//! The engine rasterises the paragraph it is handed and never shapes one
//! itself (ADR-0065).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::SceneBuilder;
use flui_painting::FontCollection;
use flui_painting::GlyphFill;
use flui_painting::{Canvas, TextPainter};
use flui_painting::{
    styling::Color,
    typography::{TextSpan, TextStyle},
};

const SIDE: u32 = 96;

fn sample(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * SIDE + x) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

/// The engine neither shapes nor names a shaper: none of a shaper's entry
/// points (cosmic-text's, Parley's, fontique's, skrifa's, zeno's or swash's)
/// nor the crates themselves
/// appears in the text path's source or the manifest. Every glyph a recorder
/// hands it comes from a `ShapedParagraph` built from the layout that
/// measured it, placed through `ShapedRun::placed_glyphs` and rasterised
/// through flui-painting's `FontRasterizer` (ADR-0065, ADR-0067, ADR-0416
/// §4-§5), so no text-context, font collection or paragraph-spec name
/// appears either.
fn the_engine_does_not_shape() {
    let sources = [
        (
            "resources/glyph_atlas.rs",
            include_str!("../resources/glyph_atlas.rs"),
        ),
        (
            "record/batches/text.rs",
            include_str!("../record/batches/text.rs"),
        ),
        (
            "layers/dispatcher.rs",
            include_str!("../layers/dispatcher.rs"),
        ),
        (
            "layers/dispatcher/commands.rs",
            include_str!("../layers/dispatcher/commands.rs"),
        ),
        (
            "layers/dispatcher/state_stack.rs",
            include_str!("../layers/dispatcher/state_stack.rs"),
        ),
        (
            "layers/dispatcher/layer_scope.rs",
            include_str!("../layers/dispatcher/layer_scope.rs"),
        ),
        ("layers/routing.rs", include_str!("../layers/routing.rs")),
        ("painter/draw.rs", include_str!("../painter/draw.rs")),
        ("painter.rs", include_str!("../painter.rs")),
        ("surface/slot.rs", include_str!("../surface/slot.rs")),
        ("frame/protocol.rs", include_str!("../frame/protocol.rs")),
        ("headless.rs", include_str!("../headless.rs")),
    ];
    for (name, source) in sources {
        for needle in [
            "shape_until_scroll",
            "set_rich_text",
            ".set_text(",
            "cosmic_text",
            "parley::",
            "fontique",
            "swash::",
            "skrifa",
            "zeno::",
            "TextContext",
            "FontCollection",
            "ParagraphSpec",
            "parley_text",
        ] {
            assert!(
                !source.contains(needle),
                "{name} reaches the shaper (`{needle}`); shaping belongs to flui-painting"
            );
        }
    }
    let manifest = include_str!("../../Cargo.toml");
    for shaper in [
        "cosmic-text",
        "parley",
        "fontique",
        "skrifa",
        "zeno",
        "swash",
    ] {
        assert!(
            !manifest.contains(shaper),
            "flui-engine must not depend on {shaper}"
        );
    }
}

/// Shapes `text` at `size` and returns a scene of it painted in `color` at
/// the origin, wrapped by `decorate` (a clip, a layer) around the paint.
fn paragraph_scene(
    text: &str,
    size: f64,
    color: Color,
    decorate: impl FnOnce(&mut Canvas, &mut dyn FnMut(&mut Canvas)),
) -> flui_layer::Scene {
    let style = TextStyle::new().with_font_size(size).with_color(color);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(
            &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
            0.0,
            f64::from(SIDE as f32 * 4.0),
        )
        .expect("readback fixture has valid layout inputs");
    let mut canvas = Canvas::new();
    decorate(&mut canvas, &mut |canvas| {
        painter.paint(canvas, Offset::ZERO);
    });
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A glyph's colour lands as recorded: a mid-grey paragraph on white
/// reaches the target as that grey where the glyph fully covers a pixel.
///
/// The engine draws in gamma space onto a `Unorm` target (see
/// `device::color::select_sdr`); a rasteriser that converted the
/// text colour to linear before writing — as the previous one did — turned
/// `#808080` into `#373737` on every mid-tone label while black and white
/// text, being fixed points of the transfer, looked right.
fn glyph_colour_lands_as_recorded() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let grey = Color::rgb(128, 128, 128);
    let tree = paragraph_scene("I", 80.0, grey, |canvas, paint| paint(canvas));
    let pixels = renderer
        .render_scene(&tree, (SIDE, SIDE))
        .expect("the headless capture path must rasterize a paragraph");

    let inked: Vec<[u8; 4]> = (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |x| (x, y)))
        .map(|(x, y)| sample(&pixels, x, y))
        .filter(|p| *p != [255, 255, 255, 255])
        .collect();
    assert!(!inked.is_empty(), "the glyph must paint");
    let darkest = inked.iter().map(|p| p[0]).min().unwrap();
    assert!(
        (127..=129).contains(&darkest),
        "a fully covered pixel of a #808080 glyph must read back as #808080, \
         darkest channel found {darkest} (a linear conversion would give ~55)"
    );
}

/// Paragraph contract, read back from the GPU: glyph colour lands as recorded,
/// and the engine does not shape.
#[test]
fn paragraphs_read_back_as_recorded() {
    glyph_colour_lands_as_recorded();
    the_engine_does_not_shape();
}

/// The target the Parley rows paint into, larger than [`SIDE`] so two lines
/// of 32 px text fit.
const WIDE: (u32, u32) = (256, 160);
/// Where each row's paragraph is painted, in logical pixels.
const ORIGIN: Offset<f64> = Offset::new(8.0, 8.0);

/// A laid-out painter for `text` in `style` over `fonts`, at `max_width`.
fn laid_out(
    fonts: &FontCollection,
    text: &str,
    style: TextStyle,
    direction: TextDirection,
    max_width: f64,
) -> TextPainter {
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style))
        .with_text_direction(direction);
    painter
        .layout(&mut flui_painting::TextContext::new(fonts), 0.0, max_width)
        .expect("readback fixture has valid layout inputs");
    painter
}

/// The paragraph `painter` records, to read its lines and glyphs.
fn recorded(painter: &TextPainter) -> std::sync::Arc<flui_painting::ShapedParagraph> {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    list.iter()
        .find_map(|command| match &command.op {
            flui_painting::DrawOp::Paragraph { paragraph, .. } => Some(paragraph.clone()),
            _ => None,
        })
        .expect("a laid-out painter records a paragraph")
}

/// Whether every glyph of `painter`'s paragraph came from a face that maps
/// its character: a row whose script the host has no face for is skipped.
fn covered(painter: &TextPainter) -> bool {
    recorded(painter)
        .runs()
        .all(|run| run.glyphs().iter().all(|glyph| glyph.id != 0))
}

/// The colour emoji families the hosts ship.
const COLOUR_EMOJI_FAMILIES: [&str; 3] =
    ["Noto Color Emoji", "Apple Color Emoji", "Segoe UI Emoji"];

/// Whether `font`'s face `index` carries colour glyphs: a `COLR`, `CBDT`,
/// `sbix` or `SVG ` table in its table directory.
fn has_colour_table(font: &[u8], index: u32) -> bool {
    let read_u32 = |at: usize| {
        font.get(at..at + 4)
            .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let directory = if font.starts_with(b"ttcf") {
        read_u32(12 + 4 * index as usize)
    } else {
        Some(0)
    };
    let Some(directory) = directory.map(|at| at as usize) else {
        return false;
    };
    let Some(tables) = font
        .get(directory + 4..directory + 6)
        .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
    else {
        return false;
    };
    (0..tables).any(|table| {
        let record = directory + 12 + 16 * table;
        font.get(record..record + 4).is_some_and(|tag| {
            [b"COLR", b"CBDT", b"sbix", b"SVG "]
                .iter()
                .any(|colour| colour.as_slice() == tag)
        })
    })
}

/// Whether every glyph of `painter`'s paragraph is mapped and the run of its
/// last line comes from a face with colour glyphs.
fn colour_covered(painter: &TextPainter) -> bool {
    let paragraph = recorded(painter);
    covered(painter)
        && paragraph.runs().last().is_some_and(|run| {
            let face = run.face();
            has_colour_table((**face.blob().bytes()).as_ref(), face.key().index)
        })
}

/// `painter` painted at [`ORIGIN`] under a uniform `scale`, read back from a
/// [`WIDE`] white target.
fn read_back(
    renderer: &crate::headless::HeadlessRenderer,
    painter: &TextPainter,
    scale: f64,
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    canvas.scale(scale, scale);
    painter.paint(&mut canvas, ORIGIN);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), WIDE)
        .expect("the headless capture path rasterizes a paragraph")
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * WIDE.0 + x) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

/// A pixel black text darkened.
fn inked(p: [u8; 4]) -> bool {
    p[..3].iter().any(|c| *c < 200)
}

/// A pixel whose channels differ widely: a colour glyph, not grey ink.
fn saturated(p: [u8; 4]) -> bool {
    let max = p[..3].iter().copied().max().unwrap_or(0);
    let min = p[..3].iter().copied().min().unwrap_or(0);
    max - min > 60
}

/// The pixels passing `test` with `y` in `rows` and `x` in `columns`, as
/// `(x, y)`.
fn ink_in(
    pixels: &[u8],
    rows: std::ops::Range<f64>,
    columns: std::ops::Range<f64>,
    test: fn([u8; 4]) -> bool,
) -> Vec<(u32, u32)> {
    let clamp = |v: f64, max: u32| (v.max(0.0) as u32).min(max);
    let (y0, y1) = (clamp(rows.start, WIDE.1), clamp(rows.end, WIDE.1));
    let (x0, x1) = (clamp(columns.start, WIDE.0), clamp(columns.end, WIDE.0));
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|(x, y)| test(pixel(pixels, *x, *y)))
        .collect()
}

/// The device rows of line `index` (0-based) of `painter`'s paragraph at
/// scale 1: from the previous line's bottom to this one's.
fn band(painter: &TextPainter, index: usize) -> std::ops::Range<f64> {
    let lines = recorded(painter).line_count() as f64;
    let line = painter.height() / lines;
    let top = ORIGIN.dy + line * index as f64;
    top..top + line
}

fn everywhere() -> std::ops::Range<f64> {
    0.0..f64::from(WIDE.0)
}

fn black(size: f64) -> TextStyle {
    TextStyle::new()
        .with_font_size(size)
        .with_color(Color::BLACK)
}

/// U+2028 ends the line on Parley; cosmic-text drew the whole text on one.
fn latin_breaks_at_a_line_separator(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::new();
    let painter = laid_out(
        &fonts,
        "Hamburg\u{2028}fonts",
        black(32.0),
        TextDirection::Ltr,
        f64::from(WIDE.0) - 16.0,
    );
    let hamburg = laid_out(
        &fonts,
        "Hamburg",
        black(32.0),
        TextDirection::Ltr,
        f64::INFINITY,
    )
    .width();
    let pixels = read_back(renderer, &painter, 1.0);
    assert!(
        !ink_in(&pixels, band(&painter, 0), everywhere(), inked).is_empty(),
        "line 1 is inked"
    );
    assert!(
        !ink_in(&pixels, band(&painter, 1), everywhere(), inked).is_empty(),
        "'fonts' is painted on line 2"
    );
    let past = ORIGIN.dx + hamburg + 2.0..f64::from(WIDE.0);
    assert!(
        ink_in(&pixels, band(&painter, 0), past, inked).is_empty(),
        "nothing on line 1 past Hamburg's measured {hamburg} px"
    );
}

/// Bold on the bundled Roboto, which has no bold face, is synthesised by the
/// weight it lacks: from SemiBold up each weight inks more than the one
/// below it, a medium weight inks as Regular, and Bold inks more than the
/// Regular word by a margin.
fn synthetic_bold_inks_more_than_regular(renderer: &crate::headless::HeadlessRenderer) {
    use flui_painting::typography::FontWeight;

    let fonts = FontCollection::new();
    let coverage = |weight: FontWeight| -> u64 {
        let painter = laid_out(
            &fonts,
            "Hamburg",
            black(32.0).with_font_weight(weight),
            TextDirection::Ltr,
            f64::INFINITY,
        );
        read_back(renderer, &painter, 1.0)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(255 - p[0]))
            .sum()
    };
    let [regular, medium, semi_bold, bold, black] = [
        FontWeight::W400,
        FontWeight::W500,
        FontWeight::W600,
        FontWeight::W700,
        FontWeight::W900,
    ]
    .map(coverage);
    assert!(regular > 0, "the regular word inks");
    assert_eq!(medium, regular, "a medium weight paints as Regular");
    let ratio = bold as f64 / regular as f64;
    assert!(
        ratio >= 1.08,
        "synthetic bold inks {bold}, regular {regular}: ratio {ratio:.3}"
    );
    // Each weight from SemiBold up inks more than the one below it: the
    // growth follows the weight the face lacks.
    assert!(
        regular < semi_bold && semi_bold < bold && bold < black,
        "ink by weight: 400 {regular}, 600 {semi_bold}, 700 {bold}, 900 {black}"
    );
}

/// Synthetic bold on the field route inks as much more than Regular as it
/// does on the grid: a slot rasterized at the canonical 48 px grows by the
/// 1/32 ratio, and a run drawn at 10 or 20 px, where the grid grows by more
/// (up to 1/24), takes the difference as the field's edge bias.
fn field_bold_inks_as_grid_bold(renderer: &crate::headless::HeadlessRenderer) {
    use flui_painting::typography::FontWeight;

    let fonts = FontCollection::new();
    let coverage = |size: f64, weight: FontWeight, angle: f64| -> u64 {
        let painter = laid_out(
            &fonts,
            "Hamburg Hamburg",
            black(size).with_font_weight(weight),
            TextDirection::Ltr,
            f64::INFINITY,
        );
        let mut canvas = Canvas::new();
        canvas.translate(ORIGIN.dx, ORIGIN.dy + 20.0);
        // Any rotation takes the field route; none, the grid.
        canvas.rotate(angle);
        painter.paint(&mut canvas, Offset::ZERO);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        renderer
            .render_scene(&builder.build(), WIDE)
            .expect("the headless capture path rasterizes a paragraph")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(255 - p[0]))
            .sum()
    };
    // The ink bold adds over Regular: the outline's growth along its length,
    // whatever the two routes' Regular inks (the field's antialiasing ramp
    // differs from a hinted mask's).
    let added = |size: f64, angle: f64| {
        coverage(size, FontWeight::W700, angle) as f64
            - coverage(size, FontWeight::W400, angle) as f64
    };
    // 10 px draws the field under the antialiasing ramp's one-pixel floor,
    // 20 px above it. Under the floor a bias the ramp does not scale adds 9%
    // less ink than the grid, past the 7% bound.
    for size in [10.0, 20.0] {
        let (grid, field) = (added(size, 0.0), added(size, 0.02));
        assert!(grid > 0.0, "grid bold inks more than Regular at {size} px");
        assert!(
            (field - grid).abs() <= 0.07 * grid,
            "ink bold adds over Regular at {size} px: grid {grid}, field {field}"
        );
    }
}

/// CJK over the host's faces breaks at U+2028 as Latin does.
fn cjk_breaks_at_a_line_separator(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::with_host_fonts(&flui_painting::HostFonts::scan());
    let painter = laid_out(
        &fonts,
        "你好\u{2028}世界",
        black(32.0),
        TextDirection::Ltr,
        f64::from(WIDE.0) - 16.0,
    );
    if !covered(&painter) {
        println!("cjk_breaks_at_a_line_separator: skipped, no host face covers CJK");
        return;
    }
    let pixels = read_back(renderer, &painter, 1.0);
    assert_ne!(
        ink_in(&pixels, band(&painter, 0), everywhere(), inked),
        [] as [(u32, u32); 0]
    );
    assert!(
        !ink_in(&pixels, band(&painter, 1), everywhere(), inked).is_empty(),
        "世界 is painted on line 2"
    );
}

/// A colour emoji after U+2028 paints its colour on line 2, and nothing
/// colourful on line 1.
///
/// The style names the host's colour emoji family: fallback alone can hand
/// the emoji to a monochrome face that also maps it (DejaVu Sans on Linux),
/// and a monochrome glyph says nothing about the colour page.
fn colour_emoji_on_line_two(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::with_host_fonts(&flui_painting::HostFonts::scan());
    let lay_out = |style| {
        laid_out(
            &fonts,
            "A\u{2028}😀",
            style,
            TextDirection::Ltr,
            f64::from(WIDE.0) - 16.0,
        )
    };
    if !COLOUR_EMOJI_FAMILIES
        .into_iter()
        .any(|family| colour_covered(&lay_out(black(32.0).with_font_family(family))))
    {
        println!("colour_emoji_on_line_two: skipped, no host colour emoji face");
        return;
    }
    // The style names no emoji family: the emoji generic must reach the
    // host's colour face ahead of a text face that maps emoji in monochrome.
    let painter = lay_out(black(32.0));
    assert!(
        colour_covered(&painter),
        "the default style shapes the emoji in the host's colour face"
    );
    let pixels = read_back(renderer, &painter, 1.0);
    assert!(
        ink_in(&pixels, band(&painter, 0), everywhere(), saturated).is_empty(),
        "line 1 holds only the black A"
    );
    assert!(
        !ink_in(&pixels, band(&painter, 1), everywhere(), saturated).is_empty(),
        "the emoji paints in colour on line 2"
    );
}

/// RTL lines end at their allocated box's right edge, including the shorter
/// second line. Tight allocation fills its width; a loose wrap cap does not
/// expand the paragraph beyond the independently measured longest line.
fn arabic_rtl_right_aligns_each_line(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::with_host_fonts(&flui_painting::HostFonts::scan());
    let max_width = f64::from(WIDE.0) - 16.0;
    let mut painter = laid_out(
        &fonts,
        "مرحبا بالعالم\u{2028}عالم",
        black(32.0),
        TextDirection::Rtl,
        max_width,
    );
    if !covered(&painter) {
        println!("arabic_rtl_right_aligns_each_line: skipped, no host face covers Arabic");
        return;
    }
    let longest = laid_out(
        &fonts,
        "مرحبا بالعالم",
        black(32.0),
        TextDirection::Rtl,
        f64::INFINITY,
    )
    .width();
    assert!(
        longest + 32.0 < max_width,
        "the loose and tight boxes differ"
    );
    for (min_width, allocation) in [(0.0, longest), (max_width, max_width)] {
        painter
            .layout(
                &mut flui_painting::TextContext::new(&fonts),
                min_width,
                max_width,
            )
            .expect("readback fixture has valid layout inputs");
        assert!((painter.width() - allocation).abs() < 0.01);
        let pixels = read_back(renderer, &painter, 1.0);
        let right = ORIGIN.dx + allocation;
        for line in 0..2 {
            let ink = ink_in(&pixels, band(&painter, line), everywhere(), inked);
            let edge = ink
                .iter()
                .map(|(x, _)| *x)
                .max()
                .expect("each line is inked");
            // Allow the visual glyph's side bearing, but not a line's slack
            // or a second alignment shift at replay.
            assert!(
                (f64::from(edge) + 1.0 - right).abs() <= 32.0 / 6.0,
                "min width {min_width}, line {} ends at {edge}, expected right edge {right}",
                line + 1
            );
        }
    }
}

/// CR LF breaks the line once: `B` is painted on the line right after `A`,
/// with no empty line between (painting mapping decision 18).
fn crlf_puts_b_on_line_two(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::new();
    let painter = laid_out(
        &fonts,
        "A\r\nB",
        black(32.0),
        TextDirection::Ltr,
        f64::from(WIDE.0) - 16.0,
    );
    assert_eq!(recorded(&painter).line_count(), 2);
    let pixels = read_back(renderer, &painter, 1.0);
    assert!(
        !ink_in(&pixels, band(&painter, 1), everywhere(), inked).is_empty(),
        "B is painted on line 2"
    );
}

/// At 2× the glyph's bottom row sits on `round(baseline × 2)`: the device
/// baseline cosmic-text placed glyphs on.
fn a_2x_baseline_row(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::new();
    let painter = laid_out(&fonts, "H", black(33.0), TextDirection::Ltr, f64::INFINITY);
    let baseline = painter
        .compute_distance_to_actual_baseline(flui_painting::typography::TextBaseline::Alphabetic);
    let pixels = read_back(renderer, &painter, 2.0);
    let ink = ink_in(&pixels, 0.0..f64::from(WIDE.1), everywhere(), inked);
    let bottom = ink.iter().map(|(_, y)| *y).max().expect("the H is inked");
    let expected = ((ORIGIN.dy + baseline) * 2.0).round();
    assert!(
        (f64::from(bottom) + 1.0 - expected).abs() <= 1.0,
        "the H's last inked row is {bottom}, the 2x baseline row {expected}"
    );
}

/// A selection of the second line's `cd` in `"ab\ncd"`, filled from
/// `boxes_for_selection` under the text as a field paints its highlight,
/// colours line 2 over `cd` and leaves line 1 alone. The cosmic-text caret
/// layout matched its per-line glyph offsets against whole-text offsets and
/// gave this range no box at all.
fn selection_highlights_the_second_line(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::new();
    let painter = laid_out(
        &fonts,
        "ab\ncd",
        black(32.0),
        TextDirection::Ltr,
        f64::from(WIDE.0) - 16.0,
    );
    let boxes = painter.boxes_for_selection(3, 5);
    assert_eq!(boxes.len(), 1, "one box for `cd`: {boxes:?}");
    let highlight = boxes[0].rect;
    let mut canvas = Canvas::new();
    let blue = flui_painting::paint::Paint::fill(Color::rgba(0, 0, 255, 255));
    canvas.draw_rect(highlight.translate_offset(ORIGIN), &blue);
    painter.paint(&mut canvas, ORIGIN);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), WIDE)
        .expect("the headless capture path rasterizes a paragraph");

    let columns = ORIGIN.dx + highlight.left() + 1.0..ORIGIN.dx + highlight.right() - 1.0;
    assert!(
        !ink_in(&pixels, band(&painter, 1), columns, saturated).is_empty(),
        "line 2 is highlighted over `cd` ({highlight:?})"
    );
    assert!(
        ink_in(&pixels, band(&painter, 0), everywhere(), saturated).is_empty(),
        "line 1 is not highlighted"
    );
    assert!(
        ink_in(
            &pixels,
            band(&painter, 1),
            ORIGIN.dx + highlight.right() + 2.0..f64::from(WIDE.0),
            saturated
        )
        .is_empty(),
        "nothing is highlighted past `cd`"
    );
}

/// An underline stops short of a tail that crosses it and goes on past it: along the middle of
/// the line there is paper on both sides of the stem of a `p`. Told to run on, it touches the
/// stem (ADR-0552).
///
/// Red-check: record the underline whole and there is none.
fn an_underline_leaves_paper_beside_a_tail(renderer: &crate::headless::HeadlessRenderer) {
    use flui_painting::typography::{TextDecoration, TextDecorationSkipInk};

    let fonts = FontCollection::new();
    for (skip_ink, wanted) in [
        (TextDecorationSkipInk::Auto, "line paper ink paper line"),
        (TextDecorationSkipInk::None, "line ink line"),
    ] {
        let decoration = TextDecoration::UNDERLINE
            .with_color(Color::rgb(255, 0, 0))
            .with_skip_ink(skip_ink);
        let style = black(96.0).with_decoration(decoration);
        let painter = laid_out(&fonts, "npn", style, TextDirection::Ltr, 240.0);
        let mut canvas = Canvas::new();
        painter.paint(&mut canvas, ORIGIN);
        let lines = canvas.finish();
        let bars = lines.iter().filter_map(|command| match &command.op {
            flui_painting::DrawOp::Rect { rect, .. } => Some(*rect),
            _ => None,
        });
        let line = bars
            .reduce(|line, bar| line.union(&bar))
            .expect("an underline is drawn");
        let pixels = read_back(renderer, &painter, 1.0);
        let row = line.center().y as u32;
        let mut seen: Vec<&str> = Vec::new();
        for x in line.left().ceil() as u32 + 1..line.right() as u32 - 1 {
            let shows = match pixel(&pixels, x, row) {
                [255, 255, 255, _] => "paper",
                [255, 0, 0, _] => "line",
                [0, 0, 0, _] => "ink",
                // The edge of one of them.
                _ => continue,
            };
            if seen.last() != Some(&shows) {
                seen.push(shows);
            }
        }
        assert_eq!(seen.join(" "), wanted, "{skip_ink:?}, along row {row}");
    }
}

/// Two image-local font namespaces can reuse a complete glyph key.
fn colliding_font_scene(text: &str, family: &str) -> flui_layer::Scene {
    let fonts = flui_painting::FontCollection::new();
    let mut context = flui_painting::TextContext::new(&fonts);
    let style = TextStyle::new().with_font_family(family);
    let spans = [(text.to_owned(), None)];
    let paragraph = context
        .shape(&flui_painting::parley_text::ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: Some(&style),
            font_size: 48.0,
            max_width: None,
            min_width: 0.0,
            text_align: flui_painting::typography::TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: true,
            overflow: flui_painting::typography::TextOverflow::Visible,
            max_height: None,
        })
        .expect("readback fixture has valid shaping inputs")
        .to_shaped();
    let paragraph = std::sync::Arc::new(
        flui_painting::testing::paragraph_with_font_ids(&paragraph, 1)
            .expect("fixture font ids fit u64"),
    );
    assert_eq!(
        paragraph.runs().len(),
        1,
        "the fixture has no fallback face"
    );
    let run = paragraph.runs().next().expect("the fixture shapes one run");
    assert_eq!(
        run.face().key(),
        flui_painting::glyphs::FaceKey {
            blob_id: 1,
            index: 0
        }
    );
    assert_eq!(run.glyphs().len(), 1);
    assert_eq!(
        run.glyphs()[0].id,
        36,
        "vendored fonts share this glyph key"
    );
    let mut canvas = Canvas::new();
    canvas.draw_paragraph(&paragraph, Offset::new(8.0, 8.0), Color::BLACK);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

#[derive(Clone, Copy)]
enum FontTransition {
    OrdinaryToPlugin,
    ReloadedPlugin,
    PluginToOrdinary,
}

fn check_font_transition(renderer: &crate::headless::HeadlessRenderer, transition: FontTransition) {
    use crate::executor::PresentOutcome;

    let before = colliding_font_scene("?", "Roboto");
    let after = colliding_font_scene("w", "Material Icons");
    let expected = |scene: &flui_layer::Scene| {
        let mut capture = renderer
            .retained_capture((SIDE, SIDE))
            .expect("reference capture");
        capture.render_scene(scene).expect("reference renders");
        capture.read_rgba().expect("reference readback")
    };
    let before_pixels = expected(&before);
    let after_pixels = expected(&after);
    assert_ne!(
        before_pixels, after_pixels,
        "the two fonts draw distinct ink"
    );
    let mut capture = renderer
        .retained_capture((SIDE, SIDE))
        .expect("transition capture");
    match transition {
        FontTransition::OrdinaryToPlugin => {
            capture.render_scene(&before).expect("ordinary frame");
        }
        FontTransition::ReloadedPlugin | FontTransition::PluginToOrdinary => {
            capture
                .render_immediate(&before, true)
                .expect("plugin frame");
            // Consume unmanaged-frame damage promotion without changing source.
            capture
                .render_plugin_frame(&before, false)
                .expect("managed plugin frame");
        }
    }
    assert_eq!(capture.read_rgba().expect("before readback"), before_pixels);
    let unchanged = match transition {
        FontTransition::OrdinaryToPlugin => capture.render_scene(&before),
        FontTransition::ReloadedPlugin | FontTransition::PluginToOrdinary => {
            capture.render_plugin_frame(&before, false)
        }
    }
    .expect("unchanged frame");
    assert_eq!(
        unchanged,
        PresentOutcome::NoDamage,
        "the transition starts with no producer damage or pending promotion"
    );
    let disposition = match transition {
        FontTransition::OrdinaryToPlugin => capture.render_plugin_frame(&after, false),
        FontTransition::ReloadedPlugin => capture.render_plugin_frame(&after, true),
        FontTransition::PluginToOrdinary => capture.render_scene(&after),
    }
    .expect("the new font namespace renders");
    assert_eq!(
        disposition,
        PresentOutcome::Presented,
        "source admission must repaint without producer damage"
    );
    assert_eq!(
        capture.read_rgba().expect("after readback"),
        after_pixels,
        "a reused font key must draw the current source's ink"
    );
}

fn ordinary_to_plugin_repaints_with_the_new_font(renderer: &crate::headless::HeadlessRenderer) {
    check_font_transition(renderer, FontTransition::OrdinaryToPlugin);
}

fn a_reloaded_plugin_repaints_with_the_new_font(renderer: &crate::headless::HeadlessRenderer) {
    check_font_transition(renderer, FontTransition::ReloadedPlugin);
}

fn plugin_to_ordinary_repaints_with_the_new_font(renderer: &crate::headless::HeadlessRenderer) {
    check_font_transition(renderer, FontTransition::PluginToOrdinary);
}

/// Frames whose paragraphs change register no face the scene does not name:
/// a fixed paragraph and a changing number, shaped over one collection and
/// rendered five times through one painter, leave the glyph registry at the
/// scene's distinct faces. Fails if the engine shapes or resolves a paragraph
/// over a collection of its own, whose faces the registry would then hold as
/// well.
fn changing_frames_register_only_the_faces_they_name(renderer: &crate::headless::HeadlessRenderer) {
    let mut capture = renderer
        .retained_capture((500, 100))
        .expect("capture target");
    let mut text = flui_painting::TextContext::new(&FontCollection::new());
    let mut shape = |label: &str, font_size: f32| {
        std::sync::Arc::new(
            text.shape(&flui_painting::parley_text::ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &[(label.to_owned(), None)],
                inline_boxes: &[],
                default_style: None,
                font_size,
                max_width: None,
                min_width: 0.0,
                text_align: flui_painting::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: flui_painting::typography::TextOverflow::Visible,
                max_height: None,
            })
            .expect("readback fixture has valid shaping inputs")
            .to_shaped(),
        )
    };
    let app = shape("Hamburg", 14.0);
    let mut counts = Vec::new();
    let mut named = std::collections::BTreeSet::new();
    for fps in [10.0, 30.0, 60.0, 99.0, 120.0] {
        let number = shape(&format!("{fps:.0} FPS"), 11.0);
        for paragraph in [&app, &number] {
            named.extend(paragraph.runs().map(|run| run.face().blob().id()));
        }
        let mut canvas = Canvas::new();
        canvas.draw_paragraph(&app, Offset::new(8.0, 70.0), Color::BLACK);
        canvas.draw_paragraph(&number, Offset::new(8.0, 20.0), Color::BLACK);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        capture
            .render_unmanaged(&builder.build())
            .expect("the frame renders");
        counts.push(capture.glyph_face_count());
    }
    assert!(!named.is_empty(), "the scene names faces");
    assert_eq!(
        counts,
        vec![named.len(); 5],
        "the registry holds exactly the faces the scene names, every frame"
    );
}

#[test]
fn off_scissor_paragraph_skips_atlas_rasterization() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer
        .retained_capture((160, 80))
        .expect("capture target");
    let mut text = flui_painting::TextContext::new(&FontCollection::new());
    let paragraph = std::sync::Arc::new(
        text.shape(&flui_painting::parley_text::ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &[("Off-screen paragraph".to_owned(), None)],
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            max_width: None,
            min_width: 0.0,
            text_align: flui_painting::typography::TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: true,
            overflow: flui_painting::typography::TextOverflow::Visible,
            max_height: None,
        })
        .expect("readback fixture has valid shaping inputs")
        .to_shaped(),
    );
    assert!(
        paragraph.ink_bounds().is_some(),
        "fixture paragraph must carry ink_bounds for pre-cull"
    );
    let mut canvas = Canvas::new();
    canvas.clip_rect(flui_foundation::geometry::Rect::from_xywh(
        0.0, 0.0, 40.0, 40.0,
    ));
    canvas.draw_paragraph(&paragraph, Offset::new(500.0, 500.0), Color::BLACK);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    capture
        .render_unmanaged(&builder.build())
        .expect("the frame renders");
    assert_eq!(
        capture.glyph_face_count(),
        0,
        "a paragraph wholly outside the clip scissor must not register faces or rasterize glyphs"
    );
}

/// Parley's runs read back as laid out: hard breaks, synthesis, fallback
/// faces, right alignment and the device baseline, each sampled where Parley
/// paint and the cosmic-text paint it replaced differ; and frames whose text
/// changes register only the faces they name.
#[test]
fn parley_runs_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Row = (&'static str, fn(&crate::headless::HeadlessRenderer));
    let rows: [Row; 14] = [
        ("field_bold_inks_as_grid_bold", field_bold_inks_as_grid_bold),
        (
            "ordinary_to_plugin_repaints_with_the_new_font",
            ordinary_to_plugin_repaints_with_the_new_font,
        ),
        (
            "a_reloaded_plugin_repaints_with_the_new_font",
            a_reloaded_plugin_repaints_with_the_new_font,
        ),
        (
            "plugin_to_ordinary_repaints_with_the_new_font",
            plugin_to_ordinary_repaints_with_the_new_font,
        ),
        (
            "latin_breaks_at_a_line_separator",
            latin_breaks_at_a_line_separator,
        ),
        (
            "synthetic_bold_inks_more_than_regular",
            synthetic_bold_inks_more_than_regular,
        ),
        (
            "cjk_breaks_at_a_line_separator",
            cjk_breaks_at_a_line_separator,
        ),
        ("colour_emoji_on_line_two", colour_emoji_on_line_two),
        (
            "arabic_rtl_right_aligns_each_line",
            arabic_rtl_right_aligns_each_line,
        ),
        ("crlf_puts_b_on_line_two", crlf_puts_b_on_line_two),
        ("a_2x_baseline_row", a_2x_baseline_row),
        (
            "changing_frames_register_only_the_faces_they_name",
            changing_frames_register_only_the_faces_they_name,
        ),
        (
            "selection_highlights_the_second_line",
            selection_highlights_the_second_line,
        ),
        (
            "an_underline_leaves_paper_beside_a_tail",
            an_underline_leaves_paper_beside_a_tail,
        ),
    ];
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row(&renderer))).is_err()
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(
        failed.is_empty(),
        "parley_runs_read_back: failing rows: {failed:?}"
    );
}

/// A pixel a red shadow tinted: red leads green and blue. The black text and
/// the white target are untinted.
fn tinted(p: [u8; 4]) -> bool {
    p[0] > p[1].saturating_add(8) && p[0] > p[2].saturating_add(8)
}

/// A pixel the black text inked: dark and untinted.
fn text_ink(p: [u8; 4]) -> bool {
    inked(p) && !tinted(p)
}

/// The device box `(left, top, right, bottom)`, inclusive, of the pixels
/// passing `test`.
fn ink_box(pixels: &[u8], test: fn([u8; 4]) -> bool) -> Option<(u32, u32, u32, u32)> {
    ink_in(pixels, 0.0..f64::from(WIDE.1), everywhere(), test)
        .into_iter()
        .fold(None, |found, (x, y)| {
            Some(
                found.map_or((x, y, x, y), |(l, t, r, b): (u32, u32, u32, u32)| {
                    (l.min(x), t.min(y), r.max(x), b.max(y))
                }),
            )
        })
}

/// How far a shadow is moved from the text it is cast by, in logical pixels.
const SHADOW_SHIFT: f64 = 48.0;

/// A black `H` casting a red shadow of `radius` [`SHADOW_SHIFT`] to its
/// right, painted at [`ORIGIN`] under `scale`.
fn shadowed_h(renderer: &crate::headless::HeadlessRenderer, radius: f64, scale: f64) -> Vec<u8> {
    let fonts = FontCollection::new();
    let shadow =
        flui_painting::styling::Shadow::new(Color::RED, Offset::new(SHADOW_SHIFT, 0.0), radius);
    let painter = laid_out(
        &fonts,
        "H",
        black(32.0).with_shadow(shadow),
        TextDirection::Ltr,
        f64::INFINITY,
    );
    read_back(renderer, &painter, scale)
}

/// The strongest red a shadow left: red over green.
fn redness(pixels: &[u8]) -> u8 {
    ink_in(pixels, 0.0..f64::from(WIDE.1), everywhere(), tinted)
        .into_iter()
        .map(|(x, y)| {
            let p = pixel(pixels, x, y);
            p[0].saturating_sub(p[1])
        })
        .max()
        .unwrap_or(0)
}

/// A sharp shadow is the glyph's silhouette in the shadow colour, at its
/// offset; a blurred one reaches past that silhouette by its sigma, in
/// device pixels, so twice as far at 2x; the text over it stays sharp.
fn a_blurred_text_shadow_inks_outside_the_silhouette(renderer: &crate::headless::HeadlessRenderer) {
    let radius = 8.0;
    let sigma = flui_painting::BlurSigma::from_blur_radius(radius)
        .expect("finite radius")
        .get();
    let mut reaches = Vec::new();
    for scale in [1.0, 2.0] {
        let sharp = shadowed_h(renderer, 0.0, scale);
        let text = ink_box(&sharp, text_ink).expect("the H is inked");
        let silhouette = ink_box(&sharp, tinted).expect("a sharp shadow paints in its colour");
        let shift = SHADOW_SHIFT * scale;
        assert!(
            (f64::from(silhouette.0) - f64::from(text.0) - shift).abs() <= 1.5
                && silhouette.1.abs_diff(text.1) <= 1
                && silhouette.3.abs_diff(text.3) <= 1,
            "at {scale}x the sharp shadow {silhouette:?} is the text {text:?} moved by {shift}"
        );
        assert!(
            redness(&sharp) > 200,
            "at {scale}x the silhouette is filled with the shadow colour, \
             strongest red over green {}",
            redness(&sharp)
        );

        let blurred = shadowed_h(renderer, radius, scale);
        let reach_box = ink_box(&blurred, tinted).expect("a blurred shadow paints");
        let reach = f64::from(silhouette.0) - f64::from(reach_box.0);
        let device_sigma = f64::from(sigma) * scale;
        assert!(
            reach >= 0.75 * device_sigma
                && f64::from(silhouette.1) - f64::from(reach_box.1) >= 0.75 * device_sigma,
            "at {scale}x the blurred shadow {reach_box:?} reaches {reach} px past the \
             silhouette {silhouette:?}, sigma {device_sigma} device px"
        );
        assert!(
            redness(&blurred) + 20 < redness(&sharp),
            "at {scale}x the blur spreads the silhouette's ink: strongest red {} vs {}",
            redness(&blurred),
            redness(&sharp)
        );
        assert_eq!(
            ink_box(&blurred, text_ink),
            Some(text),
            "at {scale}x the text over a blurred shadow stays sharp"
        );
        reaches.push(reach);
    }
    assert!(
        reaches[1] >= 1.5 * reaches[0],
        "the blur is in logical pixels: it reaches {} device px at 1x and {} at 2x",
        reaches[0],
        reaches[1]
    );
}

/// A text shadow's blur is the one a layer's filter draws, however wide: a sigma of 100 device
/// pixels, stated or made of 50 by the scale, and one of 300.
///
/// Red-check: hold the shadow's deviation to 64 and the shadow is narrower than the filter's.
fn a_wide_text_shadow_is_blurred_as_stated(renderer: &crate::headless::HeadlessRenderer) {
    const WINDOW: (u32, u32) = (900, 700);
    let fonts = FontCollection::new();
    for (sigma, scale) in [(100.0, 1.0), (50.0, 2.0), (100.0, 3.0)] {
        let size = 480.0 / scale;
        let painter = laid_out(&fonts, "H", black(size), TextDirection::Ltr, f64::INFINITY);
        let glyphs = recorded(&painter);
        let at = Offset::new(240.0 / scale, 40.0 / scale);
        let shadow = |sigma: flui_painting::BlurSigma| {
            let mut canvas = Canvas::new();
            canvas.scale(scale, scale);
            canvas.draw_paragraph_shadow(&glyphs, at, Color::RED, sigma);
            canvas.finish()
        };
        let draw = |builder: SceneBuilder| {
            renderer
                .render_scene(&builder.build(), WINDOW)
                .expect("a wide blur renders")
        };

        let mut builder = SceneBuilder::new();
        builder.add_picture(shadow(
            flui_painting::BlurSigma::try_new(sigma).expect("a sigma in range"),
        ));
        let drawn = draw(builder);

        let mut builder = SceneBuilder::new();
        let device = flui_painting::paint::FilterLength::new(sigma * scale);
        builder.push_image_filter(flui_painting::paint::ImageFilter::blur_with_tile_mode(
            device,
            device,
            flui_painting::paint::TileMode::Decal,
        ));
        builder.add_picture(shadow(flui_painting::BlurSigma::ZERO));
        builder.pop();
        let filtered = draw(builder);

        let strongest = drawn
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0].saturating_sub(p[1]))
            .max();
        assert!(
            strongest > Some(12),
            "sigma {sigma} at {scale}x inks: {strongest:?}"
        );
        let apart = drawn
            .iter()
            .zip(&filtered)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(
            apart <= Some(2),
            "sigma {sigma} at {scale}x is up to {apart:?} levels from the filter's blur"
        );
    }
}

/// A blur radius far past the maximum is clamped, at every scale, and a
/// sigma whose square the filter cannot weigh is drawn sharp: the frame
/// renders and the text paints.
fn a_huge_text_shadow_blur_does_not_fail_the_frame(renderer: &crate::headless::HeadlessRenderer) {
    for radius in [1e6, f64::MAX] {
        for scale in [1.0, 2.0, 4.0] {
            let pixels = shadowed_h(renderer, radius, scale);
            assert!(
                ink_box(&pixels, text_ink).is_some(),
                "radius {radius} at {scale}x: the text paints"
            );
        }
    }
    let fonts = FontCollection::new();
    // A window far larger than the text: the blurred layer is the text's box
    // grown by the kernel, not the window's, or its sampling exceeds the
    // frame's effect budget.
    let huge =
        flui_painting::styling::Shadow::new(Color::RED, Offset::new(SHADOW_SHIFT, 0.0), f64::MAX);
    let shadowed = laid_out(
        &fonts,
        "H",
        black(32.0).with_shadow(huge),
        TextDirection::Ltr,
        f64::INFINITY,
    );
    let mut canvas = Canvas::new();
    // At 4x a sigma of `BlurSigma::MAX` is close to the widest blur the renderer draws, over
    // the text's box grown by it.
    canvas.scale(4.0, 4.0);
    // Away from the window's edges, so no edge cuts the layer short.
    shadowed.paint(&mut canvas, Offset::new(240.0, 120.0));
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (2048, 1024))
        .expect("a shadow's blur layer is sized to its text, not the window");

    let painter = laid_out(&fonts, "H", black(32.0), TextDirection::Ltr, f64::INFINITY);
    let tiny = flui_painting::BlurSigma::try_new(1e-30).expect("a tiny sigma is in range");
    let mut canvas = Canvas::new();
    canvas.draw_paragraph_shadow(
        &recorded(&painter),
        Offset::new(ORIGIN.dx + SHADOW_SHIFT, ORIGIN.dy),
        Color::RED,
        tiny,
    );
    painter.paint(&mut canvas, ORIGIN);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), WIDE)
        .expect("a sigma too small to weigh does not fail the frame");
    assert!(
        redness(&pixels) > 200,
        "a sigma too small to weigh draws the shadow sharp"
    );
}

/// A pixel a blue shadow inked: blue leads red and green.
fn bluish(p: [u8; 4]) -> bool {
    p[2] > p[0].saturating_add(40) && p[2] > p[1].saturating_add(40)
}

/// A pixel neither white nor blue: what a colour glyph painted in its own
/// colours leaves.
fn not_blue_ink(p: [u8; 4]) -> bool {
    inked(p) && !(p[2] >= p[0] && p[2] >= p[1])
}

/// A colour emoji's shadow is its silhouette filled with the shadow colour,
/// as CSS draws it, while the emoji itself keeps its colours. Skipped where
/// the host has no colour emoji face.
fn a_colour_emoji_casts_a_silhouette(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::with_host_fonts(&flui_painting::HostFonts::scan());
    let shadow =
        flui_painting::styling::Shadow::new(Color::BLUE, Offset::new(SHADOW_SHIFT, 0.0), 0.0);
    let painter = laid_out(
        &fonts,
        "\u{1F600}",
        black(32.0).with_shadow(shadow),
        TextDirection::Ltr,
        f64::INFINITY,
    );
    if !colour_covered(&painter) {
        println!("a_colour_emoji_casts_a_silhouette: skipped, no host colour emoji face");
        return;
    }
    assert!(
        painter.width() < SHADOW_SHIFT,
        "the fixture keeps the shadow clear of the emoji: width {}",
        painter.width()
    );
    let pixels = read_back(renderer, &painter, 1.0);
    let rows = ORIGIN.dy..ORIGIN.dy + painter.height();
    let emoji = ORIGIN.dx..ORIGIN.dx + painter.width();
    let cast = emoji.start + SHADOW_SHIFT..emoji.end + SHADOW_SHIFT;
    assert!(
        !ink_in(&pixels, rows.clone(), emoji, saturated).is_empty(),
        "the emoji paints in its colours"
    );
    assert!(
        !ink_in(&pixels, rows.clone(), cast.clone(), bluish).is_empty(),
        "the emoji casts a shadow"
    );
    let stray = ink_in(&pixels, rows, cast, not_blue_ink);
    assert!(
        stray.is_empty(),
        "the shadow is the silhouette in blue, not the emoji's colours: {} pixels, first {:?}",
        stray.len(),
        stray.first().map(|(x, y)| pixel(&pixels, *x, *y))
    );
}

/// A text shadow's blur is carried by the map that draws the text: under a turn of a stretch the
/// shadow is the picture of its glyphs under an image filter of the same sigma.
///
/// Red-check: a blur alike along both device axes, by the longer scale of the map, stands where
/// the filter leaves the target white.
fn a_text_shadows_blur_is_carried_by_its_map(renderer: &crate::headless::HeadlessRenderer) {
    let fonts = FontCollection::new();
    let painter = laid_out(&fonts, "H", black(48.0), TextDirection::Ltr, f64::INFINITY);
    let map = Matrix4::translation(90.0, 30.0, 0.0)
        * Matrix4::rotation_z(0.5)
        * Matrix4::scaling(2.0, 0.6, 1.0);
    let sigma = 4.0;
    let shadow = |blur: f64| {
        let mut canvas = Canvas::new();
        canvas.draw_paragraph_shadow(
            &recorded(&painter),
            ORIGIN,
            Color::BLACK,
            flui_painting::BlurSigma::try_new(blur).expect("the sigma is in range"),
        );
        canvas.finish()
    };
    let drawn = |blur: f64, filtered: bool| {
        let mut builder = SceneBuilder::new();
        builder.push_transform(flui_layer::TransformLayer::at_rest(map));
        if filtered {
            builder.push_image_filter(flui_painting::paint::ImageFilter::blur_with_tile_mode(
                flui_painting::paint::FilterLength::new(sigma),
                flui_painting::paint::FilterLength::new(sigma),
                flui_painting::paint::TileMode::Decal,
            ));
        }
        builder.add_picture(shadow(blur));
        if filtered {
            builder.pop();
        }
        builder.pop();
        renderer
            .render_scene(&builder.build(), WIDE)
            .expect("the shadow renders")
    };
    // A sigma too small to weigh draws the glyphs sharp, for the filter to blur.
    let (carried, filtered) = (drawn(sigma, false), drawn(1e-30, true));
    let darkest = carried.iter().min().copied().unwrap_or(255);
    assert!(darkest < 180, "precondition: the shadow inks, {darkest}");
    let apart = carried
        .iter()
        .zip(&filtered)
        .map(|(a, b)| a.abs_diff(*b))
        .max();
    assert!(apart <= Some(3), "{apart:?} levels from the filter's blur");
}

/// Text shadows read back as ADR-0309 §3 specifies.
#[test]
fn text_shadows_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Row = (&'static str, fn(&crate::headless::HeadlessRenderer));
    let rows: [Row; 5] = [
        (
            "a_blurred_text_shadow_inks_outside_the_silhouette",
            a_blurred_text_shadow_inks_outside_the_silhouette,
        ),
        (
            "a_wide_text_shadow_is_blurred_as_stated",
            a_wide_text_shadow_is_blurred_as_stated,
        ),
        (
            "a_huge_text_shadow_blur_does_not_fail_the_frame",
            a_huge_text_shadow_blur_does_not_fail_the_frame,
        ),
        (
            "a_colour_emoji_casts_a_silhouette",
            a_colour_emoji_casts_a_silhouette,
        ),
        (
            "a_text_shadows_blur_is_carried_by_its_map",
            a_text_shadows_blur_is_carried_by_its_map,
        ),
    ];
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row(&renderer))).is_err()
        })
        .map(|(name, _)| *name)
        .collect();
    assert!(
        failed.is_empty(),
        "text_shadows_read_back: failing rows: {failed:?}"
    );
}

#[test]
fn msdf_transformed_text_and_colrv1_gradients_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. MSDF rotated + zoomed text renders sharply and reuses canonical slots.
    let fonts = FontCollection::new();
    let painter = laid_out(
        &fonts,
        "AVW",
        black(28.0),
        TextDirection::Ltr,
        f64::INFINITY,
    );
    let mut canvas = Canvas::new();
    canvas.translate(24.0, 48.0);
    canvas.rotate(0.35);
    canvas.scale(2.5, 2.2);
    painter.paint(&mut canvas, Offset::ZERO);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let msdf_pixels = renderer
        .render_scene(&builder.build(), WIDE)
        .expect("MSDF rotated paragraph renders");
    let msdf_inked = ink_in(&msdf_pixels, 0.0..f64::from(WIDE.1), everywhere(), inked);
    assert!(
        msdf_inked.len() > 200,
        "rotated MSDF text inks cleanly on the GPU, got {} pixels",
        msdf_inked.len()
    );

    // 2. COLRv1 linear-gradient glyph renders Red -> Purple -> Blue on the GPU!
    let colr_fonts = FontCollection::new();
    colr_fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("synthetic COLRv1 font registers");
    let colr_painter = laid_out(
        &colr_fonts,
        "A",
        black(80.0).with_font_family("ColrTest"),
        TextDirection::Ltr,
        f64::INFINITY,
    );
    let colr_pixels = read_back(&renderer, &colr_painter, 1.0);
    // Glyph 'A' spans x = 8 + 4 .. 8 + 68 (~12..72), y = 8..72.
    let mut saw_red = false;
    let mut saw_purple = false;
    let mut saw_blue = false;
    for y in 16..64 {
        for x in 12..72 {
            let p = pixel(&colr_pixels, x, y);
            if p[0] > 200 && p[2] < 40 {
                saw_red = true;
            }
            if p[0] > 90 && p[0] < 170 && p[2] > 90 && p[2] < 170 && p[1] < 30 {
                saw_purple = true;
            }
            if p[2] > 200 && p[0] < 40 {
                saw_blue = true;
            }
        }
    }
    assert!(
        saw_red && saw_purple && saw_blue,
        "COLRv1 PaintLinearGradient must render Red -> Purple -> Blue across glyph 'A' \
         (saw_red={saw_red}, saw_purple={saw_purple}, saw_blue={saw_blue})"
    );
}

#[test]
fn colrv1_scaled_color_glyph_filters_premultiplied_without_dark_edge_halo() {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    let colr_fonts = FontCollection::new();
    colr_fonts
        .register_font(flui_painting::testing::colrv1_gradient_font())
        .expect("synthetic COLRv1 font registers");
    let colr_painter = laid_out(
        &colr_fonts,
        "A",
        black(40.0).with_font_family("ColrTest"),
        TextDirection::Ltr,
        f64::INFINITY,
    );

    // Draw scaled 2.0x with a slight rotation over a pure red `[255, 0, 0, 255]` backdrop.
    // Along the left vertical stem of `'A'`, every glyph texel is pure red `[255, 0, 0, 255]`
    // bordering transparent `[0, 0, 0, 0]` gutter texels. Premultiplied bilinear filtering over
    // a red backdrop must keep red `>= 252` across the entire left edge (`x = 12..30`), whereas
    // straight-alpha hardware bilinear produces dark maroon fringes (`r ~= 191`).
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(WIDE.0), f64::from(WIDE.1)),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    canvas.save();
    canvas.translate(20.5, 10.5);
    canvas.rotate(0.05);
    canvas.scale(2.0, 2.0);
    colr_painter.paint(&mut canvas, Offset::ZERO);
    canvas.restore();

    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), WIDE)
        .expect("render scaled rotated COLRv1 glyph over red backdrop");

    let mut min_red_on_left_edge = 255u8;
    for y in 20..80 {
        for x in 14..32 {
            let p = pixel(&pixels, x, y);
            // Left of the gradient transition (`blue < 8` ensures we only inspect the pure-red stem + left transparent edge).
            if p[2] < 8 && p[1] == 0 {
                min_red_on_left_edge = min_red_on_left_edge.min(p[0]);
            }
        }
    }
    assert!(
        min_red_on_left_edge >= 246,
        "scaled/rotated COLRv1 red stem over red backdrop must have no dark straight-alpha fringe, got min red {min_red_on_left_edge}"
    );

    // Also exercise the axis-aligned Early-Z compact glyph path (`glyph_compact_z.wgsl`:
    // an opaque `draw_rect` followed by an axis-aligned subpixel-placed `COLRv1` glyph).
    let mut ez_canvas = Canvas::new();
    ez_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(WIDE.0), f64::from(WIDE.1)),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    colr_painter.paint(&mut ez_canvas, Offset::new(20.5, 10.5));
    let mut ez_builder = SceneBuilder::new();
    ez_builder.add_picture(ez_canvas.finish());
    let ez_pixels = renderer
        .render_scene(&ez_builder.build(), WIDE)
        .expect("render axis-aligned Early-Z COLRv1 glyph over red backdrop");
    let mut min_ez_red = 255u8;
    for y in 16..50 {
        for x in 18..28 {
            let p = pixel(&ez_pixels, x, y);
            if p[2] < 8 && p[1] == 0 {
                min_ez_red = min_ez_red.min(p[0]);
            }
        }
    }
    assert!(
        min_ez_red >= 246,
        "Early-Z axis-aligned COLRv1 red stem over red backdrop must have no dark fringe, got min red {min_ez_red}"
    );
}

/// A `COLR` glyph that paints `CPAL` index `0xFFFF` paints in its run's
/// resolved colour (ADR-0413 §2): the span's colour, or the paragraph's
/// where the span has none, on the device grid at rest and in a distance
/// field under a rotation. A key without the foreground draws it grey. A
/// translucent colour weighs the glyph once, as it weighs a rectangle: a
/// foreground keyed with its alpha would be weighed again by the draw.
#[test]
fn a_colr_foreground_glyph_paints_in_its_runs_colour() {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Paint;

    // The glyph draws left of this column; a rectangle of the colour it
    // should paint in, right of it.
    const REFERENCE_LEFT: f64 = 200.0;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let fonts = FontCollection::new();
    fonts
        .register_font(flui_painting::testing::colrv1_foreground_font())
        .expect("the generated COLRv1 foreground font registers");
    let green = Color::rgb(0, 160, 0);
    let blue = Color::rgb(0, 0, 255);
    let translucent_blue = Color::rgba(0, 0, 255, 128);
    // (row, span colour, paragraph colour, rotation in radians: 0 rests on
    // the grid)
    let rows: [(&str, Option<Color>, Color, f64); 6] = [
        ("grid, the span's colour", Some(blue), green, 0.0),
        ("grid, the paragraph's colour", None, green, 0.0),
        (
            "grid, a translucent paragraph colour",
            None,
            translucent_blue,
            0.0,
        ),
        ("field, the span's colour", Some(blue), green, 0.3),
        ("field, the paragraph's colour", None, green, 0.3),
        (
            "field, a translucent span colour",
            Some(translucent_blue),
            green,
            0.3,
        ),
    ];
    let mut failed = Vec::new();
    for (row, span, paragraph_colour, rotation) in rows {
        // The root's colour is the paragraph's, which the paint passes
        // beside the runs; a child span's own colour is its run's.
        let root = TextStyle::new()
            .with_font_size(48.0)
            .with_font_family("ColrForeground");
        let child = span.map_or_else(TextStyle::new, |colour| TextStyle::new().with_color(colour));
        let mut painter = TextPainter::new()
            .with_text(TextSpan::with_children(vec![TextSpan::styled("A", child)]).with_style(root))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(
                &mut flui_painting::TextContext::new(&fonts),
                0.0,
                f64::INFINITY,
            )
            .expect("the COLR fixture has valid layout inputs");
        let paragraph = recorded(&painter);
        assert!(
            paragraph
                .runs()
                .all(|run| run.fill().and_then(GlyphFill::color) == span
                    && run.glyphs().iter().all(|glyph| glyph.id == 1)),
            "{row}: precondition: the run is the generated font's 'A' in the span's colour"
        );
        let resolved = span.unwrap_or(paragraph_colour);
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_ltrb(REFERENCE_LEFT, 10.0, REFERENCE_LEFT + 40.0, 50.0),
            &Paint::fill(resolved),
        );
        canvas.translate(64.0, 40.0);
        canvas.rotate(rotation);
        canvas.draw_paragraph(&paragraph, Offset::ZERO, paragraph_colour);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let pixels = renderer
            .render_scene(&builder.build(), WIDE)
            .expect("the COLR paragraph renders");

        let want = pixel(&pixels, 220, 30);
        let near = |p: [u8; 4], c: [u8; 4]| (0..3).all(|i| p[i].abs_diff(c[i]) <= 24);
        let painted = ink_in(&pixels, 0.0..f64::from(WIDE.1), 0.0..REFERENCE_LEFT, inked)
            .into_iter()
            .map(|(x, y)| pixel(&pixels, x, y))
            .collect::<Vec<[u8; 4]>>();
        let in_colour = painted.iter().filter(|p| near(**p, want)).count();
        let in_grey = painted
            .iter()
            .filter(|p| near(**p, [128, 128, 128, 255]))
            .count();
        if in_colour < 400 || in_grey > 0 {
            failed.push(format!(
                "{row}: {in_colour} of {} inked pixels near the rectangle's {want:?}, {in_grey} in the grey default",
                painted.len()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
