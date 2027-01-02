//! Drawing a decoration's lines along the stretches a layout gives
//! (ADR-0310 §4).

use flui_foundation::ShortSort as _;
use std::ops::Range;

use flui_foundation::geometry::{Offset, Point, Rect};

use crate::canvas::Canvas;
use crate::display_list::{GlyphFill, OwnFill, PlacedFills};
use crate::paint::{Paint, PaintStyle, Path};
use smallvec::{SmallVec, smallvec};

use crate::parley_text::{
    ClusterSite, DecoratedStretch, DecorationMetrics, GlyphFills, LineBand, LinePlacement,
    ParagraphLayout,
};
use crate::styling::Color;
use crate::typography::{
    TextDecoration, TextDecorationLines, TextDecorationSkipInk, TextDecorationStyle,
};

/// A decoration as a stretch draws it, what it is drawn with resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DrawnDecoration {
    lines: TextDecorationLines,
    style: TextDecorationStyle,
    skip_ink: TextDecorationSkipInk,
    fill: LineFill,
    /// The multiple of the font's thickness.
    scale: f64,
}

/// What a line is drawn with. The fill of the text is named here and found in [`Fills`]: its colour
/// may be another at each paint and its gradient moves with it, and what is drawn along stands.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LineFill {
    /// The fill of the paragraph, or the gradient of the spans a line runs along where they have one.
    Text(Option<OwnFill>),
    Color(Color),
}

/// What the glyphs of a text are painted with, for the lines drawn along them.
pub(super) struct Fills<'a> {
    pub(super) root: &'a GlyphFill,
    pub(super) spans: PlacedFills,
    /// Where on the canvas the top-left is of the text they are laid over.
    pub(super) at: Offset<f64>,
}

impl DrawnDecoration {
    /// `decoration` drawn along the glyphs of span `span`, painted as `fills` says; `None` when it
    /// draws nothing whatever the paragraph is painted with (no line, or a transparent colour).
    ///
    /// Its line is one with that of the text beside it that names no fill where the paragraph is
    /// painted in `root` and it is drawn in the same colour; with `None` it is never.
    pub(super) fn of(
        decoration: TextDecoration,
        span: usize,
        fills: &GlyphFills,
        root: Option<Color>,
    ) -> Option<Self> {
        let own = fills.own(span);
        let color = decoration
            .color
            .or_else(|| own.and_then(|_| fills.color(span)));
        let fill = match color {
            Some(color) if Some(color) != root => LineFill::Color(color),
            Some(_) => LineFill::Text(None),
            None => LineFill::Text(own),
        };
        let clear = matches!(fill, LineFill::Color(color) if color.is_transparent());
        (!decoration.is_none() && !clear).then_some(Self {
            lines: decoration.lines,
            style: decoration.style,
            skip_ink: decoration.skip_ink,
            fill,
            scale: f64::from(decoration.thickness.get()),
        })
    }
}

/// A stretch with what is drawn along it: where its underline and its overline run, broken where
/// a glyph crosses them (ADR-0552).
#[derive(Clone, Debug)]
pub(super) struct RuledStretch {
    stretch: DecoratedStretch<DrawnDecoration>,
    under: Runs,
    over: Runs,
}

/// Where a line runs, each from its left end to its right one, from the left.
type Runs = SmallVec<[[f64; 2]; 1]>;

impl RuledStretch {
    /// The stretches of `layout` that `decorate` gives a decoration, ruled.
    pub(super) fn along(
        layout: &ParagraphLayout,
        decorate: &dyn Fn(ClusterSite) -> Option<DrawnDecoration>,
    ) -> Vec<Self> {
        let stretches = layout.decorated_stretches(decorate);
        // The lines that leave the glyphs free, each with the stretch it is of and the ink found
        // in its way.
        let mut crossed_lines: Vec<CrossedLine> = Vec::new();
        for (index, stretch) in stretches.iter().enumerate() {
            if stretch.value.skip_ink == TextDecorationSkipInk::None {
                continue;
            }
            for (lines, kind) in [
                (TextDecorationLines::UNDERLINE, Kind::Under),
                (TextDecorationLines::OVERLINE, Kind::Over),
            ] {
                if stretch.value.lines.contains(lines) {
                    crossed_lines.push(CrossedLine::by(stretch, index, kind));
                }
            }
        }
        for every_script in [false, true] {
            let asks = |line: &&mut CrossedLine| line.every_script == every_script;
            let mut asking: Vec<&mut CrossedLine> = crossed_lines.iter_mut().filter(asks).collect();
            if asking.is_empty() {
                continue;
            }
            let bands: Vec<LineBand> = asking.iter().map(|line| line.band).collect();
            layout.ink_within(
                &bands,
                |c| !every_script && is_set_close_to_the_line(c),
                |index, ink| asking[index].ink.push(ink),
            );
        }
        let mut ruled_stretches: Vec<Self> = stretches
            .into_iter()
            .map(|stretch| {
                let whole: Runs = smallvec![[stretch.left, stretch.right]];
                Self {
                    stretch,
                    under: whole.clone(),
                    over: whole,
                }
            })
            .collect();
        for line in crossed_lines {
            let of = &mut ruled_stretches[line.stretch];
            let runs = match line.kind {
                Kind::Over => &mut of.over,
                Kind::Under | Kind::Through => &mut of.under,
            };
            *runs = line.runs();
        }
        ruled_stretches
    }

    /// Whether it is drawn in `color` because the text it runs along or its decoration names it.
    pub(super) fn is_drawn_in(&self, color: Color) -> bool {
        self.stretch.value.fill == LineFill::Color(color)
    }

    /// The stretches of `layout` along `ranges` of the text, ruled as their spans' decorations
    /// would be, its first byte being the text's `first`. The ranges are in their order and
    /// apart, so one walk of the layout serves them all.
    pub(super) fn along_ranges(
        layout: &ParagraphLayout,
        first: usize,
        ranges: &[(Range<usize>, TextDecoration)],
        fills: &GlyphFills,
        root: Option<Color>,
    ) -> Vec<Self> {
        debug_assert!(
            ranges.is_sorted_by(|(before, _), (after, _)| before.end <= after.start),
            "BUG: decorated ranges are in the order of the text and apart: {ranges:?}"
        );
        if ranges.iter().all(|(range, _)| range.is_empty()) {
            return Vec::new();
        }
        Self::along(layout, &|site| {
            let text = first + site.text.start..first + site.text.end;
            let from = ranges.partition_point(|(range, _)| range.end <= text.start);
            let (_, decoration) = ranges[from..]
                .iter()
                .take_while(|(range, _)| range.start < text.end)
                .find(|(range, _)| !range.is_empty())?;
            DrawnDecoration::of(*decoration, site.span, fills, root)
        })
    }

    /// Whether it is drawn with a gradient the spans it runs along set.
    pub(super) fn takes_a_spans_gradient(&self) -> bool {
        matches!(self.stretch.value.fill, LineFill::Text(Some(_)))
    }
}

/// A line glyphs may cross, and the ink of those that do.
struct CrossedLine {
    stretch: usize,
    kind: Kind,
    band: LineBand,
    every_script: bool,
    /// How much of the line is left out on each side of the ink, and the shortest run that is
    /// drawn between two glyphs.
    clear: f64,
    shortest: f64,
    ink: Vec<[f64; 2]>,
}

impl CrossedLine {
    fn by(stretch: &DecoratedStretch<DrawnDecoration>, index: usize, kind: Kind) -> Self {
        let placement = kind.of(&stretch.metrics);
        let line = kind.scaled(placement, stretch.value.scale);
        let LinePlacement { top, thickness } = line;
        // Ink that comes less than this into the line only touches it.
        let grazed = thickness / 4.0;
        let (top, bottom) = match (stretch.value.style, kind) {
            (TextDecorationStyle::Double, Kind::Over) => (top - 2.0 * thickness, top + thickness),
            (TextDecorationStyle::Double, _) => (top, top + 3.0 * thickness),
            // Its crests rise a thickness and a half over that, but one is seldom where a letter
            // stands, and a thick wave would find every letter there.
            (TextDecorationStyle::Wavy, _) => (top, top + 2.0 * thickness),
            _ => (top, top + thickness),
        };
        Self {
            stretch: index,
            kind,
            band: LineBand {
                line: stretch.line,
                left: stretch.left,
                right: stretch.right,
                top: top + grazed,
                bottom: bottom - grazed,
            },
            every_script: stretch.value.skip_ink == TextDecorationSkipInk::All,
            clear: thickness.min(placement.thickness),
            shortest: thickness * shown_from(stretch.value.style),
            ink: Vec::new(),
        }
    }

    /// What of the line is drawn: all of it where the ink would leave nothing of the stretch, so
    /// that a linked letter is not shown as a plain one.
    fn runs(mut self) -> Runs {
        self.ink.sort_short_by(|a, b| a[0].total_cmp(&b[0]));
        let (left, right) = (self.band.left, self.band.right);
        let mut runs = Runs::new();
        let mut from = left;
        let mut crossed = false;
        for [start, end] in self.ink {
            let (start, end) = (start - self.clear, end + self.clear);
            if end <= left || start >= right {
                continue;
            }
            crossed = true;
            if start - from >= self.shortest {
                runs.push([from, start]);
            }
            from = from.max(end);
        }
        if right - from >= self.shortest {
            runs.push([from, right]);
        }
        if runs.is_empty() || !crossed {
            return smallvec![[left, right]];
        }
        runs
    }
}

/// The shortest run of a line of `style`, in thicknesses, that shows some of it wherever the run
/// falls in the pattern: a whole dot, a thickness of a dash, and as much of an unbroken line.
fn shown_from(style: TextDecorationStyle) -> f64 {
    match style {
        TextDecorationStyle::Dotted => DOTTED + 1.0,
        // With two of paper in it, the longer of the dashes beside that is half of the rest.
        TextDecorationStyle::Dashed => 4.0,
        _ => 1.0,
    }
}

/// Whether `c` is of a script whose glyphs fill their box down to where an underline lies, so that
/// a line that left each of them free would be left with nothing (CSS Text Decoration Level 4,
/// `text-decoration-skip-ink: auto`): Han, kana, Bopomofo, Hangul and their punctuation.
fn is_set_close_to_the_line(c: char) -> bool {
    matches!(
        u32::from(c),
        0x1100..=0x11FF
            | 0x2E80..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x1_AFF0..=0x1_B16F
            | 0x1_F200..=0x1_F2FF
            | 0x2_0000..=0x3_FFFF
    )
}

impl Fills<'_> {
    /// What a line of `fill` is painted with; `None` where that shows nothing.
    fn paint(&self, fill: LineFill) -> Option<Paint> {
        let fill = match fill {
            LineFill::Color(color) => GlyphFill::Color(color),
            LineFill::Text(None) => self.root.clone(),
            LineFill::Text(Some(own)) => self.spans.get(own).unwrap_or(self.root).clone(),
        };
        match fill {
            GlyphFill::Color(color) => (!color.is_transparent()).then(|| Paint::fill(color)),
            // Opaque: the paint's own alpha scales the shader's colours.
            GlyphFill::Gradient(placed) => {
                Some(Paint::fill(Color::WHITE).with_shader(placed.shader_at(self.at)))
            }
        }
    }
}

/// Which lines a pass draws: underlines and overlines under the glyphs, a
/// line-through over them, as CSS paints them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pass {
    UnderGlyphs,
    OverGlyphs,
}

/// The most dots, dashes or half-waves one line is drawn with; a longer
/// line of a finer pattern is drawn solid, so a tiny font over a wide line
/// cannot record an unbounded path.
const MAX_PATTERN_STEPS: f64 = 4096.0;

/// How many spacings of the line's coordinates a pattern's thickness must
/// span to be drawn: far from the origin a coordinate cannot place a finer
/// dot or dash, and the line is drawn solid.
const MIN_PATTERN_RESOLUTION: f64 = 16.0;

/// Records the lines of `ruled_stretch` this pass draws, with what `fills` holds, for a paragraph
/// with its top-left at `offset`.
pub(super) fn draw(
    canvas: &mut Canvas,
    ruled_stretches: &[RuledStretch],
    fills: &Fills<'_>,
    offset: Offset<f64>,
    pass: Pass,
) {
    let lines: &[(TextDecorationLines, Kind)] = match pass {
        Pass::UnderGlyphs => &[
            (TextDecorationLines::UNDERLINE, Kind::Under),
            (TextDecorationLines::OVERLINE, Kind::Over),
        ],
        Pass::OverGlyphs => &[(TextDecorationLines::LINE_THROUGH, Kind::Through)],
    };
    for ruled_stretch in ruled_stretches {
        for &(line, kind) in lines {
            if ruled_stretch.stretch.value.lines.contains(line) {
                draw_line(canvas, ruled_stretch, fills, kind, offset);
            }
        }
    }
}

/// How a line grows from the font's position when it is thicker than the
/// font's, and where a double line's second stroke goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Grows down from its top; the second stroke is below.
    Under,
    /// Grows down from the ascent; the second stroke is above.
    Over,
    /// Grows about its centre; the two strokes straddle it.
    Through,
}

impl Kind {
    /// Where the font puts it.
    fn of(self, metrics: &DecorationMetrics) -> LinePlacement {
        match self {
            Self::Under => metrics.underline,
            Self::Over => metrics.overline,
            Self::Through => metrics.line_through,
        }
    }

    /// Where a line `scale` times as thick as `placement` lies.
    fn scaled(self, placement: LinePlacement, scale: f64) -> LinePlacement {
        let thickness = placement.thickness * scale;
        let top = match self {
            Self::Under | Self::Over => placement.top,
            Self::Through => placement.top + (placement.thickness - thickness) / 2.0,
        };
        LinePlacement { top, thickness }
    }
}

/// A line's own coordinates on the canvas, for the shapes a pattern repeats along it.
#[derive(Clone, Copy)]
struct Along {
    left: f64,
    right: f64,
    top: f64,
    thickness: f64,
}

fn draw_line(
    canvas: &mut Canvas,
    ruled_stretch: &RuledStretch,
    fills: &Fills<'_>,
    kind: Kind,
    offset: Offset<f64>,
) {
    let stretch = &ruled_stretch.stretch;
    let drawn_decoration = stretch.value;
    let LinePlacement { top, thickness } =
        kind.scaled(kind.of(&stretch.metrics), drawn_decoration.scale);
    let line = Along {
        left: stretch.left + offset.dx,
        right: stretch.right + offset.dx,
        top: stretch.baseline + top + offset.dy,
        thickness,
    };
    let Along {
        left, right, top, ..
    } = line;
    if !(thickness > 0.0
        && [left, right, top, thickness]
            .iter()
            .all(|value| value.is_finite())
        && right > left)
    {
        return;
    }
    let whole = [[stretch.left, stretch.right]];
    let runs: &[[f64; 2]] = match kind {
        Kind::Under => &ruled_stretch.under,
        Kind::Over => &ruled_stretch.over,
        Kind::Through => &whole,
    };
    let runs = runs.iter().map(|run| run.map(|x| x + offset.dx));
    let Some(fill) = fills.paint(drawn_decoration.fill) else {
        return;
    };
    let bars = |canvas: &mut Canvas, top: f64| {
        for [from, to] in runs.clone() {
            canvas.draw_rect(Rect::from_ltrb(from, top, to, top + thickness), &fill);
        }
    };
    let pattern = |canvas: &mut Canvas, path: &Path, fill: &Paint| {
        if !path.is_empty() {
            canvas.draw_path(path, fill);
        }
    };
    match drawn_decoration.style {
        TextDecorationStyle::Double => {
            let second = match kind {
                Kind::Under => top + 2.0 * thickness,
                Kind::Over => top - 2.0 * thickness,
                Kind::Through => top + thickness,
            };
            let first = match kind {
                Kind::Through => top - thickness,
                Kind::Under | Kind::Over => top,
            };
            bars(canvas, first);
            bars(canvas, second);
        }
        TextDecorationStyle::Dotted if line.places(DOTTED) => {
            let mut dots = Path::new();
            for run in runs {
                line.add_dots(run, &mut dots);
            }
            pattern(canvas, &dots, &fill);
        }
        TextDecorationStyle::Dashed if line.places(DASHED) => {
            let mut dashes = Path::new();
            for run in runs {
                line.add_dashes(run, &mut dashes);
            }
            pattern(canvas, &dashes, &fill);
        }
        TextDecorationStyle::Wavy if line.places(WAVY) => {
            let mut wave = Path::new();
            for run in runs {
                line.add_wave(run, &mut wave);
            }
            let stroke = fill
                .clone()
                .with_style(PaintStyle::Stroke)
                .with_stroke_width(thickness);
            pattern(canvas, &wave, &stroke);
        }
        // Solid, a style this version does not draw, and a pattern too fine to place.
        _ => bars(canvas, top),
    }
}

/// How many thicknesses after one another the shapes of a pattern come: round dots a thickness
/// wide, dashes four long, and half-waves without a gap.
const DOTTED: f64 = 2.5;
const DASHED: f64 = 6.0;
const WAVY: f64 = 3.0;

impl Along {
    /// Whether a shape every `period` thicknesses can be placed along the line, and is met few
    /// enough times.
    fn places(self, period: f64) -> bool {
        let spacing = self.left.abs().max(self.right.abs()) * f64::EPSILON;
        let count = ((self.right - self.left) / (period * self.thickness)).ceil();
        count.is_finite()
            && count <= MAX_PATTERN_STEPS
            && self.thickness >= spacing * MIN_PATTERN_RESOLUTION
    }

    /// Where the shapes a `period` of thicknesses apart that `run` holds some of start, with their
    /// place in the pattern. Each is placed from the line's left end by that place, never by
    /// adding to a running position, which a far offset would absorb; so the pattern goes on
    /// past a glyph as though it were not there.
    fn steps(self, [from, to]: [f64; 2], period: f64) -> impl Iterator<Item = (usize, f64)> {
        let period = period * self.thickness;
        // A step early: a shape is cut to the run where it is drawn.
        let first = (((from - self.left) / period).floor() - 1.0).max(0.0) as usize;
        (first..)
            .map(move |index| (index, self.left + index as f64 * period))
            .take_while(move |&(_, x)| x < to)
    }

    /// Adds the dots that `run` holds whole.
    fn add_dots(self, run: [f64; 2], dots: &mut Path) {
        let bottom = self.top + self.thickness;
        for (_, x) in self.steps(run, DOTTED) {
            let end = x + self.thickness;
            if x >= run[0] && end <= run[1] {
                dots.add_oval(Rect::from_ltrb(x, self.top, end, bottom));
            }
        }
    }

    /// Adds what of the dashes is in `run`, but for a splinter of one: what a run has less than a
    /// thickness of.
    fn add_dashes(self, run: [f64; 2], dashes: &mut Path) {
        let bottom = self.top + self.thickness;
        for (_, x) in self.steps(run, DASHED) {
            let dash_end = (x + 4.0 * self.thickness).min(self.right);
            let (from, end) = (x.max(run[0]), dash_end.min(run[1]));
            let is_cut = from > x || end < dash_end;
            if end > from && !(is_cut && end - from < self.thickness * 0.99) {
                dashes.add_rect(Rect::from_ltrb(from, self.top, end, bottom));
            }
        }
    }

    /// Adds the wave around the line's centre as far as `run` has it: six thicknesses long and
    /// three high, one quadratic curve per half-wave, the line's last one shortened to end where
    /// the line does.
    fn add_wave(self, run: [f64; 2], wave: &mut Path) {
        let half = WAVY * self.thickness;
        let centre = self.top + self.thickness / 2.0;
        let mut drawn = false;
        for (index, start) in self.steps(run, WAVY) {
            let end = (start + half).min(self.right);
            // The part of this half-wave in the run, as its curve counts from 0 to 1. The curve
            // goes along the line evenly, its control point being halfway.
            let part = |x: f64| ((x - start) / (end - start)).clamp(0.0, 1.0);
            let (enter, leave) = (part(run[0]), part(run[1]));
            if enter >= leave {
                continue;
            }
            // A quadratic's control point twice the amplitude off the line puts the curve's
            // peak at the amplitude.
            let reach = 3.0 * self.thickness * ((end - start) / half);
            let bend = if index % 2 == 0 { -reach } else { reach };
            // The curve's blossom, whose diagonal is the curve and whose other values are the
            // control points of its parts.
            let at = |a: f64, b: f64| {
                Point::new(
                    start + (end - start) * f64::midpoint(a, b),
                    centre + bend * (a + b - 2.0 * a * b),
                )
            };
            if !drawn {
                wave.move_to(at(enter, enter));
                drawn = true;
            }
            wave.quadratic_bezier_to(at(enter, leave), at(leave, leave));
        }
    }
}
