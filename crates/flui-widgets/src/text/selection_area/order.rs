//! The order a [`SelectionArea`](super::SelectionArea) reads its texts in, and where two
//! positions fall in it (ADR-0452 §6).
//!
//! A text nested in another, as one inside a widget among a paragraph's words, stands in the
//! character of its host's placeholder: after the position before that character and before the
//! position after it. The texts of the area with no host follow each other as whole texts.

use std::cmp::Ordering;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::geometry::Rect;
use flui_foundation::{RenderId, TextDirection};
use flui_objects::{RenderParagraph, SubtreeAnchor};
use flui_painting::text_boundaries;
use flui_painting::typography::{PlaceholderOrdinal, PlaceholderSpan};
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::traits::RenderBox;
use flui_semantics::{DocumentPosition, DocumentSelection, SemanticsAnchor};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{SelectableEntry, SelectionModel};

/// The text an inline child stands in, and the child's ordinal among that text's measured
/// placeholders.
#[derive(Clone, PartialEq)]
pub(super) struct InlineHost {
    pub(super) text: SemanticsAnchor,
    pub(super) ordinal: PlaceholderOrdinal,
}

/// Where a nested text stands: its host, by its place in the order, and the byte of the host's
/// placeholder.
#[derive(Clone, Copy)]
struct Standing {
    host: usize,
    byte: usize,
}

/// A presented text at its place in the order, with its plain text as of now and
/// the byte its laid-out text ends at: a line limit can show less than the
/// whole text, and the keys move only through what is shown.
pub(super) struct Ordered {
    pub(super) entry: Rc<SelectableEntry>,
    /// The entry's index in the registry.
    pub(super) index: usize,
    pub(super) text: Rc<str>,
    pub(super) shown: usize,
    /// `None` for a text of the area's own.
    standing: Option<Standing>,
}

impl Ordered {
    /// The position at `byte` of this text.
    pub(super) fn at(&self, byte: usize) -> DocumentPosition {
        DocumentPosition::new(self.entry.anchor.clone(), byte)
    }
}

/// The part of one text a selection covers: the text's place in the order, the bytes its layout
/// shows of that part, and whether the part runs on to the text's end rather than stopping at
/// the selection's later end.
pub(super) struct Covered {
    pub(super) rank: usize,
    pub(super) range: Range<usize>,
    pub(super) to_end: bool,
}

/// A position as the places it is found at from the outermost text inwards: compared item by
/// item, two of them order their positions.
type Path = SmallVec<[usize; 8]>;

/// The bytes a placeholder's character takes in its text.
const CHARACTER: usize = PlaceholderSpan::TEXT.len();

/// The presented texts of an area, in the order a reader takes them: each nested text follows
/// its host, by its ordinal.
pub(super) struct ReadingOrder {
    texts: Vec<Ordered>,
}

impl std::ops::Deref for ReadingOrder {
    type Target = [Ordered];

    fn deref(&self) -> &[Ordered] {
        &self.texts
    }
}

impl ReadingOrder {
    /// The place of the text `at` is in.
    pub(super) fn rank_of(&self, at: &DocumentPosition) -> Option<usize> {
        self.iter().position(|text| text.entry.anchor == *at.text())
    }

    /// The path of `byte` of the text at `rank`.
    fn path(&self, rank: usize, byte: usize) -> Path {
        // A position in a text is followed by 0 and one inside the placeholder at its byte by 1,
        // so the second reads after the first and before the next character's.
        let mut path = match self[rank].standing {
            None => Path::new(),
            Some(standing) => {
                let mut path = self.path(standing.host, standing.byte);
                path.pop();
                path.push(1);
                path
            }
        };
        path.extend([rank, byte, 0]);
        path
    }

    /// Where `a` and `b` fall in the order. A position in a text that is not presented reads
    /// before every one that is.
    pub(super) fn compare(&self, a: &DocumentPosition, b: &DocumentPosition) -> Ordering {
        let path = |at: &DocumentPosition| self.rank_of(at).map(|rank| self.path(rank, at.byte()));
        path(a).cmp(&path(b))
    }

    /// `a` and `b`, the one a reader meets first before the other.
    pub(super) fn sorted<'s>(
        &self,
        a: &'s DocumentPosition,
        b: &'s DocumentPosition,
    ) -> (&'s DocumentPosition, &'s DocumentPosition) {
        if self.compare(b, a) == Ordering::Less {
            (b, a)
        } else {
            (a, b)
        }
    }

    /// How many texts the text at `rank` is nested in.
    pub(super) fn depth(&self, rank: usize) -> usize {
        self[rank]
            .standing
            .map_or(0, |standing| 1 + self.depth(standing.host))
    }

    /// The place of the text with no host that `rank` is, or is nested in, and the byte of it
    /// that `byte` of the text at `rank` stands at.
    pub(super) fn outermost(&self, rank: usize, byte: usize) -> (usize, usize) {
        match self[rank].standing {
            None => (rank, byte),
            Some(standing) => self.outermost(standing.host, standing.byte),
        }
    }

    /// The places of the texts with no host, in order.
    pub(super) fn outer(&self) -> impl DoubleEndedIterator<Item = usize> {
        (0..self.len()).filter(|&rank| self[rank].standing.is_none())
    }

    /// The places of the texts that stand in the placeholder at `byte` of the text at `host`, in
    /// order.
    pub(super) fn nested_at(
        &self,
        host: usize,
        byte: usize,
    ) -> impl DoubleEndedIterator<Item = usize> {
        (host + 1..self.len()).filter(move |&rank| {
            self[rank]
                .standing
                .is_some_and(|standing| standing.host == host && standing.byte == byte)
        })
    }

    /// The position a step forward from `byte` of the text at `rank`, by character or by word;
    /// `None` at the end of the last text.
    ///
    /// The step goes into the first text nested in a placeholder, from the end of a nested text
    /// to the next one there or to its host after the placeholder, over a placeholder that holds
    /// no text as over one character, and from the end of a text with no host to the next one.
    pub(super) fn after(
        &self,
        rank: usize,
        byte: usize,
        by_word: bool,
    ) -> Option<DocumentPosition> {
        let text = self.shown_text(rank);
        if byte >= text.len() {
            return Some(match self[rank].standing {
                None => self[self.outer().find(|&next| next > rank)?].at(0),
                Some(Standing { host, byte }) => {
                    match self.nested_at(host, byte).find(|&next| next > rank) {
                        Some(next) => self[next].at(0),
                        None => self[host].at(byte + CHARACTER),
                    }
                }
            });
        }
        if let Some(nested) = self.nested_at(rank, byte).next() {
            return Some(self[nested].at(0));
        }
        let mut next = if by_word {
            text_boundaries::next_word_start(text, byte)
        } else {
            text_boundaries::next_grapheme_boundary(text, byte)
        };
        for &(placeholder, _) in &*self[rank].entry.placeholders.borrow() {
            // Each side of a placeholder is a stop of a word step.
            for side in [placeholder, placeholder + CHARACTER] {
                if byte < side && side < next {
                    next = side;
                }
            }
        }
        Some(self[rank].at(next))
    }

    /// The position a step back from `byte` of the text at `rank`: [`after`](Self::after) the
    /// other way. `None` at the start of the first text.
    pub(super) fn before(
        &self,
        rank: usize,
        byte: usize,
        by_word: bool,
    ) -> Option<DocumentPosition> {
        let end_of = |rank: usize| self[rank].at(self[rank].shown);
        if byte == 0 {
            return Some(match self[rank].standing {
                None => end_of(self.outer().rfind(|&previous| previous < rank)?),
                Some(Standing { host, byte }) => {
                    match self
                        .nested_at(host, byte)
                        .rfind(|&previous| previous < rank)
                    {
                        Some(previous) => end_of(previous),
                        None => self[host].at(byte),
                    }
                }
            });
        }
        let nested = byte
            .checked_sub(CHARACTER)
            .and_then(|placeholder| self.nested_at(rank, placeholder).next_back());
        if let Some(nested) = nested {
            return Some(end_of(nested));
        }
        let text = self.shown_text(rank);
        let mut previous = if by_word {
            text_boundaries::previous_word_start(text, byte)
        } else {
            text_boundaries::previous_grapheme_boundary(text, byte)
        };
        for &(placeholder, _) in &*self[rank].entry.placeholders.borrow() {
            for side in [placeholder, placeholder + CHARACTER] {
                if previous < side && side < byte {
                    previous = side;
                }
            }
        }
        Some(self[rank].at(previous))
    }

    /// The text at `rank` as far as its layout shows it: a line limit's hidden tail is never
    /// stepped through, and crossing happens at the shown end.
    pub(super) fn shown_text(&self, rank: usize) -> &str {
        let text = &self[rank];
        text.text.get(..text.shown).unwrap_or(&text.text)
    }

    /// The selection of every text whole; `None` where there is none.
    pub(super) fn whole(&self) -> Option<DocumentSelection> {
        let first = self.outer().next()?;
        let last = self.outer().next_back()?;
        Some(DocumentSelection::new(
            self[first].at(0),
            self[last].at(self[last].shown),
        ))
    }

    /// The byte of the text at `rank` where the position at `(at, byte)` stands, when it is in
    /// that text or in one nested in it: `inside` picks it from the bytes of the placeholder's
    /// character.
    fn stands_in(
        &self,
        rank: usize,
        (mut at, mut byte): (usize, usize),
        inside: impl Fn(Range<usize>) -> usize,
    ) -> Option<usize> {
        if at == rank {
            return Some(byte);
        }
        while let Some(standing) = self[at].standing {
            (at, byte) = (standing.host, standing.byte);
            if at == rank {
                return Some(inside(byte..byte + CHARACTER));
            }
        }
        None
    }

    /// The parts of the texts between `anchor` and `focus`, in order, and whether the focus reads
    /// before the anchor; `None` where the two are one place or one is in no presented text.
    ///
    /// A text with no host between the two has a part, an empty one too, and a nested text one
    /// that is not empty. An end inside a nested text is, for its host, the edge of the
    /// placeholder away from the selection. Each text
    /// contributes only what its layout shows: the lines a line limit cuts are not in its runs, so
    /// they are neither reported nor highlighted.
    fn covered(
        &self,
        anchor: &DocumentPosition,
        focus: &DocumentPosition,
    ) -> Option<(Vec<Covered>, bool)> {
        let place = |at: &DocumentPosition| Some((self.rank_of(at)?, at.byte()));
        let (anchor, focus) = (place(anchor)?, place(focus)?);
        let path = |(rank, byte)| self.path(rank, byte);
        let ((from, first), (to, last), backward) = {
            let (a, b) = (path(anchor), path(focus));
            match a.cmp(&b) {
                Ordering::Equal => return None,
                Ordering::Less => ((anchor, a), (focus, b), false),
                Ordering::Greater => ((focus, b), (anchor, a), true),
            }
        };
        let part = |rank: usize| {
            let text = &self[rank];
            let start = self.stands_in(rank, from, |character| character.end);
            let end = self.stands_in(rank, to, |character| character.start);
            if start.is_none() || end.is_none() {
                // Neither end is in it: it lies whole on one side of that end.
                let whole = self.path(rank, 0);
                if (start.is_none() && whole < first) || (end.is_none() && whole > last) {
                    return None;
                }
            }
            if let (Some(start), Some(end)) = (start, end)
                && start > end
            {
                return None;
            }
            let start = start.unwrap_or(0).min(text.shown);
            let range = start..end.unwrap_or(text.shown).min(text.shown).max(start);
            (text.standing.is_none() || !range.is_empty()).then_some(Covered {
                rank,
                range,
                to_end: end.is_none(),
            })
        };
        Some(((0..self.len()).filter_map(part).collect(), backward))
    }

    /// Where the bytes `parts` cover start and end, each as a text's place and a byte of it;
    /// `None` where they cover none.
    fn bounds(&self, parts: &[Covered]) -> Option<((usize, usize), (usize, usize))> {
        let filled = || parts.iter().filter(|part| !part.range.is_empty());
        let start = filled().min_by_key(|part| self.path(part.rank, part.range.start))?;
        let end = filled().max_by_key(|part| self.path(part.rank, part.range.end))?;
        Some(((start.rank, start.range.start), (end.rank, end.range.end)))
    }

    /// Whether the text at `rank` stands in a placeholder that `parts` cover: its host highlights
    /// the whole of it.
    fn is_highlighted_by_its_host(&self, rank: usize, parts: &[Covered]) -> bool {
        self[rank].standing.is_some_and(|standing| {
            parts.iter().any(|part| {
                part.rank == standing.host
                    && part.range.start <= standing.byte
                    && standing.byte + CHARACTER <= part.range.end
            })
        })
    }

    /// The text of `parts`: a line break between two texts with no host, and a nested text's at
    /// its placeholder, whose character is left out. Two texts in one placeholder have a space
    /// between them.
    fn joined(&self, parts: &[Covered]) -> String {
        let mut by_rank: Vec<Option<&Covered>> = vec![None; self.len()];
        for part in parts {
            by_rank[part.rank] = Some(part);
        }
        // What a text writes, it does so for the ones nested in it too.
        let mut writes: Vec<bool> = by_rank.iter().map(Option::is_some).collect();
        for rank in (0..self.len()).rev() {
            if let (true, Some(standing)) = (writes[rank], self[rank].standing) {
                writes[standing.host] = true;
            }
        }
        let bytes = parts.iter().map(|part| part.range.len() + 1).sum();
        let mut text = String::with_capacity(bytes);
        for (at, rank) in self.outer().filter(|&rank| writes[rank]).enumerate() {
            if at > 0 {
                text.push('\n');
            }
            self.write(rank, &by_rank, &writes, &mut text);
        }
        text
    }

    fn write(&self, rank: usize, parts: &[Option<&Covered>], writes: &[bool], into: &mut String) {
        let own = &self[rank].text;
        let mut left = parts[rank].map_or(0..0, |part| part.range.clone());
        let take = |range: Range<usize>, into: &mut String| {
            into.push_str(own.get(range).unwrap_or_default());
        };
        for &(byte, ordinal) in &*self[rank].entry.placeholders.borrow() {
            if byte >= left.start {
                let before = left.start..byte.min(left.end);
                left.start = (byte + CHARACTER).min(left.end);
                take(before, into);
            }
            if ordinal.is_some() {
                let nested = self.nested_at(rank, byte).filter(|&nested| writes[nested]);
                for (at, nested) in nested.enumerate() {
                    if at > 0 {
                        into.push(' ');
                    }
                    self.write(nested, parts, writes, into);
                }
            }
        }
        take(left, into);
    }
}

/// The parts of an area's texts a selection covers, in the order they were read in.
pub(super) struct Coverage {
    pub(super) order: ReadingOrder,
    parts: Vec<Covered>,
    /// Whether the selection's focus reads before its anchor.
    pub(super) backward: bool,
}

impl Coverage {
    /// Where the selected bytes start and end, each as a text's place in the order and a byte of
    /// it; `None` where no byte is selected.
    pub(super) fn bounds(&self) -> Option<((usize, usize), (usize, usize))> {
        self.order.bounds(&self.parts)
    }

    /// The selected text.
    pub(super) fn text(&self) -> String {
        self.order.joined(&self.parts)
    }

    /// The parts to highlight, each once: a text nested in a placeholder its host's part covers
    /// has none, since the host highlights the whole of the placeholder.
    pub(super) fn highlighted(&self) -> impl Iterator<Item = &Covered> {
        self.parts.iter().filter(|part| {
            !part.range.is_empty()
                && !self
                    .order
                    .is_highlighted_by_its_host(part.rank, &self.parts)
        })
    }
}

impl SelectionModel {
    /// What `selection` covers of the presented texts; `None` when it covers none.
    pub(super) fn covered(&self, selection: &DocumentSelection) -> Option<Coverage> {
        let order = self.ordered();
        let (parts, backward) = order.covered(selection.anchor(), selection.focus())?;
        Some(Coverage {
            order,
            parts,
            backward,
        })
    }

    /// The presented texts in the order a reader takes them, so the text reported for a selection
    /// is the text an adapter selected and the text the pointer selects. While semantics is on,
    /// that is the last publication's order: the assembly orders a document's
    /// texts by [`reading_order`](flui_semantics::reading_order) after any sort keys, and a
    /// text it does not publish (offstage, excluded, silenced) is left out.
    /// Without it, the same function orders the texts' laid-out boxes, and
    /// texts beneath an ancestor that leaves its subtree out of semantics are
    /// left out; texts not laid out yet read last, in registration order.
    ///
    /// That orders the texts with no host, and those that stand in one placeholder. A nested text
    /// is presented where its host is and shows the placeholder.
    pub(super) fn ordered(&self) -> ReadingOrder {
        let entries = self.registry.entries.borrow().clone();
        let pipeline = self.pipeline.borrow().clone();
        let direction = self.direction.get();
        let texts = pipeline
            .and_then(|pipeline| {
                pipeline.try_with_layout(|owner| {
                    let published = owner.semantics_owner().and_then(|semantics| {
                        let of =
                            |entry: &Rc<SelectableEntry>| semantics.document_texts(&entry.anchor);
                        entries.iter().find_map(of)
                    });
                    let laid_out = LaidOut {
                        owner,
                        entries: &entries,
                        direction,
                        published: published.as_deref(),
                    };
                    nested_in_order(&entries, Some(&laid_out))
                })
            })
            .unwrap_or_else(|| nested_in_order(&entries, None));
        ReadingOrder { texts }
    }
}

/// `entries` in order, each nested text after its host: as `laid_out` orders them, or as they are
/// where no layout can be read.
fn nested_in_order(
    entries: &[Rc<SelectableEntry>],
    laid_out: Option<&LaidOut<'_>>,
) -> Vec<Ordered> {
    let presented = |indices: Vec<usize>| match laid_out {
        Some(laid_out) => laid_out.presented(indices),
        None => indices,
    };
    let mut outer = Vec::with_capacity(entries.len());
    let mut nested: Vec<usize> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if entry.host.borrow().is_some() {
            nested.push(index);
        } else {
            outer.push(index);
        }
    }
    let mut beneath: FxHashMap<SemanticsAnchor, Vec<(usize, PlaceholderOrdinal)>> =
        FxHashMap::default();
    if !nested.is_empty() {
        for index in presented(nested) {
            if let Some(host) = &*entries[index].host.borrow() {
                let group = beneath.entry(host.text.clone()).or_default();
                group.push((index, host.ordinal));
            }
        }
        for group in beneath.values_mut() {
            group.sort_by_key(|&(_, ordinal)| ordinal);
        }
    }
    let mut texts = Vec::with_capacity(entries.len());
    // Taken from the end, so a text's nested ones come before the next text.
    let mut next: Vec<(usize, Option<Standing>)> = presented(outer)
        .into_iter()
        .rev()
        .map(|index| (index, None))
        .collect();
    while let Some((index, standing)) = next.pop() {
        let entry = &entries[index];
        let rank = texts.len();
        let paragraph = laid_out.and_then(|laid_out| paragraph_of(laid_out.owner, &entry.subtree));
        // Removed, so a stale pair of hosts that name each other ends here.
        if let Some(group) = beneath.remove(&entry.anchor) {
            let placeholders = entry.placeholders.borrow();
            let shows = |ordinal: PlaceholderOrdinal| {
                paragraph.is_none_or(|(id, paragraph)| {
                    let size = laid_out.and_then(|laid_out| laid_out.owner.box_size(id));
                    paragraph.visits_child_for_semantics(ordinal.index(), size.unwrap_or_default())
                })
            };
            next.extend(group.into_iter().rev().filter_map(|(index, ordinal)| {
                let &(byte, _) = placeholders.iter().find(|(_, own)| *own == Some(ordinal))?;
                shows(ordinal).then_some((index, Some(Standing { host: rank, byte })))
            }));
        }
        let text = Rc::clone(&entry.text.borrow());
        let shown = paragraph.and_then(|(_, paragraph)| shown_end(paragraph));
        texts.push(Ordered {
            entry: Rc::clone(entry),
            index,
            shown: shown.unwrap_or(text.len()).min(text.len()),
            text,
            standing,
        });
    }
    texts
}

/// The laid-out texts of an area.
struct LaidOut<'a> {
    owner: &'a PipelineOwner,
    entries: &'a [Rc<SelectableEntry>],
    direction: TextDirection,
    /// The texts of the document as the last publication lists them, while semantics is on.
    published: Option<&'a [SemanticsAnchor]>,
}

impl LaidOut<'_> {
    /// Those of the texts at `indices` that are presented, in the order a reader takes them where
    /// no one stands in another.
    fn presented(&self, mut indices: Vec<usize>) -> Vec<usize> {
        let Some(published) = self.published else {
            indices.retain(|&index| !hidden(self.owner, &self.entries[index].subtree));
            let boxes: Vec<Rect> = indices
                .iter()
                .map(|&index| self.laid_out_box(index))
                .collect();
            return flui_semantics::reading_order(&boxes, self.direction)
                .into_iter()
                .map(|at| indices[at])
                .collect();
        };
        let anchor = |index: usize| &self.entries[index].anchor;
        let mut ordered: Vec<usize> = if indices.len() > 8 {
            let by_anchor: FxHashMap<&SemanticsAnchor, usize> = indices
                .iter()
                .map(|&index| (anchor(index), index))
                .collect();
            published
                .iter()
                .filter_map(|text| by_anchor.get(text).copied())
                .collect()
        } else {
            published
                .iter()
                .filter_map(|text| indices.iter().copied().find(|&index| anchor(index) == text))
                .collect()
        };
        // Empty paragraphs intentionally emit no semantics node,
        // so `document_texts` omits them. Re-insert visible empty
        // entries in layout reading order so multi-line copy
        // preserves blank lines regardless of semantics state.
        indices.retain(|&index| {
            !ordered.contains(&index)
                && !hidden(self.owner, &self.entries[index].subtree)
                && self.entries[index].text.borrow().is_empty()
        });
        for empty in indices {
            let empty_box = self.laid_out_box(empty);
            let insert_at = ordered
                .iter()
                .position(|&other| {
                    let boxes = [empty_box, self.laid_out_box(other)];
                    let pair = flui_semantics::reading_order(&boxes, self.direction);
                    pair.first() == Some(&0)
                })
                .unwrap_or(ordered.len());
            ordered.insert(insert_at, empty);
        }
        ordered
    }

    fn laid_out_box(&self, index: usize) -> Rect {
        laid_out_box(self.owner, &self.entries[index].subtree).unwrap_or(UNPLACED)
    }
}

/// The box of a text not laid out yet: no edge is finite, so it reads after
/// the laid-out ones.
const UNPLACED: Rect = Rect::from_ltrb(f64::NAN, f64::NAN, f64::NAN, f64::NAN);

/// The paragraph of a registered text and its render node, which it
/// publishes in `subtree` while it is mounted.
pub(super) fn paragraph_of<'a>(
    owner: &'a PipelineOwner,
    subtree: &SubtreeAnchor,
) -> Option<(RenderId, &'a RenderParagraph)> {
    let id = subtree.get()?;
    let paragraph = owner
        .render_tree()
        .get(id)?
        .as_box()?
        .render_object()
        .downcast_ref::<RenderParagraph>()?;
    Some((id, paragraph))
}

/// Where `paragraph`'s laid-out text ends: its last shown line's end, which
/// a line limit puts before the authored text's end.
fn shown_end(paragraph: &RenderParagraph) -> Option<usize> {
    let painter = paragraph.painter();
    if !painter.has_layout() {
        return None;
    }
    painter
        .line_layouts()
        .iter()
        .map(|line| line.runs.last().map_or(line.start, |run| run.range().end))
        .max()
}

/// The box in which the paragraph published in `subtree` shows its text, in the
/// render root's space; `None` before its layout.
fn laid_out_box(owner: &PipelineOwner, subtree: &SubtreeAnchor) -> Option<Rect> {
    let (node, paragraph) = paragraph_of(owner, subtree)?;
    if !paragraph.painter().has_layout() {
        return None;
    }
    let to_root = owner.transform_to(node, owner.root_id()?)?;
    let shown = paragraph.shown_bounds(owner.box_size(node)?);
    let rect = to_root.transform_rect(&shown);
    rect.is_finite().then_some(rect)
}

/// Whether the paragraph published in `subtree` is mounted beneath an
/// ancestor that leaves its subtree out of semantics. A text not in the render tree yet is
/// not hidden: it reads after the laid-out ones.
fn hidden(owner: &PipelineOwner, subtree: &SubtreeAnchor) -> bool {
    let tree = owner.render_tree();
    let Some(mut at) = subtree.get() else {
        return false;
    };
    loop {
        let Some(node) = tree.get(at) else {
            return false;
        };
        if node.excludes_semantics_subtree() {
            return true;
        }
        let Some(parent) = tree.parent(at) else {
            return false;
        };
        at = parent;
    }
}
