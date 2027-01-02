//! What a paragraph's spans paint their glyphs with, held beside its shaping,
//! which has none: a fill moves no glyph, so texts that differ in it alone
//! share one shaping.

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

use smallvec::SmallVec;

use super::ParagraphLayout;
use crate::display_list::{GlyphFill, OwnFill, PlacedFills};
use crate::styling::{Color, Gradient};
use crate::text_layout::span_fill;
use crate::typography::{InlineSpan, PlaceholderSpan, TextFill, TextSpan};

/// What each span's glyphs are painted with, in shaping order, where it is not
/// what the paragraph is drawn with. Two texts of one shaping paint alike when theirs are equal,
/// whatever either is drawn with.
///
/// Nothing where every span takes the paragraph's fill, as in most texts: each
/// painter and each kept painting holds one of these.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GlyphFills(Option<Box<OwnFills>>);

/// The fills of a text whose spans have some of their own.
#[derive(Clone, Debug, PartialEq)]
struct OwnFills {
    spans: SmallVec<[Option<OwnFill>; 8]>,
    /// The fills the spans name, in the order the text first shows them.
    set: SmallVec<[SpanFill; 3]>,
}

/// A fill some spans of a text have, which is not the paragraph's.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SpanFill {
    /// One colour, once for the spans near one another that have it.
    Color(Color),
    /// A gradient a span sets, for itself and the spans under it. Two that are equal stay two:
    /// each is laid over the text it was set for (ADR-0509 §2).
    Gradient {
        gradient: Arc<Gradient>,
        /// The bytes of the text it was set for, spans with a fill of their own among them.
        text: Range<usize>,
    },
}

/// How many fills back a colour is looked for among those a text has: a text in a few colours
/// holds each once, and one in many costs no more than its length.
const RECENT: usize = 8;

impl GlyphFills {
    /// The fills of the spans `text` is shaped as.
    ///
    /// A span that names the very colour the paragraph is drawn in takes the paragraph's, so the
    /// painting they are collected into is drawn in that colour and in no other.
    pub(crate) fn of(text: &InlineSpan) -> Self {
        let InlineSpan::Text(root) = text else {
            return Self::default();
        };
        // One without a fill is drawn in whatever colour it is painted with, which a span that
        // names a colour does not follow.
        let drawn = match root.style.as_ref().and_then(span_fill) {
            Some(TextFill::Color(color)) => Some(*color),
            None | Some(TextFill::Gradient(_)) => None,
        };
        // Most paragraphs are of one fill: they ask the heap for nothing here.
        let spans = shaped_under(root, drawn);
        if !spans.differ {
            return Self::default();
        }
        let mut fills = CollectedFills {
            drawn,
            own: OwnFills {
                spans: SmallVec::with_capacity(spans.count),
                set: SmallVec::new(),
            },
            bytes: 0,
        };
        // The root's own fill is the paragraph's.
        fills.add(root, None, None);
        if fills.own.spans.iter().all(Option::is_none) {
            return Self::default();
        }
        Self(Some(Box::new(fills.own)))
    }

    /// Whether every span takes the paragraph's fill.
    pub(crate) fn is_uniform(&self) -> bool {
        self.0.is_none()
    }

    /// How many spans take another fill than the one before them.
    pub(crate) fn changes(&self) -> usize {
        self.0.as_ref().map_or(0, |own| {
            own.spans.windows(2).filter(|two| two[0] != two[1]).count()
        })
    }

    /// Which of [`Self::placed`] span `span` is painted with, `None` where it takes the
    /// paragraph's fill.
    pub(crate) fn own(&self, span: usize) -> Option<OwnFill> {
        self.0.as_ref()?.spans.get(span).copied().flatten()
    }

    /// The colour span `span` is painted with, where it is one of its own.
    pub(crate) fn color(&self, span: usize) -> Option<Color> {
        let own = self.own(span)?;
        match self.0.as_ref()?.set.get(own.at())? {
            SpanFill::Color(color) => Some(*color),
            SpanFill::Gradient { .. } => None,
        }
    }

    /// The gradients the spans set, in the order the text first shows them.
    pub(super) fn gradients(&self) -> impl Iterator<Item = &Arc<Gradient>> + Clone {
        let set = self.0.iter().flat_map(|own| &own.set);
        set.filter_map(|fill| match fill {
            SpanFill::Gradient { gradient, .. } => Some(gradient),
            SpanFill::Color(_) => None,
        })
    }

    /// The fills over the lines of `layout`, a layout of the same text.
    pub(crate) fn placed(&self, layout: &ParagraphLayout) -> PlacedFills {
        let set = self.0.iter().flat_map(|own| &own.set);
        set.map(|fill| match fill {
            SpanFill::Color(color) => GlyphFill::Color(*color),
            SpanFill::Gradient { gradient, text } => {
                let fill = TextFill::Gradient(Arc::clone(gradient));
                GlyphFill::placed(&fill, || layout.box_of_part(text))
            }
        })
        .collect::<PlacedFills>()
    }
}

/// What the spans under one are, before anything is collected of them.
struct SpanShape {
    count: usize,
    /// Whether one sets another fill than the paragraph's.
    differ: bool,
}

/// The shaped spans of `root` and under it, in a paragraph drawn in `drawn` where that is one
/// colour.
fn shaped_under(root: &TextSpan, drawn: Option<Color>) -> SpanShape {
    let mut span_shape = SpanShape {
        count: usize::from(shaped_text(root).is_some()),
        differ: false,
    };
    for child in &root.children {
        let InlineSpan::Text(child) = child else {
            // A placeholder is shaped as one span, whose box takes no fill.
            span_shape.count += 1;
            continue;
        };
        let own = child.style.as_ref().and_then(span_fill);
        let under = shaped_under(child, drawn);
        span_shape.count += under.count;
        span_shape.differ |= under.differ
            || own.is_some_and(|own| match own {
                TextFill::Color(color) => Some(*color) != drawn,
                TextFill::Gradient(_) => true,
            });
    }
    span_shape
}

/// The text of `span`'s own, a span of the shaping, where it has some.
fn shaped_text(span: &TextSpan) -> Option<&str> {
    span.text.as_deref().filter(|text| !text.is_empty())
}

/// The fills of a text as its spans are walked.
struct CollectedFills {
    /// The colour the paragraph is drawn in, where it is one.
    drawn: Option<Color>,
    own: OwnFills,
    /// How much of the text the spans walked hold.
    bytes: usize,
}

/// A fill a span sets, as it and the spans under it have it.
struct FillOverride<'t> {
    fill: &'t TextFill,
    /// Where the text it was set for starts.
    start: usize,
    /// The place of a gradient, once a span shows it.
    place: Cell<Option<OwnFill>>,
}

impl CollectedFills {
    /// Adds `span` and the spans under it, `sets` being the fill `span` sets and `inherited` the
    /// one it has without. Only a fill some text shows is kept.
    fn add(
        &mut self,
        span: &TextSpan,
        sets: Option<&TextFill>,
        inherited: Option<&FillOverride<'_>>,
    ) {
        let own = sets.map(|fill| FillOverride {
            fill,
            start: self.bytes,
            place: Cell::new(None),
        });
        let has = own.as_ref().or(inherited);
        if let Some(text) = shaped_text(span) {
            let fill = has.and_then(|set| self.place(set));
            self.own.spans.push(fill);
            self.bytes += text.len();
        }
        for child in &span.children {
            let InlineSpan::Text(child) = child else {
                self.own.spans.push(None);
                self.bytes += PlaceholderSpan::TEXT.len();
                continue;
            };
            self.add(child, child.style.as_ref().and_then(span_fill), has);
        }
        let place = own.and_then(|own| own.place.get());
        if let Some(SpanFill::Gradient { text, .. }) = place.map(|at| &mut self.own.set[at.at()]) {
            text.end = self.bytes;
        }
    }

    /// The fill of the next span, which has `set`: the paragraph's where that is drawn in the
    /// same colour.
    fn place(&mut self, set: &FillOverride<'_>) -> Option<OwnFill> {
        let color = match set.fill {
            TextFill::Color(color) => *color,
            TextFill::Gradient(gradient) => {
                let place = set.place.get().unwrap_or_else(|| {
                    self.keep(SpanFill::Gradient {
                        gradient: Arc::clone(gradient),
                        text: set.start..set.start,
                    })
                });
                set.place.set(Some(place));
                return Some(place);
            }
        };
        if Some(color) == self.drawn {
            return None;
        }
        let color = SpanFill::Color(color);
        let kept = &self.own.set;
        // The colour of the span before is always among them: it was kept last, or found there.
        let old = kept.len().saturating_sub(RECENT);
        let near = kept[old..].iter().position(|fill| *fill == color);
        Some(near.map_or_else(|| self.keep(color), |at| OwnFill::new(old + at)))
    }

    fn keep(&mut self, fill: SpanFill) -> OwnFill {
        self.own.set.push(fill);
        OwnFill::new(self.own.set.len() - 1)
    }
}
