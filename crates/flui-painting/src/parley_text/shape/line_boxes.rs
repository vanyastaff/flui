//! What makes a line of a paragraph high: the box of each span it shows some of and each box in
//! its text (ADR-0503 §3, ADR-0452 §3). Parley's lines are as high as all they hold; one an
//! ellipsis cuts is as high as what is shown of it.

use flui_foundation::ShortSort as _;
use std::ops::Range;
use std::sync::Arc;

use parley::layout::PositionedLayoutItem;
use parley::{Layout, Line, SpanMetrics, VerticalAlign};
use smallvec::SmallVec;

use super::shifted::shift_of;
use super::{ParagraphSpec, ShapedSpan, SpanEnds, Unpainted, set_one_line_box};
use crate::parley_text::cut::Unit;
use crate::typography::TextStyle;

/// How far the first font of a span reaches from the baseline.
struct TextReach {
    ascent: f32,
    descent: f32,
}

impl From<SpanMetrics> for TextReach {
    fn from(metrics: SpanMetrics) -> Self {
        Self {
            ascent: metrics.ascent,
            descent: metrics.descent,
        }
    }
}

/// How far a line's box reaches from its baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineBox {
    pub(super) over: f32,
    pub(super) under: f32,
}

impl LineBox {
    /// That of every line of `layout`, the layout of `paragraph`, which has one span; `None` where there is
    /// no text.
    pub(super) fn of_one_span(
        paragraph: &ParagraphSpec<'_>,
        layout: &Layout<Unpainted>,
    ) -> Option<Self> {
        let (_, style) = paragraph.spans.first()?;
        let height = line_height(paragraph, style.as_ref());
        Some(Self::of(layout.root_span_metrics()?.into(), height))
    }

    /// The box of a span whose text reaches so far, in lines `height` tall, as Parley makes it.
    fn of(TextReach { ascent, descent }: TextReach, height: f32) -> Self {
        let leading = height - (ascent + descent);
        let over = ascent + leading / 2.0;
        Self {
            over,
            under: height - over,
        }
    }

    /// This box around a baseline `up` above the line's.
    fn raised(self, up: f32) -> Self {
        Self {
            over: self.over + up,
            under: self.under - up,
        }
    }

    pub(super) fn height(self) -> f32 {
        self.over + self.under
    }

    /// The box that holds both.
    fn around(self, other: Self) -> Self {
        Self {
            over: self.over.max(other.over),
            under: self.under.max(other.under),
        }
    }
}

/// The boxes that make the lines of a text high, where they are not all as high as its root.
#[derive(Clone)]
pub(super) struct LineBoxes {
    /// The box each style of the shaping gives its line, by the style's index, the root's first.
    of_styles: Arc<[LineBox]>,
    /// The boxes in the text, each with the byte it stands at, in text order; `None` where there
    /// are none.
    in_text: Option<Arc<[(usize, LineBox)]>>,
}

impl LineBoxes {
    /// Those of `layout`, the layout of `paragraph`'s `spans`; `None` where every line has the
    /// root's. A break alone in its style has the root's box here and its own in `layout`: what a
    /// cut line shows holds no break.
    pub(super) fn of(
        paragraph: &ParagraphSpec<'_>,
        layout: &Layout<Unpainted>,
        spans: &[ShapedSpan],
    ) -> Option<Self> {
        let in_text = in_text(layout);
        if spans.len() < 2 && in_text.is_none() {
            return None;
        }
        let height = |span: Option<usize>| {
            let style = span.and_then(|span| paragraph.spans.get(span)?.1.as_ref());
            line_height(paragraph, style)
        };
        // The root takes the box of the first text (`shape_spans`).
        let first = spans.iter().position(|span| span.len > 0);
        let root = LineBox::of(layout.root_span_metrics()?.into(), height(first));
        // Text off the baseline is set in no height (`Shifted::properties`).
        let is_off = |span: Option<usize>| {
            let style = span.and_then(|span| paragraph.spans.get(span)?.1.as_ref());
            shift_of(style, paragraph.default_style).is_some()
        };
        let own_height = |span| if is_off(span) { 0.0 } else { height(span) };
        let ends = SpanEnds::of(spans);
        let at_byte = |byte: usize| {
            let boxes = in_text.as_deref()?;
            boxes.binary_search_by_key(&byte, |&(at, _)| at).ok()
        };
        let mut of_styles = vec![root; layout.styles().len()];
        // A run of glyphs is of one style, and each of its clusters says of which span.
        let mut span_of: Vec<Option<usize>> = vec![None; of_styles.len()];
        // Each style some box in the text stands in, with one of those boxes.
        let mut around_boxes: SmallVec<[(usize, u16); 4]> = SmallVec::new();
        for run in layout.lines().flat_map(|line| line.runs()) {
            for cluster in run.clusters() {
                let (start, style) = (cluster.text_range().start, cluster.style_index());
                if let Some(span @ None) = span_of.get_mut(usize::from(style)) {
                    *span = ends.at(start);
                }
                if let Some(index) = at_byte(start)
                    && !around_boxes.iter().any(|&(_, known)| known == style)
                {
                    around_boxes.push((index, style));
                }
            }
        }
        let items = layout.lines().flat_map(|line| {
            let baseline = line.metrics().baseline;
            line.items().map(move |item| (item, baseline))
        });
        for (item, baseline) in items {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let style = usize::from(run.style_index());
            if let (Some(of_style), Some(span)) = (of_styles.get_mut(style), span_of.get(style)) {
                *of_style = LineBox::of(run.span_metrics().into(), own_height(*span))
                    .raised(baseline - run.baseline());
            }
            // Its glyphs tell its font.
            around_boxes.retain(|&mut (_, known)| usize::from(known) != style);
        }
        // Those are of the line's baseline.
        for (style, reach) in metrics_around(layout, &around_boxes) {
            let style = usize::from(style);
            if let (Some(of_style), Some(span)) = (of_styles.get_mut(style), span_of.get(style)) {
                *of_style = LineBox::of(reach, own_height(*span));
            }
        }
        let of_root = |of_style: &LineBox| *of_style == root;
        let one = in_text.is_none() && set_one_line_box(paragraph) && of_styles.iter().all(of_root);
        (!one).then(|| Self {
            of_styles: of_styles.into(),
            in_text: in_text.map(Into::into),
        })
    }

    /// The least any line has.
    pub(super) fn root(&self) -> LineBox {
        self.of_styles[0]
    }

    /// The box of a line that shows `parts`, each its units and the bytes of the text they are.
    pub(super) fn around(&self, parts: [(&[Unit], Range<usize>); 2]) -> LineBox {
        let in_text = self.in_text.as_deref().unwrap_or_default();
        parts.into_iter().fold(self.root(), |line, (units, bytes)| {
            let of_units = units
                .iter()
                .filter_map(|unit| self.of_styles.get(usize::from(unit.style())));
            let from = in_text.partition_point(|&(at, _)| at < bytes.start);
            let shown = in_text[from..]
                .iter()
                .take_while(|&&(at, _)| at < bytes.end)
                .map(|(_, of_box)| of_box);
            of_units
                .chain(shown)
                .fold(line, |line, other| line.around(*other))
        })
    }

    /// How far under the baseline of `line` its text reaches but for `hidden` and the break that
    /// ends it: the line's reach without what the boxes in it add.
    pub(super) fn under_text(
        &self,
        line: &Line<'_, Unpainted>,
        hidden: Option<&Range<usize>>,
    ) -> f32 {
        let of_text = line
            .runs()
            .flat_map(|run| run.clusters())
            .filter(|cluster| {
                hidden.is_none_or(|hidden| !hidden.contains(&cluster.text_range().start))
            })
            .filter(|cluster| !cluster.is_hard_line_break())
            .filter_map(|cluster| self.of_styles.get(usize::from(cluster.style_index())));
        of_text.fold(self.root().under, |under, style| under.max(style.under))
    }

    /// The bytes held for them beside this.
    pub(super) fn held_bytes(&self) -> usize {
        size_of_val(&*self.of_styles) + self.in_text.as_deref().map_or(0, size_of_val)
    }
}

/// Whether `line` holds a box.
pub(super) fn has_box(line: &Line<'_, Unpainted>) -> bool {
    let is_box = |item| matches!(item, PositionedLayoutItem::InlineBox(_));
    line.items().any(is_box)
}

/// The boxes in the text of `layout`, each with the byte it stands at, in text order; `None` where
/// there are none. How far each reaches from the baseline of its line is the same on any line.
fn in_text(layout: &Layout<Unpainted>) -> Option<Vec<(usize, LineBox)>> {
    let offsets: SmallVec<[usize; 8]> = layout.inline_boxes().map(|set| set.index).collect();
    if offsets.is_empty() {
        return None;
    }
    let mut boxes: Vec<(usize, LineBox)> = placed_boxes(layout)
        .filter_map(|(index, reach)| Some((*offsets.get(index)?, reach)))
        .collect();
    boxes.sort_short_by_key(|&(at, _)| at);
    Some(boxes)
}

/// The boxes in the text of `layout` as its lines have them, as fine as `f32` is at the baseline of
/// each line, which a box of a million pixels puts as far down: each by its index among
/// [`Layout::inline_boxes`].
fn placed_boxes(layout: &Layout<Unpainted>) -> impl Iterator<Item = (usize, LineBox)> {
    layout.lines().flat_map(|line| {
        let baseline = line.metrics().baseline;
        line.items().filter_map(move |item| match item {
            PositionedLayoutItem::InlineBox(placed) => {
                let over = baseline - placed.y;
                let reach = LineBox {
                    over,
                    under: placed.height - over,
                };
                Some((usize::try_from(placed.id).ok()?, reach))
            }
            PositionedLayoutItem::GlyphRun(_) => None,
        })
    })
}

/// The metrics of the first font of each style of `around`, which no glyph of `layout` is in but
/// the box beside it is, by its index.
///
/// Parley answers them for a run of glyphs alone. An edge of a box aligned with the top or the
/// bottom of its span's text stands where they say, and an edit places it at once.
fn metrics_around(
    layout: &Layout<Unpainted>,
    around: &[(usize, u16)],
) -> SmallVec<[(u16, TextReach); 4]> {
    if around.is_empty() {
        return SmallVec::new();
    }
    let mut asked = layout.clone();
    let mut aligned = |align: VerticalAlign| -> SmallVec<[Option<LineBox>; 4]> {
        for &(index, _) in around {
            asked.edit_inline_box(index, |set| {
                // Of no height: its own would round the metrics off as it is taken out of them.
                (set.height, set.baseline) = (0.0, None);
                set.vertical_align = align;
            });
        }
        let mut reaches = SmallVec::from_elem(None, around.len());
        for (index, reach) in placed_boxes(&asked) {
            if let Some(of) = around.iter().position(|&(of, _)| of == index) {
                reaches[of] = Some(reach);
            }
        }
        reaches
    };
    let tops = aligned(VerticalAlign::TEXT_TOP);
    let bottoms = aligned(VerticalAlign::TEXT_BOTTOM);
    around
        .iter()
        .zip(tops.into_iter().zip(bottoms))
        .filter_map(|(&(_, style), (top, bottom))| {
            let reach = TextReach {
                ascent: top?.over,
                descent: bottom?.under,
            };
            Some((style, reach))
        })
        .collect()
}

/// How tall the lines are that a span of `paragraph` styled `style` makes, as `shape_spans` has
/// Parley set them.
#[expect(
    clippy::cast_possible_truncation,
    reason = "f64 style values narrow to Parley's f32 layout space"
)]
fn line_height(paragraph: &ParagraphSpec<'_>, style: Option<&TextStyle>) -> f32 {
    let own = |of: fn(&TextStyle) -> Option<f64>| {
        let default = || paragraph.default_style.and_then(of);
        style
            .and_then(of)
            .or_else(default)
            .map(|value| value as f32)
    };
    let size = own(TextStyle::font_size).unwrap_or(paragraph.font_size);
    own(TextStyle::height).map_or_else(
        || paragraph.line_height.unwrap_or(size * 1.2),
        |height| height * size,
    )
}
