//! The order a [`SelectionArea`](super::SelectionArea) reads its texts in, and where two
//! positions fall in it (ADR-0452 §6).
//!
//! A text nested in another, as one inside a widget among a paragraph's words, stands in the
//! character of its host's placeholder: after the position before that character and before the
//! position after it. The texts of the area with no host follow each other as whole texts.
//!
//! A nested text that is not shown ([`shown`](super::shown)) keeps its place, so an end of the
//! selection in it still falls where its host has it. It is found by no pointer, stepped into by
//! no key and left out of a copy.

use flui_foundation::ShortSort as _;
use std::cmp::Ordering;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use flui_painting::text_boundaries;
use flui_painting::typography::{PlaceholderOrdinal, PlaceholderSpan, SharedText};
use flui_rendering::pipeline::PipelineOwner;
use flui_semantics::{DocumentPosition, DocumentSelection, SemanticsAnchor};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::covered_part::{CoverBound, CoveredPart};
use super::shown::{LaidParagraph, ShownContent, is_document_text, shown_end};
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

/// A text at its place in the order, with its plain text as of now and
/// the byte its laid-out text ends at: a line limit can show less than the
/// whole text, and the keys move only through what is shown.
pub(super) struct OrderedText {
    pub(super) entry: Rc<SelectableEntry>,
    /// The entry's index in the registry.
    pub(super) index: usize,
    pub(super) text: SharedText,
    pub(super) shown: usize,
    /// Whether the text is presented to who reads the area. Only a nested text can be in the
    /// order and not be.
    pub(super) presented: bool,
    /// `None` for a text of the area's own.
    standing: Option<Standing>,
}

impl OrderedText {
    /// The position at `byte` of this text.
    pub(super) fn at(&self, byte: usize) -> DocumentPosition {
        DocumentPosition::new(self.entry.anchor.clone(), byte)
    }
}

/// The part of one text a selection covers: the text's place in the order, the bytes of the part
/// and what bounds it.
pub(super) struct CoveredText {
    pub(super) rank: usize,
    /// The bytes between the two bounds.
    whole: Range<usize>,
    /// Those of them the layout of the text shows.
    pub(super) range: Range<usize>,
    from: CoverBound,
    to: CoverBound,
}

impl CoveredText {
    /// The part, for the entry of its text to hold.
    pub(super) fn part(&self) -> CoveredPart {
        CoveredPart::new(self.from.clone(), self.to.clone(), self.whole.clone())
    }
}

/// An end of a selection as one of the texts around it has it.
enum End {
    /// In this text, at the byte.
    In(usize),
    /// In the text that stands in this one's placeholder at the byte, or in one nested in that.
    Beside(SemanticsAnchor, usize),
}

/// A position as the places it is found at from the outermost text inwards: compared item by
/// item, two of them order their positions.
type Path = SmallVec<[usize; 8]>;

/// The bytes a placeholder's character takes in its text.
pub(super) const CHARACTER: usize = PlaceholderSpan::TEXT.len();

/// How far a step along the texts goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepSize {
    Character,
    /// To the start of a word.
    Word,
    /// Over the punctuation between two words, to the end of the next one or the start of the
    /// one before, as on macOS and iOS.
    LetteredWord,
}

/// The texts of an area, in the order a reader takes them: each nested text follows
/// its host, by its ordinal.
pub(super) struct ReadingOrder {
    texts: Vec<OrderedText>,
    by_anchor: FxHashMap<SemanticsAnchor, usize>,
}

impl std::ops::Deref for ReadingOrder {
    type Target = [OrderedText];

    fn deref(&self) -> &[OrderedText] {
        &self.texts
    }
}

impl ReadingOrder {
    fn from_texts(texts: Vec<OrderedText>) -> Self {
        let mut by_anchor =
            FxHashMap::with_capacity_and_hasher(texts.len(), rustc_hash::FxBuildHasher);
        for (rank, text) in texts.iter().enumerate() {
            by_anchor.insert(text.entry.anchor.clone(), rank);
        }
        Self { texts, by_anchor }
    }

    /// The place of the text `at` is in.
    pub(super) fn rank_of(&self, at: &DocumentPosition) -> Option<usize> {
        self.by_anchor.get(at.text()).copied()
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

    /// Where `a` and `b` fall in the order. A position in a text that has no place in it reads
    /// before every one in a text that has.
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

    /// The nearest presented text around the one at `rank`, with the byte of its placeholder that
    /// `rank` is in; `None` for a text with no host. The text of the area's own that a nested one is
    /// in is always presented.
    ///
    /// To who reads the area, `rank` stands there: a host between the two that is not presented, as
    /// a text its author silenced, is no place to be.
    fn presented_around(&self, rank: usize) -> Option<Standing> {
        let mut around = self[rank].standing?;
        while let (false, Some(further)) = (self[around.host].presented, self[around.host].standing)
        {
            around = further;
        }
        Some(around)
    }

    /// The places of the presented texts that the placeholder at `byte` of the text at `host`
    /// presents, in order: those a step goes into.
    fn nested_at(&self, host: usize, byte: usize) -> impl DoubleEndedIterator<Item = usize> {
        (host + 1..self.len()).filter(move |&rank| {
            self[rank].presented
                && self
                    .presented_around(rank)
                    .is_some_and(|around| around.host == host && around.byte == byte)
        })
    }

    /// The position a step forward from `byte` of the text at `rank`, by character or by word;
    /// `None` at the end of the last text.
    ///
    /// The step goes into the first text a placeholder presents, from the end of a nested text to
    /// the next one there or to its host after the placeholder, over a placeholder that presents no
    /// text as over one character, and from the end of a text with no host to the next one. From a
    /// text that is not presented it goes on as from the end of a nested one.
    pub(super) fn after(
        &self,
        rank: usize,
        byte: usize,
        size: StepSize,
    ) -> Option<DocumentPosition> {
        let text = self.shown_text(rank);
        if byte >= text.len() || !self[rank].presented {
            let Some(Standing { host, byte: at }) = self.presented_around(rank) else {
                return Some(self[self.outer().find(|&next| next > rank)?].at(0));
            };
            let from = self.path(rank, byte);
            let mut nested = self.nested_at(host, at);
            return Some(match nested.find(|&next| self.path(next, 0) > from) {
                Some(next) => self[next].at(0),
                None => self[host].at(at + CHARACTER),
            });
        }
        if let Some(nested) = self.nested_at(rank, byte).next() {
            return Some(self[nested].at(0));
        }
        let mut next = match size {
            StepSize::Character => text_boundaries::next_grapheme_boundary(text, byte),
            StepSize::Word => text_boundaries::next_word_start(text, byte),
            StepSize::LetteredWord => text_boundaries::next_lettered_word_end(text, byte),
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
        size: StepSize,
    ) -> Option<DocumentPosition> {
        let end_of = |rank: usize| self[rank].at(self[rank].shown);
        if byte == 0 || !self[rank].presented {
            let Some(Standing { host, byte: at }) = self.presented_around(rank) else {
                return Some(end_of(self.outer().rfind(|&previous| previous < rank)?));
            };
            let from = self.path(rank, byte);
            let mut nested = self.nested_at(host, at);
            return Some(
                match nested.rfind(|&previous| self.path(previous, 0) < from) {
                    Some(previous) => end_of(previous),
                    None => self[host].at(at),
                },
            );
        }
        let nested = byte
            .checked_sub(CHARACTER)
            .and_then(|placeholder| self.nested_at(rank, placeholder).next_back());
        if let Some(nested) = nested {
            return Some(end_of(nested));
        }
        let text = self.shown_text(rank);
        let mut previous = match size {
            StepSize::Character => text_boundaries::previous_grapheme_boundary(text, byte),
            StepSize::Word => text_boundaries::previous_word_start(text, byte),
            StepSize::LetteredWord => text_boundaries::previous_lettered_word_start(text, byte),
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

    /// The end at `(at, byte)` as the text at `rank` has it: in that text or in one nested in it.
    fn end_in(&self, rank: usize, (mut at, byte): (usize, usize)) -> Option<End> {
        if at == rank {
            return Some(End::In(byte));
        }
        while let Some(standing) = self[at].standing {
            if standing.host == rank {
                return Some(End::Beside(self[at].entry.anchor.clone(), standing.byte));
            }
            at = standing.host;
        }
        None
    }

    /// The parts of the texts between `anchor` and `focus`, in order, and whether the focus reads
    /// before the anchor; `None` where the two are one place or one is in no text of the order.
    ///
    /// Each text between the two has a part, an empty one too: words it is given later are covered.
    /// An end inside a nested text is, for its host, the edge of the placeholder away from the
    /// selection. Of its part a text contributes only what its layout shows: the lines a line limit
    /// cuts are not in its runs, so they are not reported.
    fn covered(
        &self,
        anchor: &DocumentPosition,
        focus: &DocumentPosition,
    ) -> Option<(Vec<CoveredText>, bool)> {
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
            // New words can have put a character around an end, which then stands before it.
            let edge = |byte| text_boundaries::grapheme_floor(&text.text, byte);
            let (start, end) = (self.end_in(rank, from), self.end_in(rank, to));
            if start.is_none() || end.is_none() {
                // Neither end is in it: it lies whole on one side of that end.
                let whole = self.path(rank, 0);
                if (start.is_none() && whole < first) || (end.is_none() && whole > last) {
                    return None;
                }
            }
            let (start, from) = match start {
                None => (0, CoverBound::Edge),
                Some(End::In(byte)) => (edge(byte), CoverBound::At(byte)),
                Some(End::Beside(nested, byte)) => (byte + CHARACTER, CoverBound::Beside(nested)),
            };
            let (end, to) = match end {
                None => (text.text.len(), CoverBound::Edge),
                Some(End::In(byte)) => (edge(byte), CoverBound::At(byte)),
                Some(End::Beside(nested, byte)) => (byte, CoverBound::Beside(nested)),
            };
            if start > end {
                return None;
            }
            let shown = start.min(text.shown);
            Some(CoveredText {
                rank,
                whole: start..end,
                range: shown..end.min(text.shown).max(shown),
                from,
                to,
            })
        };
        Some(((0..self.len()).filter_map(part).collect(), backward))
    }

    /// Where the bytes `parts` cover of the presented texts start and end, each as a text's place
    /// and a byte of it; `None` where they cover none.
    fn bounds(&self, parts: &[CoveredText]) -> Option<((usize, usize), (usize, usize))> {
        let filled = || {
            parts
                .iter()
                .filter(|part| self[part.rank].presented && !part.range.is_empty())
        };
        let start = filled().min_by_key(|part| self.path(part.rank, part.range.start))?;
        let end = filled().max_by_key(|part| self.path(part.rank, part.range.end))?;
        Some(((start.rank, start.range.start), (end.rank, end.range.end)))
    }

    /// Whether the text at `rank` stands in a placeholder that `parts` cover: its host highlights the
    /// whole of it, also once there is room for a line that a line limit cuts now.
    fn is_highlighted_by_its_host(&self, rank: usize, parts: &[CoveredText]) -> bool {
        self[rank].standing.is_some_and(|standing| {
            parts.iter().any(|part| {
                part.rank == standing.host
                    && part.whole.start <= standing.byte
                    && standing.byte + CHARACTER <= part.whole.end
            })
        })
    }

    /// Whether the text of `part` is selected: it is presented and, where it is nested, some of its
    /// bytes are in the part. One with no host needs none, as a blank line of a copy.
    fn is_selected(&self, part: &CoveredText) -> bool {
        let text = &self[part.rank];
        text.presented && (text.standing.is_none() || !part.range.is_empty())
    }

    /// The selected text of `parts`: a line break between two texts with no host, and a nested
    /// text's at its placeholder, whose character is left out. Two texts one placeholder presents have a
    /// space between them.
    fn joined(&self, parts: &[CoveredText]) -> String {
        let mut by_rank: Vec<Option<&CoveredText>> = vec![None; self.len()];
        for part in parts.iter().filter(|part| self.is_selected(part)) {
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

    fn write(
        &self,
        rank: usize,
        parts: &[Option<&CoveredText>],
        writes: &[bool],
        into: &mut String,
    ) {
        let own = &self[rank].text;
        let mut left = parts[rank].map_or(0..0, |part| part.range.clone());
        let take = |range: Range<usize>, into: &mut String| {
            into.push_str(own.get(range).unwrap_or_default());
        };
        let mut follows_another = false;
        for &(byte, ordinal) in &*self[rank].entry.placeholders.borrow() {
            // Texts in two placeholders of a text that is not presented stand in the one placeholder
            // around it.
            follows_another &= !self[rank].presented;
            if byte >= left.start {
                let before = left.start..byte.min(left.end);
                left.start = (byte + CHARACTER).min(left.end);
                take(before, into);
            }
            if ordinal.is_none() {
                continue;
            }
            for nested in rank + 1..self.len() {
                let stands_here =
                    |standing: Standing| standing.host == rank && standing.byte == byte;
                if !writes[nested] || !self[nested].standing.is_some_and(stands_here) {
                    continue;
                }
                if follows_another {
                    into.push(' ');
                }
                self.write(nested, parts, writes, into);
                follows_another = true;
            }
        }
        take(left, into);
    }
}

/// The parts of an area's texts a selection covers, in the order they were read in.
pub(super) struct Coverage {
    pub(super) order: ReadingOrder,
    parts: Vec<CoveredText>,
    /// Whether the selection's focus reads before its anchor.
    pub(super) backward: bool,
}

impl Coverage {
    /// Where the selected bytes start and end, each as a text's place in the order and a byte of
    /// it; `None` where no byte is selected.
    pub(super) fn bounds(&self) -> Option<((usize, usize), (usize, usize))> {
        self.order.bounds(&self.parts)
    }

    /// The selected text; `None` where no text is selected, as with both ends in a widget an
    /// ellipsis hides.
    pub(super) fn text(&self) -> Option<String> {
        self.selects_any().then(|| self.order.joined(&self.parts))
    }

    /// Whether a text is selected.
    pub(super) fn selects_any(&self) -> bool {
        self.parts.iter().any(|part| self.order.is_selected(part))
    }

    /// The parts to highlight, each once: a text nested in a placeholder its host's part covers
    /// has none, since the host highlights the whole of the placeholder. A nested text that is not
    /// shown has its own, which shows once the text does, and an empty one its own for the words it
    /// is given later.
    pub(super) fn highlighted(&self) -> impl Iterator<Item = &CoveredText> {
        self.parts.iter().filter(|part| {
            !self
                .order
                .is_highlighted_by_its_host(part.rank, &self.parts)
        })
    }
}

impl SelectionModel {
    /// What `selection` covers of the area's texts; `None` when it covers none.
    pub(super) fn covered(&self, selection: &DocumentSelection) -> Option<Coverage> {
        let order = self
            .cached_order
            .borrow_mut()
            .take()
            .unwrap_or_else(|| self.ordered());
        let (parts, backward) = order.covered(selection.anchor(), selection.focus())?;
        Some(Coverage {
            order,
            parts,
            backward,
        })
    }

    /// The texts in the order a reader takes them, so the text reported for a selection
    /// is the text an adapter selected and the text the pointer selects. While semantics is on,
    /// that is the last publication's order: the assembly orders a document's
    /// texts by [`reading_order`](flui_semantics::reading_order), and a
    /// text it does not publish (offstage, excluded, silenced) is left out.
    /// Without it, the same function orders the texts' laid-out boxes, and
    /// texts that are silenced or that something above them does not present are
    /// left out; texts not laid out yet read last, in registration order.
    ///
    /// That orders the texts of the area's own, and those that stand in one placeholder. A nested
    /// text stands in its host, also where it is not presented itself; where its host has no place
    /// in the order, it is a text of the area's own.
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
                    let published = published.map(|texts| {
                        let place = |(place, text)| (text, place);
                        texts.into_iter().enumerate().map(place).collect()
                    });
                    let laid_out = LaidOut {
                        owner,
                        content: ShownContent::of(owner, &self.anchor),
                        entries: &entries,
                        direction,
                        published,
                    };
                    in_order(&entries, Some(&laid_out))
                })
            })
            .unwrap_or_else(|| in_order(&entries, None));
        ReadingOrder::from_texts(texts)
    }
}

/// The nested texts of an area and what they stand in.
struct Nesting<'a> {
    entries: &'a [Rc<SelectableEntry>],
    /// Each text by its anchor; empty where none is nested.
    by_anchor: FxHashMap<&'a SemanticsAnchor, usize>,
    /// Which texts are presented.
    presented: &'a [bool],
}

impl Nesting<'_> {
    /// The text the one at `index` stands in, where it has a place in the order.
    fn host(&self, index: usize) -> Option<usize> {
        let host = self.registered_host(index)?;
        // As many steps up as there are texts: a stale pair of hosts that name each other ends.
        let mut at = host;
        for _ in 0..self.entries.len() {
            if self.presented[at] {
                return Some(host);
            }
            at = self.registered_host(at)?;
        }
        None
    }

    fn registered_host(&self, index: usize) -> Option<usize> {
        let host = self.entries[index].host.borrow();
        self.by_anchor.get(&host.as_ref()?.text).copied()
    }
}

/// `entries` in order, each nested text after its host: as `laid_out` orders them, or as they are
/// where no layout can be read.
fn in_order(entries: &[Rc<SelectableEntry>], laid_out: Option<&LaidOut<'_>>) -> Vec<OrderedText> {
    let presented: Vec<bool> = (0..entries.len())
        .map(|index| laid_out.is_none_or(|laid_out| laid_out.presents(index)))
        .collect();
    let sorted = |indices: Vec<usize>| match laid_out {
        Some(laid_out) => laid_out.in_reading_order(indices, &presented),
        None => indices,
    };
    let mut by_anchor: FxHashMap<&SemanticsAnchor, usize> = FxHashMap::default();
    if entries.iter().any(|entry| entry.host.borrow().is_some()) {
        let anchors = entries.iter().map(|entry| &entry.anchor);
        by_anchor.extend(anchors.zip(0..));
    }
    let nesting = Nesting {
        entries,
        by_anchor,
        presented: &presented,
    };
    let mut outer = Vec::with_capacity(entries.len());
    let mut beneath: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for (index, &is_presented) in presented.iter().enumerate() {
        match nesting.host(index) {
            Some(host) => beneath.entry(host).or_default().push(index),
            None if is_presented => outer.push(index),
            None => {}
        }
    }
    let mut texts = Vec::with_capacity(entries.len());
    // Taken from the end, so a text's nested ones come before the next text.
    let mut next: Vec<(usize, Option<Standing>)> = sorted(outer)
        .into_iter()
        .rev()
        .map(|index| (index, None))
        .collect();
    while let Some((index, standing)) = next.pop() {
        let entry = &entries[index];
        let rank = texts.len();
        // Removed, so a stale pair of hosts that name each other ends here.
        if let Some(group) = beneath.remove(&index) {
            let placeholders = entry.placeholders.borrow();
            let mut group: Vec<(PlaceholderOrdinal, usize, usize)> = sorted(group)
                .into_iter()
                .filter_map(|index| {
                    let ordinal = entries[index].host.borrow().as_ref()?.ordinal;
                    let &(byte, _) = placeholders.iter().find(|(_, own)| *own == Some(ordinal))?;
                    Some((ordinal, byte, index))
                })
                .collect();
            group.sort_short_by_key(|&(ordinal, ..)| ordinal);
            let standing = |(_, byte, index)| (index, Some(Standing { host: rank, byte }));
            next.extend(group.into_iter().rev().map(standing));
        }
        let text = entry.text.borrow().clone();
        let shown = laid_out.and_then(|laid_out| shown_end(laid_out.owner, &entry.subtree));
        texts.push(OrderedText {
            entry: Rc::clone(entry),
            index,
            shown: shown.unwrap_or(text.len()).min(text.len()),
            text,
            presented: presented[index],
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
    content: ShownContent<'a>,
    /// The texts of the document, each with its place in the last publication, while semantics is
    /// on.
    published: Option<FxHashMap<SemanticsAnchor, usize>>,
}

impl LaidOut<'_> {
    /// Whether the text at `index` is presented: published while semantics is on, and otherwise a
    /// text of the document that the content of the area shows, which is what is published.
    fn presents(&self, index: usize) -> bool {
        let entry = &self.entries[index];
        // An empty paragraph publishes no node; it is a blank line of a copy all the same.
        let is_empty = || entry.text.borrow().is_empty();
        let shown = || self.content.shows(&entry.subtree);
        match &self.published {
            None => (is_empty() || is_document_text(self.owner, &entry.subtree)) && shown(),
            Some(published) => published.contains_key(&entry.anchor) || (is_empty() && shown()),
        }
    }

    /// `indices` in the order a reader takes the texts at them, where no one stands in another;
    /// those that are not `presented` last.
    fn in_reading_order(&self, indices: Vec<usize>, presented: &[bool]) -> Vec<usize> {
        if indices.len() < 2 {
            return indices;
        }
        let Some(published) = &self.published else {
            let boxes: Vec<Rect> = indices
                .iter()
                .map(|&index| {
                    if presented[index] {
                        self.laid_out_box(index)
                    } else {
                        UNPLACED
                    }
                })
                .collect();
            return flui_semantics::reading_order(&boxes, self.direction)
                .into_iter()
                .map(|at| indices[at])
                .collect();
        };
        let place = |index: usize| published.get(&self.entries[index].anchor).copied();
        let (mut placed, unplaced): (Vec<usize>, Vec<usize>) = indices
            .into_iter()
            .partition(|&index| place(index).is_some());
        placed.sort_short_by_key(|&index| place(index));
        let (empty, unpresented): (Vec<usize>, Vec<usize>) =
            unplaced.into_iter().partition(|&index| presented[index]);
        // The empty texts, which have no place in the publication, go where they are laid out, so
        // a copy of several lines keeps its blank ones regardless of semantics.
        for index in empty {
            let empty_box = self.laid_out_box(index);
            let insert_at = placed
                .iter()
                .position(|&other| {
                    let boxes = [empty_box, self.laid_out_box(other)];
                    let pair = flui_semantics::reading_order(&boxes, self.direction);
                    pair.first() == Some(&0)
                })
                .unwrap_or(placed.len());
            placed.insert(insert_at, index);
        }
        placed.extend(unpresented);
        placed
    }

    fn laid_out_box(&self, index: usize) -> Rect {
        LaidParagraph::of(self.owner, &self.entries[index].subtree)
            .map(|laid| laid.lines())
            .filter(Rect::is_finite)
            .unwrap_or(UNPLACED)
    }
}

/// The box of a text not laid out yet: no edge is finite, so it reads after
/// the laid-out ones.
const UNPLACED: Rect = Rect::from_ltrb(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
