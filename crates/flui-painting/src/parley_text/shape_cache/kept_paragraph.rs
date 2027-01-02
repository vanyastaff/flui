//! A kept paragraph with its painting, and the holds of the cache and of the painters on it.

use std::sync::{Arc, OnceLock};

use super::super::glyph_fills::GlyphFills;
use super::super::inline_box::InlineBoxSpec;
use super::super::shape::{ParagraphLayout, ParagraphSpec};
use super::charge::{Charge, KeptTotals};
use super::{BoxSides, HeldBytes, LineRules, TextKey, painted_gradient_bytes};
use crate::display_list::ShapedParagraph;

/// A paragraph the cache keeps, laid out by `rules` in the box `within`.
struct SharedParagraph {
    rules: LineRules,
    within: BoxSides,
    /// Laid out and validated; its layout is the painters' too.
    paragraph: ParagraphLayout,
    /// What its lines were first painted as. Every layout of it that has not moved its lines
    /// paints that again, whatever it is drawn with, instead of collecting the glyphs once more.
    painted_paragraph: OnceLock<PaintedParagraph>,
    /// What it holds beside its shaping.
    own: Charge,
    shaping: Arc<KeptShaping>,
}

struct PaintedParagraph {
    fills: GlyphFills,
    paragraph: Arc<ShapedParagraph>,
}

/// What stands with a shaping, for all the kept paragraphs that share it.
pub(in crate::parley_text) struct KeptShaping {
    /// What it was shaped from.
    key: TextKey,
    charge: Charge,
}

impl KeptShaping {
    /// What a kept painting of its text may hold of gradients, which each paragraph of it is
    /// counted for.
    pub(super) fn painted_gradient_bytes(&self) -> usize {
        painted_gradient_bytes(self.key.gradients())
    }
}

/// The cache's hold on a paragraph it keeps.
pub(super) struct KeptParagraph {
    shared: Arc<SharedParagraph>,
    /// Whether it was found since the hand last had it to take. The hand leaves this as it is
    /// while a painter holds it, so one found on two pages outstays one kept on the last.
    is_used: bool,
}

/// A painter's hold on a kept paragraph, whose shaping it shares, and on its painting.
pub(in crate::parley_text) struct LentParagraph(Arc<SharedParagraph>);

impl KeptParagraph {
    /// What it takes itself, its paragraph's own fields included.
    pub(super) const BYTES: usize = size_of::<Self>() + size_of::<SharedParagraph>();

    /// Keeps `paragraph`, laid out from `spec`, from now on: it holds `bytes`, and counts in `kept`.
    pub(super) fn new(
        spec: &ParagraphSpec<'_>,
        paragraph: &ParagraphLayout,
        bytes: &HeldBytes,
        kept: &KeptTotals,
    ) -> Self {
        let own = Charge::new(bytes.own, kept);
        let shaping = paragraph.kept_shaping().unwrap_or_else(|| {
            Arc::new(KeptShaping {
                key: TextKey::of(spec),
                charge: Charge::new(bytes.shaping, kept),
            })
        });
        own.keep();
        shaping.charge.keep();
        kept.count(1);
        Self {
            shared: Arc::new(SharedParagraph {
                rules: LineRules::of(spec),
                within: BoxSides::of(spec),
                paragraph: paragraph.to_measure(),
                painted_paragraph: OnceLock::new(),
                own,
                shaping,
            }),
            is_used: false,
        }
    }

    /// Whether it is laid out from the text of `spec`, shaped as `spec` says, with a box where each
    /// of its boxes stands.
    pub(super) fn is_of(&self, spec: &ParagraphSpec<'_>) -> bool {
        let shaping = &self.shared.paragraph.shaping;
        self.shared.shaping.key.matches(spec, &shaping.text)
            && shaping.has_boxes_at_the_places_of(spec.inline_boxes)
    }

    /// Whether its lines are ended and placed by `rules`, around boxes as large and aligned as
    /// `boxes` are.
    pub(super) fn is_by(&self, rules: LineRules, boxes: &[InlineBoxSpec]) -> bool {
        self.shared.rules == rules && self.shared.paragraph.has_the_boxes(boxes)
    }

    pub(super) fn is_within(&self, within: BoxSides) -> bool {
        self.shared.within == within
    }

    /// Whether its lines are those of a box `max_width` wide too, as far as is known without a
    /// breaking and before it is cut or placed.
    pub(super) fn stands_at(&self, max_width: Option<f32>) -> bool {
        self.shared.paragraph.lines_stand_at(max_width)
    }

    /// Whether it is held as a label.
    pub(super) fn is_label(&self) -> bool {
        self.shared.paragraph.is_label()
    }

    /// Whether a box that ends its lines elsewhere has it shaped anew.
    pub(super) fn breaks_by_a_shaping(&self) -> bool {
        self.is_label() && !self.shared.paragraph.breaks_itself()
    }

    /// The paragraph for the painter that laid it out.
    pub(super) fn lend(&self) -> ParagraphLayout {
        self.shared.own.lend();
        self.shared.shaping.charge.lend();
        let lent = LentParagraph(Arc::clone(&self.shared));
        self.shared.paragraph.sharing(lent)
    }

    /// The paragraph for a painter that found it.
    pub(super) fn found(&mut self) -> ParagraphLayout {
        self.is_used = true;
        self.lend()
    }

    /// Whether a painter holds it.
    pub(super) fn is_lent(&self) -> bool {
        self.shared.own.is_lent()
    }

    /// Whether it was found since this was last asked.
    pub(super) fn was_used(&mut self) -> bool {
        std::mem::take(&mut self.is_used)
    }
}

impl Drop for KeptParagraph {
    fn drop(&mut self) {
        self.shared.own.let_go();
        self.shared.shaping.charge.let_go();
        self.shared.own.totals().count(-1);
    }
}

impl LentParagraph {
    /// What stands with its shaping, for another paragraph that shares it.
    pub(in crate::parley_text) fn shaping(&self) -> Arc<KeptShaping> {
        Arc::clone(&self.0.shaping)
    }

    /// The painting with `fills`: the one kept where it is with those, and otherwise the one
    /// `paint` builds. That is kept where none is and its gradients take no more than are counted
    /// for the paragraph; else it is the painter's own.
    pub(in crate::parley_text) fn painted(
        &self,
        fills: &GlyphFills,
        paint: impl FnOnce() -> ShapedParagraph,
    ) -> Arc<ShapedParagraph> {
        if let Some(painted_paragraph) = self.0.painted_paragraph.get() {
            if painted_paragraph.fills == *fills {
                return Arc::clone(&painted_paragraph.paragraph);
            }
            return Arc::new(paint());
        }
        let paragraph = Arc::new(paint());
        if painted_gradient_bytes(fills.gradients()) <= self.0.shaping.painted_gradient_bytes() {
            // One another holder of the lines kept meanwhile stays.
            let _ = self.0.painted_paragraph.set(PaintedParagraph {
                fills: fills.clone(),
                paragraph: Arc::clone(&paragraph),
            });
        }
        paragraph
    }
}

impl Drop for LentParagraph {
    fn drop(&mut self) {
        self.0.own.give_back();
        self.0.shaping.charge.give_back();
    }
}
