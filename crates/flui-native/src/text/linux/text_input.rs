//! The focused field's document as a Wayland input method reaches it through
//! `zwp_text_input_v3`: the protocol's state and events over the field's
//! [`TextStore`], and the window's [`TextStoreHost`].
//!
//! The protocol is double-buffered both ways. The client describes the field
//! (its surrounding text with the cursor and anchor in UTF-8 bytes, its
//! content type, the caret's rectangle) and makes that state current with a
//! `commit`. The compositor answers with a preedit, a committed string and a
//! deletion around the cursor, all made current by a `done` that carries the
//! number of commits it had seen. The client applies a `done` in the
//! protocol's order:
//!
//! 1. the composition the last `done` set is removed;
//! 2. the text around the selection is deleted;
//! 3. the committed string replaces the selection;
//! 4. the new preedit is inserted as the composition, with the caret where
//!    its cursor says, or hidden.
//!
//! A preedit, a commit and a deletion are each reset by the `done` that
//! applies them, so a `done` that names no preedit clears it. The state is
//! sent again after a `done` only when that `done` counted every commit sent,
//! and otherwise waits for one that does, as the protocol requires. It is sent
//! only when the `done` changed it: Mutter and KWin answer every commit with a
//! `done`, and one more commit for each would never end.
//!
//! Every edit runs under an asynchronous read-write lock: at once when the
//! store is free, else when its frame transaction lets it, so a string the
//! input method committed is not lost to a busy field. The one that closes a word
//! the field ended itself is dropped, since the word stands there already
//! ([`composed`]). Host operations never run under
//! a call into a store: a request made while one is on the stack (a lock
//! grant's application code moving focus) waits in the client's queue.
//!
//! Pure Rust over the [`TextInputWire`] seam, so its rules run on every
//! host; the Wayland backend (`text::linux::wayland`) supplies the wire.

use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_foundation::IdMint;
use flui_foundation::geometry::Bounds;
use flui_foundation::panic::FirstPanic;
use flui_platform::text::store::utf16::{self, Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Capitalization, Composition, CompositionEnd, Correction, LockGrant, LockOutcome, LockTiming,
    NumberFormat, Selection, TextChange, TextInputPurpose, TextStore, TextStoreEdit, TextStoreHost,
    TextStoreHostError, TextStoreObserver, TextStoreRead, TextStoreStatus,
};
use web_time::Instant;

use crate::owner::panic_boundary::contain_owner_callback;
use crate::text::host_queue::HostQueue;
use crate::text::mirror_host::{self, MirrorHost, MirrorHostOp};

mod composed;
#[cfg(test)]
mod tests;

pub(crate) use composed::LastWord;
use composed::{CompositionSlot, SentAs};

/// The most bytes of surrounding text one request carries: the protocol
/// caps the whole request at 4000 bytes, its header included.
pub(crate) const MAX_SURROUNDING_BYTES: usize = 3900;

/// Why the surrounding text changed (`zwp_text_input_v3.change_cause`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChangeCause {
    /// The input method's own edit, applied at a `done`.
    InputMethod,
    /// Anything else: the application, the user's selection, a focus change.
    Other,
}

/// The field's content type in the protocol's terms: the hint bits and the
/// purpose (`zwp_text_input_v3.content_hint`, `.content_purpose`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContentType {
    /// `content_hint` bits.
    pub(crate) hint: u32,
    /// `content_purpose`.
    pub(crate) purpose: u32,
}

impl ContentType {
    /// `content_hint.completion`: suggest word completions.
    pub(crate) const HINT_COMPLETION: u32 = 0x1;
    /// `content_hint.spellcheck`: suggest word corrections.
    pub(crate) const HINT_SPELLCHECK: u32 = 0x2;
    /// `content_hint.auto_capitalization`: shift the first letter of each
    /// sentence.
    pub(crate) const HINT_AUTO_CAPITALIZATION: u32 = 0x4;
    /// `content_hint.uppercase`: every letter.
    pub(crate) const HINT_UPPERCASE: u32 = 0x10;
    /// `content_hint.titlecase`: the first letter of each word.
    pub(crate) const HINT_TITLECASE: u32 = 0x20;
    /// `content_hint.multiline`.
    pub(crate) const HINT_MULTILINE: u32 = 0x200;
    /// `content_hint.hidden_text`.
    pub(crate) const HINT_HIDDEN_TEXT: u32 = 0x40;
    /// `content_hint.sensitive_data`.
    pub(crate) const HINT_SENSITIVE_DATA: u32 = 0x80;

    /// `content_purpose.normal`.
    pub(crate) const NORMAL: u32 = 0;
    /// `content_purpose.digits`: digits only.
    pub(crate) const DIGITS: u32 = 2;
    /// `content_purpose.number`: a number, with its sign and separator.
    pub(crate) const NUMBER: u32 = 3;
    /// `content_purpose.phone`.
    pub(crate) const PHONE: u32 = 4;
    /// `content_purpose.url`.
    pub(crate) const URL: u32 = 5;
    /// `content_purpose.email`.
    pub(crate) const EMAIL: u32 = 6;
    /// `content_purpose.password`.
    pub(crate) const PASSWORD: u32 = 8;

    /// What a field of `status` tells the input method: its purpose (a whole
    /// number of digits only, any other number as a number; a search composes
    /// as free text, as the protocol has no search purpose), its
    /// capitalization, completions and corrections for
    /// [`Correction::Autocorrect`] and corrections alone for
    /// [`Correction::Suggestions`], and a field of many lines. A protected
    /// field is a password whose text the input method neither shows, shifts,
    /// corrects nor learns, whatever it asks; a password or a one-time code
    /// shown in clear ([`TextStoreStatus::holds_secret`]) is sensitive data,
    /// neither shifted nor corrected. The protocol has no Enter key
    /// label: the input method draws none.
    pub(crate) fn of(status: TextStoreStatus) -> Self {
        let mut hint = if status.single_line {
            0
        } else {
            Self::HINT_MULTILINE
        };
        let text_input = status.text_input;
        if status.protected {
            hint |= Self::HINT_HIDDEN_TEXT | Self::HINT_SENSITIVE_DATA;
            return Self {
                hint,
                purpose: Self::PASSWORD,
            };
        }
        if status.holds_secret() {
            // A secret shown in clear (a one-time code): kept from the input
            // method's learning, neither shifted nor corrected.
            hint |= Self::HINT_SENSITIVE_DATA;
        } else {
            hint |= match text_input.capitalization {
                Capitalization::Sentences => Self::HINT_AUTO_CAPITALIZATION,
                Capitalization::Words => Self::HINT_TITLECASE,
                Capitalization::Characters => Self::HINT_UPPERCASE,
                // None, and a capitalization added after this table.
                _ => 0,
            };
            hint |= match text_input.correction {
                Correction::Autocorrect => Self::HINT_COMPLETION | Self::HINT_SPELLCHECK,
                Correction::Suggestions => Self::HINT_SPELLCHECK,
                // Off, and a correction added after this table.
                _ => 0,
            };
        }
        let purpose = match text_input.purpose {
            TextInputPurpose::Email => Self::EMAIL,
            TextInputPurpose::Url => Self::URL,
            TextInputPurpose::Phone => Self::PHONE,
            TextInputPurpose::Number(NumberFormat::WHOLE) => Self::DIGITS,
            TextInputPurpose::Number(_) => Self::NUMBER,
            // Free text, a search, and a purpose added after this table.
            _ => Self::NORMAL,
        };
        Self { hint, purpose }
    }

    /// What `store`'s field tells the input method.
    pub(crate) fn of_store(store: &dyn TextStore) -> Self {
        Self::of(store.status())
    }
}

/// What the client sends on a seat's `zwp_text_input_v3`.
///
/// The backend's own code: no call runs application code or comes back into
/// the client, so the client calls it under a lock grant.
pub(crate) trait TextInputWire {
    /// `enable`: the field takes text input.
    fn enable(&self);
    /// Whether an `enable` on an enabled wire makes the input method forget what it
    /// composes. Where it does not, the wire is disabled first.
    fn enable_resets(&self) -> bool;
    /// `disable`: no field takes text input.
    fn disable(&self);
    /// `set_surrounding_text`, with `cursor` and `anchor` in bytes of `text`.
    fn set_surrounding_text(&self, text: &str, cursor: usize, anchor: usize);
    /// `set_text_change_cause`.
    fn set_text_change_cause(&self, cause: ChangeCause);
    /// `set_content_type`.
    fn set_content_type(&self, content: ContentType);
    /// `set_cursor_rectangle`, from `rect` in the window's logical
    /// coordinates; the wire places it on the surface.
    fn set_cursor_rectangle(&self, rect: Bounds<f64>);
    /// `commit`: what was sent since becomes current, at once or as soon as the way to
    /// the input method has room for it.
    fn commit(&self);
    /// How many `commit`s were sent on this object, counted round past
    /// `u32::MAX` as a `done` counts them.
    fn commits(&self) -> u32;
    /// The word the input method behind it told last.
    fn last_word(&self) -> &RefCell<LastWord>;
}

/// The surrounding text the client sends: a window of the document around
/// the selection, the composition left out, with the selection's ends in
/// its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Surrounding {
    pub(crate) text: String,
    pub(crate) cursor: usize,
    pub(crate) anchor: usize,
}

/// The text of `start..end`, narrowed by a code unit at an end that splits a
/// surrogate pair; `None` for a protected field.
fn text_within(
    session: &dyn TextStoreRead,
    start: usize,
    end: usize,
) -> Option<(String, Utf16Offset)> {
    for (start, end) in [
        (start, end),
        (start + 1, end),
        (start, end.saturating_sub(1)),
        (start + 1, end.saturating_sub(1)),
    ] {
        let Some(range) = Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end))
        else {
            return Some((String::new(), Utf16Offset::new(start.min(end))));
        };
        match session.text(range) {
            Ok(text) => return Some((text, range.start())),
            Err(flui_platform::text::store::TextStoreError::Protected) => return None,
            Err(_) => {}
        }
    }
    None
}

/// The longest tail of `text` within `budget` bytes, cut at a `char`.
fn tail(text: &str, budget: usize) -> &str {
    let mut from = text.len().saturating_sub(budget);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

/// The longest head of `text` within `budget` bytes, cut at a `char`.
fn head(text: &str, budget: usize) -> &str {
    let mut to = budget.min(text.len());
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    &text[..to]
}

/// The selection as the input method is told it, with its text: whole when
/// its text fits the surrounding budget, else a caret at its active end. A
/// deletion around the selection counts from the same selection, so what the
/// input method deletes is what it saw. `None` for a protected field.
fn told_selection(session: &dyn TextStoreRead) -> Option<(Selection, String)> {
    let selection = session.selection();
    let range = selection.range();
    // A UTF-16 code unit is at least one byte: a range of more units than the
    // budget has bytes cannot fit, and is not read at all.
    if range.len() > MAX_SURROUNDING_BYTES {
        // Still `None` for a protected field, by a read of no text.
        text_within(session, range.start().get(), range.start().get())?;
        return Some((Selection::collapsed(selection.active), String::new()));
    }
    let (selected, _) = text_within(session, range.start().get(), range.end().get())?;
    if selected.len() > MAX_SURROUNDING_BYTES {
        Some((Selection::collapsed(selection.active), String::new()))
    } else {
        Some((selection, selected))
    }
}

/// The surrounding text of the document `session` reads, or `None` for a
/// protected field, whose text the input method never sees.
///
/// While a composition is open it is left out and the cursor sits where it
/// was; otherwise the selection is kept whole when it fits and the rest of
/// the budget goes to the text on either side, half each, the unused half
/// of one side going to the other. A selection that does not fit is sent as
/// a caret at its active end. A NUL, which a Wayland string cannot carry, is
/// sent as a space: one byte for one, so every offset still names the
/// document's own byte.
pub(crate) fn surrounding(session: &dyn TextStoreRead) -> Option<Surrounding> {
    let len = session.document_len().get();
    // A code unit is at least one byte: `budget` units hold every byte the
    // budget can take.
    let budget = MAX_SURROUNDING_BYTES;
    let (lo, hi, selected, forward) = if let Some(composition) = session.composition() {
        let range = composition.range;
        (range.start().get(), range.end().get(), String::new(), true)
    } else {
        let (selection, selected) = told_selection(session)?;
        let range = selection.range();
        (
            range.start().get(),
            range.end().get(),
            selected,
            selection.anchor <= selection.active,
        )
    };
    let (before, _) = text_within(session, lo.saturating_sub(budget), lo)?;
    let (after, _) = text_within(session, hi, hi.saturating_add(budget).min(len))?;
    let room = budget - selected.len();
    let after_wanted = head(&after, room / 2).len();
    let before = tail(&before, room - after_wanted);
    let after = head(&after, room - before.len());
    let start = before.len();
    let end = start + selected.len();
    let (anchor, cursor) = if forward { (start, end) } else { (end, start) };
    Some(Surrounding {
        text: format!("{before}{selected}{after}").replace('\0', " "),
        cursor,
        anchor,
    })
}

/// The span `before` bytes before `range` and `after` bytes after it cover,
/// whole characters only: a count that ends inside a character stops short
/// of it. `None` for a protected field.
pub(crate) fn surrounding_deletion(
    session: &dyn TextStoreRead,
    range: Utf16Range,
    before: usize,
    after: usize,
) -> Option<(Utf16Range, Utf16Range)> {
    let (lo, hi) = (range.start().get(), range.end().get());
    let len = session.document_len().get();
    let (text, _) = text_within(session, lo.saturating_sub(before), lo)?;
    let kept = tail(&text, before);
    let gone = utf16::utf16_len(kept).get();
    let before_span = Utf16Range::try_new(Utf16Offset::new(lo - gone), Utf16Offset::new(lo))
        .expect("BUG: a span ending at the selection starts before it");
    let (text, _) = text_within(session, hi, hi.saturating_add(after).min(len))?;
    let kept = head(&text, after);
    let gone = utf16::utf16_len(kept).get();
    let after_span = Utf16Range::try_new(Utf16Offset::new(hi), Utf16Offset::new(hi + gone))
        .expect("BUG: a span starting at the selection ends after it");
    Some((before_span, after_span))
}

/// A preedit as `preedit_string` gives it: its text and its cursor, a byte
/// range of the text, or `None` to hide the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preedit {
    pub(crate) text: String,
    pub(crate) cursor: Option<(usize, usize)>,
}

impl Preedit {
    /// From `preedit_string`'s arguments: a negative cursor hides the caret,
    /// and one past the text or splitting a character is taken as its end.
    pub(crate) fn new(text: String, begin: i32, end: i32) -> Self {
        let place = |at: i32| {
            let mut at = usize::try_from(at).ok()?.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            Some(at)
        };
        let cursor = place(begin)
            .zip(place(end))
            .map(|(begin, end)| (begin.min(end), begin.max(end)));
        Self { text, cursor }
    }
}

/// One `enable` of a client's wire, minted by its client and compared only
/// with that client's own: a grant made under one acts only while it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Session(NonZeroU64);

/// What the compositor sent since the last `done`, applied at the next.
#[derive(Debug, Default)]
struct Pending {
    preedit: Option<Preedit>,
    commit: Option<String>,
    delete: Option<(u32, u32)>,
}

impl Pending {
    /// The preedit it leaves the field.
    fn composed(&self) -> Option<&str> {
        let text = self.preedit.as_ref()?.text.as_str();
        (!text.is_empty()).then_some(text)
    }

    /// Whether it closes what the input method composed before it: with the text it
    /// comes to, or with none.
    fn closes(&self) -> bool {
        self.commit.is_some() || self.composed().is_none()
    }

    /// What is left of it once the word it was sent toward stands in the field: the
    /// preedit of the next one, where it closes that word with a text of its own. An
    /// input method that commits a word in parts closes it with the first, and what it
    /// goes on with is the rest of the same word: that rest is composed again.
    fn past_ended(self) -> Self {
        Self {
            preedit: self.preedit.filter(|_| self.commit.is_some()),
            commit: None,
            delete: None,
        }
    }
}

/// One window's text input over `zwp_text_input_v3`: the store it serves and
/// the wire of the seat whose text input is in the window.
pub(crate) struct TextInputClient {
    /// The field the input method composes in; `None` when no field has focus.
    focused: RefCell<Option<Rc<dyn TextStore>>>,
    /// The text input of the seat in this window; `None` while none is.
    wire: RefCell<Option<Rc<dyn TextInputWire>>>,
    /// Whether `enable` was sent on the wire since it entered.
    enabled: Cell<bool>,
    /// The `enable` the wire is under, `None` before the first: a grant made
    /// under one acts on the wire only while the same one holds, never on
    /// the field that took focus since.
    session: Cell<Option<Session>>,
    /// The sessions' mint. Exhausted, it enables no more: the field goes
    /// without the input method ([`Self::enable_on`]).
    sessions: IdMint<NonZeroU64>,
    /// The commit on the wire that first told the input method of the focused
    /// field: a `done` that counted fewer was made for the field before it, and
    /// applies nothing. `None` until the field's first `enable` is sent.
    since: Cell<Option<u32>>,
    /// The commit that carried the last `enable`. The input method forgot what it
    /// composed before that one: by the `enable`, or by the `disable` ahead of it.
    enabled_at: Cell<Option<u32>>,
    /// Whether a `done` has counted that commit: until then the input method may
    /// still compose what it did before.
    heard: Cell<bool>,

    /// The content type the input method was last told under this
    /// `enable`.
    content: Cell<Option<ContentType>>,
    /// The state of the field it was last told under this `enable`.
    sent_field_state: RefCell<Option<SentFieldState>>,
    /// What the input method composed in the focused field as it sent its last
    /// `done`.
    composition_slot: RefCell<Rc<CompositionSlot>>,
    /// The input method has yet to be enabled afresh for a status the field took: the
    /// field composes, or the query of the status failed.
    pending_restatus: Cell<bool>,
    pending: RefCell<Pending>,
    /// The requests made while the client is inside a call into a store.
    queue: HostQueue<MirrorHostOp>,
    retired: Cell<bool>,
    this: Weak<Self>,
}

impl std::fmt::Debug for TextInputClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInputClient")
            .field("focused", &self.focused.borrow().is_some())
            .field("entered", &self.wire.borrow().is_some())
            .field("enabled", &self.enabled.get())
            .field("retired", &self.retired.get())
            .finish_non_exhaustive()
    }
}

/// The state of the field as the input method is told it: the surrounding text, none
/// for a protected field, and the caret's rectangle, none where the field is not laid
/// out.
#[derive(Clone, Debug, PartialEq)]
struct SentFieldState {
    surrounding: Option<Surrounding>,
    caret: Option<Bounds<f64>>,
}

impl SentFieldState {
    fn of(field: &dyn TextStoreRead) -> Self {
        Self {
            surrounding: surrounding(field),
            caret: caret_rect(field),
        }
    }

    /// Send it on `wire`, then commit.
    fn send(&self, wire: &dyn TextInputWire, cause: ChangeCause) {
        if let Some(surrounding) = &self.surrounding {
            wire.set_surrounding_text(&surrounding.text, surrounding.cursor, surrounding.anchor);
            wire.set_text_change_cause(cause);
        }
        if let Some(caret) = self.caret {
            wire.set_cursor_rectangle(caret);
        }
        wire.commit();
    }
}

/// The number the next `commit` on `wire` will have, as a `done` counts them.
fn next_commit(wire: &dyn TextInputWire) -> u32 {
    wire.commits().wrapping_add(1)
}

/// Whether the commit `serial` came before the commit `other`, where there was one.
/// The counts wrap, so the shorter way round tells the order.
fn came_before(serial: u32, other: Option<u32>) -> bool {
    other.is_some_and(|other| (serial.wrapping_sub(other) as i32) < 0)
}

/// The caret's rectangle: the composition's, else the selection's.
fn caret_rect(field: &dyn TextStoreRead) -> Option<Bounds<f64>> {
    let range = field.composition().map_or_else(
        || Utf16Range::collapsed(field.selection().active),
        |composition| composition.range,
    );
    field.rect_for_range(range).ok().map(|rect| rect.bounds)
}

/// Apply one `done`'s edits in the protocol's order (see the module).
fn apply(session: &mut dyn TextStoreEdit, pending: Pending) {
    if let Some(composition) = session.composition() {
        if let Err(error) = session.replace(composition.range, "") {
            tracing::debug!(?error, "the last preedit could not be removed");
        }
        if session.composition().is_some()
            && let Err(error) = session.set_composition(None)
        {
            tracing::debug!(?error, "the last preedit could not be ended");
        }
    }
    if let Some((before, after)) = pending.delete
        && let Some((told, _)) = told_selection(session)
    {
        let range = told.range();
        // The input method saw at most the budget around the selection: a
        // longer count, untrusted, never reads or deletes past it.
        let spans = surrounding_deletion(
            session,
            range,
            usize::try_from(before).map_or(MAX_SURROUNDING_BYTES, |before| {
                before.min(MAX_SURROUNDING_BYTES)
            }),
            usize::try_from(after).map_or(MAX_SURROUNDING_BYTES, |after| {
                after.min(MAX_SURROUNDING_BYTES)
            }),
        );
        if let Some((before, after)) = spans {
            // The later span first, so the earlier one's offsets hold.
            for span in [after, before] {
                if !span.is_empty()
                    && let Err(error) = session.replace(span, "")
                {
                    tracing::debug!(?error, "text around the cursor could not be deleted");
                }
            }
            let caret = Utf16Offset::new(before.start().get());
            // The selection keeps its direction past the deleted prefix.
            let end = Utf16Offset::new(caret.get() + range.len());
            let selection = if told.anchor <= told.active {
                Selection {
                    anchor: caret,
                    active: end,
                }
            } else {
                Selection {
                    anchor: end,
                    active: caret,
                }
            };
            if let Err(error) = session.set_selection(selection) {
                tracing::debug!(?error, "the selection after a deletion was refused");
            }
        }
    }
    if let Some(text) = pending.commit
        && let Err(error) = session.insert_at_selection(&text)
    {
        tracing::debug!(?error, "an input method commit did not fit the document");
    }
    if let Some(preedit) = pending.preedit.filter(|preedit| !preedit.text.is_empty()) {
        let change = match session.insert_at_selection(&preedit.text) {
            Ok(change) => change,
            Err(error) => {
                tracing::debug!(?error, "a preedit did not fit the document");
                return;
            }
        };
        let Some(range) = Utf16Range::try_new(change.start, change.new_end) else {
            return;
        };
        let composition = Composition {
            range,
            hides_caret: preedit.cursor.is_none(),
        };
        if let Err(error) = session.set_composition(Some(composition)) {
            tracing::debug!(?error, "a preedit could not be marked");
        }
        let selection = preedit.cursor.map_or_else(
            || Selection::collapsed(change.new_end),
            |(begin, end)| caret_in(&preedit.text, change, begin, end),
        );
        if let Err(error) = session.set_selection(selection) {
            tracing::debug!(?error, "the caret inside a preedit was refused");
        }
    }
}

/// The selection inside a preedit that now spans `change`, from its cursor's
/// byte range.
fn caret_in(text: &str, change: TextChange, begin: usize, end: usize) -> Selection {
    let at = |byte: usize| {
        let units = utf16::utf16_offset(text, byte).map_or(0, Utf16Offset::get);
        Utf16Offset::new((change.start.get() + units).min(change.new_end.get()))
    };
    Selection {
        anchor: at(begin),
        active: at(end),
    }
}

impl TextInputClient {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            focused: RefCell::new(None),
            wire: RefCell::new(None),
            enabled: Cell::new(false),
            session: Cell::new(None),
            sessions: IdMint::new(),
            since: Cell::new(None),
            enabled_at: Cell::new(None),
            heard: Cell::new(false),

            content: Cell::new(None),
            sent_field_state: RefCell::default(),
            composition_slot: RefCell::default(),
            pending_restatus: Cell::new(false),
            pending: RefCell::new(Pending::default()),
            queue: HostQueue::new(),
            retired: Cell::new(false),
            this: this.clone(),
        })
    }

    /// The window is going away: the focused field is let go and the wire is
    /// never reached again. A later call is a no-op.
    pub(crate) fn retire(&self) {
        if self.retired.replace(true) {
            return;
        }
        self.pending_restatus.set(false);
        let mut failure = FirstPanic::new();
        failure.contain(|| mirror_host::retire(self));
        let wire = self.wire.borrow_mut().take();
        failure.contain(|| drop(wire));
        failure.resume();
    }

    fn wire(&self) -> Option<Rc<dyn TextInputWire>> {
        self.wire.borrow().clone()
    }

    // ------------------------------------------------------------------
    // What the seat's text input reports
    // ------------------------------------------------------------------

    /// `enter`: the seat's text input is in this window. The field with focus,
    /// if any, takes text input.
    pub(crate) fn entered(&self, wire: Rc<dyn TextInputWire>) {
        if self.retired.get() {
            return;
        }
        let previous = self.wire.borrow_mut().replace(Rc::clone(&wire));
        // Another seat's text input served the window: its input method is
        // let go first, so it neither keeps the field nor hears its keys.
        if self.enabled.get()
            && let Some(previous) = previous
        {
            previous.disable();
            previous.commit();
            previous.last_word().borrow_mut().on_reset();
        }
        self.enabled.set(false);
        self.input_method_leaves();
        let field = self.focused();
        (wire.last_word().borrow_mut()).on_entered(field.as_ref());
        self.since.set(None);
        if !wire.enable_resets() {
            // It may be as it was when it left a window last: KWin keeps it enabled,
            // with its preedit.
            wire.disable();
            wire.commit();
        }
        {
            // The store's `status` is application code, which may move
            // focus: a request it makes waits in the queue until this
            // enablement is whole, and the drain below applies it after.
            let _entered = self.queue.enter();
            self.sync_enablement();
        }
        self.drain();
    }

    /// Whether `wire` is the text input this window serves: the last seat's
    /// to enter. Another seat's events in the window are not this client's.
    fn serves(&self, wire: &dyn TextInputWire) -> bool {
        self.wire
            .borrow()
            .as_ref()
            .is_some_and(|current| std::ptr::addr_eq(Rc::as_ptr(current), std::ptr::from_ref(wire)))
    }

    /// `leave` of `wire`: the seat's text input left this window. The
    /// preedit is reset, as the protocol asks: its text leaves the field. A
    /// seat's text input the window does not serve leaves nothing behind.
    /// Whether `wire` was the one served.
    pub(crate) fn left(&self, wire: &dyn TextInputWire) -> bool {
        if !self.serves(wire) {
            return false;
        }
        let left = self.wire.borrow_mut().take();
        drop(left);
        let field = self.focused();
        (wire.last_word().borrow_mut()).on_left(field.as_ref());
        self.enabled.set(false);
        self.input_method_leaves();
        let _ = self.edit(|session| apply(session, Pending::default()));
        true
    }

    /// The input method, or the field, is another from here on: nothing it sent
    /// before its next `done` reaches the field, and it composes nothing there.
    fn input_method_leaves(&self) {
        *self.pending.borrow_mut() = Pending::default();
        self.composition_slot.replace(Rc::default());
    }

    fn composition_slot(&self) -> Rc<CompositionSlot> {
        Rc::clone(&self.composition_slot.borrow())
    }

    /// `preedit_string` on `wire`.
    pub(crate) fn preedit(
        &self,
        wire: &dyn TextInputWire,
        text: Option<String>,
        begin: i32,
        end: i32,
    ) {
        if self.serves(wire) {
            self.pending.borrow_mut().preedit = text.map(|text| Preedit::new(text, begin, end));
        }
    }

    /// `commit_string` on `wire`.
    pub(crate) fn commit_string(&self, wire: &dyn TextInputWire, text: Option<String>) {
        if self.serves(wire) {
            self.pending.borrow_mut().commit = text;
        }
    }

    /// `delete_surrounding_text` on `wire`, in bytes before and after the
    /// selection.
    pub(crate) fn delete_surrounding(&self, wire: &dyn TextInputWire, before: u32, after: u32) {
        if self.serves(wire) {
            self.pending.borrow_mut().delete = Some((before, after));
        }
    }

    /// The input method behind `wire` asks for the field's state (IBus's
    /// `RequireSurroundingText`): it is sent again, a protected field's text
    /// withheld as always.
    #[cfg(x11_host)]
    pub(crate) fn state_asked(&self, wire: &dyn TextInputWire) {
        if self.serves(wire) {
            self.resend_state();
        }
    }

    /// The surface `wire` is in moved, on the screen or on the window's content: the
    /// input method hears where the caret is now, which its window-local place does
    /// not tell.
    #[cfg(linux_host)]
    pub(crate) fn surface_moved(&self, wire: &dyn TextInputWire) {
        if self.serves(wire) {
            self.resend_caret();
        }
    }

    /// `done` on `wire`: apply what was sent since the last one, and send the
    /// field's state again when `serial` counted every commit sent as the
    /// `done` came. An edit the store holds until its frame ends keeps that
    /// answer: the commits sent by an earlier held edit's state do not make
    /// this one's stale, so the last edit's state is the one the input
    /// method holds.
    ///
    /// The protocol applies a `done` whatever it counted, and this takes four of
    /// them otherwise. One that counted less than the focused field's first commit
    /// was composed for the field that had focus before, so its text never reaches
    /// this one. The preedit of one that did not count the last `enable` is
    /// forgotten by the time the input method reads that, so only its text is
    /// taken. One that counts it may still close what was composed before: an input
    /// method that is reset or loses its field may commit its preedit then (IBus's
    /// `IBUS_ENGINE_PREEDIT_COMMIT`). The field committed the word itself by then, so
    /// the text is dropped, in this field and in the next ([`LastWord`]). And what is
    /// sent toward a word
    /// that was committed where it stood is dropped up to the text that closes it
    /// ([`CompositionSlot`]), or the word would stand there twice.
    pub(crate) fn done(&self, wire: &dyn TextInputWire, serial: u32) {
        if !self.serves(wire) {
            return;
        }
        let mut pending = std::mem::take(&mut *self.pending.borrow_mut());
        let sent = if !self.enabled.get() || came_before(serial, self.since.get()) {
            SentAs::OfFieldBefore
        } else if came_before(serial, self.enabled_at.get()) {
            SentAs::BeforeReset
        } else {
            SentAs::Current
        };
        let written_again = (wire.last_word().borrow_mut()).hears(&pending, sent, Instant::now());
        if sent == SentAs::OfFieldBefore {
            return;
        }
        if sent == SentAs::Current && !self.heard.replace(true) {
            self.composition_slot.replace(Rc::default());
        }
        if written_again {
            pending.commit = None;
        }
        let forgets = sent == SentAs::BeforeReset;
        let toward = self.composition_slot();
        let next = toward.after(&pending);
        self.composition_slot.replace(Rc::clone(&next));
        if forgets {
            pending.preedit = None;
        }
        if pending.composed().is_some() {
            next.on_sent();
        }
        let current = wire.commits() == serial;
        let session = self.session.get();
        let this = self.this.clone();
        let applied = Rc::clone(&next);
        let accepted = self.edit(move |edit| {
            let client = this.upgrade();
            let ended = toward.has_ended_in(edit);
            if ended && pending.commit.is_none() {
                applied.mark_ended();
            }
            if applied.is_ended()
                && let Some(client) = &client
                && client.reset_past(&applied, edit)
            {
                return;
            }
            apply(edit, if ended { pending.past_ended() } else { pending });
            applied.on_applied(edit);
            if current && let Some(client) = client {
                client.answer(session, edit);
            }
        });
        if !accepted {
            next.on_refused();
        }
        self.restatus_if_due();
    }

    /// Tell the input method the state its `done` left the `field` in, while the
    /// `enable` of `session` holds: where it is not the state it was told last.
    fn answer(&self, session: Option<Session>, field: &dyn TextStoreRead) {
        let Some(wire) = self.wire_of(session) else {
            return;
        };
        let state = SentFieldState::of(field);
        if self.sent_field_state.borrow().as_ref() != Some(&state) {
            self.tell(&*wire, state, ChangeCause::InputMethod);
        }
    }

    /// Send the field's `state` on `wire`, which it took for `cause`.
    fn tell(&self, wire: &dyn TextInputWire, state: SentFieldState, cause: ChangeCause) {
        state.send(wire, cause);
        self.sent_field_state.replace(Some(state));
    }

    /// The wire while the `enable` of `session` holds: the field it
    /// enabled still has focus and the seat is still in the window.
    fn wire_of(&self, session: Option<Session>) -> Option<Rc<dyn TextInputWire>> {
        self.wire()
            .filter(|_| self.enabled.get() && self.session.get() == session)
    }

    /// Reset the input method by a fresh `enable` where it still composes the `ended`
    /// word, which stands in the `field`, and send it the state of that. A word it closed
    /// itself needs no reset, nor does one in a field that lost the focus, nor one that an
    /// `enable` on its way ends. Whether it was owed one.
    fn reset_past(&self, ended: &Rc<CompositionSlot>, field: &dyn TextStoreRead) -> bool {
        let session = self.session.get();
        let wire = || {
            self.wire_of(session)
                .filter(|_| self.heard.get() && Rc::ptr_eq(&self.composition_slot(), ended))
        };
        let Some(store) = wire().and_then(|_| self.focused()) else {
            return false;
        };
        // `enable` resets the content type too: it is sent again, read now, so
        // a status that changed while the store held the grant this runs in is
        // the one the input method keeps. The status query is application code:
        // a focus change it requests runs once the query returns, and this
        // `enable` is then no longer current. One that panics leaves the reset
        // owed.
        let content = {
            let _entered = self.queue.enter();
            ContentType::of_store(&*store)
        };
        self.drain();
        if let Some(wire) = wire() {
            self.send_enable(&*wire, content);
            self.tell(&*wire, SentFieldState::of(field), ChangeCause::Other);
        }
        true
    }

    /// Send `enable` with the `content` type of the field; the state and the commit
    /// follow. The input method forgets what it composes.
    fn send_enable(&self, wire: &dyn TextInputWire, content: ContentType) {
        if self.enabled.replace(true) && !wire.enable_resets() {
            wire.disable();
            wire.commit();
        }
        self.pending_restatus.set(false);
        wire.last_word().borrow_mut().on_reset();
        self.enabled_at.set(Some(next_commit(wire)));
        self.heard.set(false);
        self.content.set(Some(content));
        self.sent_field_state.replace(None);
        wire.enable();
        wire.set_content_type(content);
    }

    // ------------------------------------------------------------------
    // Enablement and state
    // ------------------------------------------------------------------

    /// Enable or disable the wire as a field with focus and a seat in the
    /// window allow, sending the field's state as it is enabled.
    fn sync_enablement(&self) {
        let Some(wire) = self.wire() else {
            return;
        };
        let store = self.focused().filter(|_| !self.retired.get());
        match (store, self.enabled.get()) {
            (Some(store), false) => self.enable_on(&wire, &store),
            (None, true) => {
                self.enabled.set(false);
                wire.disable();
                wire.commit();
            }
            _ => {}
        }
    }

    /// Send `enable` and the state of `store` on `wire`, under a session of
    /// its own.
    ///
    /// Once the sessions are exhausted no `enable` is sent: a wire enabled
    /// before is disabled, and the field goes without the input method (its
    /// keys arrive as typed), so no grant made under an earlier `enable`
    /// finds the wire.
    fn enable_on(&self, wire: &Rc<dyn TextInputWire>, store: &Rc<dyn TextStore>) {
        let Ok(session) = self.sessions.next().map(Session) else {
            self.session.set(None);
            self.pending_restatus.set(false);
            if self.enabled.replace(false) {
                wire.disable();
                wire.commit();
            }
            tracing::warn!("the input method's sessions are exhausted: the field goes without it");
            return;
        };
        // Application code: a panic in it leaves the field to be enabled later.
        self.pending_restatus.set(true);
        let content = ContentType::of_store(&**store);
        self.session.set(Some(session));
        if self.since.get().is_none() {
            self.since.set(Some(next_commit(&**wire)));
        }
        self.send_enable(&**wire, content);
        let tells = {
            let this = self.this.clone();
            move |field: &dyn TextStoreRead| {
                if let Some(client) = this.upgrade()
                    && let Some(wire) = client.wire_of(Some(session))
                {
                    client.tell(&*wire, SentFieldState::of(field), ChangeCause::Other);
                }
            }
        };
        if self.read(tells.clone()).is_none() {
            // The store could not be read now (its frame holds it): the
            // input method is enabled at once, and the field's state follows
            // when the store lets a read run, while this `enable` holds.
            wire.commit();
            let grant = LockGrant::read(tells);
            let _entered = self.queue.enter();
            if let Err(error) = store.request_lock(grant, LockTiming::Async) {
                tracing::debug!(?error, "the focused store refused the input method's read");
            }
        }
    }

    /// The field's status changed, while enabled: a new content type takes a
    /// fresh `enable`, as the protocol lets a compositor ignore one sent
    /// within an enablement, so a field turned protected never keeps the
    /// hints of ordinary text. While a composition is in progress, the restart
    /// waits until the composition ends (`TextStoreObserver::status_changed`), and
    /// where the application's status query panics, until the field changes again.
    fn restatus(&self) {
        if !self.enabled.get() {
            return;
        }
        let (Some(wire), Some(store)) = (self.wire(), self.focused()) else {
            return;
        };
        {
            // The status query and the enablement it decides run application
            // code: a focus change they request waits for the drain below.
            let _entered = self.queue.enter();
            // Due until the query returns, should it panic.
            self.pending_restatus.set(true);
            let differs = self.content.get() != Some(ContentType::of_store(&*store));
            let waits = differs && self.composition_slot().is_open();
            self.pending_restatus.set(waits);
            if differs && !waits {
                crate::text::refusal::commit_in_place(&*store);
                self.enable_on(&wire, &store);
            }
        }
        self.drain();
    }

    /// The field changed outside the input method: tell it, while enabled.
    fn resend_state(&self) {
        if !self.enabled.get() {
            return;
        }
        let Some(wire) = self.wire() else {
            return;
        };
        let this = self.this.clone();
        let composition_slot = self.composition_slot();
        let _ = self.read(move |field| {
            let Some(client) = this.upgrade() else {
                return;
            };
            if !(composition_slot.has_ended_in(field)
                && client.reset_past(&composition_slot, field))
            {
                client.tell(&*wire, SentFieldState::of(field), ChangeCause::Other);
            }
        });
        self.restatus_if_due();
    }

    /// Enable the field afresh for the status it took while the input method
    /// composed in it, once it does not.
    fn restatus_if_due(&self) {
        if !self.composition_slot().is_open() && self.pending_restatus.get() {
            self.restatus();
        }
    }

    /// The field moved on the screen: tell the input method where the caret
    /// is now, while enabled.
    fn resend_caret(&self) {
        if !self.enabled.get() {
            return;
        }
        let Some(wire) = self.wire() else {
            return;
        };
        let this = self.this.clone();
        let _ = self.read(move |field| {
            let caret = caret_rect(field);
            if let Some(caret) = caret {
                wire.set_cursor_rectangle(caret);
            }
            wire.commit();
            if let Some(client) = this.upgrade()
                && let Some(sent_field_state) = client.sent_field_state.borrow_mut().as_mut()
            {
                sent_field_state.caret = caret;
            }
        });
    }

    // ------------------------------------------------------------------
    // Host operations
    // ------------------------------------------------------------------

    fn drain(&self) {
        mirror_host::drain_now(self);
    }

    /// Read the focused store under a synchronous lock: `None` when no field
    /// has focus or the store cannot grant one now.
    fn read<R: 'static>(&self, body: impl FnOnce(&dyn TextStoreRead) -> R + 'static) -> Option<R> {
        let store = self.focused()?;
        let answer = {
            let _entered = self.queue.enter();
            store.read_now(body)
        };
        self.drain();
        answer.ok()
    }

    /// Edit the focused store under an asynchronous lock: now when it is
    /// free, else when its frame transaction lets it. `false` when no field has
    /// focus or the store refused, and then nothing runs.
    fn edit(&self, body: impl FnOnce(&mut dyn TextStoreEdit) + 'static) -> bool {
        let Some(store) = self.focused() else {
            return false;
        };
        let asked = {
            let _entered = self.queue.enter();
            store.request_lock(LockGrant::read_write(body), LockTiming::Async)
        };
        if let Err(error) = &asked {
            tracing::debug!(?error, "the focused store refused the input method's edit");
        }
        self.drain();
        asked.is_ok()
    }
}

impl MirrorHost for TextInputClient {
    fn queue(&self) -> &HostQueue<MirrorHostOp> {
        &self.queue
    }

    fn is_retired(&self) -> bool {
        self.retired.get()
    }

    fn focused(&self) -> Option<Rc<dyn TextStore>> {
        self.focused.borrow().clone()
    }

    fn leave(&self) {
        // What the input method sent since its last `done` was for the field
        // losing focus: it never reaches the next one.
        self.input_method_leaves();
        self.since.set(None);
        let left = self.focused.borrow_mut().take();
        if let Some(wire) = self.wire() {
            // The input method is reset by the next `enable`, or told here that no
            // field takes text.
            wire.last_word().borrow_mut().on_reset();
            if self.enabled.replace(false) {
                wire.disable();
                wire.commit();
            }
        }
        drop(left);
    }

    fn serve(&self, store: Rc<dyn TextStore>) {
        let observer: Rc<dyn TextStoreObserver> = Rc::new(ClientObserver {
            client: self.this.clone(),
        });
        *self.focused.borrow_mut() = Some(Rc::clone(&store));
        contain_owner_callback(|| store.set_observer(Some(observer)));
    }

    fn focus_moved(&self, _: bool) {
        self.sync_enablement();
    }

    /// The preedit stays as the field's text, and the input method, reset by a
    /// fresh `enable`, forgets it. `Committed` when that ran now, `Abandoned`
    /// when the store queued or refused it and the caller commits in place too.
    /// The input method composes on past a refusal, as the field does until that
    /// commit: once the field is found without the word, the input method is reset
    /// ([`Self::reset_past`]).
    fn end_composition(&self, store: &Rc<dyn TextStore>) -> CompositionEnd {
        let (this, composition_slot) = (self.this.clone(), self.composition_slot());
        let grant = LockGrant::read_write(move |edit| {
            if composition_slot.commit_in(edit)
                && let Some(client) = this.upgrade()
            {
                client.reset_past(&composition_slot, edit);
            }
        });
        match store.request_lock(grant, LockTiming::Async) {
            Ok(LockOutcome::Granted) => CompositionEnd::Committed,
            Ok(LockOutcome::Deferred) | Err(_) => CompositionEnd::Abandoned,
        }
    }
}

impl TextStoreHost for TextInputClient {
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        mirror_host::focus(self, store);
    }

    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        mirror_host::complete(self, store)
    }

    /// `text-input-v3`, IBus, Fcitx5 and XIM have no request to show an
    /// on-screen keyboard: a compositor shows its own for an enabled field.
    fn show_keyboard(&self, _: &Rc<dyn TextStore>) {}
}

/// What the focused store tells the client when the application changes the
/// field.
struct ClientObserver {
    client: Weak<TextInputClient>,
}

impl TextStoreObserver for ClientObserver {
    fn text_changed(&self, _change: TextChange) {
        if let Some(client) = self.client.upgrade() {
            client.resend_state();
        }
    }

    // A composition publication includes this notice, so its surrounding
    // text and caret are resent once even when their numeric offsets match.
    fn selection_changed(&self) {
        if let Some(client) = self.client.upgrade() {
            client.resend_state();
        }
    }

    fn layout_changed(&self) {
        if let Some(client) = self.client.upgrade() {
            client.resend_caret();
        }
    }

    fn status_changed(&self) {
        if let Some(client) = self.client.upgrade() {
            client.restatus();
        }
    }
}
