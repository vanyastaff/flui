//! The editing value of a field: its text and the placeholders it holds, each with what the
//! application inserted it for (ADR-0452 §9, §10).

use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::num::NonZeroU64;
use std::ops::{Deref, Range};
use std::rc::Rc;

use flui_foundation::panic::Outbox;
use flui_foundation::{AtomicIdMint, IdExhausted, TextEdit};
use flui_platform::text::store::OwnerCalls;
use flui_view::BoxedView;

use super::controller::{TextEditingController, WeakController};

/// The character that stands where a placeholder does.
const MARK: char = '\u{FFFC}';

/// The bytes of [`MARK`].
pub(super) const MARK_LEN: usize = MARK.len_utf8();

static NEXT_PLACEHOLDER: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

// ============================================================================
// Placeholders
// ============================================================================

/// What a placeholder of an [`EditingText`] stands for: the application's data for it, and the
/// child a field shows in its place.
///
/// [`TextEditingController::insert_placeholder`] puts one in a field, and the value holds it from
/// then on: [`EditingPlaceholder::content`] reads it back as its own type, and an undo brings it
/// back with the placeholder. It is dropped once neither a value nor the history of a field can
/// show the placeholder. Its `Drop` may edit the controller that let it go.
///
/// ```
/// use flui_widgets::{
///     PlaceholderContent, PlaceholderHandle, SizedBox, TextEditingController,
/// };
/// # use flui_view::{BoxedView, ViewExt};
///
/// struct Recipient {
///     address: String,
/// }
///
/// impl PlaceholderContent for Recipient {
///     fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
///         SizedBox::new(24.0, 16.0).boxed()
///     }
/// }
///
/// let to = TextEditingController::new();
/// to.insert_placeholder(Recipient { address: "ada@example.com".into() })?;
/// let value = to.value();
/// let addresses: Vec<&str> = value
///     .placeholders()
///     .filter_map(|placeholder| placeholder.content::<Recipient>())
///     .map(|recipient| recipient.address.as_str())
///     .collect();
/// assert_eq!(addresses, ["ada@example.com"]);
/// # Ok::<(), flui_widgets::InsertPlaceholderError>(())
/// ```
pub trait PlaceholderContent: Any {
    /// The child that stands at `placeholder` in a field that shows it.
    ///
    /// It is asked for each time the field builds, with the controller free: what it edits there is
    /// an edit of the application's. The child is kept under the placeholder's id, so its state is
    /// its view's own and outlives the edits around it; an obscured field asks for none.
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView;
}

/// The name of one placeholder, minted with the content it stands for and never given to another.
///
/// It is not a key to data the application keeps: what the placeholder stands for is in the value
/// ([`EditingPlaceholder::content`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderId(NonZeroU64);

/// Whether the field a [`PlaceholderHandle`] is made by takes edits, read from the field itself.
#[derive(Clone)]
pub(super) struct TakesEdits {
    /// False while the field is disabled, and once it is unmounted.
    pub(super) enabled: Rc<Cell<bool>>,
    pub(super) read_only: Rc<Cell<bool>>,
}

impl TakesEdits {
    fn now(&self) -> bool {
        self.enabled.get() && !self.read_only.get()
    }

    fn is_same_field(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.enabled, &other.enabled) && Rc::ptr_eq(&self.read_only, &other.read_only)
    }
}

/// A placeholder as the field that shows it hands it to the child: its id, and the way to take it
/// out of that field's value while the field takes edits. It does not keep the controller alive.
#[derive(Clone)]
pub struct PlaceholderHandle {
    id: PlaceholderId,
    controller: WeakController,
    field: TakesEdits,
    /// What the field answered when it made the handle, so that a view that compares its handle is
    /// built again once the answer is another.
    took_edits: bool,
}

impl PlaceholderHandle {
    fn new(id: PlaceholderId, controller: &TextEditingController, field: &TakesEdits) -> Self {
        Self {
            id,
            controller: controller.downgrade(),
            took_edits: field.now(),
            field: field.clone(),
        }
    }

    /// The placeholder's id.
    #[must_use]
    pub fn id(&self) -> PlaceholderId {
        self.id
    }

    /// Whether the field takes edits now: it is mounted, enabled and not read-only. A child reads
    /// it in [`PlaceholderContent::build`], which the field calls again when the answer changes, to
    /// leave out a remove button that would do nothing.
    #[must_use]
    pub fn takes_edits(&self) -> bool {
        self.field.now()
    }

    /// [`TextEditingController::remove_placeholder`] of the field's controller. False, with the
    /// value as it is, where the field takes no edits ([`takes_edits`](Self::takes_edits)), the
    /// value no longer holds the placeholder or the controller is gone.
    ///
    /// It is an edit of the application's: the controller's listeners hear it, and the field's
    /// `on_changed` does not. An application that takes a placeholder out of a read-only field
    /// itself asks the controller.
    pub fn remove(&self) -> bool {
        self.takes_edits()
            && self
                .controller
                .upgrade()
                .is_some_and(|controller| controller.remove_placeholder(self.id))
    }
}

/// Two are equal when the same field made them for the same placeholder of the same controller's
/// value, and took edits at both times or at neither.
impl PartialEq for PlaceholderHandle {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.took_edits == other.took_edits
            && self.field.is_same_field(&other.field)
            && self.controller.is_same_controller(&other.controller)
    }
}

impl Eq for PlaceholderHandle {}

impl std::fmt::Debug for PlaceholderHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PlaceholderHandle").field(&self.id).finish()
    }
}

/// One placeholder of a value's list.
#[derive(Clone)]
pub(super) struct Placeholder {
    /// The byte offset of its [`MARK`].
    offset: usize,
    id: PlaceholderId,
    content: Rc<dyn PlaceholderContent>,
}

impl Placeholder {
    /// A placeholder that stands for `content`, which is dropped where no id is left.
    pub(super) fn mint(content: impl PlaceholderContent) -> Result<Self, InsertPlaceholderError> {
        Self::mint_from(&NEXT_PLACEHOLDER, content)
    }

    fn mint_from(
        ids: &AtomicIdMint<NonZeroU64>,
        content: impl PlaceholderContent,
    ) -> Result<Self, InsertPlaceholderError> {
        Ok(Self {
            offset: 0,
            id: PlaceholderId(ids.next()?),
            content: Rc::new(content),
        })
    }

    pub(super) fn id(&self) -> PlaceholderId {
        self.id
    }
}

// ============================================================================
// Errors
// ============================================================================

/// A range or an offset that does not lie on the characters of the text it was meant for.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("bytes {}..{} are not on the characters of a text of {len} bytes", range.start, range.end)]
pub struct EditRangeError {
    range: Range<usize>,
    len: usize,
}

/// Why no placeholder was inserted. The value is as it was, and the content is dropped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InsertPlaceholderError {
    /// The offset is outside the text or inside a character.
    #[error(transparent)]
    Offset(#[from] EditRangeError),
    /// The process has no id left to name a placeholder by.
    #[error(transparent)]
    Exhausted(#[from] IdExhausted),
}

// ============================================================================
// EditingText
// ============================================================================

/// A field's text and the placeholders it holds, each with its content.
///
/// The text has one U+FFFC where a placeholder stands, so an offset counts it as one character.
/// A U+FFFC that came with text, pasted or composed, is a character and no placeholder:
/// [`segments`](Self::segments) and [`placeholders`](Self::placeholders) tell the two apart, and a
/// scan of the text does not.
///
/// [`replace`](Self::replace) and [`insert_placeholder`](Self::insert_placeholder) are the only
/// ways to change it. A clone shares the contents, and two values with the same text and the same
/// ids are equal: an id is minted with its content, so the contents are the same ones.
///
/// It has no serialized form. An application that keeps a draft writes what `segments` answers,
/// and builds the value again from it.
#[derive(Clone, Default)]
pub struct EditingText {
    text: String,
    /// Sorted by offset, with no offset and no id twice, each offset that of a [`MARK`].
    placeholders: Vec<Placeholder>,
    /// Lazily materialized shared buffer reused across `Semantics` and `RenderEditable` until the
    /// next edit.
    shared_text: OnceCell<flui_painting::typography::SharedText>,
}

impl EditingText {
    /// The text, with one U+FFFC for each placeholder.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The text as a shared immutable buffer, allocated at most once between edits.
    #[must_use]
    pub(crate) fn shared_text(&self) -> flui_painting::typography::SharedText {
        self.shared_text
            .get_or_init(|| flui_painting::typography::SharedText::from(self.text.as_str()))
            .clone()
    }

    /// Replaces the bytes of `range` with `text`, whatever `text` holds.
    ///
    /// A placeholder outside the range stays. Of the range, only the stretch that `text` changes
    /// is read, and a placeholder of that stretch stays where `text` hands its character back:
    /// the stretch and what replaces it hold as many U+FFFC, and the n-th is what the n-th was.
    /// Where the numbers differ, every placeholder of the stretch goes and each U+FFFC of `text`
    /// is a character. A text that could have changed at more than one place, as one of two
    /// placeholders side by side that is gone, takes out the placeholders of each: the text does
    /// not say which was meant, and a narrower `range` does.
    ///
    /// # Errors
    ///
    /// [`EditRangeError`] where an end of `range` is outside the text or inside a character; the
    /// value is then as it was.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditRangeError> {
        self.checked(&range)?;
        let gone = follow(&mut self.placeholders, &self.text, range.clone(), text);
        self.text.replace_range(range, text);
        self.shared_text.take();
        // The contents are dropped last, once the value is whole without them.
        self.placeholders.drain(gone);
        Ok(())
    }

    /// Writes one U+FFFC at `at` and records `content` for it under a new id.
    ///
    /// # Errors
    ///
    /// [`InsertPlaceholderError`] where `at` is outside the text or inside a character, or no id
    /// is left; the value is then as it was.
    pub fn insert_placeholder(
        &mut self,
        at: usize,
        content: impl PlaceholderContent,
    ) -> Result<PlaceholderId, InsertPlaceholderError> {
        self.checked(&(at..at))?;
        let placeholder = Placeholder::mint(content)?;
        let id = placeholder.id;
        insert(&mut self.placeholders, at, placeholder);
        self.text.insert(at, MARK);
        self.shared_text.take();
        Ok(id)
    }

    /// The placeholder whose character starts at `byte`.
    #[must_use]
    pub fn placeholder_at(&self, byte: usize) -> Option<EditingPlaceholder<'_>> {
        let at = self
            .placeholders
            .binary_search_by_key(&byte, |placeholder| placeholder.offset)
            .ok()?;
        Some(EditingPlaceholder(&self.placeholders[at]))
    }

    /// The placeholder `id` names, where the value holds it.
    #[must_use]
    pub fn placeholder(&self, id: PlaceholderId) -> Option<EditingPlaceholder<'_>> {
        self.placeholders()
            .find(|placeholder| placeholder.id() == id)
    }

    /// The placeholders, in the order of the text.
    pub fn placeholders(&self) -> impl ExactSizeIterator<Item = EditingPlaceholder<'_>> + '_ {
        self.placeholders.iter().map(EditingPlaceholder)
    }

    /// The text cut at each placeholder, with no empty piece of text.
    pub fn segments(&self) -> impl Iterator<Item = EditingSegment<'_>> + '_ {
        let mut placeholders = self.placeholders();
        let mut next = placeholders.next();
        let mut at = 0;
        std::iter::from_fn(move || {
            if let Some(placeholder) = next
                && placeholder.offset() == at
            {
                at += MARK_LEN;
                next = placeholders.next();
                return Some(EditingSegment::Placeholder(placeholder));
            }
            let end = next.map_or(self.text.len(), |placeholder| placeholder.offset());
            let text = &self.text[at..end];
            at = end;
            (!text.is_empty()).then_some(EditingSegment::Text(text))
        })
    }

    /// The text of `range` with each placeholder's character left out. A U+FFFC that is a
    /// character stays.
    ///
    /// # Errors
    ///
    /// [`EditRangeError`] where an end of `range` is outside the text or inside a character.
    pub fn text_without_placeholders(&self, range: Range<usize>) -> Result<String, EditRangeError> {
        self.checked(&range)?;
        let held = &self.placeholders[within(&self.placeholders, &range)];
        let mut text = String::with_capacity(range.len() - held.len() * MARK_LEN);
        let mut at = range.start;
        for placeholder in held {
            text.push_str(&self.text[at..placeholder.offset]);
            at = placeholder.offset + MARK_LEN;
        }
        text.push_str(&self.text[at..range.end]);
        Ok(text)
    }

    /// Whether any of `range` is not a placeholder.
    pub(super) fn holds_text(&self, range: Range<usize>) -> bool {
        within(&self.placeholders, &range).len() * MARK_LEN < range.len()
    }

    fn checked(&self, range: &Range<usize>) -> Result<(), EditRangeError> {
        if self.text.get(range.clone()).is_some() {
            Ok(())
        } else {
            Err(EditRangeError {
                range: range.clone(),
                len: self.text.len(),
            })
        }
    }

    /// The part `range` of this value, a value of its own that shares the contents.
    pub(super) fn part(&self, range: Range<usize>) -> Self {
        let held = &self.placeholders[within(&self.placeholders, &range)];
        Self {
            text: self.text[range.clone()].to_owned(),
            placeholders: rebased(held, |offset| offset - range.start).collect(),
            shared_text: OnceCell::new(),
        }
    }

    /// How many bytes from the start, and how many from the end, this value and `other` hold
    /// alike, the text and the placeholders both. The two may overlap in the shorter value.
    pub(super) fn alike(&self, other: &Self) -> (usize, usize) {
        let mut from_start = common_prefix(self.text.as_bytes(), other.text.as_bytes());
        let mut from_end = common_suffix(self.text.as_bytes(), other.text.as_bytes());
        let pairs = std::iter::zip(&self.placeholders, &other.placeholders);
        let first = pairs.take_while(|(a, b)| a == b).count();
        let pairs = std::iter::zip(
            self.placeholders.iter().rev(),
            other.placeholders.iter().rev(),
        );
        let to_end =
            |value: &Self, placeholder: &Placeholder| value.text.len() - placeholder.offset;
        let last = pairs
            .take_while(|(a, b)| a.id == b.id && to_end(self, a) == to_end(other, b))
            .count();
        for value in [self, other] {
            if let Some(placeholder) = value.placeholders.get(first) {
                from_start = from_start.min(placeholder.offset);
            }
            if let Some(placeholder) = value.placeholders.iter().rev().nth(last) {
                from_end = from_end.min(to_end(value, placeholder) - MARK_LEN);
            }
        }
        (from_start, from_end)
    }

    /// What this value counts for in a bound on memory: its text and its list. What a content
    /// owns is the application's and is not known.
    pub(super) fn bytes(&self) -> usize {
        self.text.len() + self.placeholders.len() * size_of::<Placeholder>()
    }
}

/// The text and the ids where they stand; no content is asked.
impl PartialEq for EditingText {
    fn eq(&self, other: &Self) -> bool {
        self.placeholders == other.placeholders && self.text == other.text
    }
}

impl Eq for EditingText {}

/// The offset and the id: an id names its content.
impl PartialEq for Placeholder {
    fn eq(&self, other: &Self) -> bool {
        (self.offset, self.id) == (other.offset, other.id)
    }
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "shared_text is an internal lazy cache of text"
)]
impl std::fmt::Debug for EditingText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.placeholders.is_empty() {
            return self.text.fmt(f);
        }
        let ids: Vec<PlaceholderId> = self.placeholders.iter().map(Placeholder::id).collect();
        f.debug_struct("EditingText")
            .field("text", &self.text)
            .field("placeholders", &ids)
            .finish()
    }
}

impl From<String> for EditingText {
    fn from(text: String) -> Self {
        Self {
            text,
            placeholders: Vec::new(),
            shared_text: OnceCell::new(),
        }
    }
}

impl From<&str> for EditingText {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// One placeholder of an [`EditingText`].
#[derive(Clone, Copy)]
pub struct EditingPlaceholder<'a>(&'a Placeholder);

impl<'a> EditingPlaceholder<'a> {
    /// The byte offset of its U+FFFC.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.0.offset
    }

    /// Its id.
    #[must_use]
    pub fn id(&self) -> PlaceholderId {
        self.0.id
    }

    /// Its content as the type it was inserted as; `None` where it is another type.
    #[must_use]
    pub fn content<C: PlaceholderContent>(&self) -> Option<&'a C> {
        let content: &dyn Any = &*self.0.content;
        content.downcast_ref::<C>()
    }

    /// The child its content builds for the field of `controller` that `field` answers for. This
    /// is application code, to be run with no borrow of the controller held.
    pub(super) fn build(
        &self,
        controller: &TextEditingController,
        field: &TakesEdits,
    ) -> BoxedView {
        self.0
            .content
            .build(PlaceholderHandle::new(self.0.id, controller, field))
    }
}

impl std::fmt::Debug for EditingPlaceholder<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditingPlaceholder")
            .field("offset", &self.offset())
            .field("id", &self.id())
            .finish()
    }
}

/// One piece of an [`EditingText`], in the order of the text.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a value is text and placeholders: an application that writes one down handles both"
)]
pub enum EditingSegment<'a> {
    /// Text up to the next placeholder.
    Text(&'a str),
    /// A placeholder.
    Placeholder(EditingPlaceholder<'a>),
}

// ============================================================================
// Following a write
// ============================================================================

/// The entries of `placeholders` whose characters lie in `range`.
fn within(placeholders: &[Placeholder], range: &Range<usize>) -> Range<usize> {
    let before = |byte: usize| placeholders.partition_point(|held| held.offset < byte);
    before(range.start)..before(range.end)
}

/// The entries with each offset put through `to`.
fn rebased(
    placeholders: &[Placeholder],
    to: impl Fn(usize) -> usize,
) -> impl Iterator<Item = Placeholder> {
    placeholders.iter().map(move |placeholder| Placeholder {
        offset: to(placeholder.offset),
        ..placeholder.clone()
    })
}

/// Makes room in the list for the mark at `at`, and puts `placeholder` there.
fn insert(placeholders: &mut Vec<Placeholder>, at: usize, placeholder: Placeholder) {
    let index = within(placeholders, &(at..at)).start;
    for later in &mut placeholders[index..] {
        later.offset += MARK_LEN;
    }
    placeholders.insert(
        index,
        Placeholder {
            offset: at,
            ..placeholder
        },
    );
}

/// Moves the entries of `placeholders`, which stand in `old`, to where they stand once `new` has
/// replaced the bytes `range` of it, and answers the entries whose placeholders are gone.
fn follow(
    placeholders: &mut [Placeholder],
    old: &str,
    range: Range<usize>,
    new: &str,
) -> Range<usize> {
    let mut held = within(placeholders, &range);
    let mut gone = held.end..held.end;
    if !held.is_empty() {
        let Some(stretch) = Stretch::between(old, &range, new) else {
            return gone;
        };
        held = within(placeholders, &stretch.at);
        gone = if stretch.hands_back(&mut placeholders[held.clone()], old) {
            held.end..held.end
        } else {
            held.clone()
        };
    }
    for later in &mut placeholders[held.end..] {
        later.offset = later.offset + new.len() - range.len();
    }
    gone
}

/// The part of a write that changes the text.
struct Stretch<'a> {
    /// The bytes of the old text that are replaced.
    at: Range<usize>,
    /// What replaces them.
    with: &'a str,
}

impl<'a> Stretch<'a> {
    /// What `new` changes of the bytes `range` of `old`; `None` where they are the same.
    ///
    /// The longest start the two share is left out, then the longest end. Text that is only taken
    /// out, and out of repeated text, could have been taken out further towards the start as
    /// well: the stretch then runs from the first place to the last, since the text does not say
    /// which of the placeholders there the write meant.
    fn between(old: &'a str, range: &Range<usize>, new: &'a str) -> Option<Self> {
        let edit = TextEdit::between(&old[range.clone()], new)?;
        let at = range.start + edit.removed.start..range.start + edit.removed.end;
        if edit.inserted > 0 {
            let with = &new[edit.removed.start..edit.removed.start + edit.inserted];
            return Some(Self { at, with });
        }
        let old_bytes = old.as_bytes();
        let back = common_suffix(
            &old_bytes[range.start..at.start],
            &old_bytes[range.start..at.end],
        );
        let start = old.ceil_char_boundary(at.start - back);
        Some(Self {
            with: &old[start..at.start],
            at: start..at.end,
        })
    }

    /// Whether the new text has as many U+FFFC as the stretch of the old. If so, `held`, the
    /// placeholders of the stretch, are moved to where their characters stand in it.
    fn hands_back(&self, held: &mut [Placeholder], old: &str) -> bool {
        let old = &old[self.at.clone()];
        if old.matches(MARK).count() != self.with.matches(MARK).count() {
            return false;
        }
        let mut marks = std::iter::zip(old.match_indices(MARK), self.with.match_indices(MARK));
        for placeholder in held {
            let (_, (to, _)) = marks
                .find(|((from, _), _)| self.at.start + from == placeholder.offset)
                .expect("BUG: a placeholder stands at a U+FFFC of its text");
            placeholder.offset = self.at.start + to;
        }
        true
    }
}

/// The bytes compared at once: a whole block is one `memcmp`, so a key in a long text does not
/// walk it byte by byte.
const BLOCK: usize = 4096;

/// How many bytes `a` and `b` start with alike.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let blocks = a
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .zip(b.as_chunks::<BLOCK>().0);
    let same = BLOCK * blocks.take_while(|(a, b)| a == b).count();
    same + std::iter::zip(&a[same..], &b[same..])
        .take_while(|(a, b)| a == b)
        .count()
}

/// How many bytes `a` and `b` end with alike.
fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    let blocks = std::iter::zip(
        a.as_rchunks::<BLOCK>().1.iter().rev(),
        b.as_rchunks::<BLOCK>().1.iter().rev(),
    );
    let same = BLOCK * blocks.take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[..a.len() - same], &b[..b.len() - same]);
    same + std::iter::zip(a.iter().rev(), b.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

// ============================================================================
// EditingSnapshot
// ============================================================================

/// The value of a field as its controller held it: shared, read-only, cheap to clone.
///
/// A clone counts one more holder and copies nothing, so what a key press costs does not multiply
/// by how many read the field's value. An edit copies the value once when another holder keeps
/// the older one, and not at all otherwise.
///
/// `EditingText::from` takes the value out to edit it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditingSnapshot(Rc<EditingText>);

impl Deref for EditingSnapshot {
    type Target = EditingText;

    fn deref(&self) -> &EditingText {
        &self.0
    }
}

impl From<EditingText> for EditingSnapshot {
    fn from(value: EditingText) -> Self {
        Self(Rc::new(value))
    }
}

/// The value itself where nothing else holds it, a copy otherwise.
impl From<EditingSnapshot> for EditingText {
    fn from(snapshot: EditingSnapshot) -> Self {
        Rc::unwrap_or_clone(snapshot.0)
    }
}

/// The writers of a field. Each range is on characters of the text, and a content whose last
/// holder a write lets go is handed to `Orphans`.
impl EditingSnapshot {
    /// Puts `text` in place of the bytes `range`, once `list` has changed the list of
    /// placeholders to match.
    fn edit(
        &mut self,
        range: Range<usize>,
        text: &str,
        list: impl FnOnce(&mut Vec<Placeholder>, &str),
    ) {
        if let Some(value) = Rc::get_mut(&mut self.0) {
            list(&mut value.placeholders, &value.text);
            value.text.replace_range(range, text);
            value.shared_text.take();
            return;
        }
        let old = &*self.0;
        let mut placeholders = old.placeholders.clone();
        list(&mut placeholders, &old.text);
        let mut whole = String::with_capacity(old.text.len() - range.len() + text.len());
        whole.push_str(&old.text[..range.start]);
        whole.push_str(text);
        whole.push_str(&old.text[range.end..]);
        *self = EditingText {
            text: whole,
            placeholders,
            shared_text: OnceCell::new(),
        }
        .into();
    }

    /// [`EditingText::replace`].
    pub(super) fn replace(&mut self, range: Range<usize>, text: &str, orphans: &mut Orphans) {
        self.edit(range.clone(), text, |placeholders, old| {
            let gone = follow(placeholders, old, range, text);
            orphans.take_in(placeholders.drain(gone));
        });
    }

    /// Makes the whole text `text`, a [`replace`](Self::replace) of all of it.
    pub(super) fn replace_all(&mut self, text: String, orphans: &mut Orphans) {
        if self.placeholders.is_empty() {
            *self = EditingText::from(text).into();
        } else {
            self.replace(0..self.text.len(), &text, orphans);
        }
    }

    /// Puts the mark of `placeholder` at the byte `at`.
    pub(super) fn insert(&mut self, at: usize, placeholder: Placeholder) {
        self.edit(at..at, MARK.encode_utf8(&mut [0; MARK_LEN]), |list, _| {
            insert(list, at, placeholder);
        });
    }

    /// Puts what `rewrite` makes of it in place of each stretch of `range` between two
    /// placeholders. The placeholders stay, each between the stretches it stood between.
    pub(super) fn rewrite(
        &mut self,
        range: Range<usize>,
        rewrite: impl for<'t> Fn(&'t str) -> Cow<'t, str>,
    ) {
        let held = within(&self.placeholders, &range);
        let mut text = String::with_capacity(range.len());
        let mut offsets = Vec::with_capacity(held.len());
        let mut from = range.start;
        for placeholder in &self.placeholders[held.clone()] {
            text.push_str(&rewrite(&self.text[from..placeholder.offset]));
            offsets.push(range.start + text.len());
            text.push(MARK);
            from = placeholder.offset + MARK_LEN;
        }
        text.push_str(&rewrite(&self.text[from..range.end]));
        self.edit(range.clone(), &text, |placeholders, _| {
            for (placeholder, offset) in placeholders[held.clone()].iter_mut().zip(offsets) {
                placeholder.offset = offset;
            }
            for later in &mut placeholders[held.end..] {
                later.offset = later.offset + text.len() - range.len();
            }
        });
    }

    /// Puts `part`, which a step of the history took out of this value, where `range` stands,
    /// its placeholders with their ids.
    pub(super) fn put_back(
        &mut self,
        range: Range<usize>,
        part: &EditingText,
        orphans: &mut Orphans,
    ) {
        self.edit(range.clone(), &part.text, |placeholders, _| {
            let held = within(placeholders, &range);
            for later in &mut placeholders[held.end..] {
                later.offset = later.offset + part.text.len() - range.len();
            }
            let restored = rebased(&part.placeholders, |offset| range.start + offset);
            orphans.take_in(placeholders.splice(held, restored));
        });
    }

    /// Puts `text` where `range` stands in a copy that is text alone: a platform session reads no
    /// more of it, and [`Self::rewritten`] settles the placeholders when the session ends.
    pub(super) fn replace_text(&mut self, range: Range<usize>, text: &str) {
        self.edit(range, text, |placeholders, _| placeholders.clear());
    }

    /// This value once each of `writes`, in the order of the text, replaced its first range of
    /// this text with its second range of `written`; `written` is the text all of them left.
    pub(super) fn rewritten(
        &self,
        written: Self,
        writes: impl DoubleEndedIterator<Item = (Range<usize>, Range<usize>)>,
    ) -> Self {
        if self.placeholders.is_empty() {
            return written;
        }
        let mut placeholders = self.placeholders.clone();
        // The last first, so the offsets before it are still the ones of this text.
        for (range, by) in writes.rev() {
            let gone = follow(&mut placeholders, &self.text, range, &written.text[by]);
            placeholders.drain(gone);
        }
        let written_value = EditingText::from(written);
        EditingText {
            text: written_value.text,
            placeholders,
            shared_text: written_value.shared_text,
        }
        .into()
    }

    /// The value with `composing`, a byte range and the text it stands for, replaced by the
    /// latter; the same value, shared, without a composition.
    pub(super) fn committed(&self, composing: Option<(Range<usize>, &str)>) -> Self {
        let mut value = self.clone();
        if let Some((range, origin)) = composing {
            value.replace(range, origin, &mut Orphans::default());
        }
        value
    }

    /// Whether both hold the same characters, whatever placeholders stand at their U+FFFC.
    pub(super) fn reads_as(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.as_str() == other.as_str()
    }

    /// The text with no placeholder, each U+FFFC a character; the same value, shared, where it
    /// holds none.
    pub(super) fn text_alone(&self) -> Self {
        if self.placeholders.is_empty() {
            return self.clone();
        }
        let shared_text = OnceCell::new();
        if let Some(cached) = self.shared_text.get() {
            let _ = shared_text.set(cached.clone());
        }
        EditingText {
            text: self.as_str().to_owned(),
            placeholders: Vec::new(),
            shared_text,
        }
        .into()
    }
}

// ============================================================================
// Orphans
// ============================================================================

/// The contents whose last holder let them go under a borrow of the controller or of the store.
///
/// A content's `Drop` is application code. What replaces a value, or drops a step of the history,
/// hands it here and drops this once the borrow has ended and the new state stands.
#[derive(Default)]
pub(super) struct Orphans(Vec<Rc<dyn PlaceholderContent>>);

impl Orphans {
    /// Lets `snapshot` go, and keeps the contents nothing else holds.
    pub(super) fn let_go(&mut self, snapshot: EditingSnapshot) {
        if let Some(value) = Rc::into_inner(snapshot.0) {
            self.take_apart(value);
        }
    }

    /// Takes over what `other` keeps.
    pub(super) fn append(&mut self, mut other: Self) {
        self.0.append(&mut other.0);
    }

    /// [`Self::let_go`] for a value that is not shared.
    pub(super) fn take_apart(&mut self, value: EditingText) {
        self.take_in(value.placeholders.into_iter());
    }

    fn take_in(&mut self, placeholders: impl Iterator<Item = Placeholder>) {
        self.0.extend(
            placeholders
                .map(|placeholder| placeholder.content)
                .filter(|content| Rc::strong_count(content) == 1),
        );
    }

    /// Drops each content once the state `outbox` belongs to is released.
    pub(super) fn release(&mut self, outbox: &mut Outbox) {
        for content in self.0.drain(..) {
            outbox.release(content);
        }
    }

    /// Drops each content inside `calls`.
    pub(super) fn retire(self, calls: &mut OwnerCalls) {
        for content in self.0 {
            calls.retire(content);
        }
    }

    /// Lets `snapshot` go inside `calls`, a panic of one content's `Drop` contained from the
    /// next.
    pub(super) fn retire_value(snapshot: EditingSnapshot, calls: &mut OwnerCalls) {
        let mut orphans = Self::default();
        orphans.let_go(snapshot);
        orphans.retire(calls);
    }
}

#[cfg(test)]
mod tests;
