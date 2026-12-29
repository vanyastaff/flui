//! The hyphen a line ends with where it is broken at a soft hyphen (U+00AD).
//!
//! Parley takes the break and draws nothing there: the character is a glyph with no advance. The
//! line shows the hyphen of the face that glyph is in in its place, and is as wide as with it, so
//! a break whose hyphen leaves the box is not taken.

use parley::layout::{BreakReason, LineBreakData, YieldData};
use parley::{Alignment, AlignmentOptions, Cluster, Layout, Line, Run};
use smallvec::SmallVec;

use super::breaking::longest_line;
use super::display::{FaceTraits, synthesis_of};
use super::{ParagraphLayout, Unpainted};
use crate::text_boundaries::line_segmenter;

pub(in crate::parley_text) const SOFT_HYPHEN: char = '\u{ad}';

/// The hyphen that stands for a soft one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::parley_text) struct Hyphen {
    /// The byte of the soft hyphen in the text.
    pub(in crate::parley_text) at: usize,
    pub(in crate::parley_text) glyph: u16,
    pub(in crate::parley_text) advance: f32,
}

impl Hyphen {
    /// The hyphen `line`, a line of `text`, ends with; `None` where it ends otherwise, or its face
    /// has no hyphen.
    pub(in crate::parley_text) fn ending(line: &Line<'_, Unpainted>, text: &str) -> Option<Self> {
        if line.break_reason() != BreakReason::Regular {
            return None;
        }
        let shown = text.get(line.text_range())?;
        if !shown.ends_with(SOFT_HYPHEN) {
            return None;
        }
        let at = line.text_range().end - SOFT_HYPHEN.len_utf8();
        line.runs()
            .find(|run| run.text_range().contains(&at))?
            .clusters()
            .find(|cluster| cluster.text_range().start == at)
            .and_then(|cluster| Self::of(&cluster, text))
    }

    /// The hyphen `cluster` of `text` shows where a line ends with it; `None` for one that is no
    /// soft hyphen.
    fn of(cluster: &Cluster<'_, Unpainted>, text: &str) -> Option<Self> {
        if !is_soft_hyphen(cluster, text) {
            return None;
        }
        let (glyph, advance) = hyphen_of(&cluster.run())?;
        let at = cluster.text_range().start;
        Some(Self { at, glyph, advance })
    }
}

/// Whether `cluster` of `text` is a soft hyphen alone, with a glyph for the hyphen to stand in for.
fn is_soft_hyphen(cluster: &Cluster<'_, Unpainted>, text: &str) -> bool {
    let mut characters = text
        .get(cluster.text_range())
        .into_iter()
        .flat_map(str::chars);
    characters.next() == Some(SOFT_HYPHEN)
        && characters.next().is_none()
        && cluster.glyphs().count() == 1
}

/// The hyphen of the face `run` is in and how wide it is there: U+2010, or the hyphen-minus
/// where the face has none.
fn hyphen_of(run: &Run<'_, Unpainted>) -> Option<(u16, f32)> {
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

/// Breaks `layout`, a layout of `text` broken in a box `width` wide with no room kept for a hyphen,
/// so that each of its first `above` lines fits with the hyphen it ends with: a line whose hyphen
/// leaves the box ends at the place before. Lines `aligned` in a box stand in it with their
/// hyphens. Answers whether a hyphen ends a line, or did before.
pub(super) fn fit_hyphens(
    layout: &mut Layout<Unpainted>,
    text: &str,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
) -> bool {
    let (mut hyphenated, mut leaves) = (false, false);
    for line in layout.lines().take(above) {
        if let Some(hyphen) = Hyphen::ending(&line, text) {
            hyphenated = true;
            leaves |= line.metrics().advance + hyphen.advance > width;
        }
    }
    if leaves || (hyphenated && aligned.is_some()) {
        let mut ends = ClusterEnds::of(layout, text);
        while !ends.place(layout, width, above, aligned) {}
    }
    hyphenated
}

/// Where the lines of a text may end, by which a line is told from its width alone: Parley says
/// how wide the line it broke is, and which text it holds once all of them are broken.
struct ClusterEnds {
    ends: Vec<ClusterEnd>,
    /// The ends the widths told wrong: of a line, by the cluster it starts at and the width it was
    /// broken in, the clusters before its end.
    corrected: Vec<((usize, u32), usize)>,
}

/// The end of a cluster, in the order of the text.
struct ClusterEnd {
    byte: usize,
    advance: f32,
    /// How wide the text to it is on one line.
    sum: f64,
    /// Whether a line may end there and keep its words whole.
    is_place: bool,
    /// How wide the hyphen is that a line ends with there.
    hyphen: Option<f32>,
}

impl ClusterEnds {
    fn of(layout: &Layout<Unpainted>, text: &str) -> Self {
        let mut places = line_segmenter().segment_str(text).peekable();
        let mut ends = Vec::with_capacity(text.len());
        let mut sum = 0.0;
        for line in layout.lines() {
            let mut runs: SmallVec<[Run<'_, Unpainted>; 4]> = line.runs().collect();
            runs.sort_by_key(|run| run.text_range().start);
            for run in runs {
                // The hyphen of a face is looked up once for the run.
                let mut of_run = None;
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    sum += f64::from(cluster.advance());
                    while places.next_if(|&place| place < range.end).is_some() {}
                    let is_place = places.peek() == Some(&range.end);
                    let is_soft = is_place && is_soft_hyphen(&cluster, text);
                    let hyphen = is_soft
                        .then(|| *of_run.get_or_insert_with(|| hyphen_of(&run)))
                        .flatten();
                    ends.push(ClusterEnd {
                        byte: range.end,
                        advance: cluster.advance(),
                        sum,
                        is_place,
                        hyphen: hyphen.map(|(_, advance)| advance),
                    });
                }
            }
        }
        Self {
            ends,
            corrected: Vec::new(),
        }
    }

    /// Breaks `layout` with each line in the box beside its hyphen; `false`, with one more end
    /// [corrected](Self::corrected), where a line did not end where its width told.
    fn place(
        &mut self,
        layout: &mut Layout<Unpainted>,
        width: f32,
        above: usize,
        aligned: Option<(Alignment, f32)>,
    ) -> bool {
        if let Some((alignment, _)) = aligned {
            layout.set_alignment(alignment, AlignmentOptions::default());
        }
        let mut told: Vec<ToldLine> = Vec::new();
        let mut breaker = layout.break_lines();
        let mut start = 0;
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
                let end = self.end_of(start, &line, most);
                let hyphen = self.hyphen_at(end, line.reason);
                let advance = line.metrics.advance;
                // A line that is as wide shaped again at its new end has no place before.
                if advance + hyphen <= width || hyphen == 0.0 || advance >= reach {
                    break Some((end, hyphen));
                }
                if !breaker.revert() {
                    break Some((end, hyphen));
                }
                reach = advance;
                most = advance.next_down();
            };
            let Some((end, hyphen)) = line else {
                break;
            };
            // Confines Parley's public line-width escape hatch to allocation alignment.
            if let Some((_, box_width)) = aligned {
                breaker.set_prior_line_width(box_width - hyphen);
            }
            told.push(ToldLine { start, most, end });
            start = end;
        }
        breaker.finish();
        let wrong = told.iter().zip(layout.lines()).find_map(|(told, line)| {
            let byte = line.text_range().end;
            let is_told = told.end.checked_sub(1).and_then(|last| self.ends.get(last));
            (is_told.is_some_and(|end| end.byte != byte)).then_some((told, byte))
        });
        let Some((line, byte)) = wrong else {
            return true;
        };
        let end = self.ends.partition_point(|end| end.byte < byte) + 1;
        self.corrected
            .push(((line.start, line.most.to_bits()), end));
        false
    }

    /// How wide the hyphen of a line is that ends for `reason` with the first `end` clusters.
    fn hyphen_at(&self, end: usize, reason: BreakReason) -> f32 {
        let last = end.checked_sub(1).and_then(|last| self.ends.get(last));
        last.filter(|_| reason == BreakReason::Regular)
            .and_then(|end| end.hyphen)
            .unwrap_or(0.0)
    }

    /// How many clusters stand before the end of `line`, which starts after `start` of them and was
    /// broken `most` wide: up to the end its width comes nearest to.
    fn end_of(&self, start: usize, line: &LineBreakData, most: f32) -> usize {
        if line.reason == BreakReason::None {
            return self.ends.len();
        }
        let known = (start, most.to_bits());
        if let Some((_, end)) = self.corrected.iter().rev().find(|(line, _)| *line == known) {
            return *end;
        }
        let before = start.checked_sub(1).map_or(0.0, |last| self.ends[last].sum);
        let reach = before + f64::from(line.metrics.advance);
        let rest = &self.ends[start.min(self.ends.len())..];
        let near = rest.partition_point(|end| end.sum < reach);
        let may_end = |end: &ClusterEnd| end.is_place || line.reason == BreakReason::Emergency;
        let after = rest[near..].iter().position(may_end).map(|at| near + at);
        let earlier = rest[..near].iter().rposition(may_end);
        let off = |at: &usize| (rest[*at].sum - reach).abs();
        // Of the places at one width the breaker takes the last.
        let after = after.map(|at| {
            let level = |end: &&ClusterEnd| end.sum == rest[at].sum;
            let level = rest[at..].iter().take_while(level).count();
            at + rest[at..at + level].iter().rposition(may_end).unwrap_or(0)
        });
        let nearest = match (earlier, after) {
            (Some(earlier), Some(after)) if off(&earlier) < off(&after) => earlier,
            (earlier, after) => after.or(earlier).unwrap_or(0),
        };
        start + nearest + 1
    }
}

/// A line as its width told it.
struct ToldLine {
    /// How many clusters stand before it,
    start: usize,
    /// and before its end.
    end: usize,
    /// The width it was broken in.
    most: f32,
}

/// The narrowest width of `text`, laid out as `layout`, whose narrowest and widest are `widths`
/// with nothing drawn at a soft hyphen.
pub(in crate::parley_text) fn narrowest_with_hyphens(
    layout: &Layout<Unpainted>,
    text: &str,
    (narrowest, widest): (f32, f32),
) -> f32 {
    if !text.contains(SOFT_HYPHEN) {
        return narrowest;
    }
    let (mut word, mut with_hyphens) = (0.0, narrowest);
    for end in ClusterEnds::of(layout, text).ends {
        word += end.advance;
        if end.is_place {
            // Added up as the breaker does, so that a box as wide has room for the line.
            with_hyphens = with_hyphens.max(end.hyphen.map_or(0.0, |hyphen| word + hyphen));
            word = 0.0;
        }
    }
    with_hyphens.min(widest.max(narrowest))
}

impl ParagraphLayout {
    /// Whether a kept line ends with a hyphen, which its layout does not hold. Counted lines end
    /// with none.
    pub(super) fn ends_with_a_hyphen(&self) -> bool {
        let (text, layout) = (&self.shaping.text, self.shaping.layout());
        layout
            .into_iter()
            .flat_map(Layout::lines)
            .take(self.kept())
            .any(|line| Hyphen::ending(&line, text).is_some())
    }

    /// How wide what is seen of `line`, a line of `text`, is: the white space it ends with left
    /// out, and its hyphen included.
    pub(super) fn visible_line_width(line: &Line<'_, Unpainted>, text: &str) -> f32 {
        let advance: f32 = line
            .runs()
            .map(|run| run.clusters().map(|cluster| cluster.advance()).sum::<f32>())
            .sum();
        let hyphen = Hyphen::ending(line, text).map_or(0.0, |hyphen| hyphen.advance);
        advance - line.metrics().hanging_advance + hyphen
    }
}
