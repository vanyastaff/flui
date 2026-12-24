//! What a paragraph's spans paint their glyphs with, held beside its shaping,
//! which has none: a fill moves no glyph, so texts that differ in it alone
//! share one shaping.

use std::ops::Range;
use std::sync::Arc;

use smallvec::SmallVec;

use super::ParagraphLayout;
use crate::display_list::{GlyphFill, UNFILLED};
use crate::styling::{Color, Gradient};
use crate::text_layout::span_fill;
use crate::typography::{InlineSpan, TextFill, TextSpan};

/// What each span's glyphs are painted with, in shaping order, where it is not
/// what the paragraph is drawn with. Two texts that paint alike have equal ones,
/// whatever either is drawn with.
///
/// Nothing where every span takes the paragraph's fill, as in most texts: each
/// painter and each kept painting holds one of these.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GlyphFills(Option<Box<OwnFills>>);

/// The fills of a text whose spans have some of their own.
#[derive(Clone, Debug, PartialEq)]
struct OwnFills {
    spans: SmallVec<[Option<SpanFill>; 4]>,
    /// The gradients spans set, in the order of the text. Two that are equal stay
    /// two: each is laid over the text it was set for (ADR-0509 §2).
    gradients: Box<[SetGradient]>,
}

/// A fill of a span's own, as the paragraph's [`GlyphFills`] name it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SpanFill {
    /// One colour.
    Color(Color),
    /// The gradient the fills hold in this place.
    Gradient(usize),
}

/// A gradient a span of the text sets, for itself and the spans under it.
#[derive(Clone, Debug, PartialEq)]
struct SetGradient {
    gradient: Arc<Gradient>,
    /// The bytes of the text it was set for, spans with a fill of their own among them.
    text: Range<usize>,
}

impl GlyphFills {
    /// The fills of the spans `text` is shaped as.
    ///
    /// A span that names the very colour the paragraph is drawn in takes the paragraph's, so the
    /// painting they are collected into is drawn in that colour and in no other.
    pub(crate) fn of(text: &InlineSpan) -> Self {
        let InlineSpan::Text(root) = text else {
            return Self::default();
        };
        // One without a fill is drawn in the default colour.
        let drawn = match root.style.as_ref().and_then(span_fill) {
            None => Some(UNFILLED),
            Some(TextFill::Color(color)) => Some(*color),
            Some(TextFill::Gradient(_)) => None,
        };
        // Most paragraphs are of one fill: they ask the heap for nothing here.
        let spans = shaped_under(root, drawn);
        if !spans.differ {
            return Self::default();
        }
        let mut fills = Collected {
            drawn,
            spans: SmallVec::with_capacity(spans.count),
            gradients: Vec::new(),
            bytes: 0,
        };
        // The root's own fill is the paragraph's.
        fills.add(root, None, None);
        if fills.spans.iter().all(Option::is_none) {
            return Self::default();
        }
        Self(Some(Box::new(OwnFills {
            spans: fills.spans,
            gradients: fills.gradients.into_boxed_slice(),
        })))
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

    /// The fill of span `span`, `None` where it takes the paragraph's.
    pub(crate) fn at(&self, span: usize) -> Option<SpanFill> {
        self.0.as_ref()?.spans.get(span).copied().flatten()
    }

    /// The fills over the lines of `layout`, a layout of the same text.
    pub(crate) fn placed(&self, layout: &ParagraphLayout) -> PlacedFills {
        let gradients = self.0.iter().flat_map(|own| &own.gradients);
        let placed = gradients.map(|set| {
            let fill = TextFill::Gradient(Arc::clone(&set.gradient));
            GlyphFill::placed(&fill, || layout.box_of_part(&set.text))
        });
        PlacedFills(placed.collect::<SmallVec<[GlyphFill; 1]>>())
    }
}

/// The gradients of a paragraph's [`GlyphFills`], over its lines.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlacedFills(SmallVec<[GlyphFill; 1]>);

impl PlacedFills {
    /// What a span with `fill` is painted with.
    pub(crate) fn of(&self, fill: SpanFill) -> GlyphFill {
        match fill {
            SpanFill::Color(color) => GlyphFill::Color(color),
            SpanFill::Gradient(at) => self.0[at].clone(),
        }
    }
}

/// What the spans under one are, before anything is collected of them.
struct Shaped {
    count: usize,
    /// Whether one sets another fill than the paragraph's.
    differ: bool,
}

/// The shaped spans of `root` and under it, in a paragraph drawn in `drawn` where that is one
/// colour.
fn shaped_under(root: &TextSpan, drawn: Option<Color>) -> Shaped {
    let mut shaped = Shaped {
        count: usize::from(shaped_text(root).is_some()),
        differ: false,
    };
    for child in &root.children {
        let own = child.style.as_ref().and_then(span_fill);
        let under = shaped_under(child, drawn);
        shaped.count += under.count;
        shaped.differ |= under.differ
            || own.is_some_and(|own| match own {
                TextFill::Color(color) => Some(*color) != drawn,
                TextFill::Gradient(_) => true,
            });
    }
    shaped
}

/// The text of `span`'s own, a span of the shaping, where it has some.
fn shaped_text(span: &TextSpan) -> Option<&str> {
    span.text.as_deref().filter(|text| !text.is_empty())
}

/// The fills of a text as its spans are walked.
struct Collected {
    /// The colour the paragraph is drawn in, where it is one.
    drawn: Option<Color>,
    spans: SmallVec<[Option<SpanFill>; 4]>,
    gradients: Vec<SetGradient>,
    /// How much of the text the spans walked hold.
    bytes: usize,
}

impl Collected {
    /// Adds `span` and the spans under it, `own` being the fill `span` sets and `inherited` the
    /// one it has without.
    fn add(&mut self, span: &TextSpan, own: Option<&TextFill>, inherited: Option<SpanFill>) {
        let start = self.bytes;
        let mut set = None;
        let fill = match own {
            None => inherited,
            Some(&TextFill::Color(color)) => {
                (Some(color) != self.drawn).then_some(SpanFill::Color(color))
            }
            Some(TextFill::Gradient(gradient)) => {
                let at = self.gradients.len();
                self.gradients.push(SetGradient {
                    gradient: Arc::clone(gradient),
                    text: start..start,
                });
                set = Some(at);
                Some(SpanFill::Gradient(at))
            }
        };
        if let Some(text) = shaped_text(span) {
            self.spans.push(fill);
            self.bytes += text.len();
        }
        for child in &span.children {
            self.add(child, child.style.as_ref().and_then(span_fill), fill);
        }
        if let Some(at) = set {
            self.gradients[at].text.end = self.bytes;
        }
    }
}
