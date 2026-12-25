//! The conformance kit against the reference store, and against stores
//! with one fault each: the kit must pass the first and fail every other,
//! naming the case that caught the fault. A kit that cannot fail proves
//! nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point};
use flui_interaction::testing::InMemoryTextStore;
use flui_platform::text::store::{
    CommitGate, Composition, LockGrant, LockOutcome, LockTiming, PointMode, RangeRect, Selection,
    TextChange, TextStore, TextStoreEdit, TextStoreError, TextStoreObserver, TextStoreRead,
    TextStoreStatus, utf16,
    utf16::{Utf16Offset, Utf16Range},
};
use flui_testing::text_store_kit::{
    self, FixtureCapabilities, InMemoryFixture, KIT_VERSION, TextStoreFixture,
};

/// Runs the current conformance version (`KIT_VERSION`), not version 1:
/// the name predates version 2.
fn in_memory_store_conforms_to_kit_v1() {
    text_store_kit::assert_conforms(&mut InMemoryFixture::new(), KIT_VERSION);
}

/// One deliberate defect a store might have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Panics before invoking an offered grant, with a non-string payload.
    PanicsBeforeGrant,
    /// Panics before invoking the first offered grant only, with a
    /// non-string payload; every later grant is served.
    PanicsBeforeFirstGrant,
    /// Applies an application edit with no observer told: no notice and no
    /// queued platform write follows it.
    NeverPublishesAppEdits,
    /// Publishes an application edit completely, then raises a non-string
    /// payload out of the edit.
    RaisesOpaquePayloadAfterPublishing,
    /// Reports its length in UTF-8 bytes.
    CountsUtf8Bytes,
    /// Ignores the commit gate it is handed and grants at once.
    GrantsInsideTransaction,
    /// Tells the observer about the platform's own edits.
    EchoesPlatformEdits,
    /// Moves a platform selection inside a grapheme to the grapheme's end.
    SnapsPlatformSelectionToGraphemes,
    /// Answers a point in the right half of a supplementary scalar with the
    /// offset between its surrogates.
    SplitsSurrogatesOnHitTest,
    /// Hit-tests with one choice for both of `PointMode`'s: either flag set
    /// rounds inside a box and clamps outside the text.
    CouplesPointChoices,
    /// Notifies its owner once per edit rather than once per session.
    NotifiesPerEdit,
    /// Tells the observer of an app edit at once, inside a frame
    /// transaction too.
    NotifiesInsideTransaction,
    /// Notifies its owner of every session that edited anything, the
    /// composition included.
    NotifiesForComposition,
    /// Answers that no grant waits in it.
    HidesItsQueue,
    /// Notifies its owner from inside the session, under its lock.
    NotifiesUnderTheLock,
}

/// `InMemoryTextStore` with `fault` spliced into its sessions.
struct Faulty {
    inner: Rc<InMemoryTextStore>,
    fault: Fault,
    observer: Rc<RefCell<Option<Rc<dyn TextStoreObserver>>>>,
    edits: Rc<Cell<usize>>,
    /// Sessions that edited anything, for the faults that notify per session.
    sessions: Rc<Cell<usize>>,
    owner_hook: OwnerHook,
    /// Whether `PanicsBeforeFirstGrant` has fired.
    first_grant_failed: Cell<bool>,
}

type OwnerHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

impl Faulty {
    fn new(text: &str, fault: Fault) -> Self {
        Self {
            inner: InMemoryTextStore::new(text),
            fault,
            observer: Rc::new(RefCell::new(None)),
            edits: Rc::new(Cell::new(0)),
            sessions: Rc::new(Cell::new(0)),
            owner_hook: Rc::new(RefCell::new(None)),
            first_grant_failed: Cell::new(false),
        }
    }

    /// Whether this store keeps its own count of owner notifications rather
    /// than the inner store's.
    fn counts_sessions(&self) -> bool {
        matches!(
            self.fault,
            Fault::NotifiesForComposition | Fault::NotifiesUnderTheLock
        )
    }
}

impl TextStore for Faulty {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn press_target_at(
        &self,
        point: Point<f64>,
    ) -> Result<flui_platform::text::store::PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        let fault = self.fault;
        if fault == Fault::PanicsBeforeGrant {
            std::panic::panic_any(7_u8);
        }
        if fault == Fault::PanicsBeforeFirstGrant && !self.first_grant_failed.replace(true) {
            std::panic::panic_any(7_u8);
        }
        let wrapped = match grant {
            LockGrant::Read(body) => LockGrant::read(move |session| {
                body(&ReadFault {
                    inner: session,
                    fault,
                });
            }),
            LockGrant::ReadWrite(body) => {
                let (observer, edits) = (Rc::clone(&self.observer), Rc::clone(&self.edits));
                let (sessions, hook) = (Rc::clone(&self.sessions), Rc::clone(&self.owner_hook));
                let per_session = self.counts_sessions();
                LockGrant::read_write(move |session| {
                    let before = edits.get();
                    body(&mut EditFault {
                        inner: session,
                        fault,
                        observer,
                        edits: Rc::clone(&edits),
                    });
                    if per_session && edits.get() != before {
                        sessions.set(sessions.get() + 1);
                        if fault == Fault::NotifiesUnderTheLock {
                            let hook = hook.borrow().clone();
                            if let Some(hook) = hook {
                                hook();
                            }
                        }
                    }
                })
            }
        };
        self.inner.request_lock(wrapped, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        if self.fault == Fault::HidesItsQueue {
            return 0;
        }
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        if self.fault != Fault::GrantsInsideTransaction {
            self.inner.set_commit_gate(gate);
        }
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.observer.borrow_mut().clone_from(&observer);
        self.inner.set_observer(observer);
    }
}

fn whole_text(session: &dyn TextStoreRead) -> String {
    let whole = Utf16Range::try_new(Utf16Offset::ZERO, session.document_len())
        .expect("zero precedes every length");
    session.text(whole).unwrap_or_default()
}

fn faulty_len(session: &dyn TextStoreRead, fault: Fault) -> Utf16Offset {
    if fault == Fault::CountsUtf8Bytes {
        Utf16Offset::new(whole_text(session).len())
    } else {
        session.document_len()
    }
}

fn faulty_index(
    session: &dyn TextStoreRead,
    fault: Fault,
    point: Point<f64>,
    mode: PointMode,
) -> Result<Utf16Offset, TextStoreError> {
    let mode = if fault == Fault::CouplesPointChoices
        && (mode.round_to_nearest_edge || mode.nearest_when_outside)
    {
        PointMode::NEAREST
    } else {
        mode
    };
    let found = session.index_at_point(point, mode)?;
    if fault != Fault::SplitsSurrogatesOnHitTest {
        return Ok(found);
    }
    let pair = Utf16Range::try_new(found, Utf16Offset::new(found.get() + 2)).expect("ascending");
    let Ok(text) = session.text(pair) else {
        return Ok(found);
    };
    let supplementary = text.chars().count() == 1;
    let rect = session.rect_for_range(pair)?.bounds;
    let middle = rect.origin.x + rect.size.width / 2.0;
    if supplementary && point.x > middle {
        Ok(Utf16Offset::new(found.get() + 1))
    } else {
        Ok(found)
    }
}

struct ReadFault<'a> {
    inner: &'a dyn TextStoreRead,
    fault: Fault,
}

impl TextStoreRead for ReadFault<'_> {
    fn document_len(&self) -> Utf16Offset {
        faulty_len(self.inner, self.fault)
    }
    fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
        self.inner.text(range)
    }
    fn selection(&self) -> Selection {
        self.inner.selection()
    }
    fn composition(&self) -> Option<Composition> {
        self.inner.composition()
    }
    fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
        self.inner.rect_for_range(range)
    }
    fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
        self.inner.document_bounds()
    }
    fn index_at_point(
        &self,
        point: Point<f64>,
        mode: PointMode,
    ) -> Result<Utf16Offset, TextStoreError> {
        faulty_index(self.inner, self.fault, point, mode)
    }

    fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        self.inner.visible_bounds()
    }
}

struct EditFault<'a> {
    inner: &'a mut dyn TextStoreEdit,
    fault: Fault,
    observer: Rc<RefCell<Option<Rc<dyn TextStoreObserver>>>>,
    edits: Rc<Cell<usize>>,
}

impl EditFault<'_> {
    fn edited(&self, change: Option<TextChange>) {
        self.edits.set(self.edits.get() + 1);
        if self.fault == Fault::EchoesPlatformEdits {
            let observer = self.observer.borrow().clone();
            if let (Some(observer), Some(change)) = (observer, change) {
                observer.text_changed(change);
            }
        }
    }

    /// `offset` moved past a combining mark that follows it.
    fn snapped(&self, offset: Utf16Offset) -> Utf16Offset {
        let text = whole_text(&*self.inner);
        let Ok(byte) = utf16::byte_offset(&text, offset) else {
            return offset;
        };
        match text[byte..].chars().next() {
            Some('\u{300}'..='\u{36f}') => Utf16Offset::new(offset.get() + 1),
            _ => offset,
        }
    }
}

impl TextStoreRead for EditFault<'_> {
    fn document_len(&self) -> Utf16Offset {
        faulty_len(&*self.inner, self.fault)
    }
    fn text(&self, range: Utf16Range) -> Result<String, TextStoreError> {
        self.inner.text(range)
    }
    fn selection(&self) -> Selection {
        self.inner.selection()
    }
    fn composition(&self) -> Option<Composition> {
        self.inner.composition()
    }
    fn rect_for_range(&self, range: Utf16Range) -> Result<RangeRect, TextStoreError> {
        self.inner.rect_for_range(range)
    }
    fn document_bounds(&self) -> Result<Bounds<f64>, TextStoreError> {
        self.inner.document_bounds()
    }
    fn index_at_point(
        &self,
        point: Point<f64>,
        mode: PointMode,
    ) -> Result<Utf16Offset, TextStoreError> {
        faulty_index(&*self.inner, self.fault, point, mode)
    }

    fn visible_bounds(&self) -> Result<Option<Bounds<f64>>, TextStoreError> {
        self.inner.visible_bounds()
    }
}

impl TextStoreEdit for EditFault<'_> {
    fn replace(&mut self, range: Utf16Range, text: &str) -> Result<TextChange, TextStoreError> {
        let change = self.inner.replace(range, text)?;
        self.edited(Some(change));
        Ok(change)
    }

    fn insert_at_selection(&mut self, text: &str) -> Result<TextChange, TextStoreError> {
        let change = self.inner.insert_at_selection(text)?;
        self.edited(Some(change));
        Ok(change)
    }

    fn set_selection(&mut self, selection: Selection) -> Result<(), TextStoreError> {
        let selection = if self.fault == Fault::SnapsPlatformSelectionToGraphemes {
            Selection {
                anchor: self.snapped(selection.anchor),
                active: self.snapped(selection.active),
            }
        } else {
            selection
        };
        self.inner.set_selection(selection)?;
        self.edited(None);
        Ok(())
    }

    fn set_composition(&mut self, composition: Option<Composition>) -> Result<(), TextStoreError> {
        self.inner.set_composition(composition)?;
        self.edited(None);
        Ok(())
    }
}

struct FaultyFixture {
    store: Rc<Faulty>,
}

impl FaultyFixture {
    fn new(fault: Fault) -> Self {
        Self {
            store: Rc::new(Faulty::new("", fault)),
        }
    }
}

impl TextStoreFixture for FaultyFixture {
    fn application_editor(&self) -> Rc<dyn Fn(&str)> {
        let store = Rc::clone(&self.store);
        Rc::new(move |text| {
            let inner = &store.inner;
            let whole = Utf16Range::try_new(Utf16Offset::ZERO, utf16::utf16_len(&inner.text()))
                .expect("zero precedes every document length");
            // No fault here: both callers of the editor edit inside a
            // publication, and `InMemoryTextStore` reports such an edit by its
            // diff once the publication ends, so a cleared observer hides
            // nothing. `NeverPublishesAppEdits` lives in `app_replace_all`.
            inner.app_replace(whole, text);
        })
    }
    fn store(&mut self) -> Rc<dyn TextStore> {
        let store: Rc<dyn TextStore> = self.store.clone(); // the kit drives the faulty wrapper through the erased contract.
        store
    }

    fn reset(&mut self, text: &str) {
        self.store = Rc::new(Faulty::new(text, self.store.fault));
    }

    fn app_replace_all(&mut self, text: &str) {
        let inner = &self.store.inner;
        let whole = Utf16Range::try_new(Utf16Offset::ZERO, utf16::utf16_len(&inner.text()))
            .expect("zero precedes every length");
        match self.store.fault {
            Fault::NeverPublishesAppEdits => {
                inner.set_observer(None);
                inner.app_replace(whole, text);
                inner.set_observer(self.store.observer.borrow().clone());
                return;
            }
            Fault::RaisesOpaquePayloadAfterPublishing => {
                inner.app_replace(whole, text);
                std::panic::panic_any(7_u8);
            }
            Fault::NotifiesInsideTransaction => {}
            _ => {
                inner.app_replace(whole, text);
                return;
            }
        }
        // Edit with the inner store's observer unset, then tell the
        // platform's observer at once, whatever the gate says.
        let observer = self.store.observer.borrow().clone();
        inner.set_observer(None);
        inner.app_replace(whole, text);
        inner.set_observer(observer.clone());
        if let Some(observer) = observer {
            observer.text_changed(TextChange {
                start: Utf16Offset::ZERO,
                old_end: whole.end(),
                new_end: utf16::utf16_len(text),
            });
            observer.selection_changed();
        }
    }

    fn pump(&mut self) {
        let _ = self.store.run_deferred_grants();
    }

    fn owner_notifications(&self) -> usize {
        if self.store.fault == Fault::NotifiesPerEdit {
            self.store.edits.get()
        } else if self.store.counts_sessions() {
            self.store.sessions.get()
        } else {
            self.store.inner.owner_notifications()
        }
    }

    fn set_owner_hook(&mut self, hook: Option<Rc<dyn Fn()>>) {
        if self.store.counts_sessions() {
            *self.store.owner_hook.borrow_mut() = hook;
        } else {
            self.store.inner.set_owner_listener(hook);
        }
    }

    fn capabilities(&self) -> FixtureCapabilities {
        FixtureCapabilities::new().with_geometry(true)
    }
}

#[track_caller]
fn assert_kit_catches(fault: Fault, case: &str) {
    let failures = text_store_kit::run(&mut FaultyFixture::new(fault), KIT_VERSION);
    assert!(
        failures.iter().any(|failure| failure.case == case),
        "{fault:?} should fail `{case}`; the kit reported {failures:#?}"
    );
}

fn kit_fails_a_store_that_grants_inside_a_transaction() {
    assert_kit_catches(
        Fault::GrantsInsideTransaction,
        "sync_request_inside_a_transaction_is_refused",
    );
    assert_kit_catches(
        Fault::GrantsInsideTransaction,
        "async_request_inside_a_transaction_waits_for_the_next_anchor",
    );
}

fn kit_fails_a_store_that_notifies_inside_a_transaction() {
    assert_kit_catches(
        Fault::NotifiesInsideTransaction,
        "app_edits_inside_a_transaction_reach_the_observer_after_it",
    );
}

fn conformance_fails_a_store_that_notifies_its_owner_of_a_composition() {
    assert_kit_catches(
        Fault::NotifiesForComposition,
        "composition_only_sessions_do_not_notify_the_owner",
    );
}

fn conformance_fails_a_store_that_notifies_its_owner_under_the_lock() {
    assert_kit_catches(
        Fault::NotifiesUnderTheLock,
        "owner_notification_runs_after_release",
    );
}

/// An owner would retire such a store with a commit it had accepted still queued.
fn kit_fails_a_store_that_hides_its_queue() {
    assert_kit_catches(Fault::HidesItsQueue, "waiting_grants_are_counted");
}

/// A store reading `GXFPF_ROUND_NEAREST` as `GXFPF_NEAREST` passes kit
/// version 2 and fails version 3.
fn kit_fails_a_store_that_couples_its_point_choices() {
    assert_kit_catches(
        Fault::CouplesPointChoices,
        "index_at_point_reads_its_two_choices_apart",
    );
    let failures = text_store_kit::run(&mut FaultyFixture::new(Fault::CouplesPointChoices), 2);
    assert!(failures.is_empty(), "kit v2 grew: {failures:#?}");
}

/// A kit version names the cases a downstream suite certified against: the
/// version 2 cases fail a store that predates them, and a suite pinned to
/// version 1 still passes it.
fn a_pinned_conformance_version_does_not_grow() {
    let failures = text_store_kit::run(&mut FaultyFixture::new(Fault::NotifiesForComposition), 1);
    assert!(failures.is_empty(), "kit v1 grew: {failures:#?}");
}

fn a_store_failure_before_the_grant_is_reported_and_next_grant_progresses() {
    let mut fixture = FaultyFixture::new(Fault::PanicsBeforeGrant);
    let case = text_store_kit::cases()
        .iter()
        .find(|case| case.name == "a_panicking_grant_releases_the_lock")
        .expect("documented public kit case");
    let failure = case
        .run(&mut fixture)
        .expect_err("store failure did not invoke the offered grant");
    assert_eq!(failure.case, case.name);
    assert_eq!(failure.message, "panicked: a non-string panic payload");
    // Change only the consumer fixture's injected fault; an ordinary idle
    // grant does not exercise its unrelated transaction-grant defect.
    Rc::get_mut(&mut fixture.store)
        .expect("case released its store clones")
        .fault = Fault::GrantsInsideTransaction;
    let ran = Rc::new(Cell::new(false));
    let next = Rc::clone(&ran);
    assert_eq!(
        fixture
            .store()
            .request_lock(LockGrant::read(move |_| next.set(true)), LockTiming::Sync),
        Ok(LockOutcome::Granted)
    );
    assert!(ran.get());
}

/// A failure before the grant ran is the store's, so the kit reports it
/// instead of treating it as the deliberate failure of its own grant. The
/// store serves every later grant, so a kit that swallowed the first
/// failure would carry on and pass.
fn kit_reports_a_store_failure_before_a_deliberately_failing_grant() {
    for case in [
        "a_panicking_grant_releases_the_lock",
        "a_grant_that_panics_after_marking_leaves_the_committed_text",
    ] {
        let failure = run_case(Fault::PanicsBeforeFirstGrant, case)
            .expect_err("the store failed before the grant ran");
        assert_eq!(failure.message, "panicked: a non-string panic payload");
    }
}

fn kit_fails_a_store_that_notifies_its_owner_when_a_marked_composition_ends() {
    assert_kit_catches(
        Fault::NotifiesForComposition,
        "a_grant_that_panics_after_marking_leaves_the_committed_text",
    );
}

fn kit_fails_a_store_that_publishes_no_application_edit() {
    for case in [
        "publication_finishes_accepted_writes_and_keeps_the_first_failure",
        "publication_respects_the_queue_bound_and_a_closed_commit_gate",
        "publication_reports_app_edits_from_failed_queued_work",
        "publication_keeps_reentrant_application_edits_before_platform_writes",
    ] {
        assert_kit_catches(Fault::NeverPublishesAppEdits, case);
    }
}

/// The report names a payload that is no string instead of dropping it.
fn kit_names_a_publication_failure_that_is_no_string() {
    let failure = run_case(
        Fault::RaisesOpaquePayloadAfterPublishing,
        "publication_finishes_accepted_writes_and_keeps_the_first_failure",
    )
    .expect_err("the edit raised where none was expected");
    assert!(
        failure.message.contains("a non-string publication failure"),
        "{}",
        failure.message
    );
}

fn run_case(fault: Fault, name: &str) -> Result<(), text_store_kit::CaseFailure> {
    let case = text_store_kit::cases()
        .iter()
        .find(|case| case.name == name)
        .expect("documented public kit case");
    case.run(&mut FaultyFixture::new(fault))
}

fn kit_drops_opaque_failure_payloads_and_continues() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Counted(Arc<AtomicUsize>);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    struct Fixture {
        inner: InMemoryFixture,
        remaining: usize,
        drops: Arc<AtomicUsize>,
    }
    impl TextStoreFixture for Fixture {
        fn application_editor(&self) -> Rc<dyn Fn(&str)> {
            self.inner.application_editor()
        }
        fn store(&mut self) -> Rc<dyn TextStore> {
            self.inner.store()
        }
        fn reset(&mut self, text: &str) {
            if self.remaining > 0 {
                self.remaining -= 1;
                std::panic::panic_any((
                    Counted(Arc::clone(&self.drops)),
                    Counted(Arc::clone(&self.drops)),
                ));
            }
            self.inner.reset(text);
        }
        fn app_replace_all(&mut self, text: &str) {
            self.inner.app_replace_all(text);
        }
        fn pump(&mut self) {
            self.inner.pump();
        }
        fn owner_notifications(&self) -> usize {
            self.inner.owner_notifications()
        }
        fn set_owner_hook(&mut self, hook: Option<Rc<dyn Fn()>>) {
            self.inner.set_owner_hook(hook);
        }
        fn capabilities(&self) -> FixtureCapabilities {
            self.inner.capabilities()
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let mut fixture = Fixture {
        inner: InMemoryFixture::new(),
        remaining: 2,
        drops: Arc::clone(&drops),
    };
    let failures = text_store_kit::run(&mut fixture, KIT_VERSION);
    assert_eq!(
        failures.len(),
        2,
        "only the two reset failures are reported"
    );
    assert_eq!(failures[0].case, "length_counts_utf16_units");
    assert_eq!(failures[1].case, "text_reads_utf16_ranges");
    for failure in failures {
        assert_eq!(failure.message, "panicked: a non-string panic payload");
    }
    assert_eq!(
        drops.load(Ordering::SeqCst),
        4,
        "the kit dropped both failures' aggregate payloads"
    );
    text_store_kit::assert_conforms(&mut fixture, KIT_VERSION);
}

#[test]
fn text_store_kit_matrix() {
    crate::run_table(
        "text_store_kit_matrix",
        &[
            (
                "a_store_failure_before_the_grant_is_reported_and_next_grant_progresses",
                a_store_failure_before_the_grant_is_reported_and_next_grant_progresses as fn(),
            ),
            (
                "kit_drops_opaque_failure_payloads_and_continues",
                kit_drops_opaque_failure_payloads_and_continues as fn(),
            ),
            (
                "in_memory_store_conforms_to_kit_v1",
                in_memory_store_conforms_to_kit_v1 as fn(),
            ),
            (
                "kit_fails_a_store_that_grants_inside_a_transaction",
                kit_fails_a_store_that_grants_inside_a_transaction as fn(),
            ),
            (
                "kit_fails_a_store_that_notifies_inside_a_transaction",
                kit_fails_a_store_that_notifies_inside_a_transaction as fn(),
            ),
            (
                "conformance_fails_a_store_that_notifies_its_owner_of_a_composition",
                conformance_fails_a_store_that_notifies_its_owner_of_a_composition as fn(),
            ),
            (
                "conformance_fails_a_store_that_notifies_its_owner_under_the_lock",
                conformance_fails_a_store_that_notifies_its_owner_under_the_lock as fn(),
            ),
            (
                "kit_fails_a_store_that_couples_its_point_choices",
                kit_fails_a_store_that_couples_its_point_choices as fn(),
            ),
            (
                "kit_fails_a_store_that_hides_its_queue",
                kit_fails_a_store_that_hides_its_queue as fn(),
            ),
            (
                "kit_reports_a_store_failure_before_a_deliberately_failing_grant",
                kit_reports_a_store_failure_before_a_deliberately_failing_grant as fn(),
            ),
            (
                "kit_fails_a_store_that_notifies_its_owner_when_a_marked_composition_ends",
                kit_fails_a_store_that_notifies_its_owner_when_a_marked_composition_ends as fn(),
            ),
            (
                "kit_fails_a_store_that_publishes_no_application_edit",
                kit_fails_a_store_that_publishes_no_application_edit as fn(),
            ),
            (
                "kit_names_a_publication_failure_that_is_no_string",
                kit_names_a_publication_failure_that_is_no_string as fn(),
            ),
            (
                "a_pinned_conformance_version_does_not_grow",
                a_pinned_conformance_version_does_not_grow as fn(),
            ),
        ],
    );
}
