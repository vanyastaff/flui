//! Places in a laid-out text that it publishes as leaders: what a selection handle, a marker beside
//! a word or an observer of a range follows (ADR-0553).

use std::cell::{LazyCell, OnceCell};
use std::ops::Range;
use std::sync::Arc;

use flui_foundation::Arity;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::inspect::{FieldValue, Payload, Seq, ToValue, Value};
use flui_layer::{LayerLink, LeaderLayer, LeaderParts};
use flui_painting::text_boundaries::{
    grapheme_floor, is_line_break, next_grapheme_boundary, previous_grapheme_boundary,
};
use flui_painting::typography::{TextAffinity, TextBox, TextPosition};
use flui_rendering::context::PaintContext;

/// How far two `f32` edges that are one may stand apart: less than this of a glyph is not shown.
const ROUNDING: f64 = 0.01;

/// What a [`TextLeader`] stands over, in bytes of the plain text.
///
/// An offset inside a grapheme is read as the grapheme's start, and one past the text as its end.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AnchoredText {
    /// The glyphs of these bytes, and whole the ellipsis that stands for some of them. A line break
    /// at an end of the range is left out, as it draws nothing. An empty range has
    /// no place, and neither has one the text shows no glyph of.
    Range(Range<usize>),
    /// The caret at this position, as tall as its line.
    Caret(TextPosition),
}

impl AnchoredText {
    /// The place at the offsets `map` gives for its own, asked for the start of a range first: the same
    /// place in a text shown for this one, as a mask is.
    #[must_use]
    pub fn map_offsets(&self, mut map: impl FnMut(usize) -> usize) -> Self {
        match self {
            Self::Range(range) => {
                let start = map(range.start);
                Self::Range(start..map(range.end))
            }
            Self::Caret(position) => Self::Caret(TextPosition {
                offset: map(position.offset),
                ..*position
            }),
        }
    }
}

/// A place in a text, and the link the text publishes it under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextLeader {
    /// What followers and watches of the place target.
    pub link: LayerLink,
    /// The place.
    pub place: AnchoredText,
}

impl TextLeader {
    /// `place`, published under `link`.
    #[must_use]
    pub fn new(link: LayerLink, place: AnchoredText) -> Self {
        Self { link, place }
    }
}

/// A text as it is laid out, before a field scrolls it.
pub(super) trait LaidOutText {
    /// The plain text its offsets count in.
    fn text(&self) -> &str;
    /// The direction of the paragraph.
    fn direction(&self) -> TextDirection;
    /// The caret at `position`, without a width.
    fn caret(&self, position: TextPosition) -> Rect;
    /// One box per stretch of one direction of `range` on one line, in visual order.
    fn boxes(&self, range: Range<usize>) -> Vec<TextBox>;
    /// The end of the text that is laid out: before the break after the last line kept, where lines
    /// are dropped past it.
    fn laid_end(&self) -> usize;
    /// The ranges an ellipsis stands for, in order.
    fn hidden(&self) -> impl Iterator<Item = Range<usize>>;
    /// The part of the text that is shown, where it is cut.
    fn shown(&self) -> Option<Rect>;
}

/// The leaders of one text, each measured once per layout.
#[derive(Debug, Default)]
pub(super) struct TextLeaders(Vec<MeasuredLeader>);

#[derive(Debug)]
struct MeasuredLeader {
    leader: TextLeader,
    /// Where the place is in the text as it is laid out, once a paint asked; `None` inside for a
    /// place that has none.
    at: OnceCell<Option<Place>>,
    /// The parts of the layout before, which an equal place keeps, so that its leader is equal and
    /// the scene keeps its entry.
    before: Option<Arc<LeaderParts>>,
}

#[derive(Debug)]
struct Place {
    origin: Offset,
    size: Size,
    parts: Arc<LeaderParts>,
}

impl TextLeaders {
    pub(super) const NONE: Self = Self(Vec::new());

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &TextLeader> {
        self.0.iter().map(|measured_leader| &measured_leader.leader)
    }

    /// Publishes `leaders` in place of the ones held, and answers whether they are others. One that
    /// stays where it was in the text is not measured again.
    pub(super) fn set(&mut self, leaders: &[TextLeader]) -> bool {
        if self.iter().eq(leaders) {
            return false;
        }
        let mut held = std::mem::take(&mut self.0);
        self.0 = leaders
            .iter()
            .map(|leader| {
                let Some(index) = held.iter().position(|old| old.leader.link == leader.link) else {
                    return MeasuredLeader {
                        leader: leader.clone(),
                        at: OnceCell::new(),
                        before: None,
                    };
                };
                let mut kept = held.swap_remove(index);
                if kept.leader.place != leader.place {
                    kept.leader.place = leader.place.clone();
                    kept.forget();
                }
                kept
            })
            .collect();
        true
    }

    /// The text is laid out again: each place is measured at the next paint.
    pub(super) fn laid_out(&mut self) {
        for measured_leader in &mut self.0 {
            measured_leader.forget();
        }
    }

    /// Pushes a leader for each place the text has, moved by `scroll`. `text` is asked for only
    /// where a place is not measured since the last layout.
    pub(super) fn paint<A: Arity, T: LaidOutText>(
        &self,
        ctx: &mut PaintContext<'_, A>,
        scroll: Offset,
        text: impl FnOnce() -> T,
    ) {
        let text = LazyCell::new(text);
        for measured_leader in &self.0 {
            let Some(place) = measured_leader.place(|| LazyCell::force(&text)) else {
                continue;
            };
            let leader = LeaderLayer::with_offset(
                measured_leader.leader.link,
                place.size,
                place.origin + scroll,
            )
            .with_parts(Arc::clone(&place.parts));
            ctx.publish_leader(leader);
        }
    }
}

impl MeasuredLeader {
    fn forget(&mut self) {
        if let Some(Some(place)) = self.at.take() {
            self.before = Some(place.parts);
        }
    }

    fn place<'t, T: LaidOutText + 't>(&self, text: impl FnOnce() -> &'t T) -> Option<&Place> {
        self.at
            .get_or_init(|| {
                let (at, parts) = measure(text(), &self.leader.place)?;
                let parts = match &self.before {
                    Some(before) if **before == parts => Arc::clone(before),
                    _ => Arc::new(parts),
                };
                Some(Place {
                    origin: Offset::new(at.left(), at.top()),
                    size: at.size(),
                    parts,
                })
            })
            .as_ref()
    }
}

/// The rectangle over `place` in the space of `text`, and its ends and boxes from that rectangle's
/// corner.
fn measure(text: &impl LaidOutText, place: &AnchoredText) -> Option<(Rect, LeaderParts)> {
    let (over, start, end, mut fragments) = match place {
        AnchoredText::Caret(position) => {
            let caret = end_at(text, *position);
            (caret.rect, caret, caret, Vec::new())
        }
        AnchoredText::Range(range) => {
            let Range { start, end } = shown_range(text, range)?;
            let shown = text.shown();
            let boxes: Vec<TextBox> = text
                .boxes(start..end)
                .into_iter()
                .filter_map(|part| {
                    let rect = match shown {
                        Some(shown) => part.rect.intersect(&shown)?,
                        None => part.rect,
                    };
                    (rect.width() > ROUNDING && rect.height() > ROUNDING)
                        .then(|| TextBox::new(rect, part.direction))
                })
                .collect();
            let over = boxes
                .iter()
                .map(|part| part.rect)
                .reduce(|over, rect| over.union(&rect))?;
            // The start stands on the line after it and the end on the line it ends, so an end at
            // a soft wrap stays with its glyphs.
            (
                over,
                end_at(text, TextPosition::downstream(start)),
                end_at(text, TextPosition::upstream(end)),
                boxes,
            )
        }
    };
    let corner = Offset::new(-over.left(), -over.top());
    let from_corner =
        |part: TextBox| TextBox::new(part.rect.translate_offset(corner), part.direction);
    for part in &mut fragments {
        *part = from_corner(*part);
    }
    let finite = |rect: Rect| {
        [rect.left(), rect.top(), rect.right(), rect.bottom()]
            .into_iter()
            .all(f64::is_finite)
    };
    (finite(over) && finite(start.rect) && finite(end.rect)).then(|| {
        (
            over,
            LeaderParts::new(from_corner(start), from_corner(end), fragments.into()),
        )
    })
}

/// The bytes `range` marks: from grapheme to grapheme, without the line breaks at its ends, which
/// draw nothing, and with an ellipsis that stands for some of it whole, as one character is. `None`
/// where that leaves nothing the text shows; blanks alone beside an ellipsis are nothing.
fn shown_range(text: &impl LaidOutText, range: &Range<usize>) -> Option<Range<usize>> {
    let plain = text.text();
    let glyphs = |start: usize, end: usize| plain.get(start..end).unwrap_or_default();
    let (start, end) = (
        grapheme_floor(plain, range.start),
        grapheme_floor(plain, range.end),
    );
    let mut start = end - glyphs(start, end).trim_start_matches(is_line_break).len();
    let mut end = start + glyphs(start, end).trim_end_matches(is_line_break).len();
    let marked = start..end;
    let (mut shown, mut after) = (false, start);
    for hidden in text.hidden() {
        if hidden.end <= marked.start || marked.end <= hidden.start {
            continue;
        }
        shown |= glyphs(after, hidden.start).contains(|c: char| !c.is_whitespace());
        after = hidden.end;
        start = start.min(hidden.start);
        end = end.max(hidden.end);
    }
    let beside_hidden = after > marked.start;
    // Without an ellipsis the range starts with a glyph: its first line breaks are cut off above.
    shown |= glyphs(after, marked.end).contains(|c: char| !(beside_hidden && c.is_whitespace()));
    shown.then_some(start..end)
}

/// The caret at `position` with the direction of the run it stands in: that of the grapheme its
/// affinity leans to, else of the one on its other side, else the paragraph's.
fn end_at(text: &impl LaidOutText, position: TextPosition) -> TextBox {
    let plain = text.text();
    let asked = grapheme_floor(plain, position.offset);
    let offset = asked.min(text.laid_end());
    // Past the last line kept, a caret stands behind that line's last character.
    let affinity = if offset < asked {
        TextAffinity::Upstream
    } else {
        position.affinity
    };
    let after = offset..next_grapheme_boundary(plain, offset);
    let before = previous_grapheme_boundary(plain, offset)..offset;
    let beside = match affinity {
        TextAffinity::Downstream => [after, before],
        TextAffinity::Upstream => [before, after],
    };
    let direction = beside
        .into_iter()
        .filter(|range| !range.is_empty())
        .find_map(|range| text.boxes(range).first().map(|part| part.direction))
        .unwrap_or_else(|| text.direction());
    TextBox::new(text.caret(TextPosition { offset, affinity }), direction)
}

/// The links the leaders are published under, in the order given.
impl Seq for TextLeaders {
    fn each(&self, item: &mut dyn FnMut(Value<'_>)) {
        for leader in self.iter() {
            item(leader.link.to_value());
        }
    }
}

impl FieldValue for TextLeaders {
    fn payload(&self) -> Payload<'_> {
        Payload::Seq(self)
    }
}
