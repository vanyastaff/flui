//! A shaped paragraph set along a line that bends (ADR-0626).

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use skrifa::instance::{LocationRef, NormalizedCoord, Size as FontSize};
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};
use smallvec::SmallVec;

use super::display::ink_around_a_pen;
use crate::display_list::{
    GlyphTurn, GlyphTurns, INLINE_COORDS, InkBox, ShapedParagraph, ShapedRun,
};

/// A letter with what stands on it, as one is seen: they are placed and turned as one.
#[derive(Clone, Copy)]
struct Letter {
    left: f64,
    width: f64,
}

impl Letter {
    fn middle(self) -> f64 {
        self.left + self.width / 2.0
    }
}

/// A line by the way along it.
struct Way<'a> {
    points: &'a [Point<f64>],
    /// How far along each point is.
    at: SmallVec<[f64; 32]>,
}

impl<'a> Way<'a> {
    /// `None` for a line of no length, or one with a point that is not finite.
    fn of(points: &'a [Point<f64>]) -> Option<Self> {
        let mut far = 0.0;
        let mut last = *points.first()?;
        let at = points.iter().map(|point| {
            far += (point.x - last.x).hypot(point.y - last.y);
            last = *point;
            far
        });
        let at = at.collect();
        (far > 0.0 && far.is_finite()).then_some(Self { points, at })
    }

    fn length(&self) -> f64 {
        self.at.last().copied().unwrap_or(0.0)
    }

    /// The place `far` along, which is held to the line.
    fn place(&self, far: f64) -> Point<f64> {
        let far = far.clamp(0.0, self.length());
        let next = self.at.partition_point(|&at| at < far).max(1);
        let (from, to) = (self.points[next - 1], self.points[next]);
        let (start, end) = (self.at[next - 1], self.at[next]);
        let share = if end > start {
            (far - start) / (end - start)
        } else {
            0.0
        };
        Point::new(
            share.mul_add(to.x - from.x, from.x),
            share.mul_add(to.y - from.y, from.y),
        )
    }

    /// Which way the line goes under what is `width` wide with its middle `far` along: from where it
    /// begins to where it ends, so that a small kink turns a letter a little and not at once.
    fn heading(&self, far: f64, width: f64) -> GlyphTurn {
        let half = (width / 2.0).max(self.length() * 1e-6);
        let (from, to) = (self.place(far - half), self.place(far + half));
        GlyphTurn::toward(to.x - from.x, to.y - from.y)
    }
}

/// The class of a mark in the table of what glyphs are (`GDEF`).
const MARK: u32 = 3;

/// What each glyph of `run` is a part of, in their order. A mark, or a glyph without a width of its own,
/// belongs to the letter its ink is over or nearest to: its pen may stand past the letter's end.
fn letters_of(run: &ShapedRun<'_>, letters: &mut SmallVec<[Letter; 32]>) -> Option<()> {
    let bytes = (**run.face().blob().bytes()).as_ref();
    let font = FontRef::from_index(bytes, run.face().key().index).ok()?;
    let coords: SmallVec<[NormalizedCoord; INLINE_COORDS]> = (run.coords().iter())
        .map(|&coord| NormalizedCoord::from_bits(coord))
        .collect();
    let metrics = font.glyph_metrics(FontSize::new(run.font_size()), LocationRef::new(&coords));
    // The shaper takes the width a face gives a mark away, so that of the face is not asked for.
    let classes = (font.gdef().ok()).and_then(|gdef| gdef.glyph_class_def()?.ok());
    let is_mark = |id: u16| (classes.as_ref()).is_some_and(|it| it.get(GlyphId::from(id)) == MARK);
    letters.clear();
    letters.extend(run.glyphs().iter().map(|glyph| {
        let id = GlyphId::from(glyph.id);
        let width = if is_mark(glyph.id) {
            0.0
        } else {
            f64::from(metrics.advance_width(id).unwrap_or(0.0)).max(0.0)
        };
        let inked = if width > 0.0 {
            None
        } else {
            metrics.bounds(id)
        };
        let middle = inked.map_or(0.0, |ink| f64::from(ink.x_min.midpoint(ink.x_max)));
        Letter {
            left: f64::from(glyph.x) + middle,
            width,
        }
    }));
    for at in 0..letters.len() {
        let mark = letters[at];
        if mark.width > 0.0 {
            continue;
        }
        let away = |letter: &Letter| (mark.left - letter.middle()).abs() - letter.width / 2.0;
        // Marks of marks: only what has a width is looked at, which no turn of this loop changes for
        // the ones it reads, since a mark takes the very place of a letter.
        let base = (letters.iter())
            .filter(|letter| letter.width > 0.0)
            .min_by(|a, b| away(a).total_cmp(&away(b)))
            .copied();
        if let Some(base) = base {
            letters[at] = base;
        }
    }
    Some(())
}

impl ShapedParagraph {
    /// The paragraph with each letter on `line` and turned as the line goes there, and where to draw
    /// it: the offset is in the space of the line, and the box of the paragraph is what its glyphs ink
    /// within. The left end of the paragraph stands `start` along the line, and `height`, down from
    /// its top, is what lies on it: the baseline, or the middle of [`Self::letters`].
    ///
    /// It is the paragraph as it was shaped, with its ligatures, marks and right-to-left words: a
    /// letter is turned with what stands on it. It reads the way the line goes, so for a word
    /// that would stand on its head the line is given the other way round.
    ///
    /// `None` where it is longer than what the line has from `start` on, where it has no glyph or is set
    /// along a line already, and where a number is not finite.
    #[must_use]
    pub fn along(
        &self,
        line: &[Point<f64>],
        start: f64,
        height: f64,
    ) -> Option<(Self, Offset<f64>)> {
        if self.is_along() {
            return None;
        }
        let way = Way::of(line)?;
        let mut placed = self.clone();
        let mut turns = Vec::with_capacity(self.glyphs.len());
        // Where each pen is, in the space of the line.
        let mut pens = Vec::with_capacity(self.glyphs.len());
        let mut letters = SmallVec::new();
        let mut ink: Option<Rect<f64>> = None;
        let mut has_bounds = self.ink.is_some();
        for run in self.runs() {
            letters_of(&run, &mut letters)?;
            let around = ink_around_a_pen(run.face(), run.font_size(), run.synthesis());
            has_bounds &= around.is_some();
            for (glyph, letter) in run.glyphs().iter().zip(&letters) {
                let (from, to) = (start + letter.left, start + letter.left + letter.width);
                // A hair past the end is a rounding of whoever measured the two.
                let spare = way.length() * 1e-6;
                if !(from >= -spare && to <= way.length() + spare) {
                    return None;
                }
                let far = start + letter.middle();
                let (on, turn) = (way.place(far), way.heading(far, letter.width));
                let beside = Offset::new(
                    f64::from(glyph.x) - letter.middle(),
                    f64::from(run.baseline()) + f64::from(glyph.dy) - height,
                );
                let pen = on + turn.turned(beside);
                if !(pen.x.is_finite() && pen.y.is_finite()) {
                    return None;
                }
                if let Some(around) = around {
                    let inked = turn.box_of(around).translate_offset(pen.into());
                    ink = Some(ink.map_or(inked, |ink| ink.union(&inked)));
                }
                pens.push(pen);
                turns.push(turn);
            }
        }
        let first = pens.first().copied()?;
        let ink = ink.filter(|_| has_bounds);
        let corner = ink.map_or(first, |ink| ink.min);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "counted from the corner of the word, as a shaped line is"
        )]
        for (glyph, pen) in placed.glyphs.iter_mut().zip(&pens) {
            glyph.x = (pen.x - corner.x) as f32;
            glyph.dy = (pen.y - corner.y) as f32;
        }
        for run in &mut placed.runs {
            run.baseline = 0.0;
            run.raised = 0.0;
        }
        let corner = Offset::from(corner);
        let inked = ink.map(|ink| ink.translate_offset(-corner));
        placed.size = inked.map_or(Size::ZERO, |ink| Size::new(ink.width(), ink.height()));
        placed.ink = inked.map(InkBox::around);
        placed.lead = 0.0;
        // Its runs are not told apart by rows any more.
        placed.reach = None;
        placed.turns = Some(Box::new(GlyphTurns(turns)));
        Some((placed, corner))
    }
}
