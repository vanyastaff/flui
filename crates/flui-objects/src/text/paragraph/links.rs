//! Which part of a paragraph a pointer is over, and the accessible nodes a
//! paragraph with links or inline children publishes.
//!
//! A paragraph's text is cut into runs wherever its link or its cursor
//! changes, and after the character of each inline child. A link and a cursor cover a span's
//! children unless a child sets
//! its own, so a run takes them from the innermost span that sets each.
//! Links are numbered in document order, the order
//! [`InlineSpan::links`] lists them in: that index is the identity the
//! widget's [`TextLinkRoute`]s and the runs share.

use std::ops::Range;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{FocusNodeId, TextDirection};
use flui_interaction::events::CursorIcon;
use flui_interaction::pointer::PointerTarget;
use flui_painting::TextPainter;
use flui_painting::typography::{
    InlineSpan, PlaceholderSize, PlaceholderSpan, TextAffinity, TextBox, TextLanguage, TextSpan,
    TextStyle,
};
use flui_semantics::{
    InterleavedRegion, SemanticsAction, SemanticsConfiguration, SemanticsRegion,
    SemanticsRegionKey, SemanticsRole,
};

use crate::{FocusRingStyle, SemanticsActionRoute};

/// How the owner reaches one link of a paragraph: the pointer target its
/// contacts route to, and the route assistive technology activates it
/// through.
///
/// The widget that owns the link's tap recognizer and activation handler
/// registers both in the owner's interaction lane and hands the paragraph
/// one route per link, in [`InlineSpan::links`] order.
#[derive(Clone, Debug)]
pub struct TextLinkRoute {
    key: TextLinkKey,
    pointer: PointerTarget,
    activation: SemanticsActionRoute,
    focus_node: Option<FocusNodeId>,
}

/// A link's identity across rebuilds, chosen by whoever routes it.
///
/// It keys the link's accessible node, so assistive technology keeps its
/// place on a link when links are added or removed before it. The router
/// gives each link it keeps across a rebuild the same key, and no two links
/// of one paragraph the same key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextLinkKey(pub u64);

impl TextLinkRoute {
    /// Pair a link's identity with its pointer target and activation route.
    #[must_use]
    pub fn new(key: TextLinkKey, pointer: PointerTarget, activation: SemanticsActionRoute) -> Self {
        Self {
            key,
            pointer,
            activation,
            focus_node: None,
        }
    }

    /// Name the node of the focus tree the link is focused through.
    #[must_use]
    pub fn with_focus_node(mut self, node: FocusNodeId) -> Self {
        self.focus_node = Some(node);
        self
    }

    /// The link's identity across rebuilds.
    #[must_use]
    pub fn key(&self) -> TextLinkKey {
        self.key
    }

    /// The target a contact that lands on the link routes to.
    #[must_use]
    pub fn pointer_target(&self) -> PointerTarget {
        self.pointer.clone()
    }

    /// The route assistive technology activates the link through.
    #[must_use]
    pub fn activation(&self) -> &SemanticsActionRoute {
        &self.activation
    }

    /// Whether `other` reaches the same lane registrations, so the published
    /// semantics stay valid.
    pub(super) fn same_registration(&self, other: &Self) -> bool {
        self.key == other.key
            && self.focus_node == other.focus_node
            && self.pointer == other.pointer
            && self.activation.target() == other.activation.target()
            && self.activation.handler().is(other.activation.handler())
    }
}

/// Told, after a layout that changed it or that followed a change of the
/// links, which of a paragraph's links have glyphs: one flag per link, in
/// [`InlineSpan::links`] order. A link whose glyphs are all left out or cut off
/// has none, so nothing should focus it.
///
/// It runs inside layout, so it records the flags and schedules work; it
/// does not change the tree.
#[derive(Clone)]
pub struct ShownLinksListener(ShownLinksCallback);

/// What a [`ShownLinksListener`] runs: the flags, one per link.
type ShownLinksCallback = Rc<dyn Fn(&[bool])>;

impl ShownLinksListener {
    /// A listener that runs `listener` with the flags.
    #[must_use]
    pub fn new(listener: impl Fn(&[bool]) + 'static) -> Self {
        Self(Rc::new(listener))
    }

    pub(super) fn notify(&self, shown: &[bool]) {
        (self.0)(shown);
    }

    /// Whether `other` is this same listener.
    pub(super) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ShownLinksListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShownLinksListener").finish_non_exhaustive()
    }
}

/// The link that holds the primary keyboard focus, and the ring it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLinkFocus {
    /// The link, by its index in [`InlineSpan::links`].
    pub link: usize,
    /// The ring drawn just outside each line of the link's glyphs while the
    /// focus is visible; `None` while it is not (a pointer moved it).
    pub ring: Option<FocusRingStyle>,
}

/// The glyphs of a paragraph's committed layout that are shown: what a pointer finds and
/// keyboard focus goes to.
///
/// The text an ellipsis stands for has none, though its place is the ellipsis, and neither has
/// what the edge of a clipped box cuts off.
pub(super) struct ShownGlyphs<'a> {
    pub(super) painter: &'a TextPainter,
    /// The paragraph's box, where it clips the text.
    pub(super) clip: Option<Rect>,
}

impl ShownGlyphs<'_> {
    /// The boxes of those of the text in `range`, one per stretch of one direction on one line,
    /// in reading order.
    fn boxes(&self, range: &Range<usize>) -> Vec<TextBox> {
        let mut boxes = Vec::new();
        let mut start = range.start;
        let hidden = self.painter.hidden_text();
        let hidden = hidden.filter(|hidden| hidden.end > range.start && hidden.start < range.end);
        for hidden in hidden.chain(std::iter::once(range.end..range.end)) {
            if start < hidden.start {
                boxes.append(&mut self.painter.boxes_for_selection(start, hidden.start));
            }
            start = hidden.end;
        }
        if let Some(clip) = self.clip {
            boxes.retain_mut(|text_box| {
                let shown = text_box.rect.intersect(&clip);
                let shown = shown.filter(|shown| !shown.is_empty());
                shown.map(|shown| text_box.rect = shown).is_some()
            });
        }
        boxes
    }
}

/// A stretch of a paragraph's text whose spans share one link, one cursor and one language, and that no inline
/// child stands inside: one ends with the character of its placeholder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SpanRun {
    /// Byte range in the paragraph's plain text.
    range: Range<usize>,
    /// The run's link, by its index in [`InlineSpan::links`].
    pub(super) link: Option<usize>,
    /// The cursor of the innermost span that sets one.
    pub(super) cursor: Option<CursorIcon>,
    /// The language a span states for the run, and for signs alone that of the words before them,
    /// or after where none are.
    language: Option<TextLanguage>,
    /// The span whose accessibility override replaces the run's text, by
    /// its index among the spans that set one, in document order; `None`
    /// for text read as written.
    overridden: Option<usize>,
    /// How many measured placeholders stand before the run, which is the slot of the first child
    /// it is read before.
    before_child: usize,
    /// What assistive technology reads for the run: each span's semantics
    /// label in place of its own text, and nothing for a placeholder.
    label: String,
}

/// What a span takes from the spans around it.
#[derive(Clone, Copy, Default)]
struct InheritedSpan {
    link: Option<usize>,
    cursor: Option<CursorIcon>,
    language: Option<TextLanguage>,
}

/// A paragraph's text, cut where its link, its cursor or its language changes and after each measured
/// placeholder.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SpanRuns {
    runs: Vec<SpanRun>,
    link_count: usize,
    override_count: usize,
    has_cursor: bool,
    /// How many measured placeholders the text holds, each an inline child's.
    measured: usize,
}

impl SpanRuns {
    /// Those of a text without a link, a cursor, an accessibility override, an inline child or a
    /// language of a span in it.
    pub(super) const NONE: Self = Self {
        runs: Vec::new(),
        link_count: 0,
        override_count: 0,
        has_cursor: false,
        measured: 0,
    };

    /// The runs of `text`, which a paragraph shapes as its plain text; none
    /// when no span sets a link, a cursor or an accessibility override, none in it names a language and
    /// none is measured, as
    /// for most text.
    pub(super) fn of(text: &InlineSpan) -> Self {
        fn interactive(span: &InlineSpan) -> bool {
            match span {
                InlineSpan::Text(span) => {
                    span.link().is_some()
                        || span.mouse_cursor().is_some()
                        || span.semantics_label().is_some()
                        || span.children.iter().any(|child| {
                            interactive(child)
                                || matches!(child, InlineSpan::Text(child)
                                    if stated_language(child).is_some())
                        })
                }
                InlineSpan::Placeholder(placeholder) => {
                    placeholder.size == PlaceholderSize::Measured
                }
            }
        }
        let mut runs = Self::NONE;
        if interactive(text) {
            runs.walk(text, InheritedSpan::default(), &mut 0);
            runs.settle_languages();
        }
        runs
    }

    fn walk(&mut self, span: &InlineSpan, above: InheritedSpan, offset: &mut usize) {
        let InheritedSpan {
            link,
            cursor,
            language,
        } = above;
        let start = *offset;
        let span = match span {
            InlineSpan::Text(span) => span,
            InlineSpan::Placeholder(placeholder) => {
                // One position, which the link and the cursor of its span cover.
                *offset += PlaceholderSpan::TEXT.len();
                self.push(start..*offset, above, None, "");
                if placeholder.size == PlaceholderSize::Measured {
                    self.measured += 1;
                }
                return;
            }
        };
        // A link its children shadow everywhere covers no content: it takes no
        // index, as `InlineSpan::links` leaves it out.
        let link = if span.link_covers_content() {
            let index = self.link_count;
            self.link_count += 1;
            Some(index)
        } else {
            link
        };
        let cursor = span.mouse_cursor().or(cursor);
        self.has_cursor |= span.mouse_cursor().is_some();
        let text = span.text.as_deref().unwrap_or_default();
        let label = span
            .semantics_label()
            .or(span.text.as_deref())
            .unwrap_or_default();
        // An override replaces the span's own text only: its children keep
        // their own reading.
        let overridden = span.semantics_label().is_some().then(|| {
            self.override_count += 1;
            self.override_count - 1
        });
        *offset += text.len();
        let here = InheritedSpan {
            link,
            cursor,
            language: stated_language(span).or(language),
        };
        self.push(start..*offset, here, overridden, label);
        for child in &span.children {
            self.walk(child, here, offset);
        }
    }

    fn push(
        &mut self,
        range: Range<usize>,
        of: InheritedSpan,
        overridden: Option<usize>,
        label: &str,
    ) {
        if range.is_empty() && label.is_empty() {
            return;
        }
        let before_child = self.measured;
        match self.runs.last_mut() {
            Some(last)
                if last.link == of.link
                    && last.cursor == of.cursor
                    && last.language == of.language
                    && last.overridden == overridden
                    && last.before_child == before_child =>
            {
                last.range.end = range.end;
                last.label.push_str(label);
            }
            _ => self.runs.push(SpanRun {
                range,
                link: of.link,
                cursor: of.cursor,
                language: of.language,
                overridden,
                before_child,
                label: label.to_owned(),
            }),
        }
    }

    /// Gives signs that stand alone the language of the words before them, or after where none are,
    /// so the full stop behind a phrase is no stretch of its own. Words on the same side of a link's
    /// edge or an inline child go before those past it, which the text may be cut at.
    fn settle_languages(&mut self) {
        let first = self.runs.iter().find(|run| has_words(&run.label));
        let mut language = first.and_then(|run| run.language);
        let in_one_part = |one: &SpanRun, next: &SpanRun| {
            one.link == next.link && one.before_child == next.before_child
        };
        for part in self.runs.chunk_by_mut(in_one_part) {
            if let Some(words) = part.iter().find(|run| has_words(&run.label)) {
                language = words.language;
            }
            for run in part {
                if has_words(&run.label) {
                    language = run.language;
                } else {
                    run.language = language;
                }
            }
        }
    }

    /// The language all the text's words state, where they state one.
    pub(super) fn one_language(&self) -> Option<TextLanguage> {
        one_language(&self.runs)
    }

    /// Whether one part of the text is read in another language than another part.
    pub(super) fn is_in_several_languages(&self, cuts: Cuts) -> bool {
        let mut read = self
            .cut(cuts)
            .filter(|runs| runs.iter().any(|run| has_words(&run.label)))
            .map(|runs| one_language(runs).filter(|&language| Some(language) != cuts.ambient));
        read.next()
            .is_some_and(|first| read.any(|language| language != first))
    }

    /// How many inline children the text embeds.
    pub(super) fn measured_placeholders(&self) -> usize {
        self.measured
    }

    /// How many spans set an accessibility override.
    pub(super) fn override_count(&self) -> usize {
        self.override_count
    }

    /// How many spans set a link.
    pub(super) fn link_count(&self) -> usize {
        self.link_count
    }

    /// Whether any span sets a cursor.
    pub(super) fn has_cursor(&self) -> bool {
        self.has_cursor
    }

    /// The bytes where the text turns to another language, enters or leaves a link or an overridden
    /// span or an inline child ends, in order: where a selectable paragraph's runs are cut, so
    /// each region holds its own.
    pub(super) fn region_edges(&self, cuts: Cuts) -> Vec<usize> {
        self.runs
            .windows(2)
            .filter(|pair| {
                pair[0].link != pair[1].link
                    || pair[0].overridden != pair[1].overridden
                    || pair[0].before_child != pair[1].before_child
                    || cuts.turns(&pair[0], &pair[1])
            })
            .map(|pair| pair[1].range.start)
            .collect()
    }

    /// The run whose shown glyphs are under `position`, in the painter's committed
    /// layout.
    ///
    /// The painter answers the caret nearest the position; the character the
    /// pointer touches is the one after a downstream caret and the one before
    /// an upstream caret. A position past a line's end or between lines has
    /// a nearest caret too, so the run answers only when one of its boxes
    /// holds the position.
    pub(super) fn run_at(&self, shown: &ShownGlyphs<'_>, position: Offset) -> Option<&SpanRun> {
        let caret = shown.painter.position_for_offset(position);
        let byte = match caret.affinity {
            TextAffinity::Downstream => caret.offset,
            TextAffinity::Upstream => caret.offset.checked_sub(1)?,
        };
        let run = self
            .runs
            .get(self.runs.partition_point(|run| run.range.end <= byte))?;
        if !run.range.contains(&byte) {
            return None;
        }
        shown
            .boxes(&run.range)
            .iter()
            .any(|text_box| text_box.rect.contains(position.to_point()))
            .then_some(run)
    }

    /// The boxes of link `link`'s shown glyphs in the committed layout, one per
    /// stretch of one direction on one line, in reading order.
    pub(super) fn link_boxes(&self, shown: &ShownGlyphs<'_>, link: usize) -> Vec<TextBox> {
        let mut boxes = Vec::new();
        let mut runs = self.runs.iter().peekable();
        while let Some(first) = runs.next() {
            if first.link != Some(link) {
                continue;
            }
            let mut end = first.range.end;
            while let Some(next) = runs.next_if(|next| next.link == Some(link)) {
                end = next.range.end;
            }
            boxes.append(&mut shown.boxes(&(first.range.start..end)));
        }
        boxes
    }

    /// Whether each link has a glyph that is shown, in link order.
    /// Only a text that is cut can hide one.
    pub(super) fn shown_links(&self, shown: &ShownGlyphs<'_>) -> Vec<bool> {
        let whole = shown.clip.is_none() && !shown.painter.did_exceed_max_lines();
        (0..self.link_count)
            .map(|link| whole || !self.link_boxes(shown, link).is_empty())
            .collect()
    }

    /// Where link `link` is read: the slot of the inline child its stretch is read before, and the
    /// stretch among all of the text. It is the stretch that has the link's node, so the two agree
    /// on a link inside a link and on one that begins with an inline child. With nothing `shown`,
    /// the whole text is taken to be. `None` for a link without a route or a text.
    ///
    /// Only the link's own stretches are measured.
    pub(super) fn link_place(
        &self,
        shown: Option<&ShownGlyphs<'_>>,
        routes: usize,
        link: usize,
    ) -> Option<(usize, usize)> {
        let cuts = Cuts {
            hosting: false,
            routes,
            // A change of language moves no link to another place among the stretches.
            ambient: None,
        };
        let (_, nth, before_child) = self
            .cut(cuts)
            .enumerate()
            .filter(|(_, runs)| link < routes && runs[0].link == Some(link))
            .map(|(nth, runs)| {
                let range = range_of(runs);
                let is_shown =
                    range.is_empty() || shown.is_none_or(|shown| !shown.boxes(&range).is_empty());
                let says = runs.iter().any(|run| speaks(&run.label));
                (
                    StretchReading::of(is_shown, says),
                    nth,
                    runs[0].before_child,
                )
            })
            .min()?;
        Some((before_child, nth))
    }

    /// The bounds of link `link`'s shown glyphs in the committed layout; `None`
    /// when none is shown.
    pub(super) fn link_bounds(&self, shown: &ShownGlyphs<'_>, link: usize) -> Option<Rect<f64>> {
        self.link_boxes(shown, link)
            .into_iter()
            .map(|text_box| text_box.rect)
            .reduce(|bounds, rect| bounds.union(&rect))
    }

    /// One accessible node per stretch of text that is a link or is not, in
    /// reading order, each with the slot of the inline child it is read before, bounded by the
    /// stretch's glyphs in the committed
    /// layout, an ellipsis among them where it stands for some of the stretch.
    ///
    /// A link with a route is a focusable [`SemanticsRole::Link`] that
    /// assistive technology clicks and focuses through the route's handler,
    /// focused while it is `focused`, and bounded by its shown glyphs. A link
    /// without a route is read as plain text, since nothing could run it, and
    /// so is a stretch of one with no glyph that is shown. Where a widget or a link inside cuts a
    /// link into stretches, those that say something stand for it, as long as one of them is
    /// shown; where none is, each shown stretch does. The first that stands for the link has the
    /// router's key, and where none does the first that says something. A
    /// stretch that `max_lines` leaves out with no ellipsis for it, and that no change of language
    /// alone cuts from one that is read, publishes
    /// nothing, as it paints nothing. A stretch that is only a semantics label
    /// (a textless span's) has no glyphs of its own: it is bounded by the
    /// paragraph, `bounds`, so it is still read in its place. A stretch ends with an inline
    /// child's placeholder too, and is read before the child whose character it holds; one that
    /// holds nothing else speaks nothing and publishes nothing, unless it is a link or hosts runs.
    /// A selectable paragraph passes its runs' bytes as
    /// `run_ranges`, and each region holds the runs in its bytes ([`host_runs`]);
    /// each span whose accessibility override replaces its text is then a
    /// region of its own outside a link, hidden when the override silences it.
    /// So is each stretch in another language than the ambient one, which it names (ADR-0590 §2).
    pub(super) fn semantics_regions(
        &self,
        shown: &ShownGlyphs<'_>,
        routes: &[TextLinkRoute],
        focused: Option<usize>,
        ambient: Ambient,
        bounds: Rect<f64>,
        run_ranges: &[Range<usize>],
    ) -> Vec<InterleavedRegion> {
        let mut regions = Vec::new();
        let mut spans = Vec::new();
        let (mut text_ordinal, mut continued_ordinal) = (0, 0);
        // Hosting runs, each overridden span outside a link is a region of
        // its own: its override is its reading, its runs its authored text.
        let hosting = !run_ranges.is_empty();
        let cuts = Cuts {
            hosting,
            routes: routes.len(),
            ambient: ambient.language,
        };
        // Whether the stretch before is shown, or goes on from one that is.
        let mut is_shown = false;
        let stretches = self.stretches(shown, cuts);
        let links = LinkStretches::of(&stretches, routes.len());
        for (index, stretch) in stretches.into_iter().enumerate() {
            let Stretch {
                range,
                label,
                before_child,
                overridden,
                language,
                goes_on,
                link,
                found,
            } = stretch;
            let key = match link {
                Some(link) if links.keyed[link].1 == index => {
                    RegionIdentity::Link(routes[link].key())
                }
                Some(_) => {
                    continued_ordinal += 1;
                    RegionIdentity::LinkContinued(continued_ordinal - 1)
                }
                None => {
                    text_ordinal += 1;
                    RegionIdentity::Text(text_ordinal - 1)
                }
            }
            .key();
            // A link is found by its glyphs that are shown. Where none is, it is read as the text
            // it is: there is nothing to see it by.
            let found = found.filter(|_| link.is_some_and(|link| links.stands_for(link, &label)));
            let routed = link
                .filter(|_| found.is_some())
                .map(|link| (link, &routes[link]));
            let laid_out = || shown.painter.boxes_for_selection(range.start, range.end);
            let boxes: Vec<Rect<f64>> = found
                .unwrap_or_else(laid_out)
                .into_iter()
                .map(|text_box| text_box.rect)
                .collect();
            let glyphs = boxes
                .iter()
                .copied()
                .reduce(|glyphs, rect| glyphs.union(&rect));
            let rect = match glyphs {
                Some(glyphs) => glyphs,
                // A change of language takes no word from a stretch that is read, so a label in parts
                // leaves out none, as one read whole does not.
                None if range.is_empty() || (goes_on && is_shown) => bounds,
                None => {
                    is_shown = false;
                    continue;
                }
            };
            is_shown = true;
            // A silenced span reads as nothing; hosting runs, it still holds
            // its characters, hidden, so a selection across it covers them. A stretch that only
            // holds placeholders is in sight: hosting runs, it is a region with no label.
            let silenced = label.is_empty() && routed.is_none();
            if silenced && !hosting {
                continue;
            }
            let mut config = SemanticsConfiguration::new();
            if silenced && overridden {
                config.set_hidden(true);
            } else if !label.is_empty() {
                config.set_label(label);
            }
            if let Some(language) = language {
                config.set_words_language(language.to_string());
            }
            if let Some(direction) = ambient.direction {
                config.set_text_direction(direction);
            }
            if let Some((link, route)) = routed {
                let handler = route.activation().handler();
                config.set_role(SemanticsRole::Link);
                config.set_focusable(true);
                if let Some(node) = route.focus_node {
                    config.set_focus_node(node);
                }
                config.set_focused(focused == Some(link));
                config.add_action(SemanticsAction::Click, handler.clone());
                config.add_action(SemanticsAction::Focus, handler.clone());
            }
            spans.push(range);
            let mut region = SemanticsRegion::new(key, rect, config);
            // The paragraph's hit-test answers by glyph (`run_at`): a run over
            // several boxes is reached on them, not in the gaps of its rect, and a
            // run with none (a label with no text) is reached nowhere.
            if boxes.len() != 1 {
                region.hit_rects = Some(boxes);
            }
            regions.push(InterleavedRegion {
                before_child,
                region,
            });
        }
        if !run_ranges.is_empty() {
            host_runs(&mut regions, &spans, run_ranges);
        }
        regions
    }

    /// The text cut where its reading is: at each edge of a link with a route and after each inline
    /// child, outside such a link where its words turn to another language or back, and
    /// while its regions hold runs at each edge of an accessibility override outside one too.
    fn cut(&self, cuts: Cuts) -> impl Iterator<Item = &[SpanRun]> {
        self.runs
            .chunk_by(move |run, next| !cuts.between(run, next))
    }

    /// Each stretch of the text [`cut`](Self::cut) where its reading is, measured where it is of
    /// a link with a route.
    fn stretches(&self, shown: &ShownGlyphs<'_>, cuts: Cuts) -> Vec<Stretch> {
        let mut before: Option<&SpanRun> = None;
        self.cut(cuts)
            .map(|runs| {
                let first = &runs[0];
                let last = before.replace(&runs[runs.len() - 1]);
                let range = range_of(runs);
                let link = cuts.link(first);
                let boxes = link.map(|_| shown.boxes(&range));
                Stretch {
                    label: runs.iter().map(|run| run.label.as_str()).collect(),
                    before_child: first.before_child,
                    overridden: first.overridden.is_some(),
                    language: one_language(runs),
                    goes_on: last.is_some_and(|last| !cuts.leaves(last, first)),
                    link,
                    found: boxes.filter(|boxes| range.is_empty() || !boxes.is_empty()),
                    range,
                }
            })
            .collect()
    }
}

/// What a paragraph's regions take from the paragraph.
#[derive(Clone, Copy)]
pub(super) struct Ambient {
    /// The paragraph's direction.
    pub(super) direction: Option<TextDirection>,
    /// The language around the paragraph, which its regions need not name.
    pub(super) language: Option<TextLanguage>,
}

/// A stretch of a paragraph's text that is read as one.
struct Stretch {
    range: Range<usize>,
    /// What assistive technology reads for it.
    label: String,
    /// The slot of the child it is read before.
    before_child: usize,
    /// Whether its first span's accessibility override replaces the span's text.
    overridden: bool,
    /// The language of its words, where all of them state one.
    language: Option<TextLanguage>,
    /// Whether only a change of language cuts it from the stretch before.
    goes_on: bool,
    /// The link it is of, where that has a route.
    link: Option<usize>,
    /// The boxes such a link's stretch is found by, and `None` where none of it is shown. A stretch
    /// that is a label alone has no box and is found all the same.
    found: Option<Vec<TextBox>>,
}

/// Which of the stretches a link is cut into are the link to assistive technology.
struct LinkStretches {
    /// The stretch that has each link's own key, by how it is read and its place, so the link keeps
    /// its node while its other stretches come and go.
    keyed: Vec<(StretchReading, usize)>,
}

impl LinkStretches {
    /// Those of a text cut into `stretches`, `links` of whose links have a route.
    fn of(stretches: &[Stretch], links: usize) -> Self {
        let mut keyed = vec![(StretchReading::HiddenSilent, usize::MAX); links];
        for (index, stretch) in stretches.iter().enumerate() {
            let Some(link) = stretch.link else { continue };
            let reading = StretchReading::of(stretch.found.is_some(), speaks(&stretch.label));
            keyed[link] = keyed[link].min((reading, index));
        }
        Self { keyed }
    }

    /// Whether a stretch of `link` that says `label` is the link where it is shown: one with
    /// nothing to say is not beside one with words, as an avatar beside a name.
    fn stands_for(&self, link: usize, label: &str) -> bool {
        speaks(label) || self.keyed[link].0 != StretchReading::ShownWords
    }
}

/// How a stretch of a link is read, the one that has the link's node first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum StretchReading {
    /// It is a link to assistive technology.
    ShownWords,
    /// It is a link too, unless another stretch of it has words that are shown.
    ShownSilent,
    /// It is read as text.
    HiddenWords,
    /// It says nothing.
    HiddenSilent,
}

impl StretchReading {
    fn of(is_shown: bool, says: bool) -> Self {
        match (is_shown, says) {
            (true, true) => Self::ShownWords,
            (true, false) => Self::ShownSilent,
            (false, true) => Self::HiddenWords,
            (false, false) => Self::HiddenSilent,
        }
    }
}

/// Where a text is cut for its reading.
#[derive(Clone, Copy)]
pub(super) struct Cuts {
    /// Whether the regions hold runs, so each accessibility override outside a link has its own.
    pub(super) hosting: bool,
    /// How many of the first links have a route. Any other is read as the text it is.
    pub(super) routes: usize,
    /// The language around the text.
    pub(super) ambient: Option<TextLanguage>,
}

impl Cuts {
    /// The link of `run`, where that has a route.
    fn link(&self, run: &SpanRun) -> Option<usize> {
        run.link.filter(|&link| link < self.routes)
    }

    /// Whether `next` is no part of what `run`, right before it, is of: another link, another
    /// inline child's side, another override.
    fn leaves(&self, run: &SpanRun, next: &SpanRun) -> bool {
        self.link(run) != self.link(next)
            || run.before_child != next.before_child
            || (self.hosting && self.link(run).is_none() && run.overridden != next.overridden)
    }

    /// Whether the words turn to another language at `next`, right behind `run`. A link is read
    /// whole: it is one stop, and has one language or none.
    fn turns(&self, run: &SpanRun, next: &SpanRun) -> bool {
        let spoken = |run: &SpanRun| {
            run.language
                .filter(|&language| Some(language) != self.ambient)
        };
        let in_one_link = self.link(run).is_some() && self.link(run) == self.link(next);
        !in_one_link && spoken(run) != spoken(next)
    }

    fn between(&self, run: &SpanRun, next: &SpanRun) -> bool {
        self.leaves(run, next) || self.turns(run, next)
    }
}

/// The language the words of `runs` state, where all of them state one. One that is stated is kept
/// where the text's surroundings are in it too: a node above may be in another.
fn one_language(runs: &[SpanRun]) -> Option<TextLanguage> {
    let mut stated = runs
        .iter()
        .filter(|run| has_words(&run.label))
        .map(|run| run.language);
    let first = stated.next()?;
    stated.all(|language| language == first).then_some(first)?
}

/// Whether `label` holds a word: signs alone are in no language.
pub(super) fn has_words(label: &str) -> bool {
    label.chars().any(char::is_alphanumeric)
}

/// The language `span` states for itself and what is in it.
fn stated_language(span: &TextSpan) -> Option<TextLanguage> {
    span.style.as_ref().and_then(TextStyle::language)
}

/// The bytes of a stretch of `runs`.
fn range_of(runs: &[SpanRun]) -> Range<usize> {
    runs[0].range.start..runs[runs.len() - 1].range.end
}

/// Whether a label says anything.
fn speaks(label: &str) -> bool {
    !label.trim().is_empty()
}

/// What identifies an accessible region of a paragraph, in three key spaces.
enum RegionIdentity {
    /// The text between links, by its order.
    Text(usize),
    /// A link, by its router's key.
    Link(TextLinkKey),
    /// The part of a link after a link it encloses, by its order.
    LinkContinued(usize),
}

impl RegionIdentity {
    fn key(self) -> SemanticsRegionKey {
        const VALUE_LIMIT: u64 = u64::MAX >> 2;
        let ordinal = |ordinal: usize| u64::try_from(ordinal).unwrap_or(VALUE_LIMIT);
        let (value, space) = match self {
            Self::Text(ordinal_in_text) => (ordinal(ordinal_in_text), 0),
            Self::Link(key) => (key.0, 1),
            Self::LinkContinued(ordinal_in_links) => (ordinal(ordinal_in_links), 2),
        };
        SemanticsRegionKey(value.min(VALUE_LIMIT) << 2 | space)
    }
}

/// Gives each region the paragraph's runs that lie in its bytes, when every
/// run lies whole in one and each region's are consecutive in run order:
/// `run_ranges` holds each run's bytes, `spans` each region's, in order.
/// Otherwise the regions hold none and the paragraph keeps its runs: in
/// bidirectional text whose runs leave byte order, where a run crosses a
/// link edge (a grapheme cluster a link starts inside), or where a region
/// publishes nothing.
fn host_runs(
    regions: &mut [InterleavedRegion],
    spans: &[Range<usize>],
    run_ranges: &[Range<usize>],
) {
    let Some(last) = spans.len().checked_sub(1) else {
        return;
    };
    let region_of = |run: &Range<usize>| {
        spans
            .iter()
            .position(|span| span.contains(&run.start) && run.end <= span.end)
            // An empty run at the text's end belongs to the last region.
            .or_else(|| (run.is_empty() && run.start >= spans[last].end).then_some(last))
    };
    let owners: Option<Vec<usize>> = run_ranges.iter().map(region_of).collect();
    let Some(owners) = owners else {
        return;
    };
    // Consecutive in run order, region by region, so each holds a range.
    if owners.windows(2).any(|pair| pair[1] < pair[0]) {
        return;
    }
    for (index, entry) in regions.iter_mut().enumerate() {
        let first = owners.partition_point(|&owner| owner < index);
        let end = owners.partition_point(|&owner| owner <= index);
        entry.region.config.set_hosted_runs(Some(first..end));
    }
}
