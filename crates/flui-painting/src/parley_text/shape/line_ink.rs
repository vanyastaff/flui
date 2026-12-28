//! What the glyphs of the kept lines ink inside a band along one of them, for a decoration that
//! leaves their tails free (ADR-0552 §2).

use smallvec::SmallVec;

use super::display::{FaceTraits, LABEL_GLYPHS, Placed, synthesis_of};
use super::kept_line::KeptRun;
use super::{ParagraphLayout, ShownLine};
use crate::glyphs::OutlineSpans;

/// How many em from its pen a glyph is looked for in a band. What reaches further is drawn over.
const REACH: f64 = 4.0;

/// A band along a line of the paragraph.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LineBand {
    /// Which of the kept lines.
    pub(crate) line: usize,
    /// Its left and right end, in the paragraph's coordinates.
    pub(crate) left: f64,
    pub(crate) right: f64,
    /// Its top and bottom edge from the baseline of the line, y down.
    pub(crate) top: f64,
    pub(crate) bottom: f64,
}

impl ParagraphLayout {
    /// Tells `found` how far left and right each glyph inks inside each of `bands`, which are in
    /// the order of their lines: by the band's index, in the paragraph's coordinates, neither
    /// sorted nor cut to the band's ends. A glyph is left out where `skips` says so of the
    /// first character of its cluster.
    pub(crate) fn ink_within(
        &self,
        bands: &[LineBand],
        skips: impl Fn(char) -> bool,
        mut found: impl FnMut(usize, [f64; 2]),
    ) {
        let mut left = bands.iter().enumerate().peekable();
        for (index, shown) in self.shown_lines().enumerate() {
            let mut on_line: SmallVec<[(usize, &LineBand); 4]> = SmallVec::new();
            while let Some(band) = left.next_if(|(_, band)| band.line == index) {
                on_line.push(band);
            }
            if !on_line.is_empty() {
                self.ink_of_line(&shown, &on_line, &skips, &mut found);
            }
            if left.peek().is_none() {
                return;
            }
        }
    }

    fn ink_of_line(
        &self,
        shown: &ShownLine<'_>,
        bands: &[(usize, &LineBand)],
        skips: &impl Fn(char) -> bool,
        found: &mut impl FnMut(usize, [f64; 2]),
    ) {
        let starts_with = |byte: usize| self.shaping.text.get(byte..)?.chars().next();
        let place = |byte: usize, across: f32| {
            (!starts_with(byte).is_some_and(skips)).then_some(Placed { across, fill: None })
        };
        let mut placed: SmallVec<[Option<Placed>; LABEL_GLYPHS]> = SmallVec::new();
        let across = shown.start - shown.line.origin().0;
        let ellipsis_at = shown.place_glyphs(across, place, &mut placed);
        let mut taken = 0;
        for run in shown.line.glyph_runs() {
            let count = run.glyph_count();
            let placed = &placed[taken..taken + count];
            taken += count;
            ink_of_run(
                &run,
                placed.iter().map(|to| Some(to.as_ref()?.across)),
                bands,
                found,
            );
        }
        let ellipsis = self.cutting.as_deref().map(|cutting| &cutting.ellipsis);
        if let (Some(ellipsis), Some(at)) = (ellipsis, ellipsis_at)
            && let Some(line) = ellipsis.lines().next()
        {
            let across = at - line.origin().0;
            for run in line.glyph_runs() {
                ink_of_run(&run, std::iter::repeat(Some(across)), bands, found);
            }
        }
    }
}

/// Tells `found` what the glyphs of `run` ink in `bands`, each moved as `across` says and left out
/// where it says nothing.
fn ink_of_run(
    run: &KeptRun<'_>,
    across: impl Iterator<Item = Option<f32>>,
    bands: &[(usize, &LineBand)],
    found: &mut impl FnMut(usize, [f64; 2]),
) {
    let font = run.font();
    let Ok(face) = skrifa::FontRef::from_index(font.data.data(), font.index) else {
        return;
    };
    let size = run.font_size();
    let synthesis = synthesis_of(&run.synthesis(), run.weight(), &FaceTraits::of(font));
    let mut spans = OutlineSpans::of(&face, size, run.coords(), synthesis);
    let reach = f64::from(size) * REACH;
    for (glyph, across) in run.positioned_glyphs().zip(across) {
        let (Some(across), Ok(id)) = (across, u16::try_from(glyph.id)) else {
            continue;
        };
        let pen = f64::from(glyph.x + across);
        let lower = f64::from(glyph.y - run.baseline());
        for &(index, band) in bands {
            if pen < band.left - reach || pen > band.right + reach {
                continue;
            }
            // The outline is y up, from the glyph's own baseline.
            let (low, high) = (narrow(lower - band.bottom), narrow(lower - band.top));
            if let Some(ink) = spans.within(id, low, high) {
                found(index, ink.map(|x| pen + f64::from(x)));
            }
        }
    }
}

/// `height` as a font's outline has it.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a height in logical pixels, which an outline has in `f32`"
)]
fn narrow(height: f64) -> f32 {
    height as f32
}
