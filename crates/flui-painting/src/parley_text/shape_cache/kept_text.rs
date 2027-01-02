//! One kept text, in every box and by every rule it is kept laid out in.

use smallvec::SmallVec;

use super::super::shape::ParagraphSpec;
use super::kept_paragraph::KeptParagraph;
use super::{BoxSides, CacheLookup, LineRules};

/// How many boxes and rules one text is kept laid out in: a word at the right of a column has a layout
/// in each width of it. In one more it is laid out from its shaping by each painter, where no painter
/// has let go of another. A look for one of them, and one look of the hand, costs no more than these.
const MAX_LAYOUTS: usize = 16;

/// The kept layouts of a text. It is found while there is any of them, and each has the text
/// shaped, so the others are made from whichever is left.
pub(super) struct KeptText {
    /// Where it is looked for ([`SpecHashes`](super::SpecHashes)).
    pub(super) hash: u64,
    /// The first kept first; none only while the cache takes the text out.
    layouts: SmallVec<[KeptParagraph; 1]>,
}

impl KeptText {
    pub(super) fn new(hash: u64, layout: KeptParagraph) -> Self {
        Self {
            hash,
            layouts: smallvec::smallvec![layout],
        }
    }

    /// Whether it is the text of `spec`, shaped as `spec` says.
    pub(super) fn is_of(&self, spec: &ParagraphSpec<'_>) -> bool {
        self.layouts
            .first()
            .is_some_and(|layout| layout.is_of(spec))
    }

    /// What is held of the paragraph of `spec`, a layout of this text: where it is not kept itself,
    /// one of its rules around boxes of its sizes, and of those one whose lines the box of `spec`
    /// leaves as they are.
    pub(super) fn lookup(&mut self, spec: &ParagraphSpec<'_>) -> CacheLookup {
        let (rules, within) = (LineRules::of(spec), BoxSides::of(spec));
        // The first whose lines stand in the box, then the first a box can break: a label Parley set is
        // shaped again for that.
        let mut start: Option<(usize, bool)> = None;
        for (at, layout) in self.layouts.iter_mut().enumerate() {
            if !layout.is_by(rules, spec.inline_boxes) {
                continue;
            }
            if layout.is_within(within) {
                return CacheLookup::Paragraph(layout.found());
            }
            let stands = layout.stands_at(spec.max_width);
            if !stands && layout.breaks_by_a_shaping() {
                continue;
            }
            if start.is_none_or(|(_, before)| stands && !before) {
                start = Some((at, stands));
            }
        }
        if let Some((at, _)) = start {
            return CacheLookup::InAnotherBox(self.layouts[at].found());
        }
        let set = self.layouts.iter().position(|layout| !layout.is_label());
        let first = self.layouts.get_mut(set.unwrap_or_default());
        first.map_or(CacheLookup::Nothing, |layout| {
            CacheLookup::ByOtherRules(layout.found())
        })
    }

    /// Whether it is kept in a layout that has its lines, which any box and any rules can be found from.
    pub(super) fn has_lines(&self) -> bool {
        self.layouts.iter().any(|layout| !layout.is_label())
    }

    /// Makes room for one more layout, one that has the lines where `for_lines`: where there is none, of
    /// the one kept first of those no painter holds, but for the last lines of the text where a label asks,
    /// and for its first lines of any label. `false` where there is none to take.
    pub(super) fn make_room(&mut self, for_lines: bool) -> bool {
        if self.layouts.len() < MAX_LAYOUTS {
            return true;
        }
        // A text without its lines is shaped by each painter that needs them.
        let with_lines = self
            .layouts
            .iter()
            .filter(|layout| !layout.is_label())
            .count();
        let idle = self.layouts.iter().position(|layout| {
            let is_needed = with_lines == 1 && !for_lines && !layout.is_label();
            !layout.is_lent() && !is_needed
        });
        let label = (for_lines && with_lines == 0).then_some(0);
        let gone = idle.or(label);
        if let Some(gone) = gone {
            self.layouts.remove(gone);
        }
        gone.is_some()
    }

    /// Keeps `layout` too, of a spec [`lookup`](Self::lookup) had none for, in the room
    /// [`make_room`](Self::make_room) made.
    pub(super) fn keep(&mut self, layout: KeptParagraph) {
        self.layouts.push(layout);
    }

    /// Lets go of the layouts no painter holds and nothing has found since this last had them to
    /// take: one a painter holds is not asked. Whether there was any no painter holds.
    pub(super) fn let_go_of_unused(&mut self) -> bool {
        let mut any_idle = false;
        self.layouts.retain(|layout| {
            let is_lent = layout.is_lent();
            any_idle |= !is_lent;
            is_lent || layout.was_used()
        });
        any_idle
    }

    pub(super) fn has_no_layout(&self) -> bool {
        self.layouts.is_empty()
    }
}
