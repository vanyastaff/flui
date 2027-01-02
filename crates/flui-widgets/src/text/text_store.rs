//! [`EditableTextStore`]: a mounted [`EditableText`](super::EditableText)
//! as the text store an input method pulls from (ADR-0090).
//!
//! The store is built over the field's existing state — the
//! [`TextEditingController`] and the laid-out `RenderEditable` — until the
//! editing state over the Parley layout that ADR-0090 names replaces them behind the same trait.
//! The controller's UTF-8 offsets are converted at this boundary with
//! `flui_platform::text::store::utf16`, and nowhere else.
//!
//! # Sessions
//!
//! A read session answers from a snapshot of the controller taken when the
//! lock opens. A read-write session edits a working copy of that snapshot's
//! text and writes the value back to the controller once, when the session
//! ends: the field sees a platform session as one change, whatever it did
//! inside. The placeholders of the value follow the places the session wrote
//! (`ReplacedRanges`), edits that touch read as one, so a session that deletes a
//! placeholder's character and brings it back keeps the placeholder.
//! The write is dropped if the application changed the controller since the
//! snapshot (its generation moved), so an application edit is never
//! overwritten by a session that did not see it.
//!
//! # The owner
//!
//! The session's one listener notification and at most one `on_changed`
//! call are owed, not made, inside the grant: they run in `settle`, which the
//! arbiter calls once the lock is released and before the next grant, so
//! owner code may request a lock or edit the field (ADR-0142 item 2).
//! `on_changed` runs only when the committed value, the value without the
//! composition, changed, and receives its text.
//!
//! # What reaches the observer
//!
//! Only changes the platform did not make: an edit through the controller
//! (typing, a paste, `set_text`, a swapped controller) is diffed against the
//! text and selection the store last reported and sent as one
//! `TextChange`, and a moved caret rect as `layout_changed`. A key edit is
//! reported at once; any other app edit at the next frame or lock request
//! (see [`EditableTextStore::controller_changed`]). A platform session's own
//! write-back updates that record, so it is never echoed. No notification is
//! sent while a lock is held: a change made then is reported when the lock
//! is released.
//!
//! # Geometry
//!
//! Rects and points are in window-root logical pixels, mapped through the
//! editable's committed transform. A query made while the laid-out text is
//! not the text the session sees (an edit earlier in the same session, or an
//! app edit not yet laid out) is [`TextStoreError::NoLayout`], TSF's
//! `TS_E_NOLAYOUT`. An obscured field answers through the mask: one mask
//! character per source grapheme cluster.

use flui_foundation::panic::catch;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::panic::resume_unwind;
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point};
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::{HitTestResult, PressProbe};
use flui_interaction::text_input::TextInputHandle;
use flui_interaction::text_input::{CompositionLedger, EditGeneration, LockArbiter};
use flui_objects::{FieldLines, RenderEditable, SubtreeAnchor};
use flui_painting::text_boundaries::graphemes;
use flui_painting::typography::{TextAffinity, TextPosition};
use flui_platform::text::store::{
    CommitGate, Composition, EditCommand, LockGrant, LockOutcome, LockTiming, OwnerCalls,
    PointMode, PressTarget, RangeRect, Selection, TextChange, TextInputOptions, TextStore,
    TextStoreChange, TextStoreEdit, TextStoreError, TextStoreObserver, TextStoreRead,
    TextStoreStatus, utf16,
    utf16::{Utf16Offset, Utf16Range},
};
use flui_rendering::pipeline::PipelineCell;

use super::controller::{
    self, ComposingState, SessionWrite, TextEditingController, WeakController,
};
use super::editable_text::{
    EditObserver, FieldCommands, TextChanged, admitted, bounds_from_rect, obscure,
};
use super::editing_text::{EditingSnapshot, Orphans};
use super::placeholder_press::PlaceholderPress;
use super::replaced::{Beside, ReplacedRanges};

/// The committed `RenderEditable` under `inner_anchor` and its transform to
/// the render root, handed to `f`; `None` when the field is not mounted or
/// laid out, or the pipeline is busy.
///
/// `try_with_layout`: a platform query or a pointer event can arrive
/// while a frame phase holds the pipeline, and "the tree is busy" is a real
/// answer there, not a panic.
pub(super) fn with_editable_global<R>(
    owner: &PipelineCell,
    inner_anchor: &SubtreeAnchor,
    f: impl FnOnce(&RenderEditable, &Matrix4) -> Option<R>,
) -> Option<R> {
    let anchor_id = inner_anchor.get()?;
    owner
        .try_with_layout(|owner| {
            let root_id = owner.root_id()?;
            let tree = owner.render_tree();
            let editable_id = *tree.children(anchor_id).first()?;
            let editable = tree
                .get(editable_id)?
                .as_box()?
                .render_object()
                .downcast_ref::<RenderEditable>()?; // the field reaches the one concrete render object type it mounts under `inner_anchor`, through the storage layer's `&dyn RenderObject<BoxProtocol>` erasure.
            let to_root = owner.transform_to(editable_id, root_id)?;
            f(editable, &to_root)
        })
        .flatten()
}

/// The field's document as one session sees it: the controller's fields,
/// whose value holds the placeholders of the text, in UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Doc {
    text: EditingSnapshot,
    anchor: usize,
    caret: usize,
    composing: Option<(Range<usize>, bool)>,
    /// What the composition stands for in the committed text; empty
    /// without one.
    origin: String,
}

/// A document as the platform holds it: characters, and no placeholder.
///
/// The store keeps what it told the platform for as long as the field is mounted, and reports
/// nothing while no input method is attached, so a value kept here would keep the contents of
/// placeholders the field can no longer show.
#[derive(Clone, Debug)]
struct PlatformText(Doc);

impl PlatformText {
    fn of(doc: &Doc) -> Self {
        Self(Doc {
            text: doc.text.text_alone(),
            ..doc.clone()
        })
    }
}

enum Publication {
    Idle,
    Snapshot(PlatformText),
    Settling,
}

impl Doc {
    fn from_controller(controller: &TextEditingController) -> (Self, EditGeneration) {
        controller.with_inner(|inner| {
            (
                Self {
                    text: inner.text.clone(),
                    anchor: inner.selection.anchor,
                    caret: inner.selection.caret,
                    composing: inner
                        .composing
                        .as_ref()
                        .map(|state| (state.range.clone(), state.caret_hidden)),
                    origin: inner
                        .composing
                        .as_ref()
                        .map_or_default(|state| state.origin.clone()),
                },
                inner.generation,
            )
        })
    }

    /// The text with the composing range replaced by its origin.
    fn committed(&self) -> EditingSnapshot {
        self.text.committed(
            self.composing
                .as_ref()
                .map(|(range, _)| (range.clone(), self.origin.as_str())),
        )
    }

    /// A ledger for a session opening on this document.
    fn ledger(&self) -> CompositionLedger {
        CompositionLedger::open(
            self.text.as_str(),
            self.composing
                .as_ref()
                .map(|(range, _)| (range.clone(), self.origin.clone())),
        )
    }

    /// Takes the line breaks a session wrote as a field of `lines` takes them
    /// from any other outside source ([`admitted`]). `replaced_ranges` holds what it
    /// wrote, and what is left of it after; every other break is the application's own and stays.
    fn admit_breaks(
        &mut self,
        lines: FieldLines,
        replaced_ranges: &mut ReplacedRanges,
        since: &mut ReplacedRanges,
    ) {
        // The last first, so the places before it are still the ones the session wrote at.
        let written: Vec<_> = replaced_ranges.written().rev().collect();
        for range in written {
            let written = &self.text.as_str()[range.clone()];
            let Cow::Owned(kept) = admitted(written, lines) else {
                continue;
            };
            let moved = |offset: usize| {
                if offset <= range.start {
                    offset
                } else if offset >= range.end {
                    offset - (range.len() - kept.len())
                } else {
                    range.start + admitted(&written[..offset - range.start], lines).len()
                }
            };
            let (anchor, caret) = (moved(self.anchor), moved(self.caret));
            if let Some((composed, _)) = &mut self.composing {
                *composed = moved(composed.start)..moved(composed.end);
            }
            (self.anchor, self.caret) = (anchor, caret);
            since.record(&range, kept.len());
            replaced_ranges.record(&range, kept.len());
            // A replace of all that was written could take out a placeholder between two breaks.
            self.text.rewrite(range, |text| admitted(text, lines));
        }
    }

    fn units(&self, byte: usize) -> Utf16Offset {
        utf16::utf16_offset(self.text.as_str(), byte)
            .unwrap_or_else(|_| utf16::utf16_len(self.text.as_str()))
    }

    fn byte(&self, offset: Utf16Offset) -> Result<usize, TextStoreError> {
        Ok(utf16::byte_offset(self.text.as_str(), offset)?)
    }

    fn selection(&self) -> Selection {
        Selection {
            anchor: self.units(self.anchor),
            active: self.units(self.caret),
        }
    }

    fn composition(&self) -> Option<Composition> {
        self.composing
            .as_ref()
            .map(|(range, hides_caret)| Composition {
                range: Utf16Range::try_new(self.units(range.start), self.units(range.end))
                    .expect("BUG: a composing range is ordered"),
                hides_caret: *hides_caret,
            })
    }

    /// Replaces `range` with `text` and notes the place in `replaced_ranges`. The
    /// copy written to is text alone; [`ReplacedRanges::apply`] settles its
    /// placeholders when the lock is released.
    fn replace(
        &mut self,
        range: Utf16Range,
        text: &str,
        replaced_ranges: &mut ReplacedRanges,
    ) -> Result<TextChange, TextStoreError> {
        let bytes = utf16::byte_range(self.text.as_str(), range)?;
        self.text.replace_text(bytes.clone(), text);
        replaced_ranges.record(&bytes, text.len());
        let end = bytes.start + text.len();
        self.anchor = end;
        self.caret = end;
        self.composing = self.composing.take().and_then(|(composed, hides_caret)| {
            if bytes.end <= composed.start {
                let shift = |offset: usize| offset + text.len() - bytes.len();
                Some((shift(composed.start)..shift(composed.end), hides_caret))
            } else if bytes.start >= composed.end {
                Some((composed, hides_caret))
            } else {
                None
            }
        });
        Ok(TextChange {
            start: range.start(),
            old_end: range.end(),
            new_end: Utf16Offset::new(range.start().get() + utf16::utf16_len(text).get()),
        })
    }
}

/// A mounted field's text store. Built in `EditableTextState::init_state`
/// and attached through the presentation's `TextInputHandle` while the field
/// is focused.
pub(super) struct EditableTextStore {
    controller: Rc<RefCell<TextEditingController>>,
    arbiter: LockArbiter,
    observer: RefCell<Option<Rc<dyn TextStoreObserver>>>,
    /// The text and selection last reported to the observer (or written by a
    /// platform session), which app-side edits are diffed against.
    reported: RefCell<PlatformText>,
    /// A frozen view while one observer publishes an application change.
    publication: RefCell<Publication>,
    /// `false` once the field is disposed: every lock is then refused.
    alive: Cell<bool>,
    /// A layout or status change the observer has not heard of yet, because
    /// it happened while the store could not notify.
    layout_dirty: Cell<bool>,
    /// A move of the field's visible box the observer has not heard of yet.
    field_moved_dirty: Cell<bool>,
    /// The store answered `NoLayout` to a read and the observer has not been
    /// told that layout now exists (TSF's `OnLayoutChange` owes one).
    layout_owed: Cell<bool>,
    /// The controller and revision the app-side diff last ran against. Held
    /// weakly: a field handed another controller while nothing may be reported
    /// does not keep the one it had, nor what its value holds.
    diffed: RefCell<Option<(WeakController, u64)>>,
    status_dirty: Cell<bool>,
    /// What writing sessions left, those written back with what they owe the
    /// controller's listeners and
    /// `on_changed`, in commit order: delivered in [`Self::settle`], once
    /// the lock is released.
    owed: RefCell<Vec<PendingSessionWork>>,
    /// The contents a session was the last to hold: their `Drop` is application
    /// code, so it runs in [`Self::settle`] too, after the owner heard.
    orphans: RefCell<Orphans>,
    /// The presentation's text input, whose closing detaches the store.
    /// Whether commits are allowed is the gate it installs on attach, which
    /// the arbiter reads; with no presentation IME the arbiter's own gate
    /// stays open.
    handle: Option<TextInputHandle>,
    pipeline: Option<PipelineCell>,
    inner_anchor: SubtreeAnchor,
    /// Asks the window's pointer targets whether they would take a press
    /// ([`Self::press_target_at`]); set by the field's render view, `None`
    /// before it is mounted or in a window without an interaction lane.
    press_probe: Rc<RefCell<Option<PressProbe>>>,
    obscure: Rc<Cell<bool>>,
    lines: Rc<Cell<FieldLines>>,
    text_input: Rc<Cell<TextInputOptions>>,
    obscuring_character: Rc<Cell<char>>,
    edits: EditObserver,
    /// What a platform's edit menu asks of the field. `None` only inside
    /// `Drop`, which retires it: it holds the controller and `on_changed`
    /// too.
    commands: Option<FieldCommands>,
}

impl Drop for EditableTextStore {
    /// The observer, `on_changed`, the controller and what a session not yet
    /// settled owes (when the store outlives its field, it may be their last
    /// owner) are other code:
    /// retired inside a scope, each under containment, after a failure or
    /// during an unwind too (ADR-0281). The arbiter retires its queued grants
    /// the same way. A failure is not raised while the thread already unwinds.
    fn drop(&mut self) {
        // The commands' copies of the controller and `on_changed` go first,
        // so the store's own are the last ones retired below.
        let commands = self.commands.take();
        let observer = self.observer.get_mut().take();
        let controller = std::mem::replace(
            &mut self.controller,
            Rc::new(RefCell::new(TextEditingController::new())),
        );
        let owed = std::mem::take(self.owed.get_mut());
        let orphans = std::mem::take(self.orphans.get_mut());
        let mut calls = OwnerCalls::new();
        calls.retire(commands);
        calls.retire(observer);
        for PendingSessionWork {
            controller,
            written_session,
        } in owed
        {
            calls.retire(controller);
            if let Some(WrittenSession { change }) = written_session {
                calls.retire(change);
            }
        }
        orphans.retire(&mut calls);
        self.edits.retire(&mut calls);
        calls.retire(controller);
        if !std::thread::panicking() {
            calls.resume();
        }
    }
}

/// The pieces of the mounted field a store reads.
pub(super) struct FieldParts {
    pub(super) controller: Rc<RefCell<TextEditingController>>,
    pub(super) handle: Option<TextInputHandle>,
    pub(super) pipeline: Option<PipelineCell>,
    pub(super) inner_anchor: SubtreeAnchor,
    pub(super) press_probe: Rc<RefCell<Option<PressProbe>>>,
    pub(super) obscure: Rc<Cell<bool>>,
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) text_input: Rc<Cell<TextInputOptions>>,
    pub(super) obscuring_character: Rc<Cell<char>>,
    pub(super) edits: EditObserver,
    pub(super) commands: FieldCommands,
}

impl EditableTextStore {
    pub(super) fn new(parts: FieldParts) -> Rc<Self> {
        let reported = PlatformText::of(&Doc::from_controller(&parts.controller.borrow()).0);
        Rc::new(Self {
            controller: parts.controller,
            arbiter: LockArbiter::new(),
            observer: RefCell::new(None),
            reported: RefCell::new(reported),
            publication: RefCell::new(Publication::Idle),
            alive: Cell::new(true),
            layout_dirty: Cell::new(false),
            field_moved_dirty: Cell::new(false),
            layout_owed: Cell::new(false),
            diffed: RefCell::new(None),
            status_dirty: Cell::new(false),
            owed: RefCell::new(Vec::new()),
            orphans: RefCell::default(),
            handle: parts.handle,
            pipeline: parts.pipeline,
            inner_anchor: parts.inner_anchor,
            press_probe: parts.press_probe,
            obscure: parts.obscure,
            lines: parts.lines,
            text_input: parts.text_input,
            obscuring_character: parts.obscuring_character,
            edits: parts.edits,
            commands: Some(parts.commands),
        })
    }

    /// The controller may have changed. Report whatever the platform did not
    /// do itself, unless a lock is held — then it is reported on release.
    ///
    /// Called where the field can reach the store on the owner thread: after
    /// a key edit, on a controller swap, before and after every lock, and
    /// once per frame from the cursor-area loop. Controller listeners may
    /// run inside another edit or presentation phase; edits made elsewhere
    /// (`set_text`, a paste) are published at the next owner anchor instead.
    pub(super) fn controller_changed(&self) {
        let controller = self.controller.borrow().clone();
        let (held, revision) = (controller.downgrade(), controller.revision());
        let unchanged = self
            .diffed
            .borrow()
            .as_ref()
            .is_some_and(|(seen, at)| seen.is_same_controller(&held) && *at == revision);
        // A change that could not be reported now (a lock is held) leaves
        // the revision unseen, so the next call tries again.
        if unchanged || !self.may_notify() {
            return;
        }
        *self.diffed.borrow_mut() = Some((held, revision));
        let mut calls = OwnerCalls::new();
        self.report_app_changes(&mut calls);
        calls.resume();
    }

    /// Tell the observer that layout exists, if a read answered `NoLayout`
    /// and the layout has since caught up with the document, whether or not
    /// the caret rect moved: an input method that was refused a rect asks
    /// again only when told.
    pub(super) fn settle_owed_layout(&self) {
        if !self.layout_owed.get() {
            return;
        }
        let doc = self.read_doc();
        if self.viewport().is_ok() && self.with_layout(&doc, |_, _| Ok(())).is_ok() {
            self.layout_owed.set(false);
            self.layout_changed();
        }
    }

    /// The field's caret or composition rect moved. Reported now if the
    /// store may notify, otherwise at the next point it may.
    pub(super) fn layout_changed(&self) {
        self.layout_dirty.set(true);
        self.flush_now();
    }

    /// What the field is changed (obscured, of one line or of many, what it
    /// asks of the input method), so `status()` did.
    pub(super) fn status_changed(&self) {
        self.status_dirty.set(true);
        self.flush_now();
    }

    /// [`Self::flush_notifications`] in a scope of its own, whose first
    /// failure is resumed.
    fn flush_now(&self) {
        let mut calls = OwnerCalls::new();
        self.flush_notifications(&mut calls);
        if matches!(*self.publication.borrow(), Publication::Idle) {
            calls.run(|| {
                self.arbiter
                    .run_deferred(&mut |grant| self.open(grant), &mut |calls| {
                        self.settle(calls);
                    })
            });
        }
        calls.resume();
    }

    /// Whether the observer may hear from the store now: no lock is held and
    /// commits are allowed, so a sink that answers a notification with a
    /// synchronous lock request (TSF's do) is granted it.
    fn may_notify(&self) -> bool {
        matches!(*self.publication.borrow(), Publication::Idle)
            && !self.arbiter.is_locked()
            && self.may_commit().unwrap_or(false)
    }

    /// Send every notification that waited for [`Self::may_notify`], inside
    /// `calls`: each is sent though an earlier one panicked.
    fn flush_notifications(&self, calls: &mut OwnerCalls) {
        if !self.may_notify() {
            return;
        }
        self.report_app_changes(calls);
        if self.status_dirty.replace(false) {
            self.notify(calls, |observer| observer.status_changed());
        }
        if self.layout_dirty.replace(false) {
            self.notify(calls, |observer| observer.layout_changed());
        }
        if self.field_moved_dirty.replace(false) {
            self.notify(calls, |observer| observer.field_moved());
        }
    }

    /// The field's visible box moved in the window (a scroll, a transform,
    /// an ancestor's clip): reported now if the store may notify, otherwise
    /// at the next point it may. A caret move alone is [`Self::layout_changed`].
    pub(super) fn field_moved(&self) {
        self.field_moved_dirty.set(true);
        self.flush_now();
    }

    /// The field is gone: refuse every later lock and drop queued ones
    /// unrun, so a deferred edit never lands in a buffer that is no longer
    /// this field's.
    pub(super) fn detach(&self) {
        self.alive.set(false);
        let observer = self.observer.borrow_mut().take();
        let mut calls = OwnerCalls::new();
        calls.run(|| self.arbiter.clear());
        calls.retire(observer);
        calls.resume();
    }

    /// Run queued grants before a key edit, so a key typed after an IME
    /// commit that is still queued lands after it. Inside a frame
    /// transaction the grants cannot run and the key goes first.
    pub(super) fn run_deferred_before_app_edit(&self) {
        let _ran = self.run_deferred_grants();
    }

    /// Whether the gate the presentation installed on attach is open; an
    /// error once the field or its presentation is gone.
    fn may_commit(&self) -> Result<bool, TextStoreError> {
        if !self.alive.get() {
            return Err(TextStoreError::Detached);
        }
        if let Some(handle) = &self.handle {
            handle
                .ensure_serving()
                .map_err(|_| TextStoreError::Detached)?;
        }
        Ok(self.arbiter.may_commit())
    }

    /// Tell the observer, inside `calls`.
    fn notify(&self, calls: &mut OwnerCalls, call: impl FnOnce(&dyn TextStoreObserver)) {
        let observer = self.observer.borrow().clone();
        if let Some(observer) = observer {
            calls.run(|| call(&*observer));
            // An observer that replaced or cleared itself left this clone
            // its last owner.
            calls.retire(observer);
        }
    }

    fn read_doc(&self) -> Doc {
        self.snapshot().1
    }

    /// The controller, its document and its generation, read in one
    /// critical section.
    fn snapshot(&self) -> (TextEditingController, Doc, EditGeneration) {
        let controller = self.controller.borrow().clone();
        let (doc, generation) = Doc::from_controller(&controller);
        (controller, doc, generation)
    }

    /// What a platform reads of the field from now on.
    fn publish_as(&self, publication: Publication) {
        *self.publication.borrow_mut() = publication;
    }

    /// Diff the controller against what was last reported and tell the
    /// observer.
    fn report_app_changes(&self, calls: &mut OwnerCalls) {
        let now = self.read_doc();
        let (changed, moved, composition_changed) = {
            let PlatformText(old) = &*self.reported.borrow();
            // The platform's document holds the characters: another placeholder at
            // the same character is no change of it.
            let changed = !old.text.reads_as(&now.text);
            let moved = changed || (old.anchor, old.caret) != (now.anchor, now.caret);
            let composition_changed = old.composing != now.composing || old.origin != now.origin;
            (changed, moved, composition_changed)
        };
        let platform_text = (moved || composition_changed).then(|| PlatformText::of(&now));
        // The value goes before the observer hears: application code that clears the field then
        // would leave this the last to hold its contents, to drop outside `calls`.
        Orphans::retire_value(now.text, calls);
        let Some(now) = platform_text else {
            return;
        };
        let observer = self.observer.borrow().clone();
        if let Some(observer) = &observer {
            let old = self.reported.borrow().clone();
            let change = if changed {
                TextStoreChange::Text(TextChange::between(
                    old.0.text.as_str(),
                    now.0.text.as_str(),
                ))
            } else if composition_changed {
                TextStoreChange::Composition
            } else {
                TextStoreChange::Selection
            };
            self.publish_as(Publication::Snapshot(old));
            let mut published = false;
            let mut publish = |calls: &mut OwnerCalls| {
                if published {
                    return;
                }
                published = true;
                *self.reported.borrow_mut() = now.clone();
                self.publish_as(Publication::Snapshot(now.clone()));
                if let TextStoreChange::Text(change) = change {
                    calls.run(|| observer.text_changed(change));
                }
                if matches!(change, TextStoreChange::Composition) {
                    calls.run(|| observer.composition_changed());
                }
                calls.run(|| observer.selection_changed());
                // App edits made by either notification precede platform
                // writes queued by them. Publish those edits before a
                // write can update the reported snapshot and hide them.
                self.publish_as(Publication::Idle);
                if self.arbiter.pending() > 0 && self.may_notify() {
                    self.report_app_changes(calls);
                }
                self.publish_as(Publication::Settling);
                self.arbiter.run_deferred_contained(
                    calls,
                    &mut |calls| {
                        *self.publication.borrow_mut() = Publication::Idle;
                        let prepared = catch(|| self.flush_notifications(calls));
                        *self.publication.borrow_mut() = Publication::Settling;
                        if let Err(payload) = prepared {
                            calls.keep(payload.into_payload());
                        }
                    },
                    &mut |grant| self.open(grant),
                    &mut |calls| {
                        self.settle(calls);
                    },
                );
            };
            let result = catch(|| {
                observer.publish_change(change, &mut publish, calls);
            });
            if let Err(payload) = result {
                calls.keep(payload.into_payload());
            }
            publish(calls);
            self.publish_as(Publication::Idle);
        } else {
            *self.reported.borrow_mut() = now;
        }
        calls.run(|| drop(observer));
    }

    fn open(&self, grant: LockGrant) {
        match grant {
            LockGrant::Read(body) => {
                let doc = match &*self.publication.borrow() {
                    Publication::Snapshot(PlatformText(doc)) => doc.clone(),
                    Publication::Idle | Publication::Settling => self.read_doc(),
                };
                let ledger = doc.ledger();
                let session = Session {
                    store: self,
                    doc,
                    ledger,
                    replaced_ranges: ReplacedRanges::default(),
                    since: ReplacedRanges::default(),
                };
                body(&session);
                self.orphans.borrow_mut().let_go(session.doc.text);
            }
            LockGrant::ReadWrite(body) => {
                let (controller, original, generation) = self.snapshot();
                let since = controller.with_inner(|inner| inner.since.clone());
                let mut session = Session {
                    store: self,
                    doc: original.clone(),
                    ledger: original.ledger(),
                    replaced_ranges: ReplacedRanges::default(),
                    since,
                };
                body(&mut session);
                let Session {
                    mut doc,
                    ledger,
                    mut replaced_ranges,
                    since,
                    ..
                } = session;
                doc.origin = ledger.origin(doc.text.as_str()).unwrap_or_default();
                doc.text = replaced_ranges.apply(&original.text, doc.text);
                let written_session = self.write_back(
                    &controller,
                    generation,
                    doc,
                    since,
                    &mut replaced_ranges,
                    &original,
                );
                // Every content the session held is one of `original`'s, so this is where its
                // last holder can let go, also of a session that is dropped.
                self.orphans.borrow_mut().let_go(original.text);
                self.owed.borrow_mut().push(PendingSessionWork {
                    controller,
                    written_session,
                });
            }
        }
    }

    /// Apply a platform session's result to the controller in one write,
    /// unless the application changed the field since the session opened at
    /// `generation`: then its edit stays, the session is dropped, and the
    /// platform hears of the edit once the lock is released (ADR-0142
    /// item 3). A controller whose edit count ran out drops every session.
    ///
    /// `replaced_ranges` is what the session wrote, of which the field may not take the line
    /// breaks.
    ///
    /// The listeners and `on_changed` are owed, not called: they run in
    /// [`Self::settle`], after the lock is released. `None` for a session that changed nothing or
    /// is dropped.
    fn write_back(
        &self,
        controller: &TextEditingController,
        generation: EditGeneration,
        mut doc: Doc,
        mut since: ReplacedRanges,
        replaced_ranges: &mut ReplacedRanges,
        original: &Doc,
    ) -> Option<WrittenSession> {
        // A grant that unmounted the field (its owner code detached the
        // store) is dropped: a detached store writes nothing.
        if !self.alive.get() || !self.controller.borrow().is_same_controller(controller) {
            return None;
        }
        // A break written over a break of the field leaves the document as it was, and may still go.
        let as_it_was = doc == *original;
        let breaks = |range: Range<usize>| doc.text.as_str()[range].contains(['\n', '\r']);
        let breaks = replaced_ranges.written().any(breaks);
        if as_it_was && !breaks {
            return None;
        }
        // The platform holds what it wrote; the settle tells it of a break the
        // field did not take, as of any other change it did not make.
        let reported = PlatformText::of(&doc);
        if breaks {
            doc.admit_breaks(self.lines.get(), replaced_ranges, &mut since);
        }
        if as_it_was && doc == *original {
            return None;
        }
        // A session that moved only the selection leaves the committed text
        // as it was; building it twice is the cost of a long field.
        let wrote = doc.text != original.text;
        let committed_after =
            (wrote || doc.composing != original.composing || doc.origin != original.origin)
                .then(|| doc.committed());
        let held = controller.with_inner(|inner| inner.selection);
        let caret = doc.caret;
        let edited =
            |wrote| controller::Selection::after_edit(doc.text.as_str(), caret, wrote).affinity;
        let mut selection = controller::Selection {
            anchor: doc.anchor,
            caret,
            affinity: TextAffinity::Downstream,
        };
        if !wrote && held.selects_as(selection) {
            // Only the composition changed: the caret stands where it stood.
            selection = held;
        } else if doc.anchor == caret {
            selection.affinity = match replaced_ranges.beside(caret) {
                Beside::Written => edited(true),
                Beside::Changed => edited(false),
                // The keyboard corrected the word at another place of it than the caret's.
                Beside::Kept(place) if wrote && held.is_caret_at(place) => held.affinity,
                Beside::Kept(_) => TextAffinity::Downstream,
            };
        }
        let origin = doc.origin;
        let write = SessionWrite {
            text: doc.text,
            selection,
            composing: doc.composing.map(|(range, caret_hidden)| ComposingState {
                range,
                caret_hidden,
                origin,
            }),
            since,
        };
        let orphans = controller.write_session(generation, write)?;
        self.orphans.borrow_mut().append(orphans);
        *self.reported.borrow_mut() = reported;
        // The `on_changed` owed is the one installed now, when the session is
        // accepted, as for a key edit: owner code that runs before settle
        // (an earlier obligation's listeners) may rebuild the field.
        Some(WrittenSession {
            change: committed_after
                .filter(|after| *after != original.committed())
                .and_then(|after| self.edits.accept().map(|on_changed| (after, on_changed))),
        })
    }

    /// Deliver what a finished grant owes, now that its lock is released and
    /// before the next grant runs: for each session written back, in commit
    /// order, the `on_changed` installed when it was written back, with the
    /// committed text that session produced (when it changed), then the
    /// controller's listeners; then the contents the sessions let go of are
    /// dropped, and the observer hears its notifications.
    ///
    /// Every obligation and its value is taken before any owner code runs,
    /// so a session that code opens owes, and settles, its own, after the
    /// owner heard of this one. The observer is told even when owner code
    /// panics, so a grant queued behind this one never runs before the
    /// platform hears of an edit the owner made; the first panic is then
    /// resumed for the arbiter to park.
    fn settle(&self, calls: &mut OwnerCalls) {
        let owed = std::mem::take(&mut *self.owed.borrow_mut());
        let orphans = std::mem::take(&mut *self.orphans.borrow_mut());
        for PendingSessionWork {
            controller,
            written_session,
        } in owed
        {
            if let Some(WrittenSession { change }) = written_session {
                if let Some((committed, on_changed)) = change {
                    if self.alive.get() {
                        self.edits.deliver(on_changed, committed.as_str(), calls);
                    } else {
                        calls.retire(on_changed);
                    }
                    Orphans::retire_value(committed, calls);
                }
                calls.run(|| controller.notify_changed());
            }
            calls.retire(controller);
        }
        orphans.retire(calls);
        self.flush_notifications(calls);
    }

    /// The text the render object shows for `source`.
    fn rendered<'a>(&self, source: &'a str) -> Cow<'a, str> {
        if self.obscure.get() {
            obscure(source, &mut [], self.obscuring_character.get()).into()
        } else {
            source.into()
        }
    }

    /// The rendered byte range for a source byte range: the same range, or
    /// on an obscured field the mask characters of the clusters it touches.
    fn rendered_range(&self, source: &str, bytes: Range<usize>) -> Range<usize> {
        if !self.obscure.get() {
            return bytes;
        }
        let width = self.obscuring_character.get().len_utf8();
        let (mut first, mut last) = (0, 0);
        for (index, cluster) in graphemes(source).enumerate() {
            if cluster.end <= bytes.start {
                first = index + 1;
            }
            if cluster.start < bytes.end {
                last = index + 1;
            }
        }
        if bytes.is_empty() {
            last = first;
        }
        first * width..last * width
    }

    /// The source byte offset for a rendered one.
    fn source_offset(&self, source: &str, rendered: usize) -> usize {
        if self.obscure.get() {
            super::editable_text::source_offset_for_masked_offset(
                source,
                rendered,
                self.obscuring_character.get(),
            )
        } else {
            rendered
        }
    }

    /// Run `f` against the laid-out editable when it shows `doc`'s text.
    fn with_layout<R>(
        &self,
        doc: &Doc,
        f: impl FnOnce(&RenderEditable, &Matrix4) -> Result<R, TextStoreError>,
    ) -> Result<R, TextStoreError> {
        let pipeline = self.pipeline.as_ref().ok_or(TextStoreError::NoLayout)?;
        let rendered = self.rendered(doc.text.as_str());
        let answer = with_editable_global(pipeline, &self.inner_anchor, |editable, to_root| {
            (editable.plain_text() == rendered).then(|| f(editable, to_root))
        })
        .unwrap_or(Err(TextStoreError::NoLayout));
        if matches!(answer, Err(TextStoreError::NoLayout)) {
            self.layout_owed.set(true);
        }
        answer
    }

    /// The allocated field box, independently of the shaped line's extent.
    fn viewport(&self) -> Result<Rect, TextStoreError> {
        let measured = self
            .pipeline
            .as_ref()
            .zip(self.inner_anchor.get())
            .and_then(|(pipeline, anchor)| {
                pipeline
                    .try_with_layout(|owner| {
                        let tree = owner.render_tree();
                        let editable = *tree.children(anchor).first()?;
                        let size = tree.get(editable)?.size()?;
                        Some(Rect::from_origin_size(Point::ZERO, size))
                    })
                    .flatten()
            });
        measured.ok_or_else(|| {
            self.layout_owed.set(true);
            TextStoreError::NoLayout
        })
    }
}

/// What one writing session leaves for the time its lock is released: the
/// controller it opened on, which it may be the last to hold, and what it
/// wrote there, unless it was dropped.
struct PendingSessionWork {
    controller: TextEditingController,
    written_session: Option<WrittenSession>,
}

/// What a session written back owes besides the controller's listeners, fixed
/// when it was written: when the committed text changed, the text it produced
/// with the `on_changed` installed then, which receives it.
struct WrittenSession {
    change: Option<(EditingSnapshot, TextChanged)>,
}

impl TextStore for EditableTextStore {
    fn status(&self) -> TextStoreStatus {
        TextStoreStatus::EDITABLE_SINGLE_LINE
            .with_single_line(self.lines.get().is_one())
            .with_protected(self.obscure.get())
            .with_text_input(self.text_input.get())
    }

    /// The window's own hit test, the one a touch is dispatched by, and the
    /// entries' handlers asked through the press probe
    /// (`EditableTextStore::press_target`); a probe that cannot be asked (off
    /// the owner thread, a closing window) is `WindowUnavailable`.
    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.press_target(point)
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        // Retirement refuses even a frozen publication read.
        if let Err(error) = self.may_commit() {
            let mut calls = OwnerCalls::new();
            calls.retire(grant);
            calls.resume();
            return Err(error);
        }
        if !matches!(*self.publication.borrow(), Publication::Idle) {
            return match (grant, timing) {
                (LockGrant::Read(body), LockTiming::Sync) => self
                    .arbiter
                    .read_snapshot(|| self.open(LockGrant::Read(body)))
                    .map(|()| LockOutcome::Granted),
                (grant, timing) => self.arbiter.defer(grant, timing),
            };
        }
        // An app edit not yet reported is reported before the platform's
        // session can see (and write back over) it. A failure there refuses
        // the request: the grant, not yet accepted, is destroyed unrun under
        // containment, and the flush failure is raised (ADR-0281).
        let mut before = OwnerCalls::new();
        self.flush_notifications(&mut before);
        if let Some(payload) = before.into_failure() {
            crate::retirement::drop_contained(grant);
            resume_unwind(payload);
        }
        // The gate the last grant settled under, read by the arbiter before
        // that grant's owner code ran: an earlier grant may have moved the
        // store to another presentation.
        let mut settled_under = self.arbiter.owner_gate();
        let outcome =
            self.arbiter
                .request(grant, timing, &mut |grant| self.open(grant), &mut |calls| {
                    settled_under = calls.parking_gate().cloned();
                    self.settle(calls);
                });
        // What owner code edited while the grants settled reaches the
        // observer here; a failure the last settle parked came before one
        // this flush raises.
        let mut calls = OwnerCalls::new();
        calls.run_behind_parked(settled_under.as_ref(), || self.flush_now());
        calls.resume();
        outcome
    }

    /// Also the store's commit anchor for notifications: whatever waited
    /// for the frame transaction to end is reported here, before and after
    /// the queued grants run.
    fn run_deferred_grants(&self) -> usize {
        if !matches!(*self.publication.borrow(), Publication::Idle) {
            return 0;
        }
        if self.may_commit().is_err() {
            return 0;
        }
        let mut before = OwnerCalls::new();
        self.flush_notifications(&mut before);
        let mut settled_under = self.arbiter.owner_gate();
        let mut ran = 0;
        before.run(|| {
            ran = self
                .arbiter
                .run_deferred(&mut |grant| self.open(grant), &mut |calls| {
                    settled_under = calls.parking_gate().cloned();
                    self.settle(calls);
                });
        });
        before.resume();
        let mut calls = OwnerCalls::new();
        calls.run_behind_parked(settled_under.as_ref(), || self.flush_now());
        calls.resume();
        ran
    }

    fn pending_grants(&self) -> usize {
        self.arbiter.pending()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.arbiter.set_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        // The replaced observer retires after the borrow is released.
        let previous = std::mem::replace(&mut *self.observer.borrow_mut(), observer);
        let mut calls = OwnerCalls::new();
        calls.retire(previous);
        calls.resume();
    }

    fn screen_moved(&self) {
        self.layout_changed();
    }

    /// The field's own copy, cut, paste and select-all rules decide; a
    /// disposed field or one inside a lock performs nothing.
    fn edit_command_enabled(&self, command: EditCommand) -> bool {
        self.alive.get()
            && matches!(*self.publication.borrow(), Publication::Idle)
            && self
                .commands
                .as_ref()
                .is_some_and(|commands| commands.is_enabled(command))
    }

    /// A selection the command makes (select all, select word) reaches the
    /// observer at once, as a key edit does. A cut and a paste edit the text
    /// only when the clipboard's answer is delivered, at a later owner turn,
    /// never inside this call, and that edit reaches the observer at the next
    /// lock request or frame, as any other application edit.
    fn perform_edit_command(&self, command: EditCommand) -> bool {
        if !self.edit_command_enabled(command) {
            return false;
        }
        let performed = self
            .commands
            .as_ref()
            .is_some_and(|commands| commands.perform(command));
        self.controller_changed();
        performed
    }
}

/// One lock's view of the field: the snapshot (read) or working copy
/// (read-write) of its document.
struct Session<'a> {
    store: &'a EditableTextStore,
    doc: Doc,
    /// What the composition stands for as the session edits it.
    ledger: CompositionLedger,
    /// What the session wrote, by place, for the value it leaves.
    replaced_ranges: ReplacedRanges,
    /// [`ControllerInner::since`](controller::ControllerInner::since) and what the session wrote.
    since: ReplacedRanges,
}

impl Session<'_> {
    fn local_rect(
        &self,
        editable: &RenderEditable,
        range: Utf16Range,
    ) -> Result<Rect, TextStoreError> {
        let bytes = utf16::byte_range(self.doc.text.as_str(), range)?;
        let rendered = self.store.rendered_range(self.doc.text.as_str(), bytes);
        local_rect(editable, rendered).ok_or(TextStoreError::NoLayout)
    }
}

/// Combine `start` and `end` caret rects with the shaper's `boxes` union.
///
/// On a single line, the horizontal extent comes from caret positions so
/// sub-cluster queries stay consistent with `rendered_offset_at`. Across
/// multiple lines, the horizontal extent comes from the union of all line
/// boxes (`RangeRect` contract).
fn combine_range_rect(start: Rect, end: Rect, boxes: Rect) -> Rect {
    let multi_line =
        (start.top() - end.top()).abs() > 0.5 || (start.bottom() - end.bottom()).abs() > 0.5;
    let (left, right) = if multi_line {
        (
            boxes.left().min(start.left()).min(end.left()),
            boxes.right().max(start.right()).max(end.right()),
        )
    } else if start.left() <= end.left() {
        (start.left(), end.left())
    } else {
        (end.left(), start.left())
    };
    Rect::from_ltrb(
        left,
        boxes.top().min(start.top()).min(end.top()),
        right,
        boxes.bottom().max(start.bottom()).max(end.bottom()),
    )
}

/// The local rect of a rendered byte range: the caret there when it is empty,
/// the field's own as it is painted; otherwise the span between the carets at
/// its two ends, as tall as the range's boxes.
///
/// The horizontal extent comes from caret positions, not the glyph boxes, so
/// a rect query and a point query ([`rendered_offset_at`]) agree even inside
/// a cluster the shaper drew as several glyphs sharing one byte range, where
/// the boxes of a sub-range span every glyph of the cluster.
fn local_rect(editable: &RenderEditable, rendered: Range<usize>) -> Option<Rect> {
    let painted = editable.caret_position();
    if rendered.is_empty() && painted.offset == rendered.start {
        return editable.caret_rect_at(painted);
    }
    let start = editable.local_rect_for_range(rendered.start..rendered.start)?;
    if rendered.is_empty() {
        return Some(start);
    }
    // Upstream, a range that ends where its line wraps ends on that line.
    let end = editable.caret_rect_at(TextPosition::upstream(rendered.end))?;
    let boxes = editable.local_rect_for_range(rendered).unwrap_or(start);
    Some(combine_range_rect(start, end, boxes))
}

impl TextStoreRead for Session<'_> {
    fn document_len(&self) -> Utf16Offset {
        utf16::utf16_len(self.doc.text.as_str())
    }

    fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
        let bytes = utf16::byte_range(self.doc.text.as_str(), range)?;
        if self.store.obscure.get() {
            return Err(TextStoreError::Protected);
        }
        Ok(self.doc.text.as_str()[bytes].to_owned())
    }

    fn selection(&self) -> Selection {
        self.doc.selection()
    }

    fn composition(&self) -> Option<Composition> {
        self.doc.composition()
    }

    fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
        utf16::byte_range(self.doc.text.as_str(), range)?;
        let viewport = self.store.viewport()?;
        self.store.with_layout(&self.doc, |editable, to_root| {
            let local = self.local_rect(editable, range)?;
            Ok(RangeRect {
                bounds: bounds_from_rect(to_root.transform_rect(&local)),
                clipped: local.left() < viewport.left()
                    || local.top() < viewport.top()
                    || local.right() > viewport.right()
                    || local.bottom() > viewport.bottom(),
            })
        })
    }

    /// The box the field was given, in window-root pixels: the area a host
    /// hit-tests a tap or a pen against and hands the input method as the
    /// editor's, whether the field is empty or its text runs past the box
    /// (scrolled, clipped). Answers once the field is laid out for its text.
    fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
        let viewport = self.store.viewport()?;
        self.store.with_layout(&self.doc, |_editable, to_root| {
            Ok(bounds_from_rect(to_root.transform_rect(&viewport)))
        })
    }

    fn index_at_point(
        &self,
        point: Point<f64>,
        mode: PointMode,
    ) -> Result<Utf16Offset, TextStoreError> {
        let viewport = self.store.viewport()?;
        let rendered = self.store.with_layout(&self.doc, |editable, to_root| {
            let (x, y) = to_root
                .try_inverse()
                .and_then(|inv| inv.unproject_to_plane(point.x, point.y))
                .ok_or(TextStoreError::NoLayout)?;
            let visible = viewport.contains(Point::new(x, y));
            rendered_offset_at(editable, Offset::new(x, y), visible, mode)
        })?;
        let source = self.store.source_offset(self.doc.text.as_str(), rendered);
        Ok(self.doc.units(source))
    }

    fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        self.store.visible_box()
    }
}

impl EditableTextStore {
    /// Where the field is in the window after the last frame: its box, and
    /// the part of it the window and every ancestor's paint clip leave, by
    /// the pipeline's own placement query (`PipelineOwner::presented_placement`,
    /// the paint walk's gates and composition, follower placement included).
    /// `Ok(None)` when the paint walk draws nothing of the field (it is
    /// offstage, skipped or left out of its parent's paint); `NoLayout`,
    /// which owes the observer a layout notice, before the field is laid out.
    pub(super) fn placement(&self) -> Result<Option<FieldPlacement>, TextStoreError> {
        let viewport = self.viewport()?;
        let measured = self
            .pipeline
            .as_ref()
            .zip(self.inner_anchor.get())
            .and_then(|(pipeline, anchor)| {
                pipeline
                    .try_with_layout(|owner| {
                        let editable = *owner.render_tree().children(anchor).first()?;
                        let Some(placement) = owner.presented_placement(editable) else {
                            return Some(None);
                        };
                        let rect = placement.transform.transform_rect(&viewport);
                        let finite = [rect.left(), rect.top(), rect.right(), rect.bottom()]
                            .iter()
                            .all(|edge| edge.is_finite());
                        if !finite {
                            return Some(None);
                        }
                        let visible = placement
                            .clip
                            .intersect(&rect)
                            .filter(|kept| !kept.is_empty())
                            .map(bounds_from_rect);
                        Some(Some(FieldPlacement {
                            rect: bounds_from_rect(rect),
                            visible,
                        }))
                    })
                    .flatten()
            });
        measured.ok_or_else(|| {
            self.layout_owed.set(true);
            TextStoreError::NoLayout
        })
    }

    /// The part of the field the window shows ([`Self::placement`]); `None`
    /// when it shows nothing of it.
    pub(super) fn visible_box(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        Ok(self.placement()?.and_then(|placement| placement.visible))
    }

    /// What a press at `point` lands on ([`TextStore::press_target_at`]):
    /// the field when its editable is on the window's hit path, unless a widget at one of its
    /// placeholders takes the press ([`PlaceholderPress`]); another
    /// target when an entry on the path would contend for a touch going down
    /// there, asked of the entry's own handler through the press probe (a
    /// recognizer that takes the Down as a press, its admission accepting it:
    /// a scrollbar's thumb, a list row's tap, a control over or beside the
    /// field), whether or not it is one of the field's ancestors; nothing
    /// otherwise: a raw listener that only observes the Down (the field's own
    /// padding focusing it) and a drag, which claims only past its slop,
    /// admission or not, take no press. Without a probe (a window with no
    /// interaction lane) no target is registered, so none contends.
    ///
    /// Render objects' hit tests and recognizers' admission predicates are
    /// user code: the hit test runs under the pipeline's borrow, which
    /// resumes a panic once the path is complete, and the targets are asked
    /// after it is released; a panic leaves this call for the caller to
    /// contain.
    fn press_target(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        let pipeline = self.pipeline.as_ref().ok_or(TextStoreError::NoLayout)?;
        let anchor = self.inner_anchor.get().ok_or(TextStoreError::NoLayout)?;
        // The path outlives the pipeline's borrow: the targets are asked, and
        // the entries' payloads destroyed, after it is released.
        let mut path = HitTestResult::new();
        let on_field = pipeline
            .try_with_layout(|owner| {
                let editable = *owner.render_tree().children(anchor).first()?;
                owner.hit_test(Offset::new(point.x, point.y), PointerKind::Touch, &mut path);
                Some(
                    path.path()
                        .iter()
                        .any(|entry| entry.target == editable || entry.target == anchor),
                )
            })
            .flatten()
            .ok_or(TextStoreError::NoLayout);
        let target = on_field.and_then(|on_field| {
            let global = Offset::new(point.x, point.y);
            if on_field {
                let placeholders = PlaceholderPress {
                    pipeline: self.pipeline.clone(),
                    inner_anchor: self.inner_anchor.clone(),
                    probe: Rc::clone(&self.press_probe),
                };
                let taken = placeholders.takes(global, PointerKind::Touch);
                return Ok(if taken {
                    PressTarget::Other
                } else {
                    PressTarget::Field
                });
            }
            let Some(probe) = self.press_probe.borrow().clone() else {
                return Ok(PressTarget::Nothing);
            };
            for entry in path.path() {
                let claims = probe
                    .claims_press_on(entry, global, PointerKind::Touch)
                    .map_err(|_| TextStoreError::WindowUnavailable)?;
                if claims {
                    return Ok(PressTarget::Other);
                }
            }
            Ok(PressTarget::Nothing)
        });
        drop(path);
        target
    }
}

/// Where a field is in the window ([`EditableTextStore::placement`]), in
/// window-root logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FieldPlacement {
    /// The field's box.
    pub(super) rect: Bounds<f64>,
    /// The part of it the window and its ancestors' clips leave; `None` for
    /// nothing.
    pub(super) visible: Option<Bounds<f64>>,
}

/// Pick the boundary nearest `(x, y)`, prioritising the line whose vertical
/// band is closest to `y` before comparing horizontal distance to `x`.
fn nearest_boundary(boundaries: &[(usize, Rect)], x: f64, y: f64) -> usize {
    let distance_key = |rect: Rect| -> (f64, f64) {
        let dy = if y < rect.top() {
            rect.top() - y
        } else if y > rect.bottom() {
            y - rect.bottom()
        } else {
            0.0
        };
        (dy, (rect.left() - x).abs())
    };
    boundaries
        .iter()
        .min_by(|a, b| {
            let (ay, ax) = distance_key(a.1);
            let (by, bx) = distance_key(b.1);
            ay.total_cmp(&by).then_with(|| ax.total_cmp(&bx))
        })
        .map_or(0, |&(byte, _)| byte)
}

/// The rendered byte offset at a local point. A point inside a scalar's box
/// (its caret-to-caret span on the line, where the field shows it:
/// `visible`) answers the scalar's start, or with
/// [`PointMode::round_to_nearest_edge`] the nearer of its two boundaries; a
/// point outside every box answers the nearest scalar boundary with
/// [`PointMode::nearest_when_outside`], and is outside the text otherwise.
/// Always a scalar boundary of the rendered text.
fn rendered_offset_at(
    editable: &RenderEditable,
    point: Offset<f64>,
    visible: bool,
    mode: PointMode,
) -> Result<usize, TextStoreError> {
    let text = editable.plain_text();
    // Only the line under the point can hold it or the boundary nearest to
    // it, so a query costs one line of a long text. The line's end is asked
    // upstream: downstream, a wrapped line's is the start of the next.
    let line = editable
        .position_at_local_offset(point)
        .and_then(|position| editable.line_range_at(position))
        .ok_or(TextStoreError::NoLayout)?;
    let end = if line.is_empty() {
        TextPosition::downstream(line.end)
    } else {
        TextPosition::upstream(line.end)
    };
    let boundaries: Vec<(usize, Rect)> = text[line.clone()]
        .char_indices()
        .map(|(byte, _)| TextPosition::downstream(line.start + byte))
        .chain([end])
        .map(|position| {
            editable
                .caret_rect_at(position)
                .map(|caret| (position.offset, caret))
                .ok_or(TextStoreError::NoLayout)
        })
        .collect::<Result<_, _>>()?;
    let (x, y) = (point.dx, point.dy);
    let containing = visible
        .then(|| {
            boundaries.windows(2).find(|pair| {
                let same_line = (pair[0].1.top() - pair[1].1.top()).abs() <= 0.5;
                let line_top = pair[0].1.top().min(pair[1].1.top());
                let line_bottom = pair[0].1.bottom().max(pair[1].1.bottom());
                let left = pair[0].1.left().min(pair[1].1.left());
                let right = pair[0].1.left().max(pair[1].1.left());
                same_line && line_top <= y && y < line_bottom && left <= x && x < right
            })
        })
        .flatten();
    match containing {
        Some(pair) if mode.round_to_nearest_edge => Ok(nearest_boundary(pair, x, y)),
        Some(pair) => Ok(pair[0].0),
        None if mode.nearest_when_outside => Ok(nearest_boundary(&boundaries, x, y)),
        None => Err(TextStoreError::PointOutside),
    }
}

impl TextStoreEdit for Session<'_> {
    fn replace(&mut self, range: Utf16Range, text: &str) -> Result<TextChange, TextStoreError> {
        let bytes = utf16::byte_range(self.doc.text.as_str(), range)?;
        self.since.record(&bytes, text.len());
        self.ledger.replace(self.doc.text.as_str(), bytes, text);
        self.doc.replace(range, text, &mut self.replaced_ranges)
    }

    fn insert_at_selection(&mut self, text: &str) -> Result<TextChange, TextStoreError> {
        let range = self.doc.selection().range();
        self.replace(range, text)
    }

    fn set_selection(&mut self, selection: Selection) -> Result<(), TextStoreError> {
        let anchor = self.doc.byte(selection.anchor)?;
        let caret = self.doc.byte(selection.active)?;
        self.doc.anchor = anchor;
        self.doc.caret = caret;
        Ok(())
    }

    fn set_composition(&mut self, composition: Option<Composition>) -> Result<(), TextStoreError> {
        self.doc.composing = match composition {
            Some(composition) => {
                let range = utf16::byte_range(self.doc.text.as_str(), composition.range)?;
                Some((range, composition.hides_caret))
            }
            None => None,
        };
        let range = self.doc.composing.as_ref().map(|(range, _)| range.clone());
        self.ledger.set_composition(range);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::text::replaced::ReplacedRanges;
    use flui_foundation::geometry::Rect;
    use flui_objects::FieldLines;
    use flui_view::{BoxedView, ViewExt as _};

    use super::{Doc, combine_range_rect, nearest_boundary};
    use crate::{PlaceholderContent, PlaceholderHandle, SizedBox, TextEditingController};

    /// What a session wrote loses its breaks and keeps
    /// the placeholders among them; the caret stays before the characters it stood before.
    #[test]
    fn a_write_loses_its_breaks_and_keeps_its_placeholders() {
        struct Chip;
        impl PlaceholderContent for Chip {
            fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
                SizedBox::new(1.0, 1.0).boxed()
            }
        }

        for (chips, lines, kept) in [
            (0, FieldLines::ONE, ""),
            (3, FieldLines::ONE, ""),
            (3, FieldLines::many(..), "\n\n"),
        ] {
            let controller =
                TextEditingController::with_text(format!("{}é", "a\r\n\n".repeat(200)));
            for chip in 0..chips {
                // After the letter of its line.
                controller.set_caret_byte_offset(chip * (4 + '\u{FFFC}'.len_utf8()) + 1);
                controller.insert_placeholder(Chip).expect("an id is left");
            }
            controller.set_caret_byte_offset(controller.text_len() - "é".len());
            let mut doc = Doc::from_controller(&controller).0;
            let ids =
                |doc: &Doc| -> Vec<_> { doc.text.placeholders().map(|chip| chip.id()).collect() };
            let before = ids(&doc);
            let mut whole = ReplacedRanges::default();
            whole.record(&(0..0), doc.text.as_str().len());
            doc.admit_breaks(lines, &mut whole, &mut ReplacedRanges::default());
            let text = format!(
                "{}{}é",
                format!("a\u{FFFC}{kept}").repeat(chips),
                format!("a{kept}").repeat(200 - chips)
            );
            assert_eq!(doc.text.as_str(), text);
            assert_eq!(doc.caret, text.len() - "é".len());
            assert_eq!(ids(&doc), before);
            let at = |(at, _)| at;
            let marks: Vec<_> = text.match_indices('\u{FFFC}').map(at).collect();
            let held: Vec<_> = doc.text.placeholders().map(|chip| chip.offset()).collect();
            assert_eq!(held, marks);
        }
    }

    #[test]
    fn combine_range_rect_uses_caret_span_on_one_line_and_boxes_union_across_lines() {
        // Single line: sub-cluster horizontal span comes from start..end carets.
        let start = Rect::from_ltrb(50.0, 0.0, 51.0, 20.0);
        let end = Rect::from_ltrb(80.0, 0.0, 81.0, 20.0);
        let boxes = Rect::from_ltrb(40.0, 0.0, 120.0, 20.0);
        let single = combine_range_rect(start, end, boxes);
        assert_eq!(single, Rect::from_ltrb(50.0, 0.0, 80.0, 20.0));

        // Multi-line: start on line 1 (x=50), end on line 2 (x=30), line 1 extends to x=200.
        let line1_start = Rect::from_ltrb(50.0, 0.0, 51.0, 20.0);
        let line2_end = Rect::from_ltrb(30.0, 20.0, 31.0, 40.0);
        let multi_boxes = Rect::from_ltrb(0.0, 0.0, 200.0, 40.0);
        let multi = combine_range_rect(line1_start, line2_end, multi_boxes);
        assert_eq!(multi, Rect::from_ltrb(0.0, 0.0, 200.0, 40.0));
    }

    #[test]
    fn nearest_boundary_picks_matching_line_before_horizontal_distance() {
        let boundaries = [
            (0, Rect::from_ltrb(0.0, 0.0, 1.0, 20.0)),
            (5, Rect::from_ltrb(50.0, 0.0, 51.0, 20.0)),
            (6, Rect::from_ltrb(0.0, 20.0, 1.0, 40.0)),
            (10, Rect::from_ltrb(45.0, 20.0, 46.0, 40.0)),
        ];
        assert_eq!(nearest_boundary(&boundaries, 48.0, 10.0), 5);
        assert_eq!(nearest_boundary(&boundaries, 48.0, 30.0), 10);
        assert_eq!(nearest_boundary(&boundaries, 2.0, 25.0), 6);
    }
}
