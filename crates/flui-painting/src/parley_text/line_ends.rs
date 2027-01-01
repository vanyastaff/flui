//! The lines of a shaped paragraph at a width, found by addition.
//!
//! Where a line can end, and by how much each cluster moves the pen, does not
//! depend on the width the text is laid out at. [`LineEnds`] holds both, once per
//! shaping, so the lines of a width cost an addition a cluster and a comparison a
//! word, and so do the width they take and the range of widths that has the same
//! ones ([`StableWidths`]). Parley's own breaking keeps a state for each cluster,
//! shapes the clusters beside each line's edges again and places what it broke,
//! which a paragraph out of view has no use for: its lines are put into a layout
//! ([`LineEnds::place`]) when something reads where they stand.
//!
//! The lines are the ones Parley's breaker ends (`BreakLines::break_next`): each
//! at the last opportunity before the first cluster past the width, whitespace
//! hanging. A line is added up as the breaker adds it, cluster after cluster from
//! its own start in `f32`, so the two agree to the bit on what fits, and a text
//! laid out in a box as wide as it said it is has the lines it said it has.
//!
//! Sums do not tell the lines of every text. [`LineEnds::read`] makes no table where
//! none would hold at any width: a cluster moves the pen back, so a longer line may
//! be the narrower one; a line may end inside a cluster;
//! the lines are not all as tall; or a word changes beside a line's edge. And
//! [`LineEnds::lines_at`] finds no lines at a width where
//!
//! - a word is wider than the line, and is cut, or nothing before it on its line has
//!   a width, and Parley ends no line before its pen has moved;
//! - a line ends inside a word at an edge that changes a cluster beside it, as after a
//!   hyphen the face kerns: the cluster is shaped again on its own there and may come out
//!   wider. After a space the same happens to the space, which hangs past the end of its
//!   line.
//!
//! Parley's breaker is asked there.

use std::ops::Range;

use flui_foundation::ShortSort as _;
use parley::layout::{
    Alignment, AlignmentOptions, BreakReason, Cluster, Line, PositionedLayoutItem, YieldData,
};
use parley::{GlyphRun, Layout};
use smallvec::SmallVec;

use super::breaks::Breaks;
use super::cut::{Unit, units_of};
use super::indent::{After, Indent, box_for};
use super::shape::{Hyphen, Hyphenated, SOFT_HYPHEN, Unpainted, longest_line};
use super::stable_widths::{StableWidths, is_wrapped};
use crate::text_boundaries::is_line_break;

/// Whether `c` hangs past the end of a line it ends, a hard break included
/// (`whitespace_hangs` in Parley, for whitespace that is preserved and wraps).
pub(super) fn hangs(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{3000}') || is_line_break(c)
}

/// By how much `cluster`, of `bytes` of text, moves the pen in Parley's breaker, which adds up
/// shaped clusters where this one is a grapheme. `None` where the two may be added in
/// another order, which rounds otherwise: more than one glyph of what they share
/// moves the pen.
fn step(cluster: &Cluster<'_, Unpainted>, bytes: usize) -> Option<f32> {
    if cluster.is_ligature_continuation() {
        // The ligature's first grapheme takes the whole of it.
        return Some(0.0);
    }
    let advance = cluster.advance();
    let ligature = cluster.is_ligature_start();
    if !ligature && bytes == 1 {
        return Some(advance);
    }
    let mut moving = cluster
        .glyphs()
        .map(|glyph| glyph.advance)
        .filter(|&advance| advance != 0.0);
    let of_glyphs = moving.next();
    if moving.next().is_some() {
        return None;
    }
    // A share of a ligature is not the whole of it; a newline has no glyph.
    Some(of_glyphs.filter(|_| ligature).unwrap_or(advance))
}

/// By how much `cluster` moves the pen where the clusters of a line are added up: the first of a
/// ligature by the whole of it, as Parley adds it, and the others by nothing. Their shares of it round
/// apart.
pub(super) fn advance_in_line(cluster: &Cluster<'_, Unpainted>) -> f32 {
    if cluster.is_ligature_continuation() {
        return 0.0;
    }
    if cluster.is_ligature_start() {
        return cluster.glyphs().map(|glyph| glyph.advance).sum();
    }
    cluster.advance()
}

/// The clusters of `line` in the order of its text: its runs come in visual order,
/// a run's clusters in the text's.
pub(super) fn in_text_order<'l>(
    line: &Line<'l, Unpainted>,
) -> impl Iterator<Item = Cluster<'l, Unpainted>> + use<'l> {
    let mut runs: SmallVec<[_; 4]> = line.runs().collect();
    runs.sort_short_by_key(|run| run.text_range().start);
    runs.into_iter().flat_map(|run| run.clusters())
}

/// How far right the widest kept line of a broken layout reaches, its trailing
/// whitespace left out.
#[derive(Clone, Copy, Debug)]
pub(super) struct Reach {
    /// A box as wide breaks the same lines.
    pub(super) width: f32,
    /// Whether that is the end of the box the lines were broken in, for want of a sum
    /// of their own: a wider box, broken alike, has them reach further.
    pub(super) of_box: bool,
}

/// How far the first `kept` lines of `layout`, the text `of` broken in a box `width` wide,
/// reach: the sum [`LineEnds::lines_at`] answers with. The clusters of a `justified`
/// paragraph are stretched, and tell no sum.
pub(super) fn lines_reach(
    layout: &Layout<Unpainted>,
    of: Hyphenated<'_>,
    kept: usize,
    width: f32,
    justified: bool,
) -> Reach {
    let hyphen =
        |line: &Line<'_, Unpainted>| Hyphen::ending(line, of).map_or(0.0, |hyphen| hyphen.advance);
    let visible = |line: &Line<'_, Unpainted>| {
        let metrics = line.metrics();
        metrics.advance - metrics.hanging_advance + hyphen(line)
    };
    let widest = layout.lines().take(kept).fold(0.0, |widest: f32, line| {
        widest.max(visible(&line) + line.metrics().indent)
    });
    // The whitespace is taken off a sum that was rounded with it.
    let near = widest * (1.0 - ROUNDED);
    let mut reach = Reach {
        width: 0.0,
        of_box: false,
    };
    for line in layout.lines().take(kept) {
        let (visible, metrics) = (visible(&line), line.metrics());
        if visible + metrics.indent < near {
            continue;
        }
        let room = width - metrics.indent;
        let sum = if metrics.hanging_advance == 0.0 {
            Some(metrics.advance + hyphen(&line))
        } else if justified {
            None
        } else {
            visible_sum(&line, of.text)
        };
        let shown = sum.unwrap_or_else(|| {
            let above = visible * (1.0 + ROUNDED);
            // A line that fits the box fits it whatever its sum rounds to.
            if visible <= room && room < above {
                reach.of_box = true;
                room
            } else {
                above
            }
        });
        let hangs = is_wrapped(line.break_reason()) || shown > room;
        let shown = if hangs {
            shown
        } else {
            metrics.advance.min(room)
        };
        reach.width = reach.width.max(box_for(shown, metrics.indent));
    }
    reach
}

/// What a sum of a line's advances may be off by, as a part of it, where the order it
/// is added in is not the breaker's: more than a line of a thousand clusters rounds by.
pub(super) const ROUNDED: f32 = 1.0 / 16_384.0;

/// The breaker's sum of `line`, a line of `text`, up to its last cluster that does not
/// hang; `None` where a cluster does not tell its [`step`].
fn visible_sum(line: &Line<'_, Unpainted>, text: &str) -> Option<f32> {
    let range = line.text_range();
    let text = text.get(range.clone())?;
    let shown = text.trim_end_matches(hangs);
    let mut runs = line.runs();
    // Whitespace before a hard break hangs as far as it does not fit, and a character
    // that prepends itself to what follows is one cluster with the space.
    if let (Some(run), None) = (runs.next(), runs.next())
        && is_wrapped(line.break_reason())
        && &text[shown.len()..] == " "
        && shown.ends_with(|c| c < FIRST_PREPENDED)
        && let Some(sum) = before_last(run.advance(), line.metrics().hanging_advance)
    {
        debug_assert!(
            added_up(line, shown, range.start).is_none_or(|added| added == sum),
            "BUG: Parley adds the clusters of a run up in the order of its text"
        );
        return Some(sum);
    }
    added_up(line, shown, range.start)
}

/// The sum of the clusters of `line` that `shown`, its text from byte `start` on, is made
/// of; `None` where one does not tell its [`step`].
fn added_up(line: &Line<'_, Unpainted>, shown: &str, start: usize) -> Option<f32> {
    let end = start + shown.len();
    in_text_order(line)
        .map(|cluster| (cluster.text_range(), cluster))
        .take_while(|(text, _)| text.start < end)
        .try_fold(0.0, |sum, (text, cluster)| {
            Some(sum + step(&cluster, text.len())?)
        })
}

/// The first character of `Grapheme_Cluster_Break=Prepend`.
const FIRST_PREPENDED: char = '\u{600}';

/// The number `last` was added to for `sum`, read back off the two; `None` where the
/// addition rounds a neighbour of it to `sum` as well.
///
/// `sum` is a run's own advance, which Parley adds up cluster after cluster, the last one
/// included. The advance of the line is not that sum where the space at its end is shaped
/// again: it is corrected by what the space changed.
fn before_last(sum: f32, last: f32) -> Option<f32> {
    let before = sum - last;
    let adds_up = |before: f32| before + last == sum;
    (adds_up(before) && !adds_up(before.next_down()) && !adds_up(before.next_up()))
        .then_some(before)
}

/// What a line that ends at a place ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    /// Whitespace, which hangs past the line's end.
    Space,
    /// What a line edge there changes: part of a word, or white space whose shaper says so.
    Word,
    /// Part of a word that stays as it is with a line edge there.
    Clean,
    /// A hard break, or the end of the text.
    Break,
}

/// A place a line may end, by what of the text is before it.
#[derive(Clone, Copy, Debug)]
struct End {
    clusters: u32,
    /// The clusters up to the last that does not hang.
    shown: u32,
    characters: u32,
    bytes: u32,
    last: Last,
}

/// The places the lines of one shaping may end, in text order. Each hard break
/// is one, and the end of the text is the last.
#[derive(Debug)]
pub(super) struct LineEnds {
    ends: Box<[End]>,
    /// By how much each cluster moves the pen; none moves it back.
    steps: Box<[f32]>,
    /// The units an ellipsis may hide some of; empty where none may.
    units: Box<[Unit]>,
    /// By how much further white space hangs past the line it ends than its steps say, at most: an
    /// edge after it takes it out of the pairs the face moves together.
    hangs_further: f32,
}

/// What the lines a paragraph keeps at one width measure.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lines {
    /// How many lines the text breaks into, or more than are kept where some are left out.
    pub(super) total: usize,
    /// How many of them are kept.
    pub(super) kept: usize,
    /// How far right the widest kept one reaches.
    pub(super) reach: f32,
    /// How far the whitespace a kept line ends with may hang past what is seen of it.
    pub(super) hang: f32,
    /// Where the text of the last kept one ends.
    pub(super) text_end: usize,
    /// The narrowest box that breaks the same ones,
    pub(super) fits: f32,
    /// and the narrowest wider one that does not.
    pub(super) longer: f32,
}

impl Lines {
    /// No line yet.
    pub(super) const NONE: Self = Self {
        total: 0,
        kept: 0,
        reach: 0.0,
        hang: 0.0,
        text_end: 0,
        fits: 0.0,
        longer: f32::INFINITY,
    };

    /// Adds `line`, one of a box `width` wide.
    fn add(&mut self, line: &CountedLine, width: f32, kept: bool) {
        let needs = if line.ends_hard() {
            line.whole
        } else {
            line.shown
        };
        let needs = box_for(needs, line.indent);
        self.fits = self.fits.max(needs);
        self.longer = self.longer.min(box_for(line.longer, line.indent));
        self.total += 1;
        if kept {
            self.kept += 1;
            self.text_end = line.end.bytes as usize;
            // An empty line stands in even where the box has no room for its indent.
            let shown = box_for(line.shown, line.indent);
            self.reach = self.reach.max(needs.min(width)).max(shown);
            self.hang = self.hang.max(line.whole - line.shown);
        }
    }

    /// The widths that break the same ones as the box `width` wide they were found in.
    pub(super) fn stable(&self, width: f32) -> StableWidths {
        // In a narrower box the spaces that end the text would hang.
        if self.fits <= width {
            StableWidths::around(width, self.fits, self.longer.next_down())
        } else {
            StableWidths::only(width)
        }
    }
}

/// A cluster of a text whose shaper says what a line edge beside it does.
pub(super) struct Step {
    /// By how much it moves the pen, the first of a ligature by all of it.
    pub(super) advance: f32,
    /// How long it is in the text.
    pub(super) bytes: usize,
    /// Whether a line edge before it may change a cluster beside that.
    pub(super) joined: bool,
    /// Whether it is drawn with the one before it.
    pub(super) goes_on: bool,
}

/// What a line holds of its text, by number and by length.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LineSpan {
    pub(super) clusters: Range<usize>,
    pub(super) bytes: Range<usize>,
    /// How far its clusters move the pen among the others.
    pub(super) advance: f32,
    /// How many of them, at its end, are white space, which hangs.
    pub(super) hanging: usize,
}

/// The text of a table after some of its lines.
pub(super) struct Rest<'e> {
    /// What an ellipsis may hide of it.
    pub(super) units: &'e [Unit],
    /// How far its first line stands in.
    pub(super) indent: f32,
}

/// One line of a paragraph.
struct CountedLine {
    end: End,
    /// How far it stands in from its side.
    indent: f32,
    /// How wide it is to the end of its last cluster that does not hang.
    shown: f32,
    /// How wide it is with the whitespace that ends it.
    whole: f32,
    /// How wide the line is with one word more; infinite after a hard break.
    longer: f32,
}

impl CountedLine {
    /// What it is to the line that comes after it.
    fn as_before(&self) -> After {
        if self.ends_hard() {
            After::HardBreak
        } else {
            After::WrappedLine
        }
    }

    /// Whether it ends the text or at a hard break: the whitespace before one counts
    /// as far as it fits.
    fn ends_hard(&self) -> bool {
        self.end.last == Last::Break
    }
}

impl LineEnds {
    /// The places the lines of `layout`, a layout of the text `of` nothing else needs, may
    /// end. `None` where sums do not tell the lines: a cluster moves the pen back or
    /// by a sum of its own, a line may end inside one, the
    /// runs give lines boxes of several heights, or a word changes at a line's edge.
    /// With `cut` it holds the units an ellipsis may hide too.
    pub(super) fn read(
        mut layout: Layout<Unpainted>,
        of: Hyphenated<'_>,
        cut: bool,
    ) -> Option<Self> {
        if layout.lines().any(|line| is_wrapped(line.break_reason())) {
            // An edge inside the text has the clusters beside it shaped anew.
            layout.break_all_lines(None);
        }
        let mut ends = Self::of(&layout, of)?;
        // Each word is told by its own width.
        Indent::NONE.set(&mut layout);
        if cut {
            let mut units = Vec::with_capacity(ends.steps.len());
            for line in layout.lines() {
                units_of(&line, of.text, &mut units);
            }
            ends.units = units.into_boxed_slice();
        }
        if !ends.stand_alone(&mut layout) {
            return None;
        }
        ends.find_clean_edges(&mut layout, of);
        Some(ends)
    }

    /// As [`read`](Self::read) finds them in a layout none of whose lines wrapped.
    fn of(layout: &Layout<Unpainted>, of: Hyphenated<'_>) -> Option<Self> {
        if !has_one_line_box(layout) {
            return None;
        }
        let text = of.text;
        let mut opportunities = of.breaks.places(text).peekable();
        let (mut ends, mut steps) = (Vec::new(), Vec::with_capacity(text.len()));
        let mut here = End {
            clusters: 0,
            shown: 0,
            characters: 0,
            bytes: 0,
            last: Last::Break,
        };
        for line in layout.lines() {
            for cluster in in_text_order(&line) {
                let range = cluster.text_range();
                if opportunities
                    .next_if(|&at| at < range.start)
                    .is_some_and(|at| at > 0)
                {
                    return None;
                }
                if opportunities.next_if_eq(&range.start).is_some() && here.last != Last::Break {
                    if cluster.is_ligature_continuation() {
                        return None;
                    }
                    ends.push(here);
                }
                let step = step(&cluster, range.len()).filter(|&step| step >= 0.0)?;
                let characters = text.get(range.clone())?;
                steps.push(step);
                here.clusters += 1;
                here.characters += u32::try_from(characters.chars().count()).ok()?;
                here.bytes = u32::try_from(range.end).ok()?;
                here.last = if cluster.is_hard_line_break() {
                    Last::Break
                } else if characters.chars().all(hangs) {
                    Last::Space
                } else {
                    here.shown = here.clusters;
                    Last::Word
                };
            }
            here.last = Last::Break;
            ends.push(here);
        }
        // One inside the last cluster has no cluster after it to come before.
        if opportunities.any(|at| at > 0 && at < text.len()) {
            return None;
        }
        Some(Self {
            ends: ends.into_boxed_slice(),
            steps: steps.into_boxed_slice(),
            units: Box::default(),
            hangs_further: 0.0,
        })
    }

    /// The places the lines of `text`, a text of one style of which `steps` are the clusters, each a
    /// character, may end. Its shaper tells what a line edge changes, so nothing is broken to find out:
    /// white space at the end of a line hangs further than its step by `hangs_further` at most. `None`
    /// where a line may end inside a ligature.
    pub(super) fn of_steps(
        steps: impl Iterator<Item = Step>,
        text: &str,
        breaks: &Breaks,
        hangs_further: f32,
    ) -> Option<Self> {
        let mut opportunities = breaks.places(text).skip_while(|&at| at == 0).peekable();
        let mut ends = Vec::new();
        let mut advances = Vec::with_capacity(steps.size_hint().0);
        let mut here = End {
            clusters: 0,
            shown: 0,
            characters: 0,
            bytes: 0,
            last: Last::Break,
        };
        let mut start = 0;
        for step in steps {
            if opportunities.next_if_eq(&start).is_some() {
                if step.goes_on {
                    return None;
                }
                ends.push(End {
                    last: match here.last {
                        _ if step.joined => Last::Word,
                        Last::Word => Last::Clean,
                        last => last,
                    },
                    ..here
                });
            }
            let end = start + step.bytes;
            advances.push(step.advance);
            here.clusters += 1;
            here.characters += 1;
            here.bytes = u32::try_from(end).ok()?;
            here.last = if text[start..end].chars().all(hangs) {
                Last::Space
            } else {
                here.shown = here.clusters;
                Last::Word
            };
            start = end;
        }
        // The last place is the end of the text. One before it was missed: it is inside a cluster.
        if opportunities.next() != Some(text.len()) || here.clusters == 0 {
            return None;
        }
        ends.push(End {
            last: Last::Break,
            ..here
        });
        Some(Self {
            ends: ends.into_boxed_slice(),
            steps: advances.into_boxed_slice(),
            units: Box::default(),
            hangs_further,
        })
    }

    /// What each line in a box `width` wide holds, where [`lines_at`](Self::lines_at) finds them.
    pub(super) fn spans(&self, width: f32) -> impl Iterator<Item = LineSpan> + '_ {
        let (mut clusters, mut bytes) = (0, 0);
        self.lines(width, Indent::NONE).flatten().map(move |line| {
            let end = line.end;
            let shown = end.shown.max(clusters);
            let span = LineSpan {
                clusters: clusters as usize..end.clusters as usize,
                bytes: bytes as usize..end.bytes as usize,
                advance: line.whole,
                hanging: (end.clusters - shown) as usize,
            };
            (clusters, bytes) = (end.clusters, end.bytes);
            span
        })
    }

    /// Whether Parley breaks each word off in a box as wide as the word's own sum,
    /// with clusters as wide as they are among the others. An edge after whitespace
    /// changes that whitespace alone, unless the face places a letter by what stands
    /// past the space beside it: a line that ends there is then not as wide as its
    /// words are in one that goes on.
    fn stand_alone(&mut self, layout: &mut Layout<Unpainted>) -> bool {
        let words = self.ends.iter().filter(|end| end.last != Last::Word);
        let (mut all_kept, mut further) = (true, 0.0_f32);
        let apart = self.set_apart(layout, words, |kept, past| {
            all_kept &= kept;
            further = further.max(past);
        });
        self.hangs_further = further;
        apart && all_kept
    }

    /// Breaks `layout` into the pieces that end at `ends`, each in a box as wide as its own sum, and
    /// tells `each` in turn whether Parley ends it there and has its clusters as wide as they are
    /// among the others, and by how much further its white space hangs. A piece it does not is taken
    /// off by its length, so it says nothing of the
    /// ones after it. `false` where they are other pieces after all.
    fn set_apart<'e>(
        &self,
        layout: &mut Layout<Unpainted>,
        ends: impl Iterator<Item = &'e End> + Clone,
        mut each: impl FnMut(bool, f32),
    ) -> bool {
        let pieces = || {
            let mut start = 0;
            ends.clone().map(move |end| {
                let shown = end.shown.max(start) as usize;
                let steps = (
                    &self.steps[start as usize..shown],
                    &self.steps[shown..end.clusters as usize],
                );
                start = end.clusters;
                (end, steps)
            })
        };
        // The pieces that did not end by their width, in their order.
        let mut forced: Vec<u32> = Vec::new();
        let mut before = 0;
        let mut breaker = layout.break_lines();
        breaker.state_mut().set_layout_max_advance(f32::INFINITY);
        for (end, (steps, _)) in pieces() {
            let sum = steps.iter().sum::<f32>();
            breaker.state_mut().set_line_max_advance(sum);
            if let Some(YieldData::LineBreak(line)) = breaker.break_next()
                && line.reason == BreakReason::Emergency
                && breaker.revert()
            {
                forced.push(end.bytes);
                if end.last == Last::Break {
                    breaker.state_mut().set_line_max_advance(f32::INFINITY);
                    breaker.break_next();
                } else {
                    breaker.break_next_with_length(end.characters - before);
                }
            }
            before = end.characters;
        }
        breaker.finish();
        let mut forced = forced.into_iter().peekable();
        let mut lines = layout.lines();
        for (end, (steps, blank)) in pieces() {
            let Some(line) = lines
                .next()
                .filter(|line| line.text_range().end == end.bytes as usize)
            else {
                return false;
            };
            let mut clusters = in_text_order(&line);
            let kept = forced.next_if_eq(&end.bytes).is_none()
                && steps.iter().all(|&among| {
                    clusters
                        .next()
                        .and_then(|cluster| step(&cluster, cluster.text_range().len()))
                        .is_some_and(|alone| alone.to_bits() == among.to_bits())
                });
            each(
                kept,
                line.metrics().hanging_advance - blank.iter().sum::<f32>(),
            );
        }
        lines.next().is_none()
    }

    /// Marks the ends inside a word that a line may take with the clusters around them as wide
    /// as they are among the others: Parley is asked to break the text at each, and the two pieces
    /// on either side of an end are compared. The farther ones are for a face that sets a letter by
    /// the two before it or past it, which an edge beside the one between reaches too. Ideographs of
    /// nearly every face stand so, and a hyphen the face does not kern. A soft hyphen is not one of
    /// them, since it shows a hyphen where a line ends with it.
    fn find_clean_edges(&mut self, layout: &mut Layout<Unpainted>, of: Hyphenated<'_>) {
        if self.ends.iter().all(|end| end.last != Last::Word) {
            return;
        }
        let mut kept: Vec<bool> = Vec::with_capacity(self.ends.len());
        if !self.set_apart(layout, self.ends.iter(), |piece, _| kept.push(piece)) {
            return;
        }
        for (index, end) in self.ends.iter_mut().enumerate() {
            let around = index.saturating_sub(1)..(index + 3).min(kept.len());
            let bytes = end.bytes as usize;
            let shows_a_hyphen =
                of.breaks.parts_a_word_at(bytes) || of.text[..bytes].ends_with(SOFT_HYPHEN);
            if end.last == Last::Word && !shows_a_hyphen && kept[around].iter().all(|&kept| kept) {
                end.last = Last::Clean;
            }
        }
    }

    /// An estimate of the bytes the table of the text `of` holds: a step for each
    /// character, and a place for the end and for each character a line may end
    /// beside: one that is part of no word, and one from the first ideograph on
    /// (U+2E80), between any two of which it may. Four characters of the scripts
    /// whose words a dictionary tells, from Thai to Khmer, are taken for a word. A
    /// combining diacritical mark goes with the character it is on, and a place where a word is
    /// parted is one more. With `cut`, a
    /// unit for each character too.
    pub(super) fn bytes_for(of: Hyphenated<'_>, cut: bool) -> usize {
        const OF_A_WORD: usize = 4;
        let (mut characters, mut in_words) = (0, 0_usize);
        let mut places = 1 + of.breaks.parted_words();
        for c in of.text.chars() {
            characters += 1;
            match c {
                '\u{300}'..='\u{36f}' => {}
                '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' => {
                    in_words += 1;
                }
                _ => places += usize::from(!c.is_alphanumeric() || c >= '\u{2e80}'),
            }
        }
        places += in_words / OF_A_WORD;
        let units = if cut {
            characters * size_of::<Unit>()
        } else {
            0
        };
        size_of::<Self>() + characters * size_of::<f32>() + units + places * size_of::<End>()
    }

    /// How far white space that hangs `by` in the sum of its steps hangs once it ends a line, at most.
    pub(super) fn hang_at_an_edge(&self, by: f32) -> f32 {
        if by > 0.0 {
            by + self.hangs_further
        } else {
            by
        }
    }

    /// How many lines the text has in a box wide enough: hard breaks alone end them.
    pub(super) fn hard_breaks(&self) -> usize {
        let hard = |end: &&End| end.last == Last::Break;
        self.ends.iter().filter(hard).count()
    }

    /// The lines in a box `width` wide, or `None` where sums do not tell them;
    /// the first `limit` are kept.
    pub(super) fn lines_at(&self, width: f32, indent: Indent, limit: usize) -> Option<Lines> {
        let mut lines = Lines::NONE;
        for line in self.lines(width, indent) {
            lines.add(&line?, width, lines.total < limit);
        }
        Some(lines)
    }

    /// The first `above` lines in a box `width` wide, all of them kept, and the
    /// units of the text after them; `None` in its place where they are all the
    /// lines the text has.
    pub(super) fn lines_above(
        &self,
        width: f32,
        indent: Indent,
        above: usize,
    ) -> Option<(Lines, Option<Rest<'_>>)> {
        let mut lines = Lines::NONE;
        let (mut start, mut next, mut before) = (0, 0, After::Nothing);
        while lines.total < above && next < self.ends.len() {
            let stands_in = indent.of_line(before);
            let (line, words) = self.line_from(start, &self.ends[next..], width, stands_in)?;
            before = line.as_before();
            lines.add(&line, width, true);
            next += words;
            start = line.end.clusters as usize;
        }
        let rest = (next < self.ends.len()).then(|| {
            let after = self
                .units
                .partition_point(|unit| unit.start() < lines.text_end);
            Rest {
                units: &self.units[after..],
                indent: indent.of_line(before),
            }
        });
        Some((lines, rest))
    }

    /// The lines in a box `width` wide, from the first, each standing in as `indent` says; the last
    /// is `None` where sums do not tell it.
    fn lines(&self, width: f32, indent: Indent) -> impl Iterator<Item = Option<CountedLine>> + '_ {
        let (mut start, mut next, mut before) = (0, 0, After::Nothing);
        std::iter::from_fn(move || {
            let ends = self.ends.get(next..).filter(|ends| !ends.is_empty())?;
            // Past the end, so that nothing follows a line sums do not tell.
            next = self.ends.len();
            let line = self.line_from(start, ends, width, indent.of_line(before));
            if let Some((line, words)) = &line {
                next = next - ends.len() + words;
                start = line.end.clusters as usize;
                before = line.as_before();
            }
            Some(line.map(|(line, _)| line))
        })
    }

    /// The line that starts at the cluster `start` and may end at any of `ends`, in a
    /// box `width` wide, `indent` of which it leaves free, and how many of them it takes.
    fn line_from(
        &self,
        start: usize,
        ends: &[End],
        width: f32,
        indent: f32,
    ) -> Option<(CountedLine, usize)> {
        let room = width - indent;
        let (mut at, mut pen, mut shown) = (start, 0.0, 0.0);
        let mut line = None;
        for (index, &end) in ends.iter().enumerate() {
            let to = end.shown as usize;
            if to > at {
                pen = self.steps[at..to].iter().fold(pen, |pen, step| pen + step);
                if pen > room {
                    let (line, words): (CountedLine, usize) = line?;
                    // Parley takes no opportunity before the pen has moved.
                    return (line.end.last != Last::Word && line.whole != 0.0).then_some((
                        CountedLine {
                            longer: pen,
                            ..line
                        },
                        words,
                    ));
                }
                (at, shown) = (to, pen);
            }
            let to = end.clusters as usize;
            pen = self.steps[at..to].iter().fold(pen, |pen, step| pen + step);
            at = to;
            let here = CountedLine {
                indent,
                end,
                shown,
                whole: pen,
                longer: f32::INFINITY,
            };
            if here.ends_hard() {
                return Some((here, index + 1));
            }
            line = Some((here, index + 1));
        }
        None
    }

    /// Breaks `layout`, a layout of the same shaping, into the lines found in a
    /// box `width` wide, but for those after the first `above`, which end at hard breaks
    /// alone; placed as `aligned` says: how, and by how wide a box.
    pub(super) fn place(
        &self,
        width: f32,
        indent: Indent,
        above: usize,
        layout: &mut Layout<Unpainted>,
        aligned: Option<(Alignment, f32)>,
    ) {
        // Parley aligns the lines when the breaker goes.
        if let Some((alignment, _)) = aligned {
            layout.set_alignment(alignment, AlignmentOptions::default());
        }
        let mut breaker = layout.break_lines();
        breaker
            .state_mut()
            .set_layout_max_advance(longest_line(width, above));
        let mut placed = 0;
        for CountedLine { end, .. } in self.lines(width, indent).flatten().take(above) {
            breaker.state_mut().set_line_max_advance(width);
            if end.last == Last::Break {
                // Breaking by length does not hang the spaces before the end.
                breaker.break_next();
            } else {
                breaker.break_next_with_length(end.characters - placed);
            }
            if let Some((_, box_width)) = aligned {
                breaker.set_prior_line_width(box_width);
            }
            placed = end.characters;
        }
        if above != usize::MAX {
            breaker.state_mut().set_line_max_advance(f32::MAX);
            while breaker.break_next().is_some() {
                if let Some((_, box_width)) = aligned {
                    breaker.set_prior_line_width(box_width);
                }
            }
        }
        breaker.finish();
    }
}

/// Whether every line of `layout` has one height and one baseline whichever runs
/// it holds. A line is as tall as the boxes of the spans on it, a box as tall as
/// the span's first font at its size makes it, and as an inline box on it, so a
/// layout with one of those answers no.
fn has_one_line_box(layout: &Layout<Unpainted>) -> bool {
    if layout.inline_boxes().len() > 0 {
        return false;
    }
    let mut of_runs = layout
        .lines()
        .flat_map(|line| line.items())
        .filter_map(|item| match item {
            PositionedLayoutItem::GlyphRun(run) => Some(run),
            PositionedLayoutItem::InlineBox(_) => None,
        })
        .map(|run: GlyphRun<'_, Unpainted>| (run.span_metrics(), run.run().font_size()));
    let Some(first) = of_runs.next() else {
        return true;
    };
    of_runs.all(|run| run == first)
}
