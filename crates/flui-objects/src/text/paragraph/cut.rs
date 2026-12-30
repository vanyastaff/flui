//! What a paragraph's box does not show of its text, and who is told of it.

use std::ops::Range;
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::traits::{ContentFit, UnfitPart, UnfitText};

use super::RenderParagraph;

/// Told, after a layout that changed it, whether a paragraph's text is cut: whether its box leaves
/// some of the text out ([`RenderParagraph::is_cut`]).
///
/// It runs inside layout, so it records the answer and schedules work; it does not change the tree.
#[derive(Clone)]
pub struct TextCutListener(Rc<dyn Fn(bool)>);

impl TextCutListener {
    /// A listener that runs `listener` with the answer.
    #[must_use]
    pub fn new(listener: impl Fn(bool) + 'static) -> Self {
        Self(Rc::new(listener))
    }
}

impl std::fmt::Debug for TextCutListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextCutListener").finish_non_exhaustive()
    }
}

/// A listener and what it was last told: `None` until a layout tells it.
#[derive(Debug)]
pub(super) struct ToldOfCut {
    listener: TextCutListener,
    told: Option<bool>,
}

/// The lines of a text that has no room in its box.
struct Misfit {
    lines: Rect,
    /// `max_lines` leaves words out with no ellipsis for them.
    drops_lines: bool,
    /// A line stands past a side of the box, or loses a visible part of its height below.
    spills: bool,
}

impl RenderParagraph {
    /// What has no room in a box of `size`; `None` where all has, or an ellipsis stands for the
    /// rest.
    ///
    /// A line may lose a tenth of its height below and still be shown: the room under a line's
    /// glyphs is its leading and the empty part of its descent, so a style of 16.8 px lines in a
    /// row 16 px high loses nothing anyone reads.
    fn misfit(&self, size: Size) -> Option<Misfit> {
        /// The part of a line's height it may lose.
        const EMPTY_BELOW: f64 = 0.1;
        /// How far past a side a line may stand, in logical pixels: less than anyone sees.
        const BESIDE: f64 = 0.5;
        let exceeds = self.painter.did_exceed_max_lines() && !self.painter.overflow().is_ellipsis();
        if !exceeds && !self.painter.overflows(size) {
            return None;
        }
        let text = self.plain_text();
        // White space is no loss, nor are the empty lines it leaves: a text may end in a line break.
        let has_words = |of: Range<usize>| text.get(of).is_some_and(|part| !part.trim().is_empty());
        let mut kept = 0;
        let mut lines = Rect::ZERO;
        let mut loses_a_line = false;
        for line in self.painter.line_metrics() {
            kept = line.end_including_newline;
            if !has_words(line.start_index..kept) {
                continue;
            }
            let bottom = line.baseline + line.descent;
            lines.min.x = lines.min.x.min(line.left);
            lines.max.x = lines.max.x.max(line.left + line.width);
            lines.max.y = lines.max.y.max(bottom);
            loses_a_line |= bottom - size.height > line.height * EMPTY_BELOW;
        }
        let drops_lines = exceeds && has_words(kept..text.len());
        let spills = loses_a_line || lines.min.x < -BESIDE || lines.max.x > size.width + BESIDE;
        (drops_lines || spills).then_some(Misfit {
            lines,
            drops_lines,
            spills,
        })
    }

    /// How the text stands in a box of `size`.
    ///
    /// A text whose lines stand past the box, or past the most it may keep, has no room, unless an
    /// ellipsis stands for the rest: then whoever reads it sees that there is more.
    pub(super) fn fit(&self, size: Size) -> ContentFit {
        if !self.painter.has_layout() {
            return ContentFit::AwaitsLayout;
        }
        let Some(misfit) = self.misfit(size) else {
            return ContentFit::Unjudged;
        };
        let text = self.plain_text();
        if text.trim().is_empty() {
            return ContentFit::Unjudged;
        }
        let rest = if misfit.spills && self.keeps_within(size).is_none() {
            UnfitPart::PaintedPast
        } else if misfit.drops_lines {
            UnfitPart::LeftOut
        } else {
            UnfitPart::Clipped
        };
        ContentFit::Text(UnfitText::new(text, misfit.lines.size(), rest))
    }

    /// Whether a box of `size` leaves some of the text out: an ellipsis stands for it, `max_lines`
    /// drops it, or the edge of the box clips it. Text that stands past the box and is drawn there
    /// is not cut, and neither is what a clip above the paragraph hides.
    ///
    /// `false` before layout.
    #[must_use]
    pub fn is_cut(&self, size: Size) -> bool {
        if !self.painter.has_layout() || self.plain_text().trim().is_empty() {
            return false;
        }
        self.painter.hidden_text().next().is_some()
            || self.misfit(size).is_some_and(|misfit| {
                misfit.drops_lines || (misfit.spills && self.keeps_within(size).is_some())
            })
    }

    /// Tells `listener`, after each layout that changes it, whether the text is cut. A new listener
    /// is told by the layout this asks for; the one that is set already keeps what it knows.
    pub fn set_cut_listener(&mut self, listener: Option<TextCutListener>) -> RenderUpdateImpact {
        let current = self.interaction().cut_listener.as_ref();
        match (current, &listener) {
            (None, None) => return RenderUpdateImpact::NONE,
            (Some(current), Some(new)) if Rc::ptr_eq(&current.listener.0, &new.0) => {
                return RenderUpdateImpact::NONE;
            }
            _ => {}
        }
        let is_told = listener.is_some();
        self.interaction_mut().cut_listener = listener.map(|listener| ToldOfCut {
            listener,
            told: None,
        });
        if is_told {
            RenderUpdateImpact::LAYOUT
        } else {
            RenderUpdateImpact::NONE
        }
    }

    /// Tells the listener whether the committed layout is cut at `size`, when that changed.
    pub(super) fn publish_cut(&mut self, size: Size) {
        let Some(told) = self.interaction().cut_listener.as_ref() else {
            return;
        };
        let is_cut = self.is_cut(size);
        if told.told == Some(is_cut) {
            return;
        }
        let listener = told.listener.clone();
        if let Some(told) = &mut self.interaction_mut().cut_listener {
            told.told = Some(is_cut);
        }
        (listener.0)(is_cut);
    }
}
