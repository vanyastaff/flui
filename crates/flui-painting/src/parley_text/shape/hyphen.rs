//! The hyphen a line ends with where it is broken at a soft hyphen (U+00AD), or inside a word by the
//! rules of its language ([`Breaks`]).
//!
//! Parley takes the break and draws nothing there. A soft hyphen is a glyph with no advance, and the
//! line shows the hyphen of the face that glyph is in in its place; inside a word it shows the one of
//! the last letter's face past that letter. The line is as wide as with it, so
//! a break whose hyphen leaves the box is not taken.

use std::ops::Range;

use parley::layout::{BreakReason, LineBreakData, YieldData};
use parley::{Alignment, AlignmentOptions, Layout, Line, Run};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::breaking::longest_line;
use super::display::{FaceTraits, synthesis_of};
use super::{NoBrush, ParagraphLayout};
use crate::parley_text::breaks::Breaks;
use crate::parley_text::indent::{After, Indent, box_for};
use crate::parley_text::stable_widths::is_wrapped;

pub(in crate::parley_text) const SOFT_HYPHEN: char = '\u{ad}';

/// A text, and where its lines may end.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text) struct Hyphenated<'a> {
    pub(in crate::parley_text) text: &'a str,
    pub(in crate::parley_text) breaks: &'a Breaks,
}

impl Hyphenated<'_> {
    /// Whether a line may end with a hyphen its text does not show elsewhere.
    fn may_show_one(self) -> bool {
        self.breaks.may_part_a_word()
            || (self.breaks.shows_soft_hyphens() && self.text.contains(SOFT_HYPHEN))
    }

    /// Whether a line that ends with the cluster of `range` ends with a hyphen, and whether that
    /// follows the cluster or takes its place; `None` for no hyphen.
    pub(in crate::parley_text) fn hyphen_past(self, range: Range<usize>) -> Option<Stands> {
        if self.breaks.shows_soft_hyphens() && is_soft_hyphen(range.clone(), self.text) {
            return Some(Stands::InPlace);
        }
        (self.breaks.parts_a_word_at(range.end)).then_some(Stands::Past)
    }
}

/// Where a hyphen stands beside the last cluster of its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::parley_text) enum Stands {
    /// Where that is: it is the soft hyphen.
    InPlace,
    /// Past its end: it is a letter.
    Past,
}

/// The hyphen a line ends with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::parley_text) struct Hyphen {
    /// The byte the last cluster of the line starts at.
    pub(in crate::parley_text) at: usize,
    pub(in crate::parley_text) stands: Stands,
    pub(in crate::parley_text) glyph: u16,
    pub(in crate::parley_text) advance: f32,
}

impl Hyphen {
    /// The hyphen `line`, a line of the text `of`, ends with; `None` where it ends otherwise, or its face
    /// has no hyphen.
    pub(in crate::parley_text) fn ending(
        line: &Line<'_, NoBrush>,
        of: Hyphenated<'_>,
    ) -> Option<Self> {
        if line.break_reason() != BreakReason::Regular {
            return None;
        }
        let end = line.text_range().end;
        let shows_one = of.breaks.parts_a_word_at(end)
            || (of.breaks.shows_soft_hyphens() && of.text.get(..end)?.ends_with(SOFT_HYPHEN));
        if !shows_one {
            return None;
        }
        let run = line.runs().find(|run| run.text_range().end == end)?;
        let last = run
            .clusters()
            .find(|cluster| cluster.text_range().end == end)?;
        let stands = of.hyphen_past(last.text_range())?;
        // It has a glyph for the hyphen to stand in for.
        if stands == Stands::InPlace && last.glyphs().count() != 1 {
            return None;
        }
        let (glyph, advance) = hyphen_of(&run)?;
        let at = last.text_range().start;
        Some(Self {
            at,
            stands,
            glyph,
            advance,
        })
    }
}

/// Whether the cluster of `range` of `text` is a soft hyphen alone.
fn is_soft_hyphen(range: Range<usize>, text: &str) -> bool {
    let cluster = text
        .get(range)
        .and_then(|text| text.strip_prefix(SOFT_HYPHEN));
    cluster.is_some_and(str::is_empty)
}

/// The hyphen of the face `run` is in and how wide it is there: U+2010, or the hyphen-minus
/// where the face has none.
fn hyphen_of(run: &Run<'_, NoBrush>) -> Option<(u16, f32)> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, NormalizedCoord, Size};

    let font = run.font();
    let face = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
    let characters = face.charmap();
    let glyph = ['\u{2010}', '-']
        .into_iter()
        .find_map(|hyphen| characters.map(hyphen))?;
    let coords: SmallVec<[NormalizedCoord; 4]> = run
        .normalized_coords()
        .iter()
        .map(|coord| NormalizedCoord::from_bits(coord.to_bits()))
        .collect();
    let size = run.font_size();
    let advance = face
        .glyph_metrics(Size::new(size), LocationRef::new(&coords))
        .advance_width(glyph)?;
    let weight = run.font_attrs().weight.value();
    let synthesis = synthesis_of(&run.synthesis(), weight, &FaceTraits::of(font));
    let advance = advance + synthesis.embolden_width(size);
    (advance.is_finite() && advance >= 0.0)
        .then(|| Some((u16::try_from(glyph.to_u32()).ok()?, advance)))
        .flatten()
}

/// Breaks `layout`, a layout of the text `of` broken in a box `width` wide with no room kept for a hyphen,
/// so that each of its first `above` lines fits with the hyphen it ends with: a line whose hyphen
/// leaves the box ends at the place before. Lines `aligned` in a box stand in it with their
/// hyphens. Answers whether a hyphen ends a line, or did before.
pub(super) fn fit_hyphens(
    layout: &mut Layout<NoBrush>,
    of: Hyphenated<'_>,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
) -> bool {
    let (mut hyphenated, mut leaves) = (false, false);
    for line in layout.lines().take(above) {
        if let Some(hyphen) = Hyphen::ending(&line, of) {
            hyphenated = true;
            let metrics = line.metrics();
            leaves |= metrics.advance + hyphen.advance > width - metrics.indent;
        }
    }
    if leaves || (hyphenated && aligned.is_some()) {
        let mut ends = ClusterEnds::of(layout, of);
        while !ends.place(layout, width, above, aligned) {}
    }
    hyphenated
}

/// Where the lines of a text may end, by which a line is told from its width: Parley says how wide
/// the line it broke is, and which text it holds only once all of them are broken.
struct ClusterEnds {
    ends: Vec<ClusterEnd>,
    /// Whether a cluster moves the pen back, as one spaced closer than it is wide does.
    steps_back: bool,
    /// The ends the widths told wrong, each a byte of the text.
    corrected: FxHashMap<LineStart, usize>,
}

/// The end of a cluster, in the order of the text.
struct ClusterEnd {
    byte: usize,
    advance: f32,
    /// How wide the text to it is on one line.
    sum: f64,
    /// Whether a line may end there and keep its words whole.
    is_place: bool,
    is_hard_break: bool,
    /// How wide the hyphen is that a line ends with there.
    hyphen: Option<f32>,
}

/// What a line is broken from, which says where it ends: the byte it starts at, and the bits of
/// the width it is broken in.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct LineStart {
    start: usize,
    most: u32,
}

impl ClusterEnds {
    /// Those of the text `of`, whose `layout` is left with no line wrapped or stretched, so that its
    /// clusters are as wide as they are among the others.
    fn of(layout: &mut Layout<NoBrush>, of: Hyphenated<'_>) -> Self {
        layout.set_alignment(Alignment::Start, AlignmentOptions::default());
        layout.break_all_lines(None);
        let mut places = of.breaks.places(of.text).peekable();
        let mut ends = Vec::with_capacity(of.text.len());
        let mut sum = 0.0;
        for line in layout.lines() {
            let mut runs: SmallVec<[Run<'_, NoBrush>; 4]> = line.runs().collect();
            runs.sort_by_key(|run| run.text_range().start);
            for run in runs {
                // The hyphen of a face is looked up once for the run.
                let mut of_run = None;
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    let byte = range.end;
                    sum += f64::from(cluster.advance());
                    while places.next_if(|&place| place < byte).is_some() {}
                    let is_place = places.peek() == Some(&byte);
                    // No hyphen is shown where the text ends. A soft hyphen inside a ligature has no
                    // glyph until a line ends there.
                    let shows_one =
                        is_place && byte < of.text.len() && of.hyphen_past(range).is_some();
                    let hyphen = shows_one
                        .then(|| *of_run.get_or_insert_with(|| hyphen_of(&run)))
                        .flatten();
                    ends.push(ClusterEnd {
                        byte,
                        advance: cluster.advance(),
                        sum,
                        is_place,
                        is_hard_break: cluster.is_hard_line_break(),
                        hyphen: hyphen.map(|(_, advance)| advance),
                    });
                }
            }
        }
        Self {
            steps_back: ends.iter().any(|end| end.advance < 0.0),
            ends,
            corrected: FxHashMap::default(),
        }
    }

    /// Breaks `layout` with each line in the box beside its hyphen; `false`, with one more end
    /// [corrected](Self::corrected), where a line did not end where its width told.
    fn place(
        &mut self,
        layout: &mut Layout<NoBrush>,
        width: f32,
        above: usize,
        aligned: Option<(Alignment, f32)>,
    ) -> bool {
        if let Some((alignment, _)) = aligned {
            layout.set_alignment(alignment, AlignmentOptions::default());
        }
        let mut told: Vec<(LineStart, usize)> = Vec::new();
        let mut breaker = layout.break_lines();
        let (mut start, mut before) = (0, 0.0);
        for index in 0_usize.. {
            let mut most = if index < above { width } else { f32::MAX };
            let mut reach = f32::INFINITY;
            let line = loop {
                let state = breaker.state_mut();
                state.set_layout_max_advance(longest_line(width, above));
                state.set_line_max_advance(most);
                let Some(YieldData::LineBreak(line)) = breaker.break_next() else {
                    break None;
                };
                let line_start = LineStart {
                    start,
                    most: most.to_bits(),
                };
                let end = self.end_of(line_start, before, &line);
                let hyphen = self.hyphen_at(end, &line);
                let (advance, indent) = (line.metrics.advance, line.metrics.indent);
                // A line that is as wide shaped again at its new end has no place before.
                if advance + hyphen <= width - indent
                    || hyphen == 0.0
                    || advance >= reach
                    || !breaker.revert()
                {
                    break Some((line_start, end, hyphen, advance));
                }
                reach = advance;
                // An indent leaves a line of one cluster past the box: it is asked for no wider one.
                most = box_for(advance, indent).next_down().min(width);
            };
            let Some((line_start, end, hyphen, advance)) = line else {
                break;
            };
            // Confines Parley's public line-width escape hatch to allocation alignment.
            if let Some((_, box_width)) = aligned {
                breaker.set_prior_line_width(box_width - hyphen);
            }
            told.push((line_start, end));
            before = self
                .at(end)
                .map_or(before + f64::from(advance), |end| end.sum);
            start = end;
        }
        breaker.finish();
        let ended = layout.lines().map(|line| line.text_range().end);
        let wrong = told
            .into_iter()
            .zip(ended)
            .find(|((_, told), ended)| told != ended);
        // The lines before it are broken alike the next time, and so is it: an end is corrected
        // once.
        wrong.is_none_or(|((line_start, _), ended)| {
            self.corrected.insert(line_start, ended).is_some()
        })
    }

    /// The cluster that ends at `byte`; `None` where that is inside one, as Parley may end a line.
    fn at(&self, byte: usize) -> Option<&ClusterEnd> {
        let index = self.ends.binary_search_by_key(&byte, |end| end.byte);
        index.ok().and_then(|index| self.ends.get(index))
    }

    /// How wide the hyphen of `line` is, which ends at the byte `end`.
    fn hyphen_at(&self, end: usize, line: &LineBreakData) -> f32 {
        // One that white space hangs from ends with that.
        let may = line.reason == BreakReason::Regular && line.metrics.hanging_advance == 0.0;
        let end = may.then(|| self.at(end)).flatten();
        end.and_then(|end| end.hyphen).unwrap_or(0.0)
    }

    /// The byte `line` ends at, `line_start` with text `before` wide in front of it: the end its
    /// width comes nearest to, where no hard break says it.
    fn end_of(&self, line_start: LineStart, before: f64, line: &LineBreakData) -> usize {
        if let Some(&end) = self.corrected.get(&line_start) {
            return end;
        }
        let first = self
            .ends
            .partition_point(|end| end.byte <= line_start.start);
        let rest = &self.ends[first..];
        let last = self.ends.last().map_or(0, |end| end.byte);
        let ends_there = |end: &&ClusterEnd| match line.reason {
            BreakReason::Regular => end.is_place,
            _ => true,
        };
        let end = match line.reason {
            BreakReason::None => None,
            BreakReason::Explicit => rest.iter().find(|end| end.is_hard_break),
            BreakReason::Regular | BreakReason::Emergency => {
                let reach = before + f64::from(line.metrics.advance);
                let off = |end: &ClusterEnd| (end.sum - reach).abs();
                if self.steps_back {
                    // The sums are in no order.
                    let line = rest.iter().position(|end| end.is_hard_break);
                    let of_line = rest[..line.unwrap_or(rest.len())].iter().rev();
                    let near = of_line.filter(ends_there);
                    let nearest = near.min_by(|a, b| off(a).total_cmp(&off(b)));
                    return nearest.map_or(last, |end| end.byte);
                }
                let (short, long) = rest.split_at(rest.partition_point(|end| end.sum < reach));
                let short = short.iter().rfind(ends_there);
                // Of the places at one width the breaker takes the last.
                let long = long.iter().find(ends_there).map(|first| {
                    let level = long.iter().take_while(|end| end.sum <= first.sum);
                    level.filter(ends_there).last().unwrap_or(first)
                });
                match (short, long) {
                    (Some(short), Some(long)) if off(short) < off(long) => Some(short),
                    (short, long) => long.or(short),
                }
            }
        };
        end.map_or(last, |end| end.byte)
    }
}

/// The narrowest width of the text `of`, laid out as `layout`, whose narrowest and widest are `widths`
/// with nothing drawn at a soft hyphen. The layout of a text that shows one is left with no line
/// wrapped.
pub(in crate::parley_text) fn narrowest_with_hyphens(
    layout: &mut Layout<NoBrush>,
    of: Hyphenated<'_>,
    indent: Indent,
    (narrowest, widest): (f32, f32),
) -> f32 {
    if !of.may_show_one() {
        return narrowest;
    }
    let (mut word, mut with_hyphens) = (0.0, narrowest);
    let mut before = After::Nothing;
    for end in ClusterEnds::of(layout, of).ends {
        word += end.advance;
        if end.is_place {
            // Added up as the breaker does, so that a box as wide has room for the line.
            let indent = indent.of_line(before);
            let with_hyphen = |hyphen| box_for(word + hyphen, indent);
            with_hyphens = with_hyphens.max(end.hyphen.map_or(0.0, with_hyphen));
            word = 0.0;
            before = if end.is_hard_break {
                After::HardBreak
            } else {
                After::WrappedLine
            };
        }
    }
    with_hyphens.min(widest.max(narrowest))
}

impl ParagraphLayout {
    /// Whether a kept line ends with a hyphen, which its layout does not hold. Counted lines end
    /// with none.
    pub(super) fn ends_with_a_hyphen(&self) -> bool {
        let (of, layout) = (self.shaping.hyphenated(), self.shaping.layout());
        layout
            .into_iter()
            .flat_map(Layout::lines)
            .take(self.kept())
            .any(|line| Hyphen::ending(&line, of).is_some())
    }

    /// How wide what is seen of `line`, a line of the text `of`, is: the white space it ends with left
    /// out, and its hyphen included. Lines of `justified` text are as wide as they are stretched.
    pub(super) fn visible_line_width(
        line: &Line<'_, NoBrush>,
        of: Hyphenated<'_>,
        justified: bool,
    ) -> f32 {
        let metrics = line.metrics();
        let advance = if justified && is_wrapped(line.break_reason()) {
            let runs = line.runs();
            runs.map(|run| run.clusters().map(|cluster| cluster.advance()).sum::<f32>())
                .sum()
        } else {
            // Clusters added up again round otherwise.
            metrics.advance
        };
        let hyphen = Hyphen::ending(line, of).map_or(0.0, |hyphen| hyphen.advance);
        advance - metrics.hanging_advance + hyphen
    }
}
