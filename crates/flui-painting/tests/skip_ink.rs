//! Underlines and overlines leave the glyphs that cross them free (ADR-0552).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Lerp, Offset, Rect};
use flui_painting::glyphs::{FontRasterizer, GlyphRasterizer};
use flui_painting::paint::PathCommand;
use flui_painting::styling::Color;
use flui_painting::typography::{
    BaselineShift, DecorationThickness, FontStyle, FontWeight, TextAlign, TextDecoration,
    TextDecorationLines, TextDecorationSkipInk, TextDecorationStyle, TextOverflow, TextSpan,
    TextStyle, TextWrap,
};
use flui_painting::{
    Canvas, DisplayList, DrawOp, FontCollection, LongTextPainter, TextContext, TextMeasurement,
    TextPainter, TextSizing,
};

/// Large enough that a line is several pixels thick.
const SIZE: f64 = 160.0;

/// How far an edge may lie from where the rasterized glyphs put it: they are read to a whole
/// pixel on each side.
const NEAR: f64 = 1.5;

fn style() -> TextStyle {
    TextStyle::default().with_font_size(SIZE)
}

fn underlined(text: &str) -> TextPainter {
    decorated(text, TextDecoration::UNDERLINE)
}

fn decorated(text: &str, decoration: TextDecoration) -> TextPainter {
    painter(TextSpan::styled(text, style().with_decoration(decoration)))
}

fn painter(text: TextSpan) -> TextPainter {
    TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr)
}

fn record(mut painter: TextPainter, width: f64) -> DisplayList {
    painter
        .layout(&mut TextContext::new(&FontCollection::new()), 0.0, width)
        .expect("the text lays out");
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    canvas.finish()
}

fn bars(list: &DisplayList) -> Vec<Rect<f64>> {
    list.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Rect { rect, .. } => Some(*rect),
            _ => None,
        })
        .collect::<Vec<Rect<f64>>>()
}

/// Where the glyphs of `list` have ink between the rows `top` and `bottom`, read off their
/// bitmaps: the first column and the one after the last of each glyph that has some there.
fn inked_columns(list: &DisplayList, top: f64, bottom: f64) -> Vec<[f64; 2]> {
    let mut raster = FontRasterizer::new();
    let mut columns = Vec::new();
    for command in list {
        let DrawOp::Paragraph { paragraph, .. } = &command.op else {
            continue;
        };
        for run in paragraph.runs() {
            let key = raster
                .fonts_mut()
                .prepare_run(&run)
                .expect("the face registers");
            for glyph in run.placed_glyphs(key, (0.0, 0.0), (0.0, 0.0), 1.0) {
                let Some(image) = raster.rasterize(glyph.key) else {
                    continue;
                };
                let width = image.width() as usize;
                let inked = image
                    .data()
                    .iter()
                    .enumerate()
                    .filter(|(_, ink)| **ink > 127);
                let across = inked.filter_map(|(index, _)| {
                    let row = f64::from(glyph.y - image.top()) + (index / width) as f64;
                    (row >= top && row + 1.0 <= bottom)
                        .then(|| f64::from(glyph.x + image.left()) + (index % width) as f64)
                });
                let ends = across.fold(None, |ends: Option<[f64; 2]>, x| {
                    let [left, right] = ends.unwrap_or([x, x + 1.0]);
                    Some([left.min(x), right.max(x + 1.0)])
                });
                columns.extend(ends);
            }
        }
    }
    columns
}

/// The stretch from `left` to `right` without `ink` and `clear` on each side of it, in runs of
/// `shortest` and more.
fn runs_between(
    mut ink: Vec<[f64; 2]>,
    [left, right]: [f64; 2],
    clear: f64,
    shortest: f64,
) -> Vec<[f64; 2]> {
    ink.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut runs = Vec::new();
    let mut from = left;
    for [start, end] in ink {
        if start - clear - from >= shortest {
            runs.push([from, start - clear]);
        }
        from = from.max(end + clear);
    }
    if right - from >= shortest {
        runs.push([from, right]);
    }
    runs
}

/// An underline is drawn everywhere but at the ink its glyphs have in it, a line's thickness of
/// room on each side: as the glyphs' own bitmaps say, upright, slanted by the raster, thickened,
/// on a second line that is centred, and past an ellipsis.
///
/// Red-check: leave the skew out of `OutlineSpans` and the slanted row moves.
/// ```diff
/// src/glyphs/outline_span.rs
/// -            let x = from[0] + (to[0] - from[0]) * along + y * self.shear;
/// +            let x = from[0] + (to[0] - from[0]) * along;
/// ```
///
/// Red-check: leave a glyph's `across` out of `runs_of_line` and the row cut at its start moves.
/// ```diff
/// src/parley_text/shape/line_ink.rs
/// -                    placements.flat_map(move |placement| placement.shown(glyph, baseline))
/// +                    placement.flat_map(move |placement| placement.shown(glyph, baseline).map(|(shown, _)| (shown, 0.0)))
/// ```
#[test]
pub(crate) fn an_underline_leaves_the_ink_that_crosses_it_free() {
    let thick = TextDecoration::UNDERLINE
        .with_thickness(DecorationThickness::try_new(2.0).expect("a valid scale"));
    let slanted = style()
        .with_font_style(FontStyle::Italic)
        .with_decoration(TextDecoration::UNDERLINE);
    let bold = style()
        .with_font_weight(FontWeight::BOLD)
        .with_decoration(TextDecoration::UNDERLINE);
    let shifted = |shift: BaselineShift| TextStyle::new().with_baseline_shift(shift);
    let bold_slanted = bold.clone().with_font_style(FontStyle::Italic);
    let rows = [
        ("tails", underlined("agpjx Quay"), 4000.0, 1.0, 3),
        (
            "slanted",
            painter(TextSpan::styled("agpjx Quay", slanted)),
            4000.0,
            1.0,
            3,
        ),
        (
            "bold made of a regular face",
            painter(TextSpan::styled("agpjx Quay", bold)),
            4000.0,
            1.0,
            3,
        ),
        (
            "bold made of a regular face and slanted",
            painter(TextSpan::styled("agpjx Quay", bold_slanted)),
            4000.0,
            1.0,
            3,
        ),
        ("thick", decorated("agpjx Quay", thick), 4000.0, 2.0, 3),
        (
            "a raised tail and lowered digits",
            painter(
                TextSpan::styled("ax", style().with_decoration(TextDecoration::UNDERLINE))
                    .with_child(TextSpan::styled("y", shifted(BaselineShift::Superscript)))
                    .with_child(TextSpan::styled("23", shifted(BaselineShift::Subscript)))
                    .with_child(TextSpan::new(" xm")),
            ),
            4000.0,
            1.0,
            2,
        ),
        (
            "tails of another run",
            painter(
                TextSpan::styled("ax", style().with_decoration(TextDecoration::UNDERLINE))
                    .with_child(TextSpan::styled(
                        "my",
                        TextStyle::new().with_font_size(120.0),
                    ))
                    .with_child(TextSpan::styled(
                        "xg",
                        TextStyle::new().with_font_size(140.0),
                    )),
            ),
            4000.0,
            1.0,
            2,
        ),
        (
            "tails of one size in other faces",
            painter(
                TextSpan::styled("", style().with_decoration(TextDecoration::UNDERLINE))
                    .with_child(TextSpan::styled(
                        "\u{f6aa}",
                        TextStyle::new().with_font_family("CupertinoIcons"),
                    ))
                    .with_child(TextSpan::new("xjxg"))
                    .with_child(TextSpan::styled(
                        "xj",
                        TextStyle::new().with_font_weight(FontWeight::W900),
                    ))
                    .with_child(TextSpan::styled(
                        "xj",
                        TextStyle::new().with_font_style(FontStyle::Italic),
                    )),
            ),
            4000.0,
            1.0,
            4,
        ),
        (
            "a second line, centred",
            underlined("a quay beyond\nmy").with_text_align(TextAlign::Center),
            4000.0,
            1.0,
            4,
        ),
        (
            "cut at its start",
            underlined("nothing of this and happy days")
                .with_overflow(TextOverflow::StartEllipsis)
                .with_wrap(TextWrap::NoWrap),
            900.0,
            1.0,
            3,
        ),
    ];
    for (name, painter, width, scale, at_least) in rows {
        let list = record(painter, width);
        let drawn = bars(&list);
        assert!(drawn.len() >= at_least, "{name}: {drawn:?}");
        let mut lines: Vec<Vec<Rect<f64>>> = Vec::new();
        for bar in drawn {
            match lines.last_mut() {
                Some(line) if line[0].top() == bar.top() => line.push(bar),
                _ => lines.push(vec![bar]),
            }
        }
        for line in lines {
            let (top, thickness) = (line[0].top(), line[0].height());
            let grazed = thickness / 4.0;
            let ink = inked_columns(&list, top + grazed, top + thickness - grazed);
            assert!(!ink.is_empty(), "{name}: a tail crosses the line at {top}");
            let ends = [line[0].left(), line[line.len() - 1].right()];
            let expected = runs_between(ink, ends, thickness / scale, thickness);
            let runs: Vec<[f64; 2]> = line.iter().map(|bar| [bar.left(), bar.right()]).collect();
            assert_eq!(
                runs.len(),
                expected.len(),
                "{name}: {runs:?}, by the ink {expected:?}"
            );
            for (run, wanted) in runs.iter().zip(&expected) {
                assert!(
                    (run[0] - wanted[0]).abs() <= NEAR && (run[1] - wanted[1]).abs() <= NEAR,
                    "{name}: {runs:?}, by the ink {expected:?}"
                );
            }
        }
    }
}

/// Which lines a glyph breaks: an underline and an overline, not a line-through; none where the
/// decoration says so; and none of a letter that would be left without a line.
#[test]
pub(crate) fn a_line_is_whole_where_it_is_asked_to_be() {
    let through = TextDecoration::LINE_THROUGH;
    let run_on = TextDecoration::UNDERLINE.with_skip_ink(TextDecorationSkipInk::None);
    // A capital with a ring and an acute stands above the ascent.
    let over = TextDecoration::OVERLINE
        .with_thickness(DecorationThickness::try_new(2.0).expect("a valid scale"));
    for (text, decoration, broken) in [
        ("apa", TextDecoration::UNDERLINE, true),
        ("a\u{01FA}a", over, true),
        ("apa", through, false),
        ("apa", run_on, false),
        ("aHa", TextDecoration::UNDERLINE, false),
        ("g", TextDecoration::UNDERLINE, false),
    ] {
        let lines = bars(&record(decorated(text, decoration), 4000.0));
        assert_eq!(
            lines.len() > 1,
            broken,
            "{text:?} with {decoration:?}: {lines:?}"
        );
        assert!(
            !lines.is_empty(),
            "{text:?} with {decoration:?} shows a line"
        );
    }
}

/// No style and no thickness leaves decorated letters without a line, however little of one is
/// left between their tails: a dot, a dash or a wave that would fall in a gap is drawn whole.
///
/// Red-check: let a run of one thickness show dots and `gg` has none.
/// ```diff
/// src/text_painter/decoration.rs
/// -        TextDecorationStyle::Dotted => DOTTED + 1.0,
/// +        TextDecorationStyle::Dotted => 1.0,
/// ```
#[test]
pub(crate) fn letters_that_are_all_tails_keep_a_line() {
    for style in [
        TextDecorationStyle::Solid,
        TextDecorationStyle::Double,
        TextDecorationStyle::Dotted,
        TextDecorationStyle::Dashed,
        TextDecorationStyle::Wavy,
    ] {
        for scale in [1.0, 1.5, 2.0, 3.0] {
            let thickness = DecorationThickness::try_new(scale).expect("a valid scale");
            for text in ["g", "y", "gg", "gj", "jg", "jjj", "gyp"] {
                let decoration = TextDecoration::UNDERLINE
                    .with_style(style)
                    .with_thickness(thickness);
                let ops = record(decorated(text, decoration), 4000.0).iter().count();
                assert!(ops > 1, "{text:?} {style:?} {scale} thick has its line");
            }
        }
    }
    let whole = TextDecoration::UNDERLINE.with_skip_ink(TextDecorationSkipInk::None);
    assert_eq!(
        bars(&record(underlined("g"), 4000.0)),
        bars(&record(decorated("g", whole), 4000.0)),
        "a letter that leaves nothing of its line has all of it"
    );
}

/// A thick line of any style is broken by tails alone: it grows away from the letters that stand
/// on the baseline.
///
/// Red-check: begin the band of a wave over its top and the round letters break it.
/// ```diff
/// src/text_painter/decoration.rs
/// -            (TextDecorationStyle::Wavy, _) => (top, top + 2.0 * thickness),
/// +            (TextDecorationStyle::Wavy, _) => (top - thickness, top + 2.0 * thickness),
/// ```
#[test]
pub(crate) fn a_thick_line_runs_on_under_letters_without_a_tail() {
    let drawn = |style, scale, skip_ink| {
        let decoration = TextDecoration::UNDERLINE
            .with_style(style)
            .with_thickness(DecorationThickness::try_new(scale).expect("a valid scale"))
            .with_skip_ink(skip_ink);
        let list = record(decorated("season", decoration), 4000.0);
        list.iter()
            .filter(|command| !matches!(command.op, DrawOp::Paragraph { .. }))
            .map(|command| match &command.op {
                DrawOp::Path { path, .. } => extents(command.payload(*path).commands()),
                other => panic!("a pattern is a path: {other:?}"),
            })
            .collect::<Vec<Vec<[f64; 2]>>>()
    };
    for style in [
        TextDecorationStyle::Dotted,
        TextDecorationStyle::Dashed,
        TextDecorationStyle::Wavy,
    ] {
        for scale in [1.0, 2.0, 3.0, 6.0] {
            assert_eq!(
                drawn(style, scale, TextDecorationSkipInk::Auto),
                drawn(style, scale, TextDecorationSkipInk::None),
                "{style:?}, {scale} thick"
            );
        }
    }
}

/// A line runs on under Han, kana, Bopomofo and Hangul unless every script is asked for. No
/// bundled face has them: each is the box of a character no face has, with a cedilla of its own
/// that reaches into the line as their glyphs do.
#[test]
pub(crate) fn a_line_runs_on_under_scripts_set_close_to_it() {
    let every = TextDecoration::UNDERLINE.with_skip_ink(TextDecorationSkipInk::All);
    for text in [
        "a\u{4F60}\u{0327}a",
        "a\u{3042}\u{0327}a",
        "a\u{30A2}\u{0327}a",
        "a\u{3105}\u{0327}a",
        "a\u{AC00}\u{0327}a",
    ] {
        let auto = bars(&record(underlined(text), 4000.0));
        assert_eq!(auto.len(), 1, "{text:?}: {auto:?}");
        let all = bars(&record(decorated(text, every), 4000.0));
        assert_eq!(all.len(), 2, "{text:?} for every script: {all:?}");
    }
}

/// Every style leaves the same letter free, and its pattern goes on past it where it would have
/// been: what is drawn of dots, dashes and a wave is part of what the unbroken line draws.
#[test]
pub(crate) fn every_style_leaves_a_tail_free() {
    let shapes = |style: TextDecorationStyle, skip_ink: TextDecorationSkipInk| {
        let decoration = TextDecoration::UNDERLINE
            .with_style(style)
            .with_skip_ink(skip_ink);
        let list = record(decorated("nnnpnnn", decoration), 4000.0);
        let shapes = list
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, .. } => Some(vec![[rect.left(), rect.right()]]),
                DrawOp::Path { path, .. } => Some(extents(command.payload(*path).commands())),
                _ => None,
            })
            .flatten();
        shapes.collect::<Vec<[f64; 2]>>()
    };
    let solid = shapes(TextDecorationStyle::Solid, TextDecorationSkipInk::Auto);
    let [[_, gap_left], [gap_right, _]] = solid[..] else {
        panic!("a tail leaves two runs: {solid:?}");
    };
    for style in [
        TextDecorationStyle::Double,
        TextDecorationStyle::Dotted,
        TextDecorationStyle::Dashed,
        TextDecorationStyle::Wavy,
    ] {
        let whole = shapes(style, TextDecorationSkipInk::None);
        let broken = shapes(style, TextDecorationSkipInk::Auto);
        let middle = f64::midpoint(gap_left, gap_right);
        assert!(
            whole
                .iter()
                .any(|[left, right]| *left < gap_right && *right > gap_left),
            "{style:?} runs through the tail when it is whole: {whole:?}"
        );
        assert!(
            !broken
                .iter()
                .any(|[left, right]| *left < middle && *right > middle),
            "{style:?} leaves the tail free: {broken:?}"
        );
        for side in [gap_left, gap_right] {
            assert!(
                broken
                    .iter()
                    .any(|[left, right]| *left - 40.0 < side && side < *right + 40.0),
                "{style:?} comes up to the tail at {side}: {broken:?}"
            );
        }
        for [left, right] in &broken {
            assert!(
                whole
                    .iter()
                    .any(|[from, to]| left >= &(from - 1e-6) && right <= &(to + 1e-6)),
                "{style:?}: {left}..{right} is part of {whole:?}"
            );
        }
    }
}

/// How far across each contour of a path goes, by the points it is drawn through.
fn extents(commands: impl Iterator<Item = PathCommand>) -> Vec<[f64; 2]> {
    let mut contours: Vec<[f64; 2]> = Vec::new();
    let mut take = |x: f64, starts: bool| match contours.last_mut() {
        Some([left, right]) if !starts => (*left, *right) = (left.min(x), right.max(x)),
        _ => contours.push([x, x]),
    };
    for command in commands {
        match command {
            PathCommand::MoveTo(to) => take(to.x, true),
            PathCommand::LineTo(to)
            | PathCommand::QuadraticTo(_, to)
            | PathCommand::CubicTo(_, _, to) => take(to.x, false),
            PathCommand::Close => {}
        }
    }
    contours
}

/// A text laid out in blocks breaks its lines where the same text laid out whole does.
#[test]
pub(crate) fn a_long_text_breaks_its_lines_as_a_short_one_does() {
    let text = "a gap\nmy query";
    let whole = bars(&record(underlined(text), 4000.0));
    assert!(whole.len() > 4, "{whole:?}");
    let mut long = LongTextPainter::new(
        text,
        style().with_decoration(TextDecoration::UNDERLINE),
        TextDirection::Ltr,
    );
    let mut context = TextContext::new(&FontCollection::new());
    let sizing = TextSizing::fixed();
    let mut measurement = TextMeasurement::new(&mut context, &sizing);
    long.layout(&mut measurement, 0.0, 4000.0)
        .expect("the text lays out");
    let mut canvas = Canvas::new();
    long.paint(&mut canvas, Offset::ZERO, 0.0..1000.0, &[]);
    assert_eq!(bars(&canvas.finish()), whole);
}

/// Between two decorations that differ in it, whether glyphs are left free switches at the
/// midpoint, and the colour blends as it does between two that agree.
#[test]
pub(crate) fn leaving_glyphs_free_switches_at_the_midpoint() {
    let styled = |skip_ink, color| {
        let decoration = TextDecoration::new(TextDecorationLines::UNDERLINE);
        TextStyle::new().with_decoration(decoration.with_skip_ink(skip_ink).with_color(color))
    };
    let (from, to) = (
        styled(TextDecorationSkipInk::Auto, Color::BLACK),
        styled(TextDecorationSkipInk::None, Color::WHITE),
    );
    for (t, skip_ink) in [
        (0.4, TextDecorationSkipInk::Auto),
        (0.6, TextDecorationSkipInk::None),
    ] {
        let between = from.lerp_to(&to, t).decoration().expect("both decorate");
        assert_eq!(between.skip_ink, skip_ink, "at {t}");
        assert_eq!(between.color, Some(Color::BLACK.lerp_to(&Color::WHITE, t)));
    }
}
