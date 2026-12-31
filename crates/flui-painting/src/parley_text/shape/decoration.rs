//! What is painted beside the glyphs of a paragraph: the backgrounds of its spans, and the
//! stretches and heights of its decoration lines (ADR-0309 §2, ADR-0310).

use flui_foundation::geometry::Rect;
use parley::FontMetrics;

use super::shown::{Piece, Shows};
use super::{ParagraphLayout, ShapedSpan};
use crate::styling::Color;

/// How many of its thicknesses a decoration line reaches from where a line of the font's own
/// thickness starts, whatever its style: the control points of a wave lie three from its centre,
/// and the stroke along it is at most two wide at a bend.
const DECORATION_REACH: f64 = 6.0;

impl ParagraphLayout {
    /// The span backgrounds over the kept lines: one
    /// rectangle per stretch of adjacent clusters on one line whose
    /// paragraph span `fill` gives the same colour, as tall as the line box
    /// (ADR-0309 §2). A hard break paints nothing. An ellipsis is asked for as the
    /// span after the last ([`ellipsis_span`](Self::ellipsis_span)).
    pub(crate) fn backgrounds(
        &self,
        fill: &dyn Fn(usize) -> Option<Color>,
    ) -> Vec<(Rect<f64>, Color)> {
        let ends = SpanEnds::of(&self.shaping.spans);
        let mut out: Vec<(Rect<f64>, Color)> = Vec::new();
        for line in self.shown_lines() {
            let mut open: Option<(f32, f32, Color)> = None;
            let mut close = |open: &mut Option<(f32, f32, Color)>| {
                if let Some((left, right, color)) = open.take() {
                    out.push((
                        Rect::from_ltrb(
                            f64::from(left),
                            f64::from(line.top),
                            f64::from(right),
                            f64::from(line.bottom),
                        ),
                        color,
                    ));
                }
            };
            for Piece {
                left, right, shows, ..
            } in line.pieces()
            {
                let span = match shows {
                    Shows::Cluster(cluster) if cluster.is_hard_line_break() => None,
                    Shows::Cluster(cluster) => ends.at(cluster.text_range().start),
                    Shows::Ellipsis(_) => Some(self.ellipsis_span()),
                };
                match (&mut open, span.and_then(fill)) {
                    (Some((_, open_right, open_color)), Some(color))
                        if *open_color == color && (*open_right - left).abs() < 1e-3 =>
                    {
                        *open_right = right;
                    }
                    (_, Some(color)) => {
                        close(&mut open);
                        open = Some((left, right, color));
                    }
                    (_, None) => close(&mut open),
                }
            }
            close(&mut open);
        }
        out
    }

    /// The span an ellipsis is asked for as: the one after the paragraph's last. It is
    /// painted as the root is, whose style no span of the text need have.
    pub(super) fn ellipsis_span(&self) -> usize {
        self.shaping.spans.len()
    }

    /// The stretches of the kept lines a decoration is drawn along
    /// (ADR-0310 §3): adjacent clusters on one line that `decorate` gives
    /// the same value, joined into one stretch, with the line's trailing
    /// whitespace and hard breaks left out. A stretch takes the decoration
    /// metrics of its largest run, so a fallback face inside decorated text
    /// does not step the line.
    pub(crate) fn decorated_stretches<V: Copy + PartialEq>(
        &self,
        decorate: &dyn Fn(ClusterSite) -> Option<V>,
    ) -> Vec<DecoratedStretch<V>> {
        let ends = SpanEnds::of(&self.shaping.spans);
        let mut out: Vec<DecoratedStretch<V>> = Vec::new();
        for (index, line) in self.shown_lines().enumerate() {
            let baseline = f64::from(line.baseline);
            let trailing = self.trailing_whitespace_start(line.line.text_range());
            let mut open: Option<(DecoratedStretch<V>, f32)> = None;
            for Piece {
                left, right, shows, ..
            } in line.pieces()
            {
                let (site, face) = match shows {
                    Shows::Cluster(cluster) => {
                        let text = cluster.text_range();
                        let text_start = text.start;
                        let span = ends.at(text.start).filter(|_| text.start < trailing);
                        let site = span.map(|span| ClusterSite { span, text });
                        // No line is drawn through a box, which has no face to say where.
                        let face =
                            (!self.shaping.has_box_at(text_start)).then(|| cluster.face_at_size());
                        (site, face)
                    }
                    Shows::Ellipsis(hidden) => {
                        let site = ClusterSite {
                            span: self.ellipsis_span(),
                            text: hidden.clone(),
                        };
                        (Some(site), self.ellipsis_face_at_size())
                    }
                };
                let value = site.and_then(decorate).zip(face);
                match (&mut open, value) {
                    (Some((stretch, largest)), Some((value, (size, face))))
                        if stretch.value == value
                            && (stretch.right - f64::from(left)).abs() < 1e-3 =>
                    {
                        stretch.right = f64::from(right);
                        if size > *largest {
                            *largest = size;
                            stretch.metrics = DecorationMetrics::of(&face, size);
                        }
                    }
                    (_, Some((value, (size, face)))) => {
                        out.extend(open.take().map(|(stretch, _)| stretch));
                        open = Some((
                            DecoratedStretch {
                                left: f64::from(left),
                                right: f64::from(right),
                                line: index,
                                baseline,
                                metrics: DecorationMetrics::of(&face, size),
                                value,
                            },
                            size,
                        ));
                    }
                    (_, None) => out.extend(open.take().map(|(stretch, _)| stretch)),
                }
            }
            out.extend(open.take().map(|(stretch, _)| stretch));
        }
        out
    }

    /// A box that holds the backgrounds of the spans and the lines of their decorations, the
    /// thickest of which is `thickest` times as thick as its font's (`None` where none is drawn).
    /// It is told of lines that are counted and placed nowhere yet; of others it is `None`, and
    /// they say themselves where each stands.
    pub(crate) fn room_beside_glyphs(&self, thickest: Option<f64>) -> Option<Rect<f64>> {
        if !self.awaits_placing() {
            return None;
        }
        let (left, right) = self.pens_across();
        // The box of a line and the row it stands in round apart.
        let lines = Rect::from_ltrb(
            f64::from(left),
            -1.0,
            f64::from(right),
            f64::from(self.lines.height) + 1.0,
        );
        let Some(thickest) = thickest else {
            return Some(lines);
        };
        // Lines Parley stopped among do not have every face.
        let layout = self.shaping.layout()?;
        let last = layout.lines().last()?;
        if last.text_range().end < self.shaping.text.len() {
            return None;
        }
        let faces = layout
            .lines()
            .flat_map(|line| line.runs())
            .map(|run| (run.font_size(), *run.font_metrics()))
            .chain(self.ellipsis_face_at_size());
        // Around a baseline: the highest and the lowest a line of a font's own thickness starts,
        // and how thick the thickest is.
        let (mut highest, mut lowest, mut thickness) = (0.0_f64, 0.0_f64, 0.0_f64);
        for (size, face) in faces {
            let DecorationMetrics {
                underline,
                overline,
                line_through,
            } = DecorationMetrics::of(&face, size);
            for line in [underline, overline, line_through] {
                highest = highest.min(line.top);
                lowest = lowest.max(line.top);
                thickness = thickness.max(line.thickness);
            }
        }
        let reach = thickness * thickest.max(1.0) * DECORATION_REACH;
        let (first, last) = self.lines.baselines();
        Some(lines.union(&Rect::from_ltrb(
            f64::from(left) - reach,
            f64::from(first) + highest - reach,
            f64::from(right) + reach,
            f64::from(last) + lowest + reach,
        )))
    }

    /// The size of the run the ellipsis is set in, and what its face reports there.
    pub(super) fn ellipsis_face_at_size(&self) -> Option<(f32, FontMetrics)> {
        let run = self
            .cutting
            .as_deref()?
            .ellipsis
            .lines()
            .next()?
            .glyph_runs()
            .next()?;
        Some((run.font_size(), run.font_metrics()))
    }

    /// Where the whitespace a line ends with starts, in the shaped text: a
    /// decoration is not drawn under the spaces and break a line hangs past
    /// its end. No-break spaces are not trailing whitespace.
    pub(super) fn trailing_whitespace_start(&self, line: std::ops::Range<usize>) -> usize {
        let Some(text) = self.shaping.text.get(line.clone()) else {
            return line.end;
        };
        let kept = text.trim_end_matches(|c: char| {
            c.is_whitespace() && !matches!(c, '\u{00A0}' | '\u{2007}' | '\u{202F}')
        });
        line.start + kept.len()
    }
}

/// Where each span of a shaped text ends.
pub(super) struct SpanEnds(Vec<usize>);

impl SpanEnds {
    pub(super) fn of(spans: &[ShapedSpan]) -> Self {
        let mut end = 0_usize;
        Self(
            spans
                .iter()
                .map(|span| {
                    end = end.saturating_add(span.len);
                    end
                })
                .collect::<Vec<usize>>(),
        )
    }

    /// The span byte `byte` of the text belongs to.
    pub(super) fn at(&self, byte: usize) -> Option<usize> {
        let index = self.0.partition_point(|&end| end <= byte);
        (index < self.0.len()).then_some(index)
    }
}

/// What a decoration may be drawn along, as
/// [`ParagraphLayout::decorated_stretches`] asks about it: a cluster, or an ellipsis.
#[derive(Clone, Debug)]
pub(crate) struct ClusterSite {
    /// The paragraph span the cluster belongs to; for an ellipsis the one after the last.
    pub(crate) span: usize,
    /// The text it is, or stands for.
    pub(crate) text: std::ops::Range<usize>,
}

/// One stretch of one line a decoration is drawn along, in the paragraph's
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecoratedStretch<V> {
    pub(crate) left: f64,
    pub(crate) right: f64,
    /// Which of the kept lines it is on.
    pub(crate) line: usize,
    /// The line's baseline.
    pub(crate) baseline: f64,
    pub(crate) metrics: DecorationMetrics,
    pub(crate) value: V,
}

/// Where a decoration line lies, from the baseline, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LinePlacement {
    /// The line's top edge.
    pub(crate) top: f64,
    pub(crate) thickness: f64,
}

/// Where a run's font puts its decoration lines (ADR-0310 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecorationMetrics {
    pub(crate) underline: LinePlacement,
    /// At the ascent, as thick as the underline.
    pub(crate) overline: LinePlacement,
    pub(crate) line_through: LinePlacement,
}

impl DecorationMetrics {
    /// The decoration lines of a run of `size` whose font reports `metrics`.
    ///
    /// Parley fills in what a font does not report with HarfBuzz's defaults, in
    /// pixels: an underline an eighteenth of an em thick, that far below the
    /// baseline, and a line-through that thick at half the ascent. The values
    /// are trusted only within an em of the baseline and with a thickness up to
    /// a quarter em. A font that reports more, or a non-finite value, gets the
    /// default underline and a line-through centred half an x-height above the
    /// baseline.
    pub(crate) fn of(metrics: &parley::FontMetrics, size: f32) -> Self {
        let em = f64::from(size).max(0.0);
        let fallback = em / 18.0;
        let thickness = |size: f32| {
            let size = f64::from(size);
            (size.is_finite() && size > 0.0 && size <= em / 4.0).then_some(size)
        };
        // The font's offsets are y up, to the line's top edge.
        let top = |offset: f32, range: std::ops::RangeInclusive<f64>| {
            let offset = f64::from(offset);
            (offset.is_finite() && range.contains(&offset)).then_some(-offset)
        };
        let placed = |top: Option<f64>, thickness: Option<f64>| {
            Some(LinePlacement {
                top: top?,
                thickness: thickness?,
            })
        };
        let underline = placed(
            top(metrics.underline_offset, -em..=0.0),
            thickness(metrics.underline_size),
        )
        .unwrap_or(LinePlacement {
            top: fallback,
            thickness: fallback,
        });
        let line_through = placed(
            top(metrics.strikethrough_offset, 0.0..=em),
            thickness(metrics.strikethrough_size),
        )
        .unwrap_or_else(|| {
            let x_height = metrics
                .x_height
                .map(f64::from)
                .filter(|height| height.is_finite() && (0.0..=em).contains(height))
                .unwrap_or(em * 0.5);
            LinePlacement {
                top: -(x_height / 2.0) - underline.thickness / 2.0,
                thickness: underline.thickness,
            }
        });
        let ascent = f64::from(metrics.ascent);
        let ascent = if ascent.is_finite() && (0.0..=em * 2.0).contains(&ascent) {
            ascent
        } else {
            em * 0.8
        };
        Self {
            underline,
            overline: LinePlacement {
                top: -ascent,
                thickness: underline.thickness,
            },
            line_through,
        }
    }
}
