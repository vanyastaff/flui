//! [`TextEditingController`] owns the editing value and the selection of an
//! [`EditableText`](super::editable_text::EditableText) field. The caret is
//! the collapsed case of that selection, not a separate value:
//! [`TextEditingController::caret_byte_offset`] reports the extent and
//! [`TextEditingController::selection`] the span.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::{Rc, Weak};

use flui_painting::text_boundaries::{
    is_grapheme_boundary, is_line_break, next_grapheme_boundary, next_word_start,
    previous_grapheme_boundary, previous_word_start,
};
use flui_painting::typography::{TextAffinity, TextPosition};

use flui_foundation::panic::{PanicRecovery, commit_into};
use flui_foundation::{ChangeNotifier, Listenable};
use flui_interaction::text_input::EditGeneration;

use super::edit_history::EditHistory;
use super::editing_text::{
    EditingSnapshot, EditingText, InsertPlaceholderError, MARK_LEN, Orphans, Placeholder,
    PlaceholderContent, PlaceholderId,
};
use super::replaced::Replaced;

// ============================================================================
// ControllerInner
// ============================================================================

/// The selection: the caret is a **collapsed selection** (anchor equals caret),
/// not a separate concept.
///
/// # Why one field, not `anchor` beside `caret`
///
/// The same reasoning [`ComposingState`] records for folding its two fields
/// into one option. Two independent `usize`s carry an invariant — "the anchor
/// equals the caret unless a selection is active" — that nothing enforces:
/// every mutator that collapses would have to remember to write BOTH, and one
/// that forgets leaves a phantom selection that paints a highlight the user
/// never made. Making the caret a projection of the selection means there is
/// no second field to forget.
///
/// Both offsets are byte offsets into [`ControllerInner::text`] and always sit
/// on UTF-8 char boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    /// Where the selection started. Unmoved by extension; a drag moves the
    /// caret, not this.
    pub(super) anchor: usize,
    /// Where the caret is. The end a further extension moves.
    pub(super) caret: usize,
    /// Which text the caret is painted beside where the text before it and the text after it stand
    /// apart: over a soft wrap, where the text turns, and before a line break. Upstream where the
    /// layout answered the place (a tap past the end of a wrapped line, End, a step between lines),
    /// and as [`Self::after_edit`] says. Any other move leaves the caret downstream, at the text
    /// that follows it.
    pub(super) affinity: TextAffinity,
}

impl ControllerInner {
    /// Puts `with` where `range` stands, the caret after it. False when that changes nothing.
    fn replace(&mut self, range: Range<usize>, with: &str) -> bool {
        if range.is_empty() && with.is_empty() {
            return false;
        }
        self.write(range, with);
        true
    }

    /// Puts `with` where `range` stands and leaves the caret after it, with no composition: one
    /// replace of the value, so a placeholder of `range` whose character `with` hands back stays.
    fn write(&mut self, range: Range<usize>, with: &str) {
        let caret = range.start + with.len();
        self.since.record(&range, with.len());
        self.text.replace(range, with, &mut self.orphans);
        self.end_edit(caret);
        let (text, caret) = (self.text.as_str(), self.selection.caret);
        self.selection = Selection::after_edit(text, caret, !with.is_empty());
    }

    /// Leaves a caret at `offset`, moved onto a character's boundary, and no composition.
    fn end_edit(&mut self, offset: usize) {
        self.selection =
            Selection::collapsed(clamp_to_grapheme_boundary(self.text.as_str(), offset));
        self.composing = None;
    }

    /// Makes `text` the value, and lets the value before it go.
    fn hold(&mut self, text: EditingSnapshot) {
        self.orphans.let_go(std::mem::replace(&mut self.text, text));
    }

    /// The application put another value in the field: the caret goes to its end, and a new
    /// history begins, since what the old one knows is not of it.
    fn begin_anew(&mut self) {
        self.end_edit(self.text.as_str().len());
        let history = EditHistory::of(self.text.clone(), self.selection);
        std::mem::replace(&mut self.history, history).let_go(&mut self.orphans);
    }

    /// A caret at `to`, moved onto a character's boundary. Its affinity holds
    /// for the offset it was answered for only.
    fn caret_at(&self, to: TextPosition) -> Selection {
        let offset = clamp_to_grapheme_boundary(self.text.as_str(), to.offset);
        Selection {
            affinity: if offset == to.offset {
                to.affinity
            } else {
                TextAffinity::Downstream
            },
            ..Selection::collapsed(offset)
        }
    }
}

impl Selection {
    /// A caret: a selection with nothing between its ends.
    pub(super) const fn collapsed(offset: usize) -> Self {
        Self {
            anchor: offset,
            caret: offset,
            affinity: TextAffinity::Downstream,
        }
    }

    /// The caret an edit leaves at `offset` of `text`, the value after it: beside what it `wrote`
    /// up to there, or before a line break, whose own place is the end of the line. After a
    /// deletion it stands beside the text that follows, at a soft wrap on the lower line.
    pub(super) fn after_edit(text: &str, offset: usize, wrote: bool) -> Self {
        let is_after = wrote || text[offset..].starts_with(is_line_break);
        Self {
            affinity: if is_after {
                TextAffinity::Upstream
            } else {
                TextAffinity::Downstream
            },
            ..Self::collapsed(offset)
        }
    }

    /// Whether both have the same ends, whichever text the caret stands beside.
    pub(super) const fn selects_as(self, other: Self) -> bool {
        self.anchor == other.anchor && self.caret == other.caret
    }

    /// Whether this is a caret at `offset`, beside either text.
    pub(super) const fn is_caret_at(self, offset: usize) -> bool {
        self.is_collapsed() && self.caret == offset
    }

    /// The selected span in ascending order, which is what text operations
    /// need — the anchor may sit after the caret when the user dragged
    /// backwards.
    pub(super) const fn range(self) -> Range<usize> {
        if self.anchor <= self.caret {
            self.anchor..self.caret
        } else {
            self.caret..self.anchor
        }
    }

    const fn is_collapsed(self) -> bool {
        self.anchor == self.caret
    }

    /// The positive of [`Self::is_collapsed`]: something is actually
    /// selected. Named rather than negated at each site because every caller
    /// is asking "is there a selection to replace/delete/collapse", and that
    /// question reads forwards.
    const fn is_extended(self) -> bool {
        !self.is_collapsed()
    }
}

/// Mutable interior of a [`TextEditingController`].
///
/// Held in an `Rc<RefCell>` so any clone of the controller refers to
/// the same live text and caret state.
///
/// The field's text store (`super::text_store`) reads and writes these fields
/// directly through [`TextEditingController::with_inner`] and
/// [`TextEditingController::write_session`]: a platform session applies
/// its edits in one write and notifies once.
pub(super) struct ControllerInner {
    pub(super) text: EditingSnapshot,
    /// The selection, of which the caret is the collapsed case — see
    /// [`Selection`].
    pub(super) selection: Selection,
    /// The in-progress IME composition, if any. `None` means no composition
    /// is active — see [`ComposingState`]'s doc for why its two fields are
    /// folded into one option rather than a sibling `caret_hidden: bool`
    /// field tracked independently.
    pub(super) composing: Option<ComposingState>,
    /// How many application edits the controller has taken: every public
    /// mutator that changes something advances it, the text store's own
    /// write-back does not. A platform session records it when its lock
    /// opens and drops its result if it moved (ADR-0142 item 3).
    pub(super) generation: EditGeneration,
    /// How many times the controller has been handed out for mutation, by an
    /// application edit or silently by a session or a key handler: a reader
    /// that saw this value and sees it again has nothing to diff.
    pub(super) revision: u64,
    /// What undo and redo put back.
    history: EditHistory,
    /// What was written since the history last heard of the value, over the value it knows.
    pub(super) since: Replaced,
    /// What the write under way let go of, for the call that made it to drop.
    orphans: Orphans,
}

impl ControllerInner {
    /// Runs `write`, which stores an edit, a move or a session's result, between what the history
    /// has to hear of it: what was selected before, and the committed text after. A composition
    /// is not told until it ends.
    fn told<R>(&mut self, write: impl FnOnce(&mut Self) -> R) -> R {
        if self.composing.is_none() {
            self.history.selected(self.selection);
        }
        let result = write(self);
        if self.composing.is_none() {
            self.history.committed(
                &self.text,
                self.selection,
                self.since.whole(),
                &mut self.orphans,
            );
            self.since.forget();
        }
        result
    }

    /// Takes the value to where `step` takes the history; false without a step, and while an input
    /// method composes, whose text no step knows.
    fn travel(&mut self, step: fn(&mut EditHistory, &mut Orphans) -> Option<Selection>) -> bool {
        if self.composing.is_some() {
            return false;
        }
        let Some(selection) = step(&mut self.history, &mut self.orphans) else {
            return false;
        };
        self.hold(self.history.text());
        self.selection = selection;
        true
    }
}

/// A platform session's result, which
/// [`TextEditingController::write_session`] stores in one write.
pub(super) struct SessionWrite {
    pub(super) text: EditingSnapshot,
    pub(super) selection: Selection,
    pub(super) composing: Option<ComposingState>,
    /// [`ControllerInner::since`] with what the session wrote.
    pub(super) since: Replaced,
}

/// The in-progress IME composition: its byte range into
/// [`ControllerInner::text`] plus whether the caret should stay hidden while
/// the IME owns its position.
///
/// # Why one option, not a sibling bool
///
/// An earlier shape tracked `composing: Option<Range<usize>>` and a
/// hypothetical `caret_hidden: bool` as two independent fields. That shape is
/// structurally leak-prone: nothing stops `caret_hidden` from staying `true`
/// after composition ends unless every single site that clears `composing`
/// remembers to *also* clear `caret_hidden` — a rule enforced by convention,
/// not the type system. Folding both into one `Option<ComposingState>` makes
/// the leak impossible instead of merely disciplined: every `composing =
/// None` site (the text store ending a composition, and every non-IME
/// mutator — [`TextEditingController::insert_str`]
/// /[`backspace`](TextEditingController::backspace)/
/// [`delete_forward`](TextEditingController::delete_forward)) drops
/// `caret_hidden` for free, along with the range it was never meaningful
/// without.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ComposingState {
    /// Byte range into `text`, on char boundaries: the text store converts
    /// and checks every platform offset before writing one here, and every
    /// non-IME edit clears the composition rather than leaving the range
    /// describing text that moved.
    pub(super) range: Range<usize>,
    /// Whether the caret should be hidden because the IME currently owns
    /// its position — the `ImeEvent::Preedit { cursor: None, .. }`
    /// signal. Cleared (implicitly, by this whole struct going away) on
    /// commit, on `Disabled`, and on any non-IME edit; explicitly reset to
    /// `false` by a direct caret-navigation call while composing stays
    /// active (see [`TextEditingController::move_caret_left`] and its
    /// siblings) — the user taking the caret back means the IME no longer
    /// owns its position, even though the composition itself continues.
    pub(super) caret_hidden: bool,
    /// What the composition stands for in the committed text: the text its
    /// range held before the composition began, empty for a new preedit and
    /// the reconverted words for a reconversion (ADR-0142 item 1).
    pub(super) origin: String,
}

// ============================================================================
// TextEditingController
// ============================================================================

/// Owns the value, the text and its placeholders ([`EditingText`]), and the caret position of a
/// text input field.
///
/// # Sharing
///
/// `TextEditingController` is `Clone`: every clone shares the same underlying
/// buffer and listener list (both are `Rc`-backed internally).  The owning
/// widget state typically holds one clone; the key-event handler closure
/// captures a second.  `notify_listeners` propagates through every clone so
/// a listener added to any one clone fires regardless of which clone mutates
/// the buffer.
///
/// # Listening
///
/// Implement a reactive rebuild by registering via
/// [`Listenable::listen_with_recovery`] or [`Listenable::listen`] (an owned
/// [`Subscription`](flui_foundation::Subscription); hold it, and the listener
/// fires on every change; drop it, and the listener detaches) or by passing
/// [`TextEditingController::listenable`] to
/// [`AnimatedBuilder`](crate::AnimatedBuilder).
///
/// # IME composition
///
/// The controller holds the composing region, but
/// only a mounted [`EditableText`](super::EditableText)'s text store edits
/// it: the platform's input method reads and edits the field through that
/// store (ADR-0090), and a push-model `ImeEvent` is projected onto the same
/// store (`flui_platform::text::store::project_ime_event`), so there is
/// one editing path. The controller exposes what the rest of the widget
/// reads: [`Self::composing_range`], [`Self::is_composing`] and the **hidden
/// caret** case (`cursor: None` on a preedit event, winit's own semantics for
/// "the IME wants no caret drawn") through [`Self::caret_hidden_by_ime`] —
/// the owning `EditableTextState` consults it to suppress the painted caret
/// while composition still paints its own underline (see ADR-0030).
/// Composition end — a commit, `Disabled`, a non-IME edit, or `Preedit`
/// cancellation — always drops the whole internal composing state, so the
/// hidden-caret flag can never outlive the composition it describes.
///
/// # Not supported
///
/// - **Input formatters**: no validation or transformation pipeline.
///
/// # Left and right
///
/// The methods named `left` and `right` step by offset: `left` toward the
/// text's start, `right` toward its end. In an `EditableText` the Left and Right
/// keys name sides of the screen: a caret goes over the text painted there, and
/// the end of a selection toward the start or the end by how its paragraph reads.
///
/// # Character unit
///
/// Caret movement ([`Self::move_caret_left`]/[`Self::move_caret_right`],
/// [`Self::extend_selection_left`]/[`Self::extend_selection_right`]) and
/// single-character deletion ([`Self::backspace`]/[`Self::delete_forward`])
/// step by **extended grapheme cluster** (UAX #29), the user-perceived
/// character, as ICU4X segments it
/// ([`flui_painting::text_boundaries`]), the same boundaries a tap snaps to
/// and the painted text is clustered by. A
/// Zero-Width-Joiner sequence (`'👨‍👩‍👦'`), a regional-indicator flag (`'🇺🇸'`)
/// or a base letter with combining marks (`"e\u{301}"`) is one step and one
/// deletion; stepping by Unicode scalar instead would leave a dangling joiner
/// rendered as a broken partial glyph. Offsets stay UTF-8 byte offsets — a
/// grapheme boundary is always a `char` boundary, so every slice below stays
/// valid.
///
/// # Word unit
///
/// Word-boundary movement ([`Self::move_caret_word_left`]/
/// [`Self::move_caret_word_right`], [`Self::extend_selection_word_left`]/
/// [`Self::extend_selection_word_right`]) and word deletion
/// ([`Self::delete_word_backward`]/[`Self::delete_word_forward`]) step by
/// UAX #29 **word** segments, stopping at
/// [`flui_painting::text_boundaries::word_starts`], the starts a field
/// publishes to assistive technology, not ASCII whitespace runs: a
/// straight/curly apostrophe inside a word (`"don't"`) and a letter-digit
/// run (`"foo123"`) each stay one segment per the standard's own rules,
/// and a run of plain whitespace is skipped as a whole rather than
/// becoming its own stop. Clusters-only, not dictionary-based — CJK
/// (segments per character/script-run, not per linguistic word) and
/// Thai/Lao/Khmer/Myanmar (no boundary at all without a lexicon) are
/// known limitations; see `flui-widgets/ARCHITECTURE.md`, "Word and grapheme
/// movement use ICU4X (UAX #29), not dictionary segmentation".
///
/// Forward and backward are deliberately NOT mirror images of each other,
/// matching the convention most editors already use: forward always
/// advances to the **next** word's start (finishing whichever segment the
/// caret currently touches, word or whitespace, then skipping any
/// whitespace beyond it); backward returns to the **current** word's own
/// start without skipping it — only a caret already sitting exactly at a
/// word's start, or inside/after pure whitespace, continues back to the
/// *previous* word's start. With text selected a word move starts at the caret, not at the
/// selection's edge: only [`Self::move_caret_left`] and its mirror stop there.
///
/// The segments are the ones
/// [`flui_painting::TextPainter::word_boundary`] picks from for a
/// double-tap (through `EditableTextState::wrap_double_tap_word_select`,
/// private to `editable_text.rs`); only the tie-breaks differ, by design,
/// because the two answer different questions: a directional jump here, a
/// positional lookup there.
#[derive(Clone)]
pub struct TextEditingController {
    /// Shared text buffer + caret state.
    inner: Rc<RefCell<ControllerInner>>,
    /// Listener list wrapped in `Rc` so repeated [`Self::listenable`] calls
    /// return pointer-equal `Rc<dyn Listenable>` handles for `AnimatedBehavior`.
    notifier: Rc<ChangeNotifier>,
}

impl TextEditingController {
    /// Whether `self` and `other` are clones of the SAME controller.
    ///
    /// Identity, not value: two controllers holding the same text are
    /// different controllers, and a caller swapping one for another expects
    /// the swap to be noticed even when the text happens to match. Clones
    /// share the buffer, so `Clone` preserves identity — which is what makes
    /// this the right question for "did the parent hand me a different
    /// controller?".
    ///
    /// Deliberately a named method rather than `PartialEq`: `==` on a value
    /// type reads as value equality, and answering `false` for two controllers
    /// with identical text under that spelling would be a trap.
    #[must_use]
    pub fn is_same_controller(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// The controller without a hold on it.
    pub(super) fn downgrade(&self) -> WeakController {
        WeakController {
            inner: Rc::downgrade(&self.inner),
            notifier: Rc::downgrade(&self.notifier),
        }
    }

    /// How many change listeners are registered.
    ///
    /// Crate-internal, and it exists for one reason: a test that claims a
    /// mounted field registers its listener exactly once, and moves it rather
    /// than duplicating it on a controller swap, has to be able to SEE that.
    /// Asserting the visible text instead would pass just as well against a
    /// field that had accumulated a listener per rebuild.
    ///
    /// A shipped build has no caller: the integration tests read it through
    /// `crate::__test_access::TextEditingControllerProbe` (ADR-0083 §4), and it
    /// leaves with that module.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn listener_count(&self) -> usize {
        self.notifier.len()
    }
}

/// A controller held weakly, for a [`PlaceholderHandle`](super::PlaceholderHandle): a content is
/// held by the value the controller holds, so a clone of the controller kept beside one would
/// keep them all alive.
#[derive(Clone)]
pub(super) struct WeakController {
    inner: Weak<RefCell<ControllerInner>>,
    notifier: Weak<ChangeNotifier>,
}

impl WeakController {
    /// The controller, while a field or an application holds it.
    pub(super) fn upgrade(&self) -> Option<TextEditingController> {
        Some(TextEditingController {
            inner: self.inner.upgrade()?,
            notifier: self.notifier.upgrade()?,
        })
    }

    pub(super) fn is_same_controller(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.inner, &other.inner)
    }
}

impl std::fmt::Debug for TextEditingController {
    /// Names the type and nothing of what was typed, its length and selection included.
    ///
    /// A controller does not know that the field it serves is
    /// [obscured](super::EditableText::obscure_text), and every widget and state that holds one
    /// prints it, so a password would reach a log through any of them. [`Self::text`] is how a
    /// caller that means to print the text asks for it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextEditingController")
            .finish_non_exhaustive()
    }
}

impl Default for TextEditingController {
    fn default() -> Self {
        Self::new()
    }
}

impl TextEditingController {
    /// Create a controller with an empty text buffer and caret at position 0.
    #[must_use]
    pub fn new() -> Self {
        Self::with_value(EditingText::default())
    }

    /// Create a controller pre-populated with `initial_text`, caret at the end.
    #[must_use]
    pub fn with_text(initial_text: impl Into<String>) -> Self {
        Self::with_value(EditingText::from(initial_text.into()))
    }

    /// Create a controller that holds `value`, its placeholders with it, caret at the end.
    #[must_use]
    pub fn with_value(value: impl Into<EditingSnapshot>) -> Self {
        let text = value.into();
        let selection = Selection::collapsed(text.as_str().len());
        Self {
            inner: Rc::new(RefCell::new(ControllerInner {
                history: EditHistory::of(text.clone(), selection),
                text,
                selection,
                composing: None,
                generation: EditGeneration::FIRST,
                revision: 0,
                since: Replaced::default(),
                orphans: Orphans::default(),
            })),
            notifier: Rc::new(ChangeNotifier::new()),
        }
    }

    /// Whether the current text buffer is empty, without cloning the string.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.borrow().text.as_str().is_empty()
    }

    /// Byte length of the current text buffer, without cloning the string.
    #[must_use]
    pub fn text_len(&self) -> usize {
        self.inner.borrow().text.as_str().len()
    }

    // =========================================================================
    // Read accessors
    // =========================================================================

    /// The text, with one U+FFFC where each placeholder of [`Self::value`] stands: the text
    /// offsets are counted in.
    pub fn text(&self) -> String {
        self.inner.borrow().text.as_str().to_owned()
    }

    /// The value as it is now, shared and read-only: the text and its placeholders with their
    /// ids and contents.
    ///
    /// What the field shows, an input method's composition included. An application that may want
    /// this value back after [`Self::set_text`] keeps it and calls [`Self::set_value`].
    #[must_use]
    pub fn value(&self) -> EditingSnapshot {
        self.inner.borrow().text.clone()
    }

    /// The committed text: [`Self::text`] with the IME composition's range
    /// replaced by the text it held before the composition began — nothing
    /// for a new preedit, the original words for a reconversion — so what
    /// the user has confirmed rather than what an input method is still
    /// composing.
    ///
    /// This is the text a field's owner works with: `on_changed` receives
    /// it and is called only when it changes, and a text form field
    /// validates and saves it (ADR-0090). Equal to [`Self::text`] whenever
    /// [`Self::is_composing`] is `false`.
    #[must_use]
    pub fn committed_text(&self) -> String {
        self.committed().as_str().to_owned()
    }

    /// The value [`Self::committed_text`] is the text of, shared with the controller where nothing
    /// is being composed.
    pub(super) fn committed(&self) -> EditingSnapshot {
        let guard = self.inner.borrow();
        guard.text.committed(
            guard
                .composing
                .as_ref()
                .map(|state| (state.range.clone(), state.origin.as_str())),
        )
    }

    /// The current caret position as a byte offset into [`Self::text`].
    ///
    /// Always points to a valid UTF-8 char boundary (including one past the
    /// last byte when the caret is at the end).
    pub fn caret_byte_offset(&self) -> usize {
        self.inner.borrow().selection.caret
    }

    /// The caret with the side of a soft wrap it is painted on.
    #[must_use]
    pub fn caret_position(&self) -> TextPosition {
        let selection = self.inner.borrow().selection;
        TextPosition::new(selection.caret, selection.affinity)
    }

    /// The selected span as a byte range into [`Self::text`], in ascending
    /// order.
    ///
    /// Empty when nothing is selected — the caret is a collapsed selection, so
    /// `selection().is_empty() == true` and `selection().start ==
    /// caret_byte_offset()` is the resting state of a focused field.
    ///
    /// Ascending order, not anchor-then-caret: the anchor sits *after* the
    /// caret whenever the user dragged backwards, and every consumer of this
    /// — painting a highlight, deleting a range — needs the span, not the
    /// direction. [`Self::caret_byte_offset`] is where the direction lives.
    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.inner.borrow().selection.range()
    }

    /// Whether anything is selected, i.e. the selection is not collapsed.
    #[must_use]
    pub fn has_selection(&self) -> bool {
        !self.inner.borrow().selection.is_collapsed()
    }

    /// The selected text with the placeholders left out: what a copy writes to the clipboard.
    /// Empty when the selection is collapsed or holds placeholders alone.
    #[must_use]
    pub fn selected_text(&self) -> String {
        let guard = self.inner.borrow();
        guard
            .text
            .text_without_placeholders(guard.selection.range())
            .expect("BUG: a selection is on characters of its text")
    }

    /// Whether [`Self::selected_text`] is not empty.
    pub(super) fn selects_text(&self) -> bool {
        let guard = self.inner.borrow();
        guard.text.holds_text(guard.selection.range())
    }

    // =========================================================================
    // Mutation — each method notifies listeners after the change
    // =========================================================================

    /// Place the caret at `offset`, discarding any selection.
    ///
    /// `offset` is clamped to the buffer and snapped forward to an
    /// extended-grapheme-cluster boundary (see the type doc's "Character
    /// unit"), so a caller working from a hit test can neither slice a
    /// codepoint nor park the caret inside one user-perceived character.
    /// Notifies only on an actual change.
    ///
    /// Does **not** clear the composing region: moving the caret is not a text
    /// edit, and the IME keeps owning its composition. It does clear
    /// [`Self::caret_hidden_by_ime`], for the reason
    /// [`Self::move_caret_left`] documents — the user reaching for the caret
    /// directly means the IME no longer owns its position.
    pub fn set_caret_byte_offset(&self, offset: usize) {
        self.set_selection(offset, offset);
    }

    /// Select from `anchor` to `extent`, leaving the caret at `extent`.
    ///
    /// The two are given in the order the user made them — a backwards drag
    /// passes an `anchor` greater than the `extent` — so that a later
    /// extension moves the right end. [`Self::selection`] normalises.
    ///
    /// Both offsets are clamped to the buffer and snapped forward to
    /// extended-grapheme-cluster boundaries (see the type doc's "Character
    /// unit"): an offset inside a ZWJ sequence or a base-plus-combining-mark
    /// lands after that cluster. Passing the same value twice is a collapse,
    /// which is what [`Self::set_caret_byte_offset`] is.
    ///
    /// Notifies only on an actual change, so a drag that re-reports the same
    /// offset — which a pointer-move stream does constantly — does not
    /// rebuild the field on every event.
    pub fn set_selection(&self, anchor: usize, extent: usize) {
        self.app_edit(|guard| {
            let anchor = clamp_to_grapheme_boundary(guard.text.as_str(), anchor);
            let next = Selection {
                anchor,
                ..guard.caret_at(TextPosition::downstream(extent))
            };
            // The offsets it has already say nothing of the text the caret is painted beside.
            let moved = !guard.selection.selects_as(next);
            if moved {
                guard.selection = next;
            }
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// [`Self::set_selection`] to a place the field's layout answered, whose
    /// affinity says which of two wrapped lines the caret is painted on.
    pub(super) fn select_to(&self, anchor: usize, to: TextPosition) {
        self.app_edit(|guard| {
            let anchor = clamp_to_grapheme_boundary(guard.text.as_str(), anchor);
            let next = Selection {
                anchor,
                ..guard.caret_at(to)
            };
            let moved = guard.selection != next;
            guard.selection = next;
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Moves the caret to a place the field's layout answered, leaving the
    /// anchor when it `extend`s the selection and collapsing onto the caret
    /// otherwise.
    pub(super) fn move_caret_to(&self, to: TextPosition, extend: bool) {
        self.app_edit(|guard| {
            let caret = guard.caret_at(to);
            let next = if extend {
                Selection {
                    anchor: guard.selection.anchor,
                    ..caret
                }
            } else {
                caret
            };
            let moved = guard.selection != next;
            guard.selection = next;
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Insert `text` at the current caret position and advance the caret past it.
    ///
    /// Clears any active composing region: every programmatic change resets it.
    /// A stale composing region left pointing at a now-shifted buffer is
    /// exactly the "stored range no longer describes the current text" bug
    /// class this controller must not reintroduce — this is a non-IME edit,
    /// so IME composition state does not survive it.
    ///
    /// Notifies listeners after the insertion.
    pub fn insert_str(&self, text: &str) {
        self.app_edit(|guard| {
            // What is selected is replaced, as in every text editor: one replace of the value and
            // one notification.
            guard.write(guard.selection.range(), text);
            true
        });
    }

    /// Insert `text` at source byte `offset` and leave the caret after it,
    /// as one edit with one notification: a paste where a middle press
    /// landed. `offset` is clamped and snapped like
    /// [`Self::set_caret_byte_offset`]'s, and the composing region is
    /// cleared as [`Self::insert_str`] clears it. One mutation, so a
    /// listener that panics cannot leave the caret moved and the text
    /// unpasted.
    pub(crate) fn insert_str_at(&self, offset: usize, text: &str) {
        self.app_edit(|guard| {
            let at = clamp_to_grapheme_boundary(guard.text.as_str(), offset);
            guard.write(at..at, text);
            true
        });
    }

    /// Replaces the selection with a new placeholder that stands for `content`, and leaves the
    /// caret after it.
    ///
    /// The text gains one U+FFFC, and [`Self::value`] holds `content` beside it from the
    /// notification of this edit on. The edit ends a composition, as [`Self::insert_str`] does,
    /// and is one step of the history.
    ///
    /// # Errors
    ///
    /// [`InsertPlaceholderError`] where no id is left: the value and the selection are as they
    /// were, and `content` is dropped.
    pub fn insert_placeholder(
        &self,
        content: impl PlaceholderContent,
    ) -> Result<PlaceholderId, InsertPlaceholderError> {
        let placeholder = Placeholder::mint(content)?;
        let id = placeholder.id();
        self.app_edit(|guard| {
            let range = guard.selection.range();
            let at = range.start;
            guard.since.record(&range, MARK_LEN);
            guard.text.replace(range, "", &mut guard.orphans);
            guard.text.insert(at, placeholder);
            guard.end_edit(at + MARK_LEN);
            guard.selection.affinity = TextAffinity::Upstream;
            true
        });
        Ok(id)
    }

    /// Removes the placeholder `id` names and leaves the caret and the selection where they
    /// stand in the text: one edit, which ends a composition, and one step of the history. False
    /// where the value does not hold it.
    ///
    /// [`PlaceholderHandle::remove`](super::PlaceholderHandle::remove) calls this for the child a
    /// field shows at the placeholder.
    pub fn remove_placeholder(&self, id: PlaceholderId) -> bool {
        let mut removed = false;
        self.app_edit(|guard| {
            let Some(at) = guard.text.placeholder(id).map(|held| held.offset()) else {
                return false;
            };
            guard.since.record(&(at..at + MARK_LEN), 0);
            guard
                .text
                .replace(at..at + MARK_LEN, "", &mut guard.orphans);
            // The neighbours of the placeholder may be one character now, so each end is moved
            // onto a boundary.
            let text = guard.text.as_str();
            let moved = |end: usize| {
                let end = if end > at { end - MARK_LEN } else { end };
                clamp_to_grapheme_boundary(text, end)
            };
            let caret = guard.selection.caret;
            let after = moved(caret);
            let affinity = if caret == at || caret == at + MARK_LEN {
                Selection::after_edit(text, after, false).affinity
            } else {
                guard.selection.affinity
            };
            guard.selection = Selection {
                anchor: moved(guard.selection.anchor),
                caret: after,
                affinity,
            };
            guard.composing = None;
            removed = true;
            true
        });
        removed
    }

    /// Replace the whole buffer with `text`, ignoring the current selection —
    /// the programmatic counterpart to typing. Clears any active composing
    /// region, the same non-IME-edit rule [`Self::insert_str`] documents.
    ///
    /// The caret collapses to `text.len()` — the visible, unsurprising place to
    /// leave it after a programmatic replacement. Leaving
    /// no off-the-end sentinel selection (which would paint no caret until
    /// something else moves it) is deliberate, not an oversight.
    ///
    /// A placeholder stays where `text` hands its U+FFFC back
    /// ([`EditingText::replace`] of the whole text), so [`Self::text`], edited and set again,
    /// takes out only the placeholders whose characters the edit took out. The history begins
    /// anew, so no undo brings one of those back: keep [`Self::value`] for that.
    ///
    /// A no-op (no notification) when `text` already equals the current
    /// buffer — the same "notify only on a real change" rule most mutators
    /// here follow ([`Self::insert_str`] is the exception: it notifies
    /// unconditionally on every call) — so a
    /// caller that calls this unconditionally on every build does not force
    /// a rebuild loop.
    pub fn set_text(&self, text: impl Into<String>) {
        let text = text.into();
        self.app_edit(|guard| {
            if guard.text.as_str() == text {
                return false;
            }
            guard.text.replace_all(text, &mut guard.orphans);
            guard.begin_anew();
            true
        });
    }

    /// Puts another value in the field, its placeholders with their ids and contents: a value
    /// this controller held before, or one of another controller, whose placeholders the two then
    /// share.
    ///
    /// The caret goes to the end and the history begins anew, as after [`Self::set_text`]. A
    /// no-op (no notification) when the controller holds an equal value.
    pub fn set_value(&self, value: impl Into<EditingSnapshot>) {
        let value = value.into();
        self.app_edit(|guard| {
            if guard.text == value {
                return false;
            }
            guard.hold(value);
            guard.begin_anew();
            true
        });
    }

    /// Makes the whole text `text` as an edit of the user's, which one [`Self::undo`] takes back:
    /// what assistive technology sets. A no-op when the text is the same.
    pub(super) fn rewrite(&self, text: &str) {
        self.app_edit(|guard| {
            let whole = 0..guard.text.as_str().len();
            guard.text.as_str() != text && guard.replace(whole, text)
        });
    }

    /// End the composition, keeping the text it shows as committed text: an
    /// application edit (listeners hear it, and a platform session open
    /// across it is dropped). A no-op without a composition.
    pub(crate) fn end_composition(&self) {
        self.app_edit(|guard| guard.composing.take().is_some());
    }

    /// Empty the buffer and collapse the caret to `0`.
    ///
    /// Defined in terms of [`Self::set_text`] so the two cannot drift — same
    /// no-op-when-already-empty rule, same composing-region reset.
    pub fn clear(&self) {
        self.set_text(String::new());
    }

    /// Shared body of the deletions: takes out what is selected, or with nothing selected what
    /// `span` answers of the text and the caret, and leaves the caret there.
    pub(super) fn delete(&self, span: impl FnOnce(&str, usize) -> Range<usize>) {
        self.app_edit(|guard| {
            let span = if guard.selection.is_extended() {
                guard.selection.range()
            } else {
                span(guard.text.as_str(), guard.selection.caret)
            };
            guard.replace(span, "")
        });
    }

    /// Puts `with` where `range` of the text stands, the caret after it: one edit.
    pub(super) fn replace(&self, range: Range<usize>, with: &str) {
        self.app_edit(|guard| guard.replace(range, with));
    }

    /// Puts a line break after the caret, in place of what is selected.
    pub(super) fn open_line(&self) {
        self.app_edit(|guard| {
            let range = guard.selection.range();
            let caret = range.start;
            let changed = guard.replace(range, "\n");
            guard.selection = Selection::after_edit(guard.text.as_str(), caret, false);
            changed
        });
    }

    /// Delete the character immediately **before** the caret in the text
    /// (Backspace), whichever side of it that is on screen.
    ///
    /// No-op when the caret is at the beginning of the buffer. Clears any
    /// active composing region on an actual deletion — see
    /// [`Self::insert_str`]'s doc for why a non-IME text edit must not
    /// leave a stale composing range behind.
    pub fn backspace(&self) {
        self.delete(|text, caret| previous_grapheme_boundary(text, caret)..caret);
    }

    /// Delete the character immediately **after** the caret in the text
    /// (Delete key), whichever side of it that is on screen.
    ///
    /// No-op when the caret is at the end of the buffer. Clears any active
    /// composing region on an actual deletion — see [`Self::insert_str`]'s
    /// doc for why a non-IME text edit must not leave a stale composing
    /// range behind.
    pub fn delete_forward(&self) {
        self.delete(|text, caret| caret..next_grapheme_boundary(text, caret));
    }

    /// Move the selection's EXTENT one character toward the text's start,
    /// leaving the anchor: Shift+Left in a left-to-right field.
    ///
    /// Moves the selection's extent past the user-perceived character before it.
    /// The contrast with [`Self::move_caret_left`] is the whole point of the pair:
    /// unmodified, an arrow COLLAPSES a selection to its edge and stops;
    /// modified, it steps the caret from wherever it is and grows or shrinks
    /// the span. A selection dragged rightwards then shrunk with Shift+Left
    /// therefore narrows rather than jumping.
    ///
    /// Also clears [`Self::caret_hidden_by_ime`], for the reason
    /// [`Self::move_caret_left`] documents.
    pub fn extend_selection_left(&self) {
        self.extend_to(|guard| {
            let caret = guard.selection.caret;
            (caret != 0).then(|| previous_grapheme_boundary(guard.text.as_str(), caret))
        });
    }

    /// Move the selection's extent one character toward the text's end:
    /// Shift+Right in a left-to-right field. The
    /// mirror of [`Self::extend_selection_left`].
    pub fn extend_selection_right(&self) {
        self.extend_to(|guard| {
            let caret = guard.selection.caret;
            (caret != guard.text.as_str().len())
                .then(|| next_grapheme_boundary(guard.text.as_str(), caret))
        });
    }

    /// Move the selection's extent to the start of the buffer —
    /// Shift+Home.
    pub fn extend_selection_home(&self) {
        self.extend_to(|_| Some(0));
    }

    /// Move the selection's extent to the end of the buffer — Shift+End.
    pub fn extend_selection_end(&self) {
        self.extend_to(|guard| Some(guard.text.as_str().len()));
    }

    /// Shared body of the four extend operations: move the caret to whatever
    /// `next` computes, leave the anchor, notify only on a real change.
    ///
    /// One function rather than four copies because "leave the anchor" is the
    /// property that distinguishes these from the plain moves, and a copy that
    /// forgot it would silently collapse — the failure this whole shape exists
    /// to make impossible.
    fn extend_to(&self, next: impl FnOnce(&ControllerInner) -> Option<usize>) {
        self.app_edit(|guard| {
            let moved = match next(guard) {
                Some(caret) if caret != guard.selection.caret => {
                    guard.selection.caret = caret;
                    guard.selection.affinity = TextAffinity::Downstream;
                    true
                }
                _ => false,
            };
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the caret one character toward the text's start: to the left in
    /// a left-to-right line, to the right in a right-to-left one.
    ///
    /// No-op when the caret is at the beginning. Also clears
    /// [`Self::caret_hidden_by_ime`] when a composition is active — the user
    /// taking the caret back means the IME no longer owns its position, even
    /// though the composition itself keeps running.
    pub fn move_caret_left(&self) {
        self.app_edit(|guard| {
            // With a selection, Left COLLAPSES to its logical start and moves
            // no further. Collapsing *and* stepping would skip a character
            // the user can see.
            let moved = if guard.selection.is_extended() {
                guard.selection = Selection::collapsed(guard.selection.range().start);
                true
            } else {
                let caret = guard.selection.caret;
                if caret == 0 {
                    false
                } else {
                    let prev_boundary = previous_grapheme_boundary(guard.text.as_str(), caret);
                    guard.selection = Selection::collapsed(prev_boundary);
                    true
                }
            };
            // Always invoked (not short-circuited by `moved`): the flag must
            // clear even when the caret was already at the boundary — a
            // no-op move at the buffer's edge still means the user reached
            // for the caret directly.
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the caret one character toward the text's end. The mirror of
    /// [`Self::move_caret_left`].
    ///
    /// No-op when the caret is at the end. Also clears
    /// [`Self::caret_hidden_by_ime`] when a composition is active — see
    /// [`Self::move_caret_left`]'s doc.
    pub fn move_caret_right(&self) {
        self.app_edit(|guard| {
            // The mirror of Left — see its comment for the reference.
            let moved = if guard.selection.is_extended() {
                guard.selection = Selection::collapsed(guard.selection.range().end);
                true
            } else {
                let caret = guard.selection.caret;
                if caret == guard.text.as_str().len() {
                    false
                } else {
                    let next_boundary = next_grapheme_boundary(guard.text.as_str(), caret);
                    guard.selection = Selection::collapsed(next_boundary);
                    true
                }
            };
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the caret to the beginning of the buffer (Home).
    ///
    /// No-op when the caret is already at position 0. Also clears
    /// [`Self::caret_hidden_by_ime`] when a composition is active — see
    /// [`Self::move_caret_left`]'s doc.
    pub fn move_caret_home(&self) {
        self.app_edit(|guard| {
            let moved = if guard.selection.is_caret_at(0) {
                false
            } else {
                guard.selection = Selection::collapsed(0);
                true
            };
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the caret to the end of the buffer (End).
    ///
    /// No-op when the caret is already at the end. Also clears
    /// [`Self::caret_hidden_by_ime`] when a composition is active — see
    /// [`Self::move_caret_left`]'s doc.
    pub fn move_caret_end(&self) {
        self.app_edit(|guard| {
            let end = guard.text.as_str().len();
            let moved = if guard.selection.is_caret_at(end) {
                false
            } else {
                guard.selection = Selection::collapsed(end);
                true
            };
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    // =========================================================================
    // Word movement
    // =========================================================================

    /// Move the caret one WORD toward the text's start: Ctrl/Alt+Left in a
    /// left-to-right field.
    ///
    /// An active selection collapses, and the word is counted from the caret, whichever of the
    /// selection's ends it is. Also clears
    /// [`Self::caret_hidden_by_ime`], for the reason
    /// [`Self::move_caret_left`] documents.
    pub fn move_caret_word_left(&self) {
        self.app_edit(|guard| {
            let caret = guard.selection.caret;
            let to = if caret == 0 {
                caret
            } else {
                previous_word_start(guard.text.as_str(), caret)
            };
            let moved = guard.selection.is_extended() || to != caret;
            if moved {
                guard.selection = Selection::collapsed(to);
            }
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the caret one WORD toward the text's end: Ctrl/Alt+Right in a
    /// left-to-right field. The mirror
    /// of [`Self::move_caret_word_left`] — see its doc.
    pub fn move_caret_word_right(&self) {
        self.app_edit(|guard| {
            let caret = guard.selection.caret;
            let to = if caret == guard.text.as_str().len() {
                caret
            } else {
                next_word_start(guard.text.as_str(), caret)
            };
            let moved = guard.selection.is_extended() || to != caret;
            if moved {
                guard.selection = Selection::collapsed(to);
            }
            let unhid = clear_caret_hidden(guard);
            moved || unhid
        });
    }

    /// Move the selection's EXTENT one WORD toward the text's start, leaving
    /// the anchor: Shift+Ctrl/Alt+Left in a left-to-right field. The
    /// word-granularity counterpart of
    /// [`Self::extend_selection_left`] — see its doc for why this shares
    /// the same private `extend_to` helper rather than duplicating the
    /// anchor-preserving logic.
    pub fn extend_selection_word_left(&self) {
        self.extend_to(|guard| {
            let caret = guard.selection.caret;
            (caret != 0).then(|| previous_word_start(guard.text.as_str(), caret))
        });
    }

    /// Move the selection's EXTENT one WORD toward the text's end, leaving
    /// the anchor: Shift+Ctrl/Alt+Right in a left-to-right field. Mirror of
    /// [`Self::extend_selection_word_left`].
    pub fn extend_selection_word_right(&self) {
        self.extend_to(|guard| {
            let caret = guard.selection.caret;
            (caret != guard.text.as_str().len())
                .then(|| next_word_start(guard.text.as_str(), caret))
        });
    }

    /// Delete the WORD immediately before the caret in the text —
    /// Ctrl+Backspace.
    ///
    /// With an active selection, deletes the selection rather than a word —
    /// same rule [`Self::backspace`] documents. No-op at the start of the
    /// buffer. Clears any active composing region on an actual deletion,
    /// same reason as [`Self::backspace`].
    pub fn delete_word_backward(&self) {
        self.delete(|text, caret| previous_word_start(text, caret)..caret);
    }

    /// Delete the WORD immediately after the caret in the text — Ctrl+Delete.
    /// Mirror of [`Self::delete_word_backward`], for the same reason
    /// [`Self::delete_forward`] exists beside [`Self::backspace`].
    pub fn delete_word_forward(&self) {
        self.delete(|text, caret| caret..next_word_start(text, caret));
    }

    // =========================================================================
    // Undo and redo
    // =========================================================================

    /// Undo the newest step: letters typed one after another up to the next word, with what the
    /// first of them was typed over, characters
    /// deleted one after another, or one paste, replacement, or text an input method committed.
    /// The selection goes back to what it was before the step. Whether anything was undone: not
    /// with nothing left to undo, and not while an input method composes.
    ///
    /// Every edit is a step, an application's own [`Self::insert_str`] too. [`Self::set_text`],
    /// [`Self::set_value`] and [`Self::clear`] put another text in the field, and what came
    /// before it cannot be undone. The newest thousand steps are kept, and about a mebibyte of
    /// their text.
    ///
    /// A placeholder a step took out comes back with the id and the content it had. One that is
    /// inserted or removed is a step of its own, joined to none of the letters beside it, but for
    /// one a letter was typed over, which is in the step of that letter.
    pub fn undo(&self) -> bool {
        self.travel(EditHistory::undo)
    }

    /// Make the step [`Self::undo`] took back last again. Whether anything was: an edit after the
    /// undo leaves nothing to redo.
    pub fn redo(&self) -> bool {
        self.travel(EditHistory::redo)
    }

    /// Whether [`Self::undo`] would undo something now.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.with_inner(|inner| inner.composing.is_none() && inner.history.can_undo())
    }

    /// Whether [`Self::redo`] would redo something now.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.with_inner(|inner| inner.composing.is_none() && inner.history.can_redo())
    }

    fn travel(&self, step: fn(&mut EditHistory, &mut Orphans) -> Option<Selection>) -> bool {
        let mut travelled = false;
        self.app_edit(|guard| {
            travelled = guard.travel(step);
            travelled
        });
        travelled
    }

    // =========================================================================
    // IME composing region
    // =========================================================================

    /// The current composing region, if a composition is active.
    ///
    /// A byte range into [`Self::text`], always char-boundary-clamped.
    #[must_use]
    pub fn composing_range(&self) -> Option<Range<usize>> {
        self.inner
            .borrow()
            .composing
            .as_ref()
            .map(|state| state.range.clone())
    }

    /// Whether an IME composition is currently in progress.
    ///
    /// [`EditableText`](super::EditableText)'s key handler consults this to
    /// implement the suppression contract
    /// ([`flui_platform::ImeEvent`]'s doc): suppress `Key::Character` insertion
    /// **only** while this is `true` — a field must not swallow plain
    /// typing for the rest of a focus session just because IME composition
    /// happened once.
    #[must_use]
    pub fn is_composing(&self) -> bool {
        self.inner.borrow().composing.is_some()
    }

    /// Whether the caret should currently be hidden because the IME owns its
    /// position — `false` whenever no composition is active, so a caller
    /// never needs to separately check [`Self::is_composing`] first.
    ///
    /// Reflects the composition's `hides_caret` as the input method last set
    /// it (winit's `Preedit { cursor: None }` sets it `true`); a
    /// caret-navigation call (
    /// [`move_caret_left`](Self::move_caret_left)/
    /// [`move_caret_right`](Self::move_caret_right)/
    /// [`move_caret_home`](Self::move_caret_home)/
    /// [`move_caret_end`](Self::move_caret_end)) clears it back to `false`
    /// without ending the composition — the user took the caret back, so the
    /// IME no longer owns its position even though composing text is still
    /// present. [`EditableTextState`](super::EditableTextState) consults this
    /// to suppress the painted caret while the composing-region underline
    /// keeps painting (ADR-0030).
    #[must_use]
    pub fn caret_hidden_by_ime(&self) -> bool {
        self.inner
            .borrow()
            .composing
            .as_ref()
            .is_some_and(|state| state.caret_hidden)
    }

    // =========================================================================
    // Text-store access
    // =========================================================================

    /// Read the controller's state.
    ///
    /// For the field's text store (`super::text_store`), which answers a
    /// platform's reads from these fields directly. `f` runs under the
    /// borrow, so it is crate code that calls nothing back.
    pub(super) fn with_inner<R>(&self, f: impl FnOnce(&ControllerInner) -> R) -> R {
        f(&self.inner.borrow())
    }

    /// Store a platform session's result WITHOUT notifying listeners, unless
    /// the application edited the controller since the session opened at
    /// `generation`. The caller notifies once through
    /// [`Self::notify_changed`] when it is done, so the session is one change
    /// to the field, not one per edit.
    ///
    /// The result is built before the borrow: under it only fields are
    /// assigned, so no code runs while the controller is borrowed. What the
    /// write let go of is the caller's to drop, in the same place it notifies;
    /// `None` where the result was not stored.
    pub(super) fn write_session(
        &self,
        generation: EditGeneration,
        write: SessionWrite,
    ) -> Option<Orphans> {
        let SessionWrite {
            text,
            selection,
            composing,
            since,
        } = write;
        let mut inner = self.inner.borrow_mut();
        inner.revision = inner.revision.wrapping_add(1);
        if !inner.generation.admits(generation) {
            return None;
        }
        inner.told(|inner| {
            inner.hold(text);
            inner.selection = selection;
            inner.composing = composing;
            inner.since = since;
        });
        Some(std::mem::take(&mut inner.orphans))
    }

    /// [`ControllerInner::revision`].
    pub(super) fn revision(&self) -> u64 {
        self.with_inner(|inner| inner.revision)
    }

    /// Notify listeners of a change stored through [`Self::write_session`].
    pub(super) fn notify_changed(&self) {
        self.notifier.notify_listeners();
    }

    /// Apply an application edit. `edit` says whether it changed anything;
    /// a change advances [`ControllerInner::generation`] under the same
    /// borrow, and the listeners hear of it once the borrow is released.
    ///
    /// The contents the edit let go of are dropped first, with the new value
    /// in place: their `Drop` may read the controller and edit it. The
    /// listeners are told though one of them panicked.
    fn app_edit(&self, edit: impl FnOnce(&mut ControllerInner) -> bool) {
        let mut recovery = PanicRecovery::new();
        let changed = commit_into(&self.inner, &mut recovery, |inner, outbox| {
            let changed = inner.told(edit);
            if changed {
                inner.generation.advance();
                inner.revision = inner.revision.wrapping_add(1);
            }
            inner.orphans.release(outbox);
            changed
        });
        if changed == Some(true) {
            recovery.run(|| self.notifier.notify_listeners());
        }
        recovery.finish();
    }

    // =========================================================================
    // Reactive integration
    // =========================================================================

    /// Return a listenable that fires whenever the controller's text or caret
    /// changes.  Pass it to [`AnimatedBuilder`](crate::AnimatedBuilder) to
    /// rebuild a widget subtree on every edit.
    ///
    /// Repeated calls return pointer-equal `Rc<dyn Listenable>` handles so
    /// `AnimatedBehavior` keeps its subscription without re-subscribing.
    pub fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.notifier) as Rc<dyn Listenable>
    }
}

// Delegate `Listenable` to the shared notifier so external code can subscribe
// directly on the controller rather than going through `controller.listenable()`.
impl Listenable for TextEditingController {
    fn listen(&self, listener: flui_foundation::ListenerCallback) -> flui_foundation::Subscription {
        self.notifier.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.notifier.listen_with_recovery(relay)
    }
}

/// Clears the active composition's `caret_hidden` flag, if one is set.
/// Returns whether it actually changed (`true` → `false`), for callers that
/// only want to notify listeners on a real change — see
/// [`TextEditingController::move_caret_left`]'s doc for why direct caret
/// navigation takes the caret back from the IME without ending composition.
fn clear_caret_hidden(guard: &mut ControllerInner) -> bool {
    match guard.composing.as_mut() {
        Some(state) if state.caret_hidden => {
            state.caret_hidden = false;
            true
        }
        _ => false,
    }
}

/// Clamp `offset` to the nearest extended-grapheme-cluster boundary of `s`,
/// rounding forward like [`clamp_to_char_boundary`] (which it applies
/// first, so an offset off a char boundary is safe too).
///
/// The controller's user-facing selection setters
/// ([`TextEditingController::set_selection`],
/// [`TextEditingController::set_caret_byte_offset`]) snap through this: a
/// selection edge strictly inside a cluster — from a hit test that resolved
/// to a scalar, or a caller's arithmetic — would render as a caret in the
/// middle of one glyph and make the next `move_caret_*` step look like it
/// skipped. The IME preedit path is the deliberate exception: a composition
/// cursor inside a still-forming cluster is the input method's own state and
/// stays where it was reported.
fn clamp_to_grapheme_boundary(s: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(s, offset);
    if is_grapheme_boundary(s, offset) {
        offset
    } else {
        // Not a boundary: the next one forward is the cluster's end.
        next_grapheme_boundary(s, offset)
    }
}

/// Clamp `offset` to the nearest valid UTF-8 char boundary in `s`, rounding
/// forward. Mirrors
/// [`RenderEditable`](flui_objects::RenderEditable)'s own
/// `safe_caret_offset` — an untrusted, platform-supplied byte offset (an IME
/// preedit cursor) must never panic a `str` slice operation.
fn clamp_to_char_boundary(s: &str, offset: usize) -> usize {
    if offset >= s.len() {
        return s.len();
    }
    if s.is_char_boundary(offset) {
        return offset;
    }
    s.char_indices()
        .map(|(idx, _)| idx)
        .chain(std::iter::once(s.len()))
        .find(|idx| *idx >= offset)
        .unwrap_or(s.len())
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------------------------------------------
    // Selection
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Basic buffer operations
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Caret navigation
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Multi-byte (UTF-8) correctness
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Grapheme-cluster correctness: the unit is the user-perceived
    // character, not the Unicode scalar.
    // ------------------------------------------------------------------

    /// A family emoji is one grapheme made of five scalars (three people
    /// joined by two Zero-Width-Joiners); one Backspace removes all of it.
    const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F466}";

    /// One Backspace, and one Delete, take the whole cluster.
    ///
    /// Red-check: step one scalar in `previous_grapheme_boundary` or in `next_grapheme_boundary`;
    /// a joiner is left dangling.
    /// ```diff
    /// /crates/flui-painting/src/text_boundaries.rs
    /// +    return text.floor_char_boundary(offset - 1);
    ///      let from = line_start(text, offset - 1);
    /// ```
    /// ```diff
    /// /crates/flui-painting/src/text_boundaries.rs
    /// +    return text.ceil_char_boundary(offset + 1);
    ///      grapheme_boundaries_from(text, line_start(text, offset))
    ///          .find(|&boundary| boundary > offset)
    /// ```
    fn backspace_removes_a_whole_zwj_sequence_not_one_scalar() {
        let controller = TextEditingController::with_text(format!("a{FAMILY}"));
        controller.backspace();
        assert_eq!(
            controller.text(),
            "a",
            "one Backspace must remove the whole family emoji, not leave a \
             dangling joiner behind"
        );
        assert_eq!(controller.caret_byte_offset(), 1);

        let controller = TextEditingController::with_text(format!("{FAMILY}a"));
        controller.set_caret_byte_offset(0);
        controller.delete_forward();
        assert_eq!(
            controller.text(),
            "a",
            "one Delete removes the whole family emoji"
        );
    }

    // ------------------------------------------------------------------
    // Change notification
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // The composing region, as the field's text store leaves it
    //
    // Only the text store edits the composition (the IME rules themselves
    // are pinned by `flui_platform::text::store`'s projection tests);
    // these pin what the controller does with one while it is there.
    // ------------------------------------------------------------------

    /// Mark `range` as composed, silently, as a platform session's
    /// write-back does.
    fn compose(controller: &TextEditingController, range: Range<usize>, caret_hidden: bool) {
        let (text, selection, generation) =
            controller.with_inner(|inner| (inner.text.clone(), inner.selection, inner.generation));
        let write = SessionWrite {
            text,
            selection,
            composing: Some(ComposingState {
                range,
                caret_hidden,
                origin: String::new(),
            }),
            since: Replaced::default(),
        };
        assert!(controller.write_session(generation, write).is_some());
    }

    /// A non-IME edit while composing ends the composition rather than
    /// leaving its range describing text that moved: Backspace is never
    /// suppressed while composing (only `Key::Character` is, per ADR-0030).
    ///
    /// Red-check: keep the composition through `end_edit`; it survives with a stale range.
    /// ```diff
    /// src/text/controller.rs
    /// -        self.composing = None;
    /// ```
    fn backspace_during_active_composition_clears_it() {
        let controller = TextEditingController::with_text("Hello nihao");
        compose(&controller, 6..11, false);

        controller.backspace();

        assert_eq!(controller.text(), "Hello niha");
        assert!(!controller.is_composing());
    }

    /// Backspace edits on grapheme and composition boundaries.
    #[test]
    fn backspace_grapheme_and_composition_contracts() {
        backspace_removes_a_whole_zwj_sequence_not_one_scalar();
        backspace_during_active_composition_clears_it();
    }

    #[test]
    fn listenable_returns_pointer_equal_rc_across_calls() {
        let controller = TextEditingController::with_text("hello");
        assert!(!controller.is_empty());
        assert_eq!(controller.text_len(), 5);
        assert!(TextEditingController::new().is_empty());
        assert_eq!(TextEditingController::new().text_len(), 0);
        let a = controller.listenable();
        let b = controller.listenable();
        assert!(
            Rc::ptr_eq(&a, &b),
            "repeated listenable() calls must return pointer-equal Rc for AnimatedBehavior fast path"
        );
    }
}
