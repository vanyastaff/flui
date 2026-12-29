//! The hyphen a line ends with where it is broken at a soft hyphen (U+00AD).
//!
//! Parley takes the break and draws nothing there: the character is a glyph with no advance. The
//! line shows the hyphen of the face that glyph is in in its place, and is as wide as with it, so
//! a break whose hyphen leaves the box is not taken.

use std::ops::Range;

use parley::layout::BreakReason;
use parley::{Alignment, Cluster, Layout, Line, Run};
use smallvec::SmallVec;

use super::breaking::{NarrowedLine, break_narrowed};
use super::display::{FaceTraits, synthesis_of};
use super::{ParagraphLayout, Unpainted};
use crate::parley_text::line_ends::in_text_order;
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
            .find_map(|cluster| Self::of(&cluster, at))
    }

    /// The hyphen `cluster` shows where it is the soft one at byte `at` of the text.
    fn of(cluster: &Cluster<'_, Unpainted>, at: usize) -> Option<Self> {
        if cluster.text_range() != (at..at + SOFT_HYPHEN.len_utf8())
            || cluster.glyphs().count() != 1
        {
            return None;
        }
        let (glyph, advance) = hyphen_of(&cluster.run())?;
        Some(Self { at, glyph, advance })
    }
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

/// Breaks again, in a box `width` wide, those of the first `above` lines of `layout`, a layout of
/// `text` broken there, whose hyphen leaves the box: such a line ends at the place before. Lines
/// `aligned` in a box stand in it with their hyphens. Answers whether a hyphen ends a
/// line, or ended one before.
pub(super) fn fit_hyphens(
    layout: &mut Layout<Unpainted>,
    text: &str,
    width: f32,
    above: usize,
    aligned: Option<(Alignment, f32)>,
) -> bool {
    let mut narrowed: Vec<NarrowedLine> = Vec::new();
    let mut settled = 0;
    // Each turn ends a line before the one it had or settles it, so the lines are gone through once.
    while let Some((index, reach)) = first_past(layout, text, width, settled..above) {
        match narrowed.last_mut() {
            Some(last) if last.index == index => {
                // Shaped again at its new end, the line is as wide as it was.
                if reach >= last.reach {
                    settled = index + 1;
                    continue;
                }
                last.reach = reach;
            }
            _ => narrowed.push(NarrowedLine { index, reach }),
        }
        settled = index;
        break_narrowed(layout, width, above, aligned, &narrowed, &[]);
    }
    let hyphens: SmallVec<[(usize, f32); 8]> = layout
        .lines()
        .take(above)
        .enumerate()
        .filter_map(|(index, line)| Some((index, Hyphen::ending(&line, text)?.advance)))
        .collect();
    if aligned.is_some() && !hyphens.is_empty() {
        break_narrowed(layout, width, above, aligned, &narrowed, &hyphens);
    }
    !(narrowed.is_empty() && hyphens.is_empty())
}

/// The first of `lines` whose hyphen ends past a box `width` wide, and how wide it is without.
fn first_past(
    layout: &Layout<Unpainted>,
    text: &str,
    width: f32,
    lines: Range<usize>,
) -> Option<(usize, f32)> {
    let count = lines.len();
    layout
        .lines()
        .enumerate()
        .skip(lines.start)
        .take(count)
        .find_map(|(index, line)| {
            let reach = line.metrics().advance;
            let hyphen = Hyphen::ending(&line, text)?;
            (reach + hyphen.advance > width).then_some((index, reach))
        })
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
    let mut ends = line_segmenter().segment_str(text).peekable();
    let (mut word, mut with_hyphens) = (0.0, narrowest);
    for line in layout.lines() {
        for cluster in in_text_order(&line) {
            let range = cluster.text_range();
            while ends.next_if(|&end| end <= range.start).is_some() {
                word = 0.0;
            }
            word += cluster.advance();
            if ends.peek() == Some(&range.end)
                && let Some(hyphen) = Hyphen::of(&cluster, range.start)
                && text[range].starts_with(SOFT_HYPHEN)
            {
                with_hyphens = with_hyphens.max(word + hyphen.advance);
            }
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
