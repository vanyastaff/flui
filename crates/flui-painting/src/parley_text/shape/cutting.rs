//! What an ellipsis makes of a paragraph's lines (ADR-0503): how many of them its box keeps, and
//! which of their text the ellipsis stands for.
//!
//! The kept lines but the last are the ones the text has in its box. The last, and every line of
//! a text that does not wrap, runs to its hard break and is cut to the box ([`fit`]). A text whose
//! lines all run so far is never broken at a width: its lines are its shaping's, and only what is
//! hidden of them changes.

use std::num::NonZeroUsize;
use std::ops::Range;
use std::sync::Arc;

use parley::Layout;
use smallvec::SmallVec;

use super::line_boxes::{LineBox, LineBoxes};
use super::{Hyphenated, NoBrush, ParagraphSpec, break_above, trim_hard_breaks};
use crate::parley_text::cut::{Unit, fit, hard_lines, units_of};
use crate::parley_text::indent::{After, Indent, box_for};
use crate::parley_text::line_ends::{LineEnds, Lines, Rest, hangs, lines_reach};
use crate::parley_text::shape_cache::Shaping;
use crate::parley_text::stable_widths::{all_fit, steps_back_by};
use crate::typography::TextOverflow;

/// How far a text may stand past its box and be in it, in logical pixels: a box as
/// high as its parent worked out for three lines holds three.
pub(super) const PAST_THE_BOX: f64 = 0.01;

/// What cuts the lines of a paragraph, and how it does in the box the paragraph is laid out in.
#[derive(Clone)]
pub(in crate::parley_text) struct Cutting {
    overflow: TextOverflow,
    /// The greatest height of the box, where the paragraph [reads one](Self::reads_height).
    max_height: Option<f32>,
    reads_height: bool,
    /// How far the lines stand in.
    indent: Indent,
    /// `…` in the paragraph's own style.
    pub(super) ellipsis: Arc<Shaping>,
    pub(super) ellipsis_width: f32,
    /// The text's units, where all its lines end at hard breaks alone.
    units: Option<Arc<[Unit]>>,
    /// What makes its lines high, where they are not all as high as the root; `None` where they
    /// are.
    pub(super) boxes: Option<LineBoxes>,
    /// The kept lines that run to their hard breaks: the last ones.
    pub(super) lines: SmallVec<[CutLine; 1]>,
    /// How far back the clusters of a line move the pen at most, all of them together, where letters
    /// are set closer than they are wide.
    pub(super) back: f32,
}

/// The box of a line, and how far in it the line stands.
#[derive(Clone, Copy)]
struct Room {
    width: f32,
    indent: f32,
    /// What Parley adds the line up to, where a layout holds it.
    sum: Option<f32>,
}

/// A kept line that runs to its hard break, as its box shows it.
#[derive(Clone, Debug)]
pub(in crate::parley_text) struct CutLine {
    /// What an ellipsis stands for; `None` where the line is shown whole.
    pub(super) hidden_text: Option<HiddenText>,
    /// How far it stands in from its side.
    pub(super) indent: f32,
    /// How wide what is shown is, the ellipsis included.
    pub(super) shown: f32,
    /// How far the white space that ends the line hangs past it.
    pub(super) hang: f32,
    /// The box of what is shown, where the line is cut and its text has several.
    pub(super) line_box: Option<LineBox>,
}

/// The text an ellipsis stands for.
#[derive(Clone, Debug)]
pub(super) struct HiddenText {
    pub(super) bytes: Range<usize>,
    /// The first byte of the cluster whose place the ellipsis takes: the hidden one next to what
    /// is kept.
    pub(super) at: usize,
    /// The byte of the carriage return behind them, of the break that ends the line. It is no
    /// part of what the ellipsis stands for, and Parley sets it as wide as a space.
    pub(super) carriage_return: Option<usize>,
}

/// What the lines a box keeps say of the lines of a box of another height.
#[derive(Clone, Copy)]
pub(super) struct LinesInABox {
    /// They do not show all of the text.
    pub(super) truncated: bool,
    /// They are of about one length where they all fit, and may then be lower than the ones that
    /// tell whether they do.
    pub(super) balanced: bool,
    /// One of them is wider than the box: a letter does not wrap, and is cut in the last line a box may
    /// have.
    pub(super) too_wide: bool,
}

impl Cutting {
    /// What cuts `paragraph`, shaped as `shaped` with no line wrapped, beside `ellipsis`, which
    /// is `ellipsis_width` wide.
    pub(super) fn new(
        paragraph: &ParagraphSpec<'_>,
        shaped: &Shaping,
        ellipsis: Arc<Shaping>,
        ellipsis_width: f32,
    ) -> Self {
        let (layout, text) = (shaped.laid_out(), &shaped.text);
        let hard = paragraph.ends_lines_at_breaks_alone();
        Self {
            overflow: paragraph.overflow,
            max_height: None,
            reads_height: paragraph.reads_height(),
            indent: shaped.indent(),
            ellipsis,
            ellipsis_width,
            units: hard.then(|| {
                let mut units = Vec::with_capacity(text.len());
                for line in layout.lines() {
                    units_of(&line, text, &mut units);
                }
                units.into()
            }),
            boxes: LineBoxes::of(paragraph, layout, &shaped.spans),
            lines: SmallVec::new(),
            back: if hard {
                steps_back_by(layout.lines())
            } else {
                0.0
            },
        }
    }

    /// Whether every line ends at a hard break, so that the shaping's own lines are the paragraph's
    /// in every box.
    pub(super) fn is_hard(&self) -> bool {
        self.units.is_some()
    }

    /// Takes the greatest height of the next box, and whether that is another one.
    pub(super) fn set_height(&mut self, max_height: Option<f32>) -> bool {
        let max_height = max_height.filter(|height| self.reads_height && height.is_finite());
        let changed = max_height != self.max_height;
        self.max_height = max_height;
        changed
    }

    /// Takes the greatest height of the next box. Whether it keeps the lines the one before did:
    /// `height` tall together, and of which `lines` tells the rest.
    pub(super) fn move_to_height(
        &mut self,
        max_height: Option<f32>,
        layout: &Layout<NoBrush>,
        max_lines: Option<NonZeroUsize>,
        height: f32,
        lines: LinesInABox,
    ) -> bool {
        let before = self.line_limit(layout, max_lines);
        if !self.set_height(max_height) {
            return true;
        }
        // Neither of these wraps in the last line a box may have as it does in the ones above it: a line
        // wider than the box, and one that runs back into the box after it left it.
        let limited = lines.truncated || lines.too_wide || self.back > 0.0;
        if self.boxes.is_some() && (limited || lines.balanced) {
            false
        } else if limited {
            self.line_limit(layout, max_lines) == before
        } else {
            self.max_height
                .is_none_or(|most| f64::from(height) <= f64::from(most) + PAST_THE_BOX)
        }
    }

    /// Whether an ellipsis stands for some of the text.
    pub(super) fn hides(&self) -> bool {
        self.lines.iter().any(|line| line.hidden_text.is_some())
    }

    /// The bytes held beside the paragraph's own shaping.
    pub(in crate::parley_text) fn held_bytes(&self) -> usize {
        size_of::<Self>()
            + self.units.as_deref().map_or(0, size_of_val)
            + self.boxes.as_ref().map_or(0, LineBoxes::held_bytes)
    }

    /// The lines of `text`, laid out as `layout`, that a box `width` wide keeps, where all of them
    /// end at hard breaks alone; `None` for another text.
    pub(super) fn cut_hard_lines(
        &mut self,
        layout: &Layout<NoBrush>,
        text: &str,
        width: f32,
        max_lines: Option<NonZeroUsize>,
    ) -> Option<Lines> {
        let units = self.units.clone()?;
        let mut limit = self.line_limit(layout, max_lines);
        let mut lines = Lines::NONE;
        loop {
            self.lines.clear();
            let (mut at, mut hard) = (0, hard_lines(&units));
            for line in hard.by_ref().take(limit) {
                at += line.len();
                let end = units.get(at).map_or(text.len(), Unit::start);
                let below = lines.kept + 1 == limit && goes_on(text, end);
                let before = if lines.kept == 0 {
                    After::Nothing
                } else {
                    After::HardBreak
                };
                let room = Room {
                    width,
                    indent: self.indent.of_line(before),
                    sum: (layout.get(lines.kept)).map(|line| line.metrics().advance),
                };
                self.keep(line, text, end, room, below, &mut lines);
            }
            lines.total += usize::from(hard.next().is_some());
            let Some(fewer) = self.fewer(layout, lines.kept) else {
                return Some(lines);
            };
            limit = fewer;
            // As few are kept at the widths that cut the lines of every try as this one does.
            lines = Lines {
                fits: lines.fits,
                longer: lines.longer,
                ..Lines::NONE
            };
        }
    }

    /// Breaks `layout`, a layout of the text `of`, into the lines a box `width` wide keeps.
    pub(super) fn break_lines(
        &mut self,
        layout: &mut Layout<NoBrush>,
        of: Hyphenated<'_>,
        width: f32,
        max_lines: Option<NonZeroUsize>,
        justified: bool,
    ) -> Lines {
        let mut units = Vec::new();
        let mut limit = self.line_limit(layout, max_lines);
        loop {
            break_above(layout, of, width, limit - 1, None);
            let mut lines = Lines::NONE;
            self.lines.clear();
            // A text that ends before the last line it may have is shown whole.
            let above = layout.len().min(limit - 1);
            let reach = lines_reach(layout, of, above, width, justified);
            lines.reach = reach.width;
            lines.hang = layout
                .lines()
                .take(above)
                .map(|line| line.metrics().hanging_advance)
                .fold(0.0, f32::max);
            (lines.kept, lines.total) = (above, above);
            if let Some(line) = layout.get(above) {
                let end = line.text_range().end;
                units.clear();
                units_of(&line, of.text, &mut units);
                let below = above + 1 < layout.len() && goes_on(of.text, end);
                let room = Room {
                    width,
                    indent: line.metrics().indent,
                    sum: Some(line.metrics().advance),
                };
                self.keep(&units, of.text, end, room, below, &mut lines);
            }
            lines.total = layout.len();
            lines.fits = width;
            // A wider box changes nothing where every line ends hard, fits and is kept whole.
            let whole = !reach.of_box && lines.total == lines.kept && !self.hides();
            if !(whole && all_fit(layout, width)) {
                lines.longer = width;
            }
            let Some(fewer) = self.fewer(layout, lines.kept) else {
                self.back = steps_back_by(layout.lines().take(lines.kept));
                return lines;
            };
            limit = fewer;
        }
    }

    /// The lines of `text` a box `width` wide keeps, those above the last added up from `ends`;
    /// `None` where sums do not tell them.
    pub(super) fn count_lines(
        &mut self,
        ends: &LineEnds,
        layout: &Layout<NoBrush>,
        text: &str,
        width: f32,
        max_lines: Option<NonZeroUsize>,
    ) -> Option<Lines> {
        if self.boxes.is_some() {
            return None;
        }
        let limit = self.line_limit(layout, max_lines);
        let (mut lines, rest) = ends.lines_above(width, self.indent, limit - 1)?;
        // No cluster of such a text does.
        self.back = 0.0;
        self.lines.clear();
        if let Some(Rest { units, indent }) = rest {
            let line = hard_lines(units).next().unwrap_or(&[]);
            let end = units.get(line.len()).map_or(text.len(), Unit::start);
            self.keep(
                line,
                text,
                end,
                Room {
                    width,
                    indent,
                    sum: None,
                },
                goes_on(text, end),
                &mut lines,
            );
            lines.total += usize::from(line.last().is_some_and(Unit::is_break));
        }
        Some(lines)
    }

    /// Adds `line`, which ends at byte `end` of `text`, to the kept lines, cut to a box `width`
    /// wide; text `below` it that is left out is hidden with its end.
    fn keep(
        &mut self,
        line: &[Unit],
        text: &str,
        end: usize,
        room: Room,
        below: bool,
        lines: &mut Lines,
    ) {
        let Room { width, indent, sum } = room;
        let room = (width - indent).max(0.0);
        let fitted = fit(line, sum, room, self.ellipsis_width, self.overflow, below);
        // Of the line without its hard break.
        let length = line.len() - usize::from(line.last().is_some_and(Unit::is_break));
        let byte = |unit: usize| line.get(unit).map_or(end, Unit::start);
        let hidden_text = fitted.hidden.as_ref().map(|units| {
            let to = if below { text.len() } else { byte(units.end) };
            let to_break = before_carriage_return(text, to);
            HiddenText {
                bytes: byte(units.start)..to_break,
                at: byte(if units.start == 0 && units.end < length {
                    units.end - 1
                } else {
                    units.start
                }),
                carriage_return: (to_break < to).then_some(to_break),
            }
        });
        let line_box = fitted.hidden.and_then(|units| {
            let shown = [
                (&line[..units.start], byte(0)..byte(units.start)),
                (&line[units.end..length], byte(units.end)..byte(length)),
            ];
            Some(self.boxes.as_ref()?.around(shown))
        });
        lines.kept += 1;
        lines.total += 1;
        lines.reach = lines.reach.max(box_for(fitted.shown, indent));
        lines.hang = lines.hang.max(fitted.hang);
        lines.text_end = if below { text.len() } else { end };
        lines.fits = lines.fits.max(box_for(fitted.least, indent));
        lines.longer = lines.longer.min(box_for(fitted.more, indent));
        self.lines.push(CutLine {
            hidden_text,
            indent,
            shown: fitted.shown,
            hang: fitted.hang,
            line_box,
        });
    }

    /// How many lines are kept at most: as many as `max_lines` allows and, where all have the box
    /// of the first one of `layout`, as end within the height.
    fn line_limit(&self, layout: &Layout<NoBrush>, max_lines: Option<NonZeroUsize>) -> usize {
        let limit = max_lines.map_or(usize::MAX, NonZeroUsize::get);
        let line_height = layout.get(0).map_or(0.0, |line| line.metrics().line_height);
        match self.max_height {
            Some(height) if self.boxes.is_none() && line_height > 0.0 => {
                let within = (f64::from(height) + PAST_THE_BOX) / f64::from(line_height);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the whole lines a height holds; a negative one holds none"
                )]
                let within = within as usize;
                limit.min(within.max(1))
            }
            _ => limit,
        }
    }

    /// How many lines to try where the `count` kept ones end past the height; `None` where they
    /// do not, or where only one is left.
    ///
    /// The lines that end within it stay as they are, and the one after them may be lower once it
    /// is the last: what makes it high may be what its ellipsis hides.
    fn fewer(&self, layout: &Layout<NoBrush>, count: usize) -> Option<usize> {
        let (height, boxes) = (self.max_height?, self.boxes.as_ref()?);
        let height = f64::from(height) + PAST_THE_BOX;
        let (mut within, mut bottom) = (0, 0.0);
        for line in super::shown::standing(layout, count, &self.lines) {
            let below = bottom + f64::from(line.height);
            if below > height {
                break;
            }
            bottom = below;
            within += 1;
        }
        if within == count || count == 1 {
            return None;
        }
        let may_be_lower =
            within + 1 < count && bottom + f64::from(boxes.root().height()) <= height;
        Some(if may_be_lower {
            within + 1
        } else {
            within.max(1)
        })
    }

    /// Where the text of the kept `lines` ends for a reader: with it all where the ellipsis stands
    /// for the rest, or without the hard breaks after which lines were left out.
    pub(super) fn kept_text(&self, text: &str, lines: &Lines) -> usize {
        let hidden_text = self.lines.last().and_then(|line| line.hidden_text.as_ref());
        if lines.total > lines.kept
            && hidden_text.is_none_or(|hidden_text| hidden_text.bytes.end < text.len())
        {
            trim_hard_breaks(text, lines.text_end)
        } else {
            text.len()
        }
    }
}

/// Whether there is text a reader would miss after byte `end` of `text`: more than white space.
fn goes_on(text: &str, end: usize) -> bool {
    text.get(end..)
        .is_some_and(|below| below.chars().any(|c| !hangs(c)))
}

/// `end`, or the byte before the carriage return that breaks the line with a line feed there: no
/// caret stands between the two.
fn before_carriage_return(text: &str, end: usize) -> usize {
    match text.as_bytes().get(end.wrapping_sub(1)..=end) {
        Some(b"\r\n") => end - 1,
        _ => end,
    }
}
