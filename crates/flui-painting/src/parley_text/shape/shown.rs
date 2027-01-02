//! The kept lines of a paragraph as they are seen: where each stands, and what it shows from its
//! left end to its right one, an ellipsis in the place of the text it stands for (ADR-0503 §3).
//!
//! Painting, carets, hit tests and line metrics all read the lines here, so a cut line is one
//! line to each of them.

use std::ops::Range;

use parley::{Alignment, Layout};

use super::cutting::{CutLine, HiddenText};
use super::display::{GlyphPlacement, PlacedGlyphs, ShownHyphen};
use super::hyphen::{Hyphen, Stands};
use super::kept_line::{KeptCluster, KeptLine};
use super::label::LabelRow;
use super::{NoBrush, ParagraphLayout};

/// A kept line and the box it stands in.
pub(super) struct Standing<'l> {
    line: KeptLine<'l>,
    cut: Option<&'l CutLine>,
    top: f32,
    pub(super) baseline: f32,
    pub(super) bottom: f32,
    pub(super) height: f32,
    /// Where the next line starts.
    pub(super) below: f32,
}

/// `height` in `f32`, as Parley keeps the lines it adds up in `f64`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a height in logical pixels, which Parley answers in `f32`"
)]
fn narrow(height: f64) -> f32 {
    height as f32
}

/// The first `count` lines of `layout` one below the other, the last of them cut as `cuts` says.
pub(super) fn standing<'l>(
    layout: &'l Layout<NoBrush>,
    count: usize,
    cuts: &'l [CutLine],
) -> impl Iterator<Item = Standing<'l>> {
    let whole = count - cuts.len().min(count);
    let mut bottom = 0.0_f64;
    // Set below the first line that is lower than Parley set it.
    let mut moved = false;
    layout
        .lines()
        .take(count)
        .enumerate()
        .map(move |(index, line)| {
            let metrics = line.metrics();
            let cut = index.checked_sub(whole).and_then(|index| cuts.get(index));
            let top = if moved {
                narrow(bottom)
            } else {
                metrics.block_min_coord
            };
            let mut stands = Standing {
                line: KeptLine::Set(line),
                cut,
                top,
                baseline: metrics.baseline,
                bottom: metrics.block_max_coord,
                height: metrics.line_height,
                below: 0.0,
            };
            if let Some(line_box) = cut.and_then(|cut| cut.line_box) {
                stands.baseline = top + line_box.over;
                stands.bottom = stands.baseline + line_box.under;
                stands.height = line_box.height();
                moved = true;
            } else if moved {
                stands.baseline = top + (metrics.baseline - metrics.block_min_coord);
                stands.bottom = top + (metrics.block_max_coord - metrics.block_min_coord);
            }
            bottom += f64::from(stands.height);
            stands.below = narrow(bottom);
            stands
        })
}

/// How much wider `cluster` is for the `hyphen` its line ends with, there or past it.
fn advance_beside(hyphen: Option<Hyphen>, cluster: &KeptCluster<'_>) -> f32 {
    hyphen
        .filter(|hyphen| hyphen.at == cluster.text_range().start)
        .map_or(0.0, |hyphen| hyphen.advance)
}

/// The line `row` of a label where it stands.
fn of_label(row: LabelRow<'_>) -> Standing<'_> {
    Standing {
        line: KeptLine::Label(row),
        cut: None,
        top: row.top,
        baseline: row.baseline(),
        bottom: row.bottom(),
        height: row.height(),
        // Nothing is set below it by where it ends.
        below: row.top + row.height(),
    }
}

/// A kept line where it is seen.
pub(in crate::parley_text) struct ShownLine<'l> {
    pub(in crate::parley_text) line: KeptLine<'l>,
    pub(in crate::parley_text) top: f32,
    pub(in crate::parley_text) baseline: f32,
    pub(in crate::parley_text) bottom: f32,
    /// Where its first cluster from the left starts.
    pub(in crate::parley_text) start: f32,
    /// How wide what is seen of it is, the white space that hangs past its end left out,
    pub(in crate::parley_text) width: f32,
    /// and how far that hangs.
    pub(in crate::parley_text) hang: f32,
    pub(super) hidden_text: Option<&'l HiddenText>,
    pub(super) ellipsis_width: f32,
    /// The hyphen it ends with.
    pub(super) hyphen: Option<Hyphen>,
}

/// What stands beside each other on a line.
pub(in crate::parley_text) struct Piece<'l> {
    pub(in crate::parley_text) left: f32,
    pub(in crate::parley_text) right: f32,
    pub(in crate::parley_text) rtl: bool,
    /// How wide the hyphen is that stands past the letter it shows, up to `right`.
    pub(in crate::parley_text) hyphen: f32,
    pub(in crate::parley_text) shows: Shows<'l>,
}

pub(in crate::parley_text) enum Shows<'l> {
    /// A cluster, with the hyphen it shows or that stands past it.
    Cluster(KeptCluster<'l>),
    /// The ellipsis, for these bytes of the text.
    Ellipsis(&'l Range<usize>),
}

impl<'l> ShownLine<'l> {
    /// What the line shows, from the left.
    pub(in crate::parley_text) fn pieces(&self) -> impl Iterator<Item = Piece<'l>> + use<'l> {
        let (hidden_text, ellipsis_width, hyphen) =
            (self.hidden_text, self.ellipsis_width, self.hyphen);
        let mut right = self.start;
        self.line.clusters().filter_map(move |cluster| {
            let rtl = cluster.is_rtl();
            let past = hyphen.filter(|hyphen| hyphen.stands == Stands::Past);
            let past = advance_beside(past, &cluster);
            let (advance, shows) = match hidden_text {
                Some(hidden_text) if hidden_text.bytes.contains(&cluster.text_range().start) => {
                    if cluster.text_range().start != hidden_text.at {
                        return None;
                    }
                    (ellipsis_width, Shows::Ellipsis(&hidden_text.bytes))
                }
                Some(hidden_text)
                    if hidden_text.carriage_return == Some(cluster.text_range().start) =>
                {
                    (0.0, Shows::Cluster(cluster))
                }
                _ => (
                    advance_beside(hyphen, &cluster) + cluster.advance(),
                    Shows::Cluster(cluster),
                ),
            };
            let left = right;
            right += advance;
            Some(Piece {
                left,
                right,
                rtl,
                hyphen: past,
                shows,
            })
        })
    }

    /// Adds to `placements`, for each glyph of the line in the order its runs come in, what `place`
    /// makes of the byte its cluster starts at and how far it is moved: `across` until what is
    /// hidden, and past it by what the ellipsis is wider than that. `None` for a hidden one.
    /// Answers where the ellipsis stands.
    pub(super) fn place_glyphs(
        &self,
        mut across: f32,
        place: impl Fn(usize, f32) -> Option<GlyphPlacement>,
        placements: &mut PlacedGlyphs,
    ) -> Option<f32> {
        let mut ellipsis_at = None;
        let mut set = self.start - across;
        for cluster in self.line.clusters() {
            let after = advance_beside(self.hyphen, &cluster);
            let (start, advance) = (cluster.text_range().start, cluster.advance());
            let hidden_text = self
                .hidden_text
                .filter(|hidden_text| hidden_text.bytes.contains(&start));
            if let Some(hidden_text) = hidden_text {
                if start == hidden_text.at {
                    ellipsis_at = Some(set + across);
                    across += self.ellipsis_width;
                }
                across -= advance;
            }
            set += advance;
            let to = hidden_text
                .is_none()
                .then(|| place(start, across))
                .flatten();
            let of_cluster = self.hyphen.filter(|hyphen| hyphen.at == start);
            let to = to.map(|to| GlyphPlacement {
                hyphen: of_cluster
                    .filter(|hyphen| hyphen.stands == Stands::InPlace)
                    .map(|hyphen| ShownHyphen::InPlace(hyphen.glyph)),
                ..to
            });
            placements.extend((0..cluster.glyph_count()).map(|_| to));
            if let Some(hyphen) = of_cluster.filter(|hyphen| hyphen.stands == Stands::Past)
                && to.is_some()
                // The last letter of a ligature has no glyph of its own.
                && let Some(Some(last)) = placements.last_mut()
            {
                last.hyphen = Some(ShownHyphen::Past {
                    glyph: hyphen.glyph,
                    x: set + across,
                });
            }
            across += after;
            let is_carriage_return =
                |hidden_text: &HiddenText| hidden_text.carriage_return == Some(start);
            if self.hidden_text.is_some_and(is_carriage_return) {
                across -= advance;
            }
        }
        ellipsis_at
    }

    /// Where its text ends for a reader, `end` being where the kept text does: with what an
    /// ellipsis stands for below the line.
    pub(in crate::parley_text) fn text_range(&self, end: usize) -> Range<usize> {
        let range = self.line.text_range();
        let shown = self.hidden_text.map_or(range.end, |hidden_text| {
            range.end.max(hidden_text.bytes.end)
        });
        let end = shown.min(end);
        range.start.min(end)..end
    }
}

impl ParagraphLayout {
    /// The kept lines as they are seen, from the top.
    pub(in crate::parley_text) fn shown_lines(&self) -> impl Iterator<Item = ShownLine<'_>> {
        let cutting = self.cutting.as_deref();
        let ellipsis_width = cutting.map_or(0.0, |cutting| cutting.ellipsis_width);
        let cuts = cutting.map_or(&[][..], |cutting| &cutting.lines);
        let set = self
            .parley_lines()
            .into_iter()
            .flat_map(move |layout| standing(layout, self.kept(), cuts));
        let justified = self.alignment == Some(Alignment::Justify);
        let label = self.label_rows().map(of_label);
        set.chain(label).map(move |stands| {
            let hyphen = match (stands.cut, &stands.line) {
                (None, KeptLine::Set(line)) => Hyphen::ending(line, self.shaping.hyphenated()),
                _ => None,
            };
            let (start, width, hang) = match (stands.cut, &stands.line) {
                (Some(cut), _) => (self.start_of(cut), cut.shown, cut.hang),
                (None, KeptLine::Set(line)) => (
                    stands.line.origin().0,
                    Self::visible_line_width(line, self.shaping.hyphenated(), justified),
                    line.metrics().hanging_advance,
                ),
                (None, KeptLine::Label(row)) => (row.start(), row.width(), row.hang),
            };
            ShownLine {
                line: stands.line,
                top: stands.top,
                baseline: stands.baseline,
                bottom: stands.bottom,
                start,
                width,
                hang,
                hidden_text: stands.cut.and_then(|cut| cut.hidden_text.as_ref()),
                ellipsis_width,
                hyphen,
            }
        })
    }

    /// The ranges of the text an ellipsis stands for, in order.
    pub(crate) fn hidden_text(&self) -> impl Iterator<Item = Range<usize>> {
        let cuts = self
            .cutting
            .as_ref()
            .map_or(&[][..], |cutting| &cutting.lines);
        cuts.iter()
            .filter_map(|cut| Some(cut.hidden_text.as_ref()?.bytes.clone()))
    }

    /// Where a line that shows `cut` starts in the paragraph's box, the white space it ends with
    /// among it.
    fn start_of(&self, cut: &CutLine) -> f32 {
        // White space hangs past the end the text reads to: of right-to-left text, the left one.
        let hanging = if self.shaping.is_rtl() {
            -cut.hang
        } else {
            0.0
        };
        let start = hanging + self.line_start(cut.indent, cut.shown);
        if self.shaping.is_rtl() {
            start
        } else {
            start + cut.indent
        }
    }
}
