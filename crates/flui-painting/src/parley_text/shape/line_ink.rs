//! What the glyphs of the kept lines ink inside a band along one of them, for a decoration that
//! leaves their tails free (ADR-0552 §2).

use parley::{FontData, Glyph};
use smallvec::SmallVec;

use super::display::{FaceTraits, GlyphPlacement, PlacedGlyphs, synthesis_of};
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
    /// Tells `found` how far left and right each glyph inks inside each of `bands`, which are in the
    /// order of their lines, and those of one line in the order they come from its left: neither
    /// end of one is left of the same end of the one before. A span is told by the band's index,
    /// in the paragraph's coordinates, neither
    /// sorted nor cut to the band's ends. A glyph is left out where `skips` says so of the
    /// first character of its cluster.
    pub(crate) fn ink_within(
        &self,
        bands: &[LineBand],
        skips: impl Fn(char) -> bool,
        mut found: impl FnMut(usize, [f64; 2]),
    ) {
        let mut left = bands.iter().enumerate().peekable();
        let mut face = None;
        for (index, shown) in self.shown_lines().enumerate() {
            let mut on_line: SmallVec<[(usize, &LineBand); 4]> = SmallVec::new();
            while let Some(band) = left.next_if(|(_, band)| band.line == index) {
                on_line.push(band);
            }
            if !on_line.is_empty() {
                self.runs_of_line(&shown, &skips, |run, baseline, glyphs| {
                    let Some(spans) = SetFace::of(&mut face, run) else {
                        return;
                    };
                    let reach = f64::from(run.font_size()) * REACH;
                    for (glyph, across) in glyphs {
                        let pen = f64::from(glyph.x + across);
                        let lower = f64::from(glyph.y - baseline);
                        let near = on_line.partition_point(|(_, band)| band.right + reach < pen);
                        for &(index, band) in &on_line[near..] {
                            if pen < band.left - reach {
                                break;
                            }
                            // The outline is y up, from the glyph's own baseline.
                            let (low, high) =
                                (narrow(lower - band.bottom), narrow(lower - band.top));
                            if let Some(ink) = spans.within(glyph.id, low, high) {
                                found(index, ink.map(|x| pen + f64::from(x)));
                            }
                        }
                    }
                });
            }
            if left.peek().is_none() {
                return;
            }
        }
    }

    /// Hands `each` the runs `shown` shows, the ellipsis's among them, with the baseline of the line
    /// they were set on, which a run may stand off (ADR-0580), their glyphs and how
    /// far each is moved from where the run has it, but for those of a cluster `skips` says so of.
    fn runs_of_line<'l>(
        &'l self,
        shown: &ShownLine<'l>,
        skips: &impl Fn(char) -> bool,
        mut each: impl FnMut(&KeptRun<'l>, f32, &mut dyn Iterator<Item = (Glyph, f32)>),
    ) {
        let starts_with = |byte: usize| self.shaping.text.get(byte..)?.chars().next();
        let place = |byte: usize, across: f32| {
            (!starts_with(byte).is_some_and(skips)).then_some(GlyphPlacement {
                across,
                fill: None,
                hyphen: None,
            })
        };
        let mut placements: PlacedGlyphs = SmallVec::new();
        let across = shown.start - shown.line.origin().0;
        let ellipsis_at = shown.place_glyphs(across, place, &mut placements);
        let mut placements = placements.as_slice();
        for run in shown.line.glyph_runs() {
            let (of_run, rest) = placements.split_at(run.glyph_count());
            placements = rest;
            let glyphs = run.positioned_glyphs().zip(of_run);
            let baseline = run.baseline();
            each(
                &run,
                shown.line.origin().1,
                &mut glyphs.flat_map(|(glyph, placement)| {
                    let placements = placement.iter();
                    placements.flat_map(move |placement| placement.shown(glyph, baseline))
                }),
            );
        }
        let ellipsis = self.cutting.as_deref().map(|cutting| &cutting.ellipsis);
        if let (Some(ellipsis), Some(at)) = (ellipsis, ellipsis_at)
            && let Some(line) = ellipsis.lines().next()
        {
            let (start, baseline) = line.origin();
            let across = at - start;
            for run in line.glyph_runs() {
                each(
                    &run,
                    baseline,
                    &mut run.positioned_glyphs().map(|glyph| (glyph, across)),
                );
            }
        }
    }
}

/// The face, size and style the last run met is set in, and the outlines read of it: the lines of
/// a text are mostly set in one, and a letter is met many times.
struct SetFace<'l> {
    font: &'l FontData,
    size: f32,
    weight: f32,
    synthesis: parley::fontique::Synthesis,
    /// `None` for a face that cannot be read.
    spans: Option<OutlineSpans<'l>>,
}

impl<'l> SetFace<'l> {
    /// The outlines `run` is set in, those of `last` where it is set alike.
    fn of<'s>(last: &'s mut Option<Self>, run: &KeptRun<'l>) -> Option<&'s mut OutlineSpans<'l>> {
        let (font, size, weight) = (run.font(), run.font_size(), run.weight());
        let synthesis = run.synthesis();
        let alike = |set: &Self| {
            let same_face = set.font.data.id() == font.data.id() && set.font.index == font.index;
            same_face
                && set.size.to_bits() == size.to_bits()
                && set.weight.to_bits() == weight.to_bits()
                && set.synthesis == synthesis
                && set
                    .spans
                    .as_ref()
                    .is_none_or(|set| set.stands_at(run.coords()))
        };
        if !last.as_ref().is_some_and(alike) {
            let face = skrifa::FontRef::from_index(font.data.data(), font.index).ok();
            let spans = face.map(|face| {
                let synthesis = synthesis_of(&synthesis, weight, &FaceTraits::of(font));
                OutlineSpans::of(&face, size, run.coords(), synthesis)
            });
            *last = Some(Self {
                font,
                size,
                weight,
                synthesis,
                spans,
            });
        }
        last.as_mut()?.spans.as_mut()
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
