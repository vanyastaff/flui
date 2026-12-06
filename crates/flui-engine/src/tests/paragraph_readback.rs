//! The engine rasterises the paragraph it is handed and never shapes one
//! itself (ADR-0065).

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_layer::SceneBuilder;
use flui_painting::FontCollection;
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
/// through flui-painting's `FontRasterizer` (ADR-0065, ADR-0067, ADR-0092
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
        ("layers/render.rs", include_str!("../layers/render.rs")),
        (
            "layers/command_renderer.rs",
            include_str!("../layers/command_renderer.rs"),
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
/// `surface::color::select_sdr`); a rasteriser that converted the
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

/// Bold on the bundled Roboto, which has no bold face, is synthesised: the
/// same word inks more coverage than at regular weight, where cosmic-text
/// painted the regular face for both.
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
    let (regular, bold) = (coverage(FontWeight::W400), coverage(FontWeight::W700));
    assert!(regular > 0, "the regular word inks");
    let ratio = bold as f64 / regular as f64;
    assert!(
        ratio >= 1.08,
        "synthetic bold inks {bold}, regular {regular}: ratio {ratio:.3}"
    );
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
/// `get_boxes_for_selection` under the text as a field paints its highlight,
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
    let boxes = painter.get_boxes_for_selection(3, 5);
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
            default_style: Some(&style),
            font_size: 48.0,
            max_width: None,
            min_width: 0.0,
            text_align: flui_painting::typography::TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            ellipsis: None,
        })
        .expect("readback fixture has valid shaping inputs")
        .to_shaped(None);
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
                default_style: None,
                font_size,
                max_width: None,
                min_width: 0.0,
                text_align: flui_painting::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                ellipsis: None,
            })
            .expect("readback fixture has valid shaping inputs")
            .to_shaped(None),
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
    let rows: [Row; 12] = [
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
    // At 4x the clamped sigma is the device cap: past it the kernel outgrows
    // the budget even over the text's box.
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

/// Text shadows read back as ADR-0309 §3 specifies.
#[test]
fn text_shadows_read_back() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Row = (&'static str, fn(&crate::headless::HeadlessRenderer));
    let rows: [Row; 3] = [
        (
            "a_blurred_text_shadow_inks_outside_the_silhouette",
            a_blurred_text_shadow_inks_outside_the_silhouette,
        ),
        (
            "a_huge_text_shadow_blur_does_not_fail_the_frame",
            a_huge_text_shadow_blur_does_not_fail_the_frame,
        ),
        (
            "a_colour_emoji_casts_a_silhouette",
            a_colour_emoji_casts_a_silhouette,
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

/// Builds a minimal spec-valid OpenType font with a `COLRv1` `PaintLinearGradient`
/// glyph for `'A'` (Red at the left edge to Blue at the right edge) and `' '`.
fn synthetic_colrv1_font() -> Vec<u8> {
    fn be_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn be_i16(out: &mut Vec<u8>, v: i16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn be_u24(out: &mut Vec<u8>, v: u32) {
        let b = v.to_be_bytes();
        out.extend_from_slice(&[b[1], b[2], b[3]]);
    }
    fn be_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    // 1. glyf: glyph 0 empty, glyph 1 square (50,0)..(850,800), glyph 2 empty.
    let mut glyf1 = Vec::new();
    be_i16(&mut glyf1, 1); // numberOfContours
    be_i16(&mut glyf1, 50); // xMin
    be_i16(&mut glyf1, 0); // yMin
    be_i16(&mut glyf1, 850); // xMax
    be_i16(&mut glyf1, 800); // yMax
    be_u16(&mut glyf1, 3); // endPtsOfContours[0] = 3
    be_u16(&mut glyf1, 0); // instructionLength = 0
    // 4 on-curve points: (50,0), (50,800), (850,800), (850,0)
    // Flags: ON_CURVE_POINT (0x01) for all 4 points.
    glyf1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // X deltas: +50, 0, +800, 0 (16-bit signed since flag 0x02/0x10 are 0)
    be_i16(&mut glyf1, 50);
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, 800);
    be_i16(&mut glyf1, 0);
    // Y deltas: 0, +800, 0, -800
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, 800);
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, -800);
    while !glyf1.len().is_multiple_of(4) {
        glyf1.push(0);
    }
    let glyf_len = glyf1.len() as u32;

    let mut loca = Vec::new();
    be_u32(&mut loca, 0);
    be_u32(&mut loca, 0);
    be_u32(&mut loca, glyf_len);
    be_u32(&mut loca, glyf_len);

    // 2. head (54 bytes)
    let mut head = Vec::new();
    be_u32(&mut head, 0x0001_0000); // version 1.0
    be_u32(&mut head, 0x0001_0000); // fontRevision
    be_u32(&mut head, 0); // checksumAdjustment
    be_u32(&mut head, 0x5F0F_3CF5); // magicNumber
    be_u16(&mut head, 0x000B); // flags
    be_u16(&mut head, 1000); // unitsPerEm
    head.extend_from_slice(&[0u8; 16]); // created, modified
    be_i16(&mut head, 0);
    be_i16(&mut head, 0);
    be_i16(&mut head, 900);
    be_i16(&mut head, 800);
    be_u16(&mut head, 0); // macStyle
    be_u16(&mut head, 8); // lowestRecPPEM
    be_i16(&mut head, 2); // fontDirectionHint
    be_i16(&mut head, 1); // indexToLocFormat = long (u32)
    be_i16(&mut head, 0); // glyphDataFormat

    // 3. hhea (36 bytes)
    let mut hhea = Vec::new();
    be_u32(&mut hhea, 0x0001_0000);
    be_i16(&mut hhea, 800); // ascent
    be_i16(&mut hhea, -200); // descent
    be_i16(&mut hhea, 0); // lineGap
    be_u16(&mut hhea, 900); // advanceWidthMax
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 850);
    be_i16(&mut hhea, 1);
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 0);
    hhea.extend_from_slice(&[0u8; 10]);
    be_u16(&mut hhea, 3); // numberOfHMetrics = 3

    // 4. hmtx (12 bytes)
    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500u16, 0i16), (900, 50), (500, 0)] {
        be_u16(&mut hmtx, adv);
        be_i16(&mut hmtx, lsb);
    }

    // 5. maxp (32 bytes, v1.0)
    let mut maxp = Vec::new();
    be_u32(&mut maxp, 0x0001_0000);
    be_u16(&mut maxp, 3); // numGlyphs
    be_u16(&mut maxp, 4); // maxPoints
    be_u16(&mut maxp, 1); // maxContours
    maxp.extend_from_slice(&[0u8; 22]);

    // 6. OS/2 (78 bytes, v1)
    let mut os2 = Vec::new();
    be_u16(&mut os2, 1); // version
    be_i16(&mut os2, 600); // xAvgCharWidth
    be_u16(&mut os2, 400); // usWeightClass
    be_u16(&mut os2, 5); // usWidthClass
    be_u16(&mut os2, 0); // fsType
    os2.extend_from_slice(&[0u8; 52]);
    be_u16(&mut os2, 0x0020); // usFirstCharIndex
    be_u16(&mut os2, 0x0041); // usLastCharIndex
    be_i16(&mut os2, 800); // sTypoAscender
    be_i16(&mut os2, -200); // sTypoDescender
    be_i16(&mut os2, 0); // sTypoLineGap
    be_u16(&mut os2, 800); // usWinAscent
    be_u16(&mut os2, 200); // usWinDescent
    be_u32(&mut os2, 1); // ulCodePageRange1
    be_u32(&mut os2, 0); // ulCodePageRange2

    // 7. post (32 bytes, v3.0)
    let mut post = Vec::new();
    be_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0u8; 28]);

    // 8. name: family "ColrTest" (nameID 1) and subfamily "Regular" (nameID 2)
    let fam_utf16: Vec<u8> = "ColrTest"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let mut name = Vec::new();
    be_u16(&mut name, 0); // format
    be_u16(&mut name, 2); // count
    be_u16(&mut name, 6 + 2 * 12); // stringOffset
    // Record 0: nameID 1 ("ColrTest")
    be_u16(&mut name, 3); // platformID Windows
    be_u16(&mut name, 1); // encodingID Unicode BMP
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 1); // Family
    be_u16(&mut name, fam_utf16.len() as u16);
    be_u16(&mut name, 0);
    // Record 1: nameID 2 ("Regular")
    be_u16(&mut name, 3);
    be_u16(&mut name, 1);
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 2); // Subfamily
    be_u16(&mut name, sub_utf16.len() as u16);
    be_u16(&mut name, fam_utf16.len() as u16);
    name.extend_from_slice(&fam_utf16);
    name.extend_from_slice(&sub_utf16);

    // 9. cmap: format 4 mapping 0x0020 -> 2, 0x0041 -> 1, 0xFFFF -> 0 (segCount = 3)
    let mut cmap_sub = Vec::new();
    be_u16(&mut cmap_sub, 4); // format
    be_u16(&mut cmap_sub, 16 + 4 * 6); // length = 40
    be_u16(&mut cmap_sub, 0); // language
    be_u16(&mut cmap_sub, 6); // segCountX2 = 6
    be_u16(&mut cmap_sub, 4); // searchRange
    be_u16(&mut cmap_sub, 1); // entrySelector
    be_u16(&mut cmap_sub, 2); // rangeShift
    // endCode: 0x0020, 0x0041, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, 0x0041);
    be_u16(&mut cmap_sub, 0xFFFF);
    be_u16(&mut cmap_sub, 0); // reservedPad
    // startCode: 0x0020, 0x0041, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, 0x0041);
    be_u16(&mut cmap_sub, 0xFFFF);
    // idDelta: (2 - 0x0020), (1 - 0x0041), 1
    be_i16(&mut cmap_sub, 2 - 0x0020);
    be_i16(&mut cmap_sub, 1 - 0x0041);
    be_i16(&mut cmap_sub, 1);
    // idRangeOffset: 0, 0, 0
    be_u16(&mut cmap_sub, 0);
    be_u16(&mut cmap_sub, 0);
    be_u16(&mut cmap_sub, 0);

    let mut cmap = Vec::new();
    be_u16(&mut cmap, 0); // version
    be_u16(&mut cmap, 1); // numTables
    be_u16(&mut cmap, 3); // platformID Windows
    be_u16(&mut cmap, 1); // encodingID Unicode BMP
    be_u32(&mut cmap, 12); // subtable offset
    cmap.extend_from_slice(&cmap_sub);

    // 10. CPAL: 1 palette with 2 BGRA entries: [0,0,255,255] (Red), [255,0,0,255] (Blue)
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, 2); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, 2); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0] = 0
    cpal.extend_from_slice(&[0, 0, 255, 255]); // entry 0: Red (BGRA)
    cpal.extend_from_slice(&[255, 0, 0, 255]); // entry 1: Blue (BGRA)

    // 11. COLR version 1: glyph 1 -> PaintGlyph(glyph=1) -> PaintLinearGradient((50,0)..(850,0))
    let mut colr = Vec::new();
    be_u16(&mut colr, 1); // version 1
    be_u16(&mut colr, 0); // numBaseGlyphRecords
    be_u32(&mut colr, 0); // baseGlyphRecordsOffset
    be_u32(&mut colr, 0); // layerRecordsOffset
    be_u16(&mut colr, 0); // numLayerRecords
    be_u32(&mut colr, 34); // baseGlyphListOffset
    be_u32(&mut colr, 0); // layerListOffset
    be_u32(&mut colr, 0); // clipListOffset
    be_u32(&mut colr, 0); // varIndexMapOffset
    be_u32(&mut colr, 0); // itemVariationStoreOffset
    assert_eq!(colr.len(), 34);
    // BaseGlyphList at offset 34 (10 bytes)
    be_u32(&mut colr, 1); // numBaseGlyphPaintRecords
    be_u16(&mut colr, 1); // glyphID = 1 ('A')
    be_u32(&mut colr, 10); // paintOffset relative to BaseGlyphList (34 + 10 = 44)
    assert_eq!(colr.len(), 44);
    // PaintGlyph (Format 10, 6 bytes) at offset 44
    colr.push(10); // format = PaintGlyph
    be_u24(&mut colr, 6); // paintOffset relative to PaintGlyph (44 + 6 = 50)
    be_u16(&mut colr, 1); // glyphID = 1
    assert_eq!(colr.len(), 50);
    // PaintLinearGradient (Format 4, 16 bytes) at offset 50
    colr.push(4); // format = PaintLinearGradient
    be_u24(&mut colr, 16); // colorLineOffset relative to PaintLinearGradient (50 + 16 = 66)
    be_i16(&mut colr, 50); // x0
    be_i16(&mut colr, 0); // y0
    be_i16(&mut colr, 850); // x1
    be_i16(&mut colr, 0); // y1
    be_i16(&mut colr, 50); // x2
    be_i16(&mut colr, 100); // y2
    assert_eq!(colr.len(), 66);
    // ColorLine at offset 66
    colr.push(0); // extend = Pad
    be_u16(&mut colr, 2); // numStops = 2
    // Stop 0: offset 0.0 (0x0000), paletteIndex 0 (Red), alpha 1.0 (0x4000)
    be_i16(&mut colr, 0x0000);
    be_u16(&mut colr, 0);
    be_i16(&mut colr, 0x4000);
    // Stop 1: offset 1.0 (0x4000), paletteIndex 1 (Blue), alpha 1.0 (0x4000)
    be_i16(&mut colr, 0x4000);
    be_u16(&mut colr, 1);
    be_i16(&mut colr, 0x4000);

    // Assemble SFNT directory in sorted tag order!
    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"COLR", colr),
        (*b"CPAL", cpal),
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"glyf", glyf1),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = tables.len() as u16;
    let max_pow2 = 1u16 << num_tables.ilog2();
    let search_range = max_pow2 * 16;
    let entry_selector = num_tables.ilog2() as u16;
    let range_shift = num_tables * 16 - search_range;

    let mut sfnt = Vec::new();
    be_u32(&mut sfnt, 0x0001_0000);
    be_u16(&mut sfnt, num_tables);
    be_u16(&mut sfnt, search_range);
    be_u16(&mut sfnt, entry_selector);
    be_u16(&mut sfnt, range_shift);

    let dir_end = 12 + (tables.len() * 16);
    let mut offset = dir_end;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        let len = data.len() as u32;
        sfnt.extend_from_slice(tag);
        be_u32(&mut sfnt, 0); // checksum
        be_u32(&mut sfnt, offset as u32);
        be_u32(&mut sfnt, len);
        body.extend_from_slice(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        offset = dir_end + body.len();
    }
    sfnt.extend_from_slice(&body);
    sfnt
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
        .register_font(synthetic_colrv1_font())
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
