//! How much text the platform wrote into a presentation's fields.
//!
//! A pull-model platform edits the focused field's [`TextStore`] itself: AppKit's `insertText:`
//! with each character typed, an input method with what it commits. The window is delivered no
//! input for such text, so whoever asks how much was typed into it asks here. [`WrittenText`]
//! wraps the presentation's host, which hands the platform each focused store behind one that adds
//! up what the platform's locks write. The [`TextInputOwner`](super::TextInputOwner) commits a
//! composition the platform left to it through the same store. An edit of the application, and an
//! input event the owner projects, goes to the application's store and is not counted.
//!
//! A composition is text still being chosen: what the platform wrote of it counts once it is
//! committed, by its last form, however many steps led there, whoever commits it, and nothing when
//! it is cancelled. So a lock's writing is followed by its place in the text, and what stands in
//! the composition the lock leaves waits for the next one.
//!
//! A lock's text counts as the lock ends. A field drops a lock's edits when the application edited
//! it, or closed it, from inside the lock: that text is counted and is not in the field.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point};
use flui_foundation::panic::FirstPanic;
use flui_platform::text::autofill::AutofillHost;
use flui_platform::text::store::{
    CommitGate, Composition, CompositionEnd, EditCommand, LockGrant, LockOutcome, LockTiming,
    PointMode, PressTarget, RangeRect, Selection, SelectionUi, StandIn, TextChange, TextStore,
    TextStoreEdit, TextStoreError, TextStoreHost, TextStoreHostError, TextStoreObserver,
    TextStoreRead, TextStoreStatus,
    utf16::{Utf16Offset, Utf16Range, utf16_len},
};

/// How much text a presentation's platform wrote into its fields' stores, in UTF-16 code units.
#[derive(Debug, Clone, Default)]
pub struct WrittenText(Rc<Cell<u64>>);

impl WrittenText {
    /// The code units written so far: never less than an earlier answer.
    #[must_use]
    pub fn so_far(&self) -> u64 {
        self.0.get()
    }

    /// `host`, with what the platform writes through it counted here.
    #[must_use]
    pub fn counting(&self, host: Rc<dyn TextStoreHost>) -> Rc<dyn TextStoreHost> {
        Rc::new(CountingHost {
            inner: host,
            focused: StandIn::default(),
            written: self.clone(),
        })
    }

    fn add(&self, units: u64) {
        self.0.set(self.0.get().saturating_add(units));
    }
}

/// A host that serves each focused store as a [`CountedStore`].
struct CountingHost {
    inner: Rc<dyn TextStoreHost>,
    focused: StandIn<CountedStore>,
    written: WrittenText,
}

impl TextStoreHost for CountingHost {
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        let pair = store.map(|store| {
            let counted = self.focused.of(&store).unwrap_or_else(|| {
                Rc::new(CountedStore {
                    inner: Rc::clone(&store),
                    written: self.written.clone(),
                    composing: Rc::default(),
                })
            });
            (store, counted)
        });
        let served = pair
            .as_ref()
            .map(|(_, counted)| Rc::clone(counted) as Rc<dyn TextStore>);
        let before = self.focused.focus(pair);
        // The host is told whatever the drop of the store let go does.
        let mut failure = FirstPanic::new();
        failure.contain(|| self.inner.focus_store(served));
        failure.contain(|| drop(before));
        failure.resume();
    }

    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        self.inner
            .complete_composition(&self.focused.serving(store))
    }

    /// The presentation's commit counts what the platform wrote of the composition as one of the
    /// platform's own does, in the lock that commits it.
    fn commits_through(&self, store: &Rc<dyn TextStore>) -> Rc<dyn TextStore> {
        self.inner.commits_through(&self.focused.serving(store))
    }

    fn show_keyboard(&self, store: &Rc<dyn TextStore>) {
        self.inner.show_keyboard(&self.focused.serving(store));
    }

    fn selection_ui(&self) -> SelectionUi {
        self.inner.selection_ui()
    }

    /// What the system fills a field with is no typing, and is not counted.
    fn autofill(&self) -> Option<Rc<dyn AutofillHost>> {
        self.inner.autofill()
    }
}

/// A focused store, as the platform is served it.
struct CountedStore {
    inner: Rc<dyn TextStore>,
    written: WrittenText,
    /// What the platform wrote of the composition that stands, by its place in it: written once
    /// the composition ends as text.
    composing: Rc<RefCell<Spans>>,
}

impl TextStore for CountedStore {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        let LockGrant::ReadWrite(body) = grant else {
            return self.inner.request_lock(grant, timing);
        };
        let written = self.written.clone();
        let composing = Rc::clone(&self.composing);
        let counted = LockGrant::read_write(move |session| {
            let composed = session.composition().map(place);
            // One that ended with no lock of the platform's is forgotten: the application edited
            // the field or put an end to it.
            let fresh = composing.borrow().placed_in(composed.as_ref());
            let mut session = CountedSession {
                session,
                composed,
                fresh,
            };
            body(&mut session);
            let left = session.session.composition().map(place);
            let still_composed = session.fresh.within(left.as_ref());
            written.add(session.fresh.units() - still_composed.units());
            composing.replace(still_composed);
        });
        self.inner.request_lock(counted, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }

    fn screen_moved(&self) {
        self.inner.screen_moved();
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn edit_command_enabled(&self, command: EditCommand) -> bool {
        self.inner.edit_command_enabled(command)
    }

    fn perform_edit_command(&self, command: EditCommand) -> bool {
        self.inner.perform_edit_command(command)
    }
}

/// A platform's read-write lock on a counted store.
struct CountedSession<'s> {
    session: &'s mut dyn TextStoreEdit,
    /// Where the composition stands, or stood when an edit of this lock ended it: an input method
    /// may write its result clause by clause.
    composed: Option<Range<usize>>,
    /// Where the text stands that the platform wrote and nothing has counted yet.
    fresh: Spans,
}

impl CountedSession<'_> {
    /// Runs `edit`, which puts `text` in place of `range`, and notes what it wrote once the store
    /// took it. An input method writes the whole composition again for each letter, so what an edit
    /// of the composition kept at either end is not written anew. In a password field, where that
    /// cannot be read, all of it is.
    fn insert(
        &mut self,
        range: Utf16Range,
        text: &str,
        edit: impl FnOnce(&mut dyn TextStoreEdit) -> Result<TextChange, TextStoreError>,
    ) -> Result<TextChange, TextStoreError> {
        let replaced = range.start().get()..range.end().get();
        let inserted = utf16_len(text).get();
        let composed = self.composed.clone();
        let within = composed
            .filter(|composed| composed.start <= replaced.start && replaced.end <= composed.end);
        let (head, tail) = match within {
            // A password field takes the edit and does not say what it held there. The edit says
            // whether the place is one.
            Some(_) => self
                .session
                .text(range)
                .map_or((0, 0), |held| kept(&held, text)),
            None => (0, 0),
        };
        let change = edit(&mut *self.session)?;
        self.composed = match within {
            Some(composed) => Some(composed.start..composed.end - replaced.len() + inserted),
            None => self
                .composed
                .take()
                .and_then(|composed| what_is_left(&composed, &replaced, inserted)),
        };
        self.fresh.replace(
            &(replaced.start + head..replaced.end - tail),
            inserted - head - tail,
        );
        Ok(change)
    }
}

/// How much of `old` the text `new` in its place keeps at its start and at its end: whole
/// characters, in UTF-16 code units.
fn kept(old: &str, new: &str) -> (usize, usize) {
    let common = |(old, new): (char, char)| (old == new).then(|| old.len_utf16());
    let head: usize = old.chars().zip(new.chars()).map_while(common).sum();
    let mut room = utf16_len(old).get().min(utf16_len(new).get()) - head;
    let tail = old
        .chars()
        .rev()
        .zip(new.chars().rev())
        .map_while(common)
        .map_while(|units| {
            room = room.checked_sub(units)?;
            Some(units)
        })
        .sum();
    (head, tail)
}

/// Where the composition at `composed` stands once `inserted` code units took the place of
/// `replaced`, which reaches past it; `None` when nothing of it is left.
fn what_is_left(
    composed: &Range<usize>,
    replaced: &Range<usize>,
    inserted: usize,
) -> Option<Range<usize>> {
    let mut spans = Spans(vec![composed.clone()]);
    spans.replace(replaced, 0);
    let left = spans.0.pop()?;
    let shift = if left.start >= replaced.start {
        inserted
    } else {
        0
    };
    Some(left.start + shift..left.end + shift)
}

/// Stretches of a text, in UTF-16 code units: in order, apart from each other and none empty.
#[derive(Debug, Clone, Default)]
struct Spans(Vec<Range<usize>>);

impl Spans {
    fn units(&self) -> u64 {
        let units = self.0.iter().map(|span| span.len() as u64);
        units.sum()
    }

    /// Follows an edit of the text that puts `inserted` code units, a stretch of these, in place
    /// of `replaced`.
    fn replace(&mut self, replaced: &Range<usize>, inserted: usize) {
        let mut after = Vec::new();
        let mut spans = Vec::with_capacity(self.0.len() + 2);
        for span in self.0.drain(..) {
            spans.push(span.start..span.end.min(replaced.start));
            let rest = span.start.max(replaced.end)..span.end;
            if !rest.is_empty() {
                let moved = |at: usize| at - replaced.len() + inserted;
                after.push(moved(rest.start)..moved(rest.end));
            }
        }
        spans.push(replaced.start..replaced.start + inserted);
        spans.append(&mut after);
        for span in spans.into_iter().filter(|span| !span.is_empty()) {
            match self.0.last_mut() {
                Some(last) if last.end == span.start => last.end = span.end,
                _ => self.0.push(span),
            }
        }
    }

    /// These, held by their place in the composition at `composed`, by their place in the text:
    /// none without one.
    fn placed_in(&self, composed: Option<&Range<usize>>) -> Self {
        let Some(composed) = composed else {
            return Self::default();
        };
        let placed = |span: &Range<usize>| {
            let end = (composed.start + span.end).min(composed.end);
            composed.start + span.start..end
        };
        let spans = self.0.iter().map(placed);
        Self(spans.filter(|span| !span.is_empty()).collect())
    }

    /// What of these stands in the composition at `composed`, by its place in it.
    fn within(&self, composed: Option<&Range<usize>>) -> Self {
        let Some(composed) = composed else {
            return Self::default();
        };
        let held = self.0.iter().filter_map(|span| {
            let held = span.start.max(composed.start)..span.end.min(composed.end);
            (!held.is_empty()).then(|| held.start - composed.start..held.end - composed.start)
        });
        Self(held.collect())
    }
}

/// Where `composition` stands in its text.
fn place(composition: Composition) -> Range<usize> {
    composition.range.start().get()..composition.range.end().get()
}

impl TextStoreRead for CountedSession<'_> {
    fn document_len(&self) -> Utf16Offset {
        self.session.document_len()
    }

    fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
        self.session.text(range)
    }

    fn selection(&self) -> Selection {
        self.session.selection()
    }

    fn composition(&self) -> Option<Composition> {
        self.session.composition()
    }

    fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
        self.session.rect_for_range(range)
    }

    fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
        self.session.document_bounds()
    }

    fn index_at_point(
        &self,
        point: Point<f64>,
        mode: PointMode,
    ) -> Result<Utf16Offset, TextStoreError> {
        self.session.index_at_point(point, mode)
    }

    fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        self.session.visible_bounds()
    }
}

impl TextStoreEdit for CountedSession<'_> {
    fn replace(&mut self, range: Utf16Range, text: &str) -> Result<TextChange, TextStoreError> {
        self.insert(range, text, |session| session.replace(range, text))
    }

    fn insert_at_selection(&mut self, text: &str) -> Result<TextChange, TextStoreError> {
        let range = self.session.selection().range();
        self.insert(range, text, |session| session.insert_at_selection(text))
    }

    fn set_selection(&mut self, selection: Selection) -> Result<(), TextStoreError> {
        self.session.set_selection(selection)
    }

    fn set_composition(&mut self, composition: Option<Composition>) -> Result<(), TextStoreError> {
        self.session.set_composition(composition)?;
        if let Some(composition) = composition {
            self.composed = Some(place(composition));
        }
        Ok(())
    }
}
