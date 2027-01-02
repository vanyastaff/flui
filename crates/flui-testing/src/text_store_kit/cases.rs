//! Versioned text-store lock, editing and publication checks.

use flui_foundation::panic::{CaughtPanic, catch};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Bounds, Point};
use flui_platform::text::store::{
    CommitGate, Composition, DEFERRED_LOCK_CAPACITY, LockGrant, LockOutcome, LockTiming,
    OwnerCalls, PointMode, Selection, TextChange, TextStore, TextStoreChange, TextStoreEdit,
    TextStoreError, TextStoreObserver, TextStoreRead, utf16,
    utf16::{OffsetError, Utf16Offset, Utf16Range},
};

use super::{Case, TextStoreFixture};

/// "a", a supplementary emoji (two units), "e" and a combining acute
/// (one unit each, one grapheme), a ZWJ family (eight units, one grapheme)
/// and a flag (four units, one grapheme): 17 UTF-16 units.
const CORPUS: &str = "a😀e\u{301}👨‍👩‍👧🇯🇵";
const CORPUS_LEN: usize = 17;

type Outcome = Result<(), String>;

macro_rules! case {
    ($name:ident) => {
        case!($name, since 1)
    };
    ($name:ident, since $since:literal) => {
        Case {
            name: stringify!($name),
            since: $since,
            check: $name,
        }
    };
}

pub(super) const CASES: &[Case] = &[
    case!(length_counts_utf16_units),
    case!(text_reads_utf16_ranges),
    case!(offset_inside_a_surrogate_pair_is_refused),
    case!(offset_past_the_end_is_refused),
    case!(backward_selection_round_trips),
    case!(selection_inside_a_grapheme_is_kept_exactly),
    case!(replace_reports_ts_textchange_and_collapses_the_selection),
    case!(insert_at_selection_replaces_the_selection),
    case!(edit_shifts_an_untouched_composition_and_clears_an_overlapped_one),
    case!(composition_round_trips_with_hides_caret),
    case!(tsf_style_conversion_script),
    case!(sync_request_inside_a_session_is_refused),
    case!(async_request_inside_a_session_runs_after_it_closes_before_request_returns),
    case!(sync_request_inside_a_transaction_is_refused),
    case!(async_request_inside_a_transaction_waits_for_the_next_anchor),
    case!(deferred_grants_run_in_request_order),
    case!(a_panicking_grant_releases_the_lock),
    case!(platform_edits_are_not_echoed_to_the_observer),
    case!(app_edits_reach_the_observer_with_utf16_ranges),
    case!(app_edits_inside_a_transaction_reach_the_observer_after_it),
    case!(one_session_is_one_owner_notification),
    case!(rects_advance_left_to_right),
    case!(index_at_point_round_trips_rect_for_range),
    case!(index_at_point_never_splits_a_surrogate_pair),
    case!(protected_store_refuses_text_reads),
    case!(composition_over_a_selection_replaces_the_selection, since 2),
    case!(composition_only_sessions_do_not_notify_the_owner, since 2),
    case!(owner_notification_runs_after_release, since 2),
    case!(reconverting_committed_text_notifies_only_on_commit, since 2),
    case!(a_grant_that_panics_after_marking_leaves_the_committed_text, since 2),
    case!(moving_a_composition_to_adjacent_text_keeps_each_origin_apart, since 2),
    case!(narrowing_a_reconversion_keeps_the_committed_text, since 2),
    case!(marking_part_of_new_text_leaves_the_rest_new, since 2),
    case!(index_at_point_reads_its_two_choices_apart, since 3),
    case!(application_publication_brackets_old_and_new_documents, since 4),
    case!(composition_only_application_changes_are_published, since 4),
    case!(publication_finishes_accepted_writes_and_keeps_the_first_failure, since 4),
    case!(publication_keeps_reentrant_application_edits_before_platform_writes, since 4),
    case!(publication_finishes_with_its_captured_observer, since 4),
    case!(publication_respects_the_queue_bound_and_a_closed_commit_gate, since 4),
    case!(publication_reports_app_edits_from_failed_queued_work, since 4),
    case!(waiting_grants_are_counted, since 5),
];

// ============================================================================
// Helpers
// ============================================================================

fn at(units: usize) -> Utf16Offset {
    Utf16Offset::new(units)
}

fn range(start: usize, end: usize) -> Utf16Range {
    Utf16Range::try_new(at(start), at(end)).expect("BUG: the kit only builds ordered ranges")
}

fn ensure(condition: bool, message: impl FnOnce() -> String) -> Outcome {
    if condition { Ok(()) } else { Err(message()) }
}

fn ensure_eq<T: PartialEq + std::fmt::Debug>(actual: T, expected: T, what: &str) -> Outcome {
    ensure(actual == expected, || {
        format!("{what}: expected {expected:?}, got {actual:?}")
    })
}

/// Reset the fixture to `text` and hand back its store.
fn fresh(fixture: &mut dyn TextStoreFixture, text: &str) -> Rc<dyn TextStore> {
    fixture.reset(text);
    fixture.store()
}

/// Run `body` inside a frame transaction the kit holds, the way a store's
/// owner holds one: a [`CommitGate`] installed through
/// [`TextStore::set_commit_gate`] and shut for `body`'s length. A store
/// that ignores the gate it is handed grants inside, and fails.
fn within_transaction(store: &Rc<dyn TextStore>, body: impl FnOnce()) {
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    gate.set_open(false);
    body();
    gate.set_open(true);
}

/// Run `body` under a synchronous read lock and return what it returned.
fn read<R: 'static>(
    store: &Rc<dyn TextStore>,
    body: impl FnOnce(&dyn TextStoreRead) -> R + 'static,
) -> Result<R, String> {
    let slot = Rc::new(RefCell::new(None));
    let sink = Rc::clone(&slot);
    let outcome = store.request_lock(
        LockGrant::read(move |session| *sink.borrow_mut() = Some(body(session))),
        LockTiming::Sync,
    );
    ensure_eq(
        outcome,
        Ok(LockOutcome::Granted),
        "a sync read lock on an idle store",
    )?;
    slot.take()
        .ok_or_else(|| "the store reported Granted without running the grant".to_owned())
}

/// Run `body` under a synchronous read-write lock and return what it
/// returned.
fn edit<R: 'static>(
    store: &Rc<dyn TextStore>,
    body: impl FnOnce(&mut dyn TextStoreEdit) -> R + 'static,
) -> Result<R, String> {
    let slot = Rc::new(RefCell::new(None));
    let sink = Rc::clone(&slot);
    let outcome = store.request_lock(
        LockGrant::read_write(move |session| *sink.borrow_mut() = Some(body(session))),
        LockTiming::Sync,
    );
    ensure_eq(
        outcome,
        Ok(LockOutcome::Granted),
        "a sync read-write lock on an idle store",
    )?;
    slot.take()
        .ok_or_else(|| "the store reported Granted without running the grant".to_owned())
}

/// Check `store`'s text in `range` is `expected` — or, on a protected
/// fixture, that the read is refused.
fn expect_text(
    fixture: &dyn TextStoreFixture,
    store: &Rc<dyn TextStore>,
    within: Utf16Range,
    expected: &str,
) -> Outcome {
    let actual = read(store, move |session| session.text(within))?;
    if fixture.capabilities().protected {
        ensure_eq(
            actual,
            Err(TextStoreError::Protected),
            "a protected text read",
        )
    } else {
        ensure_eq(
            actual,
            Ok(expected.to_owned()),
            &format!("text in {within:?}"),
        )
    }
}

/// The UTF-16 offset of every scalar boundary of `text`, end included.
fn scalar_boundaries(text: &str) -> Vec<Utf16Offset> {
    let mut boundaries: Vec<Utf16Offset> = text
        .char_indices()
        .map(|(byte, _)| utf16::utf16_offset(text, byte).expect("BUG: char_indices are boundaries"))
        .collect();
    boundaries.push(utf16::utf16_len(text));
    boundaries
}

fn centre(bounds: Bounds<f64>) -> Point<f64> {
    Point::new(
        bounds.origin.x + bounds.size.width / 2.0,
        bounds.origin.y + bounds.size.height / 2.0,
    )
}

fn right(bounds: Bounds<f64>) -> f64 {
    bounds.origin.x + bounds.size.width
}

/// What an observer heard, and whether the store was lockable each time.
#[derive(Default)]
struct StoreObservation {
    changes: RefCell<Vec<TextChange>>,
    selections: Cell<usize>,
    /// Each notification requests a sync read lock: TSF sinks do, and a
    /// store that notifies from inside a lock refuses it.
    refused_inside_notification: Cell<usize>,
    store: RefCell<Option<Weak<dyn TextStore>>>,
}

struct Observer(Rc<StoreObservation>);

impl Observer {
    fn probe(&self) {
        let store = self.0.store.borrow().as_ref().and_then(Weak::upgrade);
        if let Some(store) = store {
            let outcome = store.request_lock(LockGrant::read(|_| {}), LockTiming::Sync);
            if outcome != Ok(LockOutcome::Granted) {
                self.0
                    .refused_inside_notification
                    .set(self.0.refused_inside_notification.get() + 1);
            }
        }
    }
}

impl TextStoreObserver for Observer {
    fn text_changed(&self, change: TextChange) {
        self.0.changes.borrow_mut().push(change);
        self.probe();
    }

    fn selection_changed(&self) {
        self.0.selections.set(self.0.selections.get() + 1);
        self.probe();
    }

    fn layout_changed(&self) {
        self.probe();
    }

    fn status_changed(&self) {
        self.probe();
    }
}

fn observe(store: &Rc<dyn TextStore>) -> Rc<StoreObservation> {
    let store_observation = Rc::new(StoreObservation::default());
    *store_observation.store.borrow_mut() = Some(Rc::downgrade(store));
    store.set_observer(Some(Rc::new(Observer(Rc::clone(&store_observation)))));
    store_observation
}

// ============================================================================
// Lengths and reads
// ============================================================================

fn length_counts_utf16_units(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let len = read(&store, |session| session.document_len())?;
    ensure_eq(len, at(CORPUS_LEN), "document_len of the corpus")
}

fn text_reads_utf16_ranges(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    expect_text(fixture, &store, range(1, 3), "😀")?;
    expect_text(fixture, &store, range(5, 13), "👨‍👩‍👧")?;
    expect_text(fixture, &store, range(0, CORPUS_LEN), CORPUS)
}

// ============================================================================
// Offset refusals
// ============================================================================

fn offset_inside_a_surrogate_pair_is_refused(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let split = Some(TextStoreError::Offset(OffsetError::SplitsSurrogatePair(2)));
    for (start, end) in [(0, 2), (1, 2), (2, 3), (2, 2)] {
        let read_result = read(&store, move |session| session.text(range(start, end)))?;
        ensure_eq(
            read_result.err(),
            split,
            "a text range splitting the supplementary scalar, protected stores included",
        )?;
    }
    let (replaced, selected) = edit(&store, |session| {
        (
            session.replace(range(2, 2), "x").err(),
            session.set_selection(Selection::collapsed(at(2))).err(),
        )
    })?;
    ensure_eq(replaced, split, "replace(2..2)")?;
    ensure_eq(selected, split, "set_selection(2)")?;
    let len = read(&store, |session| session.document_len())?;
    ensure_eq(len, at(CORPUS_LEN), "the length after refused edits")
}

fn offset_past_the_end_is_refused(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let past = Some(TextStoreError::Offset(OffsetError::PastEnd {
        offset: CORPUS_LEN + 1,
        len: CORPUS_LEN,
    }));
    let read_result = read(&store, |session| session.text(range(0, CORPUS_LEN + 1)))?;
    ensure_eq(read_result.err(), past, "text past the end")?;
    let selected = edit(&store, |session| {
        session
            .set_selection(Selection::collapsed(at(CORPUS_LEN + 1)))
            .err()
    })?;
    ensure_eq(selected, past, "set_selection past the end")
}

// ============================================================================
// Selection
// ============================================================================

fn backward_selection_round_trips(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let backward = Selection {
        anchor: at(13),
        active: at(1),
    };
    let set = edit(&store, move |session| session.set_selection(backward))?;
    ensure_eq(set, Ok(()), "set_selection(13 -> 1)")?;
    let seen = read(&store, |session| session.selection())?;
    ensure_eq(seen, backward, "the selection in a later session")?;
    ensure_eq(seen.range(), range(1, 13), "the backward selection's range")
}

fn selection_inside_a_grapheme_is_kept_exactly(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    // Offset 4 lies between "e" and its combining acute: a scalar boundary,
    // not a grapheme boundary. The platform's selection is kept as given.
    let set = edit(&store, |session| {
        session.set_selection(Selection::collapsed(at(4)))
    })?;
    ensure_eq(set, Ok(()), "set_selection(4)")?;
    fixture.pump();
    let seen = read(&store, |session| session.selection())?;
    ensure_eq(
        seen,
        Selection::collapsed(at(4)),
        "the selection after a commit anchor",
    )
}

// ============================================================================
// Edits
// ============================================================================

fn replace_reports_ts_textchange_and_collapses_the_selection(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let (change, selection) = edit(&store, |session| {
        (session.replace(range(1, 3), "xy"), session.selection())
    })?;
    ensure_eq(
        change,
        Ok(TextChange {
            start: at(1),
            old_end: at(3),
            new_end: at(3),
        }),
        "replace(1..3, \"xy\")",
    )?;
    ensure_eq(
        selection,
        Selection::collapsed(at(3)),
        "the selection after replace",
    )?;
    expect_text(fixture, &store, range(0, 4), "axye")
}

fn insert_at_selection_replaces_the_selection(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let (change, selection, len) = edit(&store, |session| {
        let _ = session.set_selection(Selection {
            anchor: at(1),
            active: at(0),
        });
        let change = session.insert_at_selection("Z😀");
        (change, session.selection(), session.document_len())
    })?;
    ensure_eq(
        change,
        Ok(TextChange {
            start: at(0),
            old_end: at(1),
            new_end: at(3),
        }),
        "insert_at_selection over 0..1",
    )?;
    ensure_eq(
        selection,
        Selection::collapsed(at(3)),
        "the caret after the insertion",
    )?;
    ensure_eq(len, at(CORPUS_LEN + 2), "the length after the insertion")?;
    expect_text(fixture, &store, range(0, 5), "Z😀😀")
}

fn edit_shifts_an_untouched_composition_and_clears_an_overlapped_one(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "abcdef");
    let composing = |start, end| {
        Some(Composition {
            range: range(start, end),
            hides_caret: false,
        })
    };
    let (before, at_end, inside) = edit(&store, move |session| {
        let _ = session.set_composition(composing(2, 4));
        let _ = session.replace(range(0, 1), "xyz");
        let before = session.composition();
        let _ = session.replace(range(6, 6), "!");
        let at_end = session.composition();
        let _ = session.replace(range(5, 5), "?");
        (before, at_end, session.composition())
    })?;
    ensure_eq(
        before,
        composing(4, 6),
        "a composition after an edit before it",
    )?;
    ensure_eq(
        at_end,
        composing(4, 6),
        "a composition after an insertion at its end (never extended)",
    )?;
    ensure_eq(inside, None, "a composition after an insertion inside it")
}

// ============================================================================
// Composition
// ============================================================================

fn composition_round_trips_with_hides_caret(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    for composition in [
        Some(Composition {
            range: range(1, 3),
            hides_caret: true,
        }),
        Some(Composition {
            range: range(5, 13),
            hides_caret: false,
        }),
        None,
    ] {
        let set = edit(&store, move |session| session.set_composition(composition))?;
        ensure_eq(set, Ok(()), &format!("set_composition({composition:?})"))?;
        let seen = read(&store, |session| session.composition())?;
        ensure_eq(seen, composition, "the composition in a later session")?;
    }
    Ok(())
}

fn tsf_style_conversion_script(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "");
    let before = fixture.owner_notifications();
    let steps = edit(&store, |session| -> Result<(), TextStoreError> {
        let typed = session.insert_at_selection("とうきょう")?;
        session.set_composition(Some(Composition {
            range: range(0, 5),
            hides_caret: false,
        }))?;
        session.set_selection(Selection::collapsed(typed.new_end))?;
        let converted = session.replace(range(0, 5), "東京")?;
        session.set_composition(Some(Composition {
            range: range(0, 2),
            hides_caret: false,
        }))?;
        session.set_composition(None)?;
        session.set_selection(Selection::collapsed(converted.new_end))
    })?;
    ensure_eq(steps, Ok(()), "the conversion script's edits")?;
    let (composition, selection, len) = read(&store, |session| {
        (
            session.composition(),
            session.selection(),
            session.document_len(),
        )
    })?;
    ensure_eq(composition, None, "the composition after the conversion")?;
    ensure_eq(
        selection,
        Selection::collapsed(at(2)),
        "the caret after the conversion",
    )?;
    ensure_eq(len, at(2), "the length after the conversion")?;
    expect_text(fixture, &store, range(0, 2), "東京")?;
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications for the one conversion session",
    )
}

// ============================================================================
// Locks
// ============================================================================

fn sync_request_inside_a_session_is_refused(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let inner_store = Rc::clone(&store);
    let nested = read(&store, move |_| {
        inner_store.request_lock(LockGrant::read(|_| {}), LockTiming::Sync)
    })?;
    ensure_eq(
        nested,
        Err(TextStoreError::SyncLockUnavailable),
        "a sync request inside a session",
    )
}

fn async_request_inside_a_session_runs_after_it_closes_before_request_returns(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let log = Rc::new(RefCell::new(Vec::new()));
    let (outer_log, inner_store) = (Rc::clone(&log), Rc::clone(&store));
    let nested = edit(&store, move |_| {
        outer_log.borrow_mut().push("outer");
        let inner_log = Rc::clone(&outer_log);
        let nested = inner_store.request_lock(
            LockGrant::read(move |_| inner_log.borrow_mut().push("nested")),
            LockTiming::Async,
        );
        outer_log.borrow_mut().push("outer ends");
        nested
    })?;
    ensure_eq(
        nested,
        Ok(LockOutcome::Deferred),
        "an async request inside a session",
    )?;
    ensure_eq(
        log.borrow().clone(),
        vec!["outer", "outer ends", "nested"],
        "the order the grants ran in",
    )
}

fn sync_request_inside_a_transaction_is_refused(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let ran = Rc::new(Cell::new(false));
    let mut outcome = None;
    within_transaction(&store, || {
        let ran = Rc::clone(&ran);
        outcome =
            Some(store.request_lock(LockGrant::read(move |_| ran.set(true)), LockTiming::Sync));
    });
    ensure_eq(
        outcome,
        Some(Err(TextStoreError::SyncLockUnavailable)),
        "a sync request inside a transaction",
    )?;
    fixture.pump();
    ensure(!ran.get(), || "a refused sync grant ran later".to_owned())
}

fn async_request_inside_a_transaction_waits_for_the_next_anchor(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "abc");
    let edits = Rc::new(Cell::new(0));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut outcomes = Vec::new();
    let mut ran_inside = None;
    within_transaction(&store, || {
        let edits_run = Rc::clone(&edits);
        outcomes.push(store.request_lock(
            LockGrant::read_write(move |session| {
                edits_run.set(edits_run.get() + 1);
                let _ = session.insert_at_selection("X");
            }),
            LockTiming::Async,
        ));
        let sink = Rc::clone(&seen);
        outcomes.push(store.request_lock(
            LockGrant::read(move |session| {
                sink.borrow_mut()
                    .push((session.document_len(), session.selection()));
            }),
            LockTiming::Async,
        ));
        ran_inside = Some(edits.get() + seen.borrow().len());
    });
    ensure_eq(
        outcomes,
        vec![Ok(LockOutcome::Deferred); 2],
        "async requests inside a transaction",
    )?;
    ensure_eq(ran_inside, Some(0), "grants run inside the transaction")?;
    // One anchor runs both, and a later one runs neither again.
    fixture.pump();
    ensure_eq(edits.get(), 1, "runs of the deferred edit after one anchor")?;
    ensure_eq(
        seen.borrow().clone(),
        vec![(at(4), Selection::collapsed(at(4)))],
        "what the deferred read saw after one anchor (once, after the deferred edit)",
    )?;
    fixture.pump();
    ensure_eq(
        edits.get(),
        1,
        "runs of the deferred edit after a second anchor",
    )?;
    ensure_eq(
        seen.borrow().len(),
        1,
        "runs of the deferred read after a second anchor",
    )
}

fn deferred_grants_run_in_request_order(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let log = Rc::new(RefCell::new(Vec::new()));
    within_transaction(&store, || {
        for label in ["first", "second", "third"] {
            let sink = Rc::clone(&log);
            let _ = store.request_lock(
                LockGrant::read(move |_| sink.borrow_mut().push(label)),
                LockTiming::Async,
            );
        }
    });
    fixture.pump();
    ensure_eq(
        log.borrow().clone(),
        vec!["first", "second", "third"],
        "the order deferred grants ran in",
    )
}

fn a_panicking_grant_releases_the_lock(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let grant_ran = Rc::new(Cell::new(false));
    let ran = Rc::clone(&grant_ran);
    let unwound = catch(|| {
        let _ = store.request_lock(
            LockGrant::read_write(move |_| {
                ran.set(true);
                panic!("the kit's deliberately failing grant");
            }),
            LockTiming::Sync,
        );
    });
    match unwound {
        Err(caught) => {
            if !grant_ran.get() {
                // A store failure before the grant is not evidence that the
                // deliberately panicking grant released its lock.
                caught.raise();
            }
            drop(caught);
        }
        Ok(()) => return Err("a panicking grant did not unwind out of request_lock".to_owned()),
    }
    let len = read(&store, |session| session.document_len())?;
    ensure_eq(len, at(CORPUS_LEN), "the length after a panicking grant")
}

// ============================================================================
// Observer and notifications
// ============================================================================

fn platform_edits_are_not_echoed_to_the_observer(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let store_observation = observe(&store);
    edit(&store, |session| {
        let _ = session.replace(range(0, 1), "b");
        let _ = session.set_selection(Selection::collapsed(at(1)));
        let _ = session.set_composition(Some(Composition {
            range: range(1, 3),
            hides_caret: false,
        }));
    })?;
    fixture.pump();
    store.set_observer(None);
    ensure_eq(
        store_observation.changes.borrow().clone(),
        Vec::new(),
        "text changes echoed back for the platform's own edits",
    )?;
    ensure_eq(
        store_observation.selections.get(),
        0,
        "selection changes echoed back for the platform's own edits",
    )
}

enum PublicationBehavior {
    Normal,
    Omit,
    Repeat,
    QueueWrite,
    QueueCapacity,
    CloseGate(CommitGate),
    CloseGateOnWill(CommitGate),
    EditApplication(Rc<dyn Fn(&str)>),
    FailBefore,
    FailAfter,
    FailBeforeAndDid,
    FailDidAndAfter,
    QueuedGrantFailure,
    QueuedSettleFailure,
    QueuedGrantClosesGate(CommitGate),
    QueuedGrantAppEdit(Rc<dyn Fn(&str)>),
    QueuedSettleAppEdit,
    ReplaceObserver(Rc<PublicationObserver>),
}

type PublicationRead = (&'static str, Utf16Offset, Selection, Option<Composition>);

struct PublicationObserver {
    store: Weak<dyn TextStore>,
    events: RefCell<Vec<PublicationRead>>,
    delivered: RefCell<Vec<&'static str>>,
    behavior: PublicationBehavior,
    acted: Cell<bool>,
    writes_completed: Rc<Cell<usize>>,
    completed_before_return: Cell<Option<usize>>,
}

impl PublicationObserver {
    fn new(store: &Rc<dyn TextStore>, behavior: PublicationBehavior) -> Rc<Self> {
        Rc::new(Self {
            store: Rc::downgrade(store),
            events: RefCell::new(Vec::new()),
            delivered: RefCell::new(Vec::new()),
            behavior,
            acted: Cell::new(false),
            writes_completed: Rc::new(Cell::new(0)),
            completed_before_return: Cell::new(None),
        })
    }

    fn record(&self, phase: &'static str) {
        self.delivered.borrow_mut().push(phase);
        let store = self
            .store
            .upgrade()
            .expect("the fixture keeps its store alive");
        if let PublicationBehavior::CloseGateOnWill(gate) = &self.behavior
            && !gate.is_open()
        {
            assert_eq!(
                store.request_lock(
                    LockGrant::read(|_| panic!("a closed publication gate granted a read")),
                    LockTiming::Sync
                ),
                Err(TextStoreError::SyncLockUnavailable)
            );
            return;
        }
        let nested = Rc::clone(&store);
        let (len, selection, composition) = read(&store, move |session| {
            assert_eq!(
                nested.request_lock(
                    LockGrant::read(|_| panic!("a nested publication read ran")),
                    LockTiming::Sync
                ),
                Err(TextStoreError::SyncLockUnavailable)
            );
            (
                session.document_len(),
                session.selection(),
                session.composition(),
            )
        })
        .expect("a publication callback can synchronously read its document");
        self.events
            .borrow_mut()
            .push((phase, len, selection, composition));
    }

    fn queue_write(&self) {
        let store = self
            .store
            .upgrade()
            .expect("the fixture keeps its store alive");
        assert_eq!(
            store.request_lock(
                LockGrant::read_write(|_| panic!("a synchronous publication write ran")),
                LockTiming::Sync
            ),
            Err(TextStoreError::SyncLockUnavailable)
        );
        let completed = Rc::clone(&self.writes_completed);
        assert_eq!(
            store.request_lock(
                LockGrant::read_write(move |session| {
                    session
                        .insert_at_selection("!")
                        .expect("the caret is a valid insertion point");
                    completed.set(completed.get() + 1);
                }),
                LockTiming::Async
            ),
            Ok(LockOutcome::Deferred)
        );
    }
}

impl TextStoreObserver for PublicationObserver {
    fn publish_change(
        &self,
        change: TextStoreChange,
        publish: &mut dyn FnMut(&mut OwnerCalls),
        calls: &mut OwnerCalls,
    ) {
        assert!(matches!(
            change,
            TextStoreChange::Text(_) | TextStoreChange::Composition
        ));
        self.record("will");
        let first = !self.acted.replace(true);
        if first {
            match &self.behavior {
                PublicationBehavior::QueuedGrantFailure
                | PublicationBehavior::QueuedGrantClosesGate(_)
                | PublicationBehavior::QueuedGrantAppEdit(_) => {
                    let gate =
                        if let PublicationBehavior::QueuedGrantClosesGate(gate) = &self.behavior {
                            Some(gate.clone())
                        } else {
                            None
                        };
                    let edit = if let PublicationBehavior::QueuedGrantAppEdit(edit) = &self.behavior
                    {
                        Some(Rc::clone(edit))
                    } else {
                        None
                    };
                    assert_eq!(
                        self.store.upgrade().expect("live fixture").request_lock(
                            LockGrant::read_write(move |_| {
                                if let Some(edit) = edit {
                                    edit("latest");
                                }
                                if let Some(gate) = gate {
                                    gate.set_open(false);
                                }
                                panic!("queued grant failure");
                            }),
                            LockTiming::Async
                        ),
                        Ok(LockOutcome::Deferred)
                    );
                    self.queue_write();
                }
                PublicationBehavior::QueuedSettleFailure
                | PublicationBehavior::QueuedSettleAppEdit => {
                    self.queue_write();
                    self.queue_write();
                }
                PublicationBehavior::EditApplication(edit) => {
                    edit("latest");
                    self.queue_write();
                }
                PublicationBehavior::QueueWrite
                | PublicationBehavior::CloseGate(_)
                | PublicationBehavior::FailBefore
                | PublicationBehavior::FailAfter
                | PublicationBehavior::FailBeforeAndDid
                | PublicationBehavior::FailDidAndAfter => self.queue_write(),
                PublicationBehavior::CloseGateOnWill(gate) => {
                    self.queue_write();
                    gate.set_open(false);
                }
                PublicationBehavior::QueueCapacity => {
                    for _ in 0..DEFERRED_LOCK_CAPACITY {
                        self.queue_write();
                    }
                    assert_eq!(
                        self.store.upgrade().expect("live fixture").request_lock(
                            LockGrant::read_write(|_| panic!(
                                "an overflowing publication write ran"
                            )),
                            LockTiming::Async
                        ),
                        Err(TextStoreError::DeferredQueueFull)
                    );
                }
                PublicationBehavior::ReplaceObserver(observer) => self
                    .store
                    .upgrade()
                    .expect("live fixture")
                    .set_observer(Some(Rc::clone(observer) as Rc<dyn TextStoreObserver>)),
                _ => {}
            }
        }
        if matches!(self.behavior, PublicationBehavior::FailBefore) {
            panic!("publication before");
        }
        if matches!(self.behavior, PublicationBehavior::FailBeforeAndDid) {
            calls.run(|| panic!("publication before"));
        }
        if matches!(self.behavior, PublicationBehavior::Omit) {
            return;
        }
        publish(calls);
        if first {
            // Record this before assertions: an expected earlier failure
            // must not hide a later oracle panic in the shared ledger.
            self.completed_before_return
                .set(Some(self.writes_completed.get()));
            let queued = match &self.behavior {
                PublicationBehavior::QueuedSettleFailure
                | PublicationBehavior::QueuedSettleAppEdit => Some(2),
                PublicationBehavior::QueueCapacity => Some(DEFERRED_LOCK_CAPACITY),
                PublicationBehavior::QueueWrite
                | PublicationBehavior::QueuedGrantFailure
                | PublicationBehavior::QueuedGrantAppEdit(_)
                | PublicationBehavior::EditApplication(_)
                | PublicationBehavior::FailAfter
                | PublicationBehavior::FailBeforeAndDid
                | PublicationBehavior::FailDidAndAfter => Some(1),
                _ => None,
            };
            if let Some(queued) = queued {
                // A read can itself run queued grants. Count first, so it
                // cannot mask a write the publication failed to finish.
                assert_eq!(
                    self.writes_completed.get(),
                    queued,
                    "accepted writes finish before publish returns"
                );
                let store = self
                    .store
                    .upgrade()
                    .expect("the fixture keeps its store alive");
                let len = read(&store, |session| session.document_len())
                    .expect("the finished publication is readable");
                let expected_len = if matches!(
                    self.behavior,
                    PublicationBehavior::QueuedGrantAppEdit(_)
                        | PublicationBehavior::QueuedSettleAppEdit
                ) {
                    7
                } else if matches!(self.behavior, PublicationBehavior::EditApplication(_)) {
                    6 + queued
                } else {
                    5 + queued
                };
                assert_eq!(
                    len,
                    at(expected_len),
                    "the completed writes are visible before the observer returns"
                );
            }
        }
        if matches!(self.behavior, PublicationBehavior::Repeat) {
            publish(calls);
        }
        if matches!(
            self.behavior,
            PublicationBehavior::FailAfter | PublicationBehavior::FailDidAndAfter
        ) {
            panic!("publication after");
        }
    }

    fn text_changed(&self, _change: TextChange) {
        self.record("text did");
        if matches!(
            self.behavior,
            PublicationBehavior::FailBeforeAndDid | PublicationBehavior::FailDidAndAfter
        ) {
            panic!("publication did");
        }
    }

    fn selection_changed(&self) {
        self.record("selection did");
        if let PublicationBehavior::CloseGate(gate) = &self.behavior {
            gate.set_open(false);
        }
    }

    fn composition_changed(&self) {
        self.record("composition did");
    }

    fn layout_changed(&self) {}
    fn status_changed(&self) {}
}

fn application_publication_brackets_old_and_new_documents(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    for (gated, behavior) in [
        (false, PublicationBehavior::Normal),
        (true, PublicationBehavior::Normal),
        (false, PublicationBehavior::Omit),
        (false, PublicationBehavior::Repeat),
    ] {
        let store = fresh(fixture, "old");
        let observer = PublicationObserver::new(&store, behavior);
        store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
        if gated {
            within_transaction(&store, || {
                fixture.app_replace_all("intermediate");
                fixture.app_replace_all("new😀");
                assert!(observer.events.borrow().is_empty());
            });
            fixture.pump();
        } else {
            fixture.app_replace_all("new😀");
        }
        store.set_observer(None);
        ensure_eq(
            observer.events.take(),
            vec![
                ("will", at(3), Selection::collapsed(at(3)), None),
                ("text did", at(5), Selection::collapsed(at(5)), None),
                ("selection did", at(5), Selection::collapsed(at(5)), None),
            ],
            "before/after reads of the application publication",
        )?;
    }
    Ok(())
}

fn composition_only_application_changes_are_published(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "old");
    let composition = Composition {
        range: range(0, 3),
        hides_caret: false,
    };
    edit(&store, move |session| {
        session.set_composition(Some(composition))
    })?
    .map_err(|error| format!("marking the existing text: {error}"))?;
    let observer = PublicationObserver::new(&store, PublicationBehavior::Normal);
    store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
    within_transaction(&store, || {
        fixture.app_replace_all("");
        fixture.app_replace_all("old");
    });
    fixture.pump();
    store.set_observer(None);
    ensure_eq(
        observer.events.take(),
        vec![
            (
                "will",
                at(3),
                Selection::collapsed(at(3)),
                Some(composition),
            ),
            ("composition did", at(3), Selection::collapsed(at(3)), None),
            ("selection did", at(3), Selection::collapsed(at(3)), None),
        ],
        "composition-only publication with unchanged text and selection",
    )
}

fn publication_finishes_accepted_writes_and_keeps_the_first_failure(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    for (behavior, expected_failure, completed) in [
        (PublicationBehavior::QueueWrite, None, 1),
        (
            PublicationBehavior::FailBefore,
            Some("publication before"),
            1,
        ),
        (PublicationBehavior::FailAfter, Some("publication after"), 1),
        (
            PublicationBehavior::FailBeforeAndDid,
            Some("publication before"),
            1,
        ),
        (
            PublicationBehavior::FailDidAndAfter,
            Some("publication did"),
            1,
        ),
        (
            PublicationBehavior::QueuedSettleFailure,
            Some("queued settle failure"),
            2,
        ),
        (
            PublicationBehavior::QueuedGrantFailure,
            Some("queued grant failure"),
            1,
        ),
    ] {
        let store = fresh(fixture, "old");
        if matches!(behavior, PublicationBehavior::QueuedSettleFailure) {
            let failed = Cell::new(false);
            fixture.set_owner_hook(Some(Rc::new(move || {
                assert!(failed.replace(true), "queued settle failure");
            })));
        }
        let records_return = !matches!(behavior, PublicationBehavior::FailBefore);
        let observer = PublicationObserver::new(&store, behavior);
        store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
        let result = catch(|| fixture.app_replace_all("new😀"));
        ensure_eq(
            observer.writes_completed.get(),
            completed,
            "accepted writes finish before the application edit returns or raises",
        )?;
        let actual_failure = publication_failure(result);
        fixture.set_owner_hook(None);
        store.set_observer(None);
        ensure_eq(
            actual_failure.as_deref(),
            expected_failure,
            "first publication failure",
        )?;
        ensure_eq(
            observer.completed_before_return.get(),
            records_return.then_some(completed),
            "completion witnessed before publish returns, outside any caught failure",
        )?;
        ensure_eq(
            read(&store, |session| session.document_len())?,
            at(5 + completed),
            "accepted write completed without a manual pump",
        )?;
        ensure_eq(
            observer.events.borrow().len(),
            3,
            "one Will and both Did notices despite failures",
        )?;
        fixture.app_replace_all("next");
        ensure_eq(
            read(&store, |session| session.document_len())?,
            at(4),
            "the next application operation after containment",
        )?;
    }
    Ok(())
}

fn publication_failure(result: Result<(), CaughtPanic>) -> Option<String> {
    result.err().map(|caught| {
        caught
            .text()
            .unwrap_or("a non-string publication failure")
            .to_owned()
    })
}

fn publication_keeps_reentrant_application_edits_before_platform_writes(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "old");
    let observer = PublicationObserver::new(
        &store,
        PublicationBehavior::EditApplication(fixture.application_editor()),
    );
    store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
    fixture.app_replace_all("new😀");
    store.set_observer(None);
    let lengths: Vec<(&str, usize)> = observer
        .events
        .borrow()
        .iter()
        .map(|(phase, len, _, _)| (*phase, len.get()))
        .collect();
    ensure_eq(
        lengths,
        vec![
            ("will", 3),
            ("text did", 5),
            ("selection did", 5),
            ("will", 5),
            ("text did", 6),
            ("selection did", 6),
        ],
        "a reentrant application edit is published before a platform write",
    )?;
    ensure_eq(
        read(&store, |session| session.document_len())?,
        at(7),
        "the platform write follows the newer application edit",
    )
}

fn publication_finishes_with_its_captured_observer(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "old");
    let next = PublicationObserver::new(&store, PublicationBehavior::Normal);
    let first = PublicationObserver::new(
        &store,
        PublicationBehavior::ReplaceObserver(Rc::clone(&next)),
    );
    store.set_observer(Some(Rc::clone(&first) as Rc<dyn TextStoreObserver>));
    fixture.app_replace_all("new😀");
    ensure_eq(
        first.events.borrow().len(),
        3,
        "the old observer receives its entire transaction",
    )?;
    ensure_eq(
        next.events.borrow().len(),
        0,
        "the new observer receives no old transaction tail",
    )?;
    fixture.app_replace_all("next");
    store.set_observer(None);
    ensure_eq(
        next.events.borrow().len(),
        3,
        "the new observer receives the next transaction",
    )
}

fn publication_respects_the_queue_bound_and_a_closed_commit_gate(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "old");
    let observer = PublicationObserver::new(&store, PublicationBehavior::QueueCapacity);
    store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
    fixture.app_replace_all("new😀");
    store.set_observer(None);
    ensure_eq(
        observer.writes_completed.get(),
        DEFERRED_LOCK_CAPACITY,
        "every accepted bounded publication write completed",
    )?;
    ensure_eq(
        read(&store, |session| session.document_len())?,
        at(5 + DEFERRED_LOCK_CAPACITY),
        "the full bounded queue's writes",
    )?;

    enum GateClosure {
        Will,
        Did,
        FailingGrant,
    }
    for closes in [
        GateClosure::Will,
        GateClosure::Did,
        GateClosure::FailingGrant,
    ] {
        let store = fresh(fixture, "old");
        let gate = CommitGate::new();
        store.set_commit_gate(gate.clone());
        let behavior = match closes {
            GateClosure::Will => PublicationBehavior::CloseGateOnWill(gate.clone()),
            GateClosure::Did => PublicationBehavior::CloseGate(gate.clone()),
            GateClosure::FailingGrant => PublicationBehavior::QueuedGrantClosesGate(gate.clone()),
        };
        let observer = PublicationObserver::new(&store, behavior);
        store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
        let failure = publication_failure(catch(|| {
            fixture.app_replace_all("new😀");
        }));
        ensure_eq(
            failure.as_deref(),
            matches!(closes, GateClosure::FailingGrant).then_some("queued grant failure"),
            "the failure before the gate closed",
        )?;
        ensure_eq(
            observer.completed_before_return.get(),
            Some(0),
            "the closed-gate boundary is witnessed without an implicit pump",
        )?;
        ensure_eq(
            observer.delivered.borrow().clone(),
            vec!["will", "text did", "selection did"],
            "an admitted publication finishes its matched notices after gate closure",
        )?;
        ensure_eq(
            observer.writes_completed.get(),
            0,
            "a gate closed by Did prevents the queued write",
        )?;
        ensure_eq(
            store.request_lock(
                LockGrant::read(|_| panic!("a closed gate granted a read")),
                LockTiming::Sync,
            ),
            Err(TextStoreError::SyncLockUnavailable),
            "a read after the gate closed",
        )?;
        gate.set_open(true);
        fixture.pump();
        store.set_observer(None);
        ensure_eq(
            observer.writes_completed.get(),
            1,
            "the next real owner anchor delivers the accepted write",
        )?;
        ensure_eq(
            read(&store, |session| session.document_len())?,
            at(6),
            "the write after its gate reopened",
        )?;
    }
    Ok(())
}

/// The owner asks a store how many grants wait in it, to know whether it is owed a run: each accepted grant counts
/// from the request to its run, one that failed no more.
fn waiting_grants_are_counted(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "abc");
    ensure_eq(store.pending_grants(), 0, "grants waiting in a new store")?;
    let gate = CommitGate::new();
    store.set_commit_gate(gate.clone());
    gate.set_open(false);
    let failing = LockGrant::read(|_| panic!("a grant of the kit"));
    let accepted = [
        store.request_lock(failing, LockTiming::Async),
        store.request_lock(LockGrant::read(|_| ()), LockTiming::Async),
    ];
    ensure_eq(
        accepted,
        [const { Ok(LockOutcome::Deferred) }; 2],
        "async requests inside a transaction",
    )?;
    ensure_eq(store.pending_grants(), 2, "grants waiting for the anchor")?;
    gate.set_open(true);
    let mut left = Vec::new();
    for _ in 0..2 {
        let _ = catch(|| store.run_deferred_grants());
        left.push(store.pending_grants());
    }
    ensure_eq(left, vec![1, 0], "grants waiting after each run")
}

fn publication_reports_app_edits_from_failed_queued_work(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let mut failures = Vec::new();
    for in_settle in [false, true] {
        if let Err(failure) = queued_work_app_edit(fixture, in_settle) {
            failures.push(format!(
                "{}: {failure}",
                if in_settle { "settle" } else { "grant body" }
            ));
        }
    }
    ensure(failures.is_empty(), || failures.join("; "))
}

fn queued_work_app_edit(fixture: &mut dyn TextStoreFixture, in_settle: bool) -> Outcome {
    let store = fresh(fixture, "old");
    let edit = fixture.application_editor();
    let behavior = if in_settle {
        let failed = Cell::new(false);
        fixture.set_owner_hook(Some(Rc::new(move || {
            if !failed.replace(true) {
                edit("latest");
                panic!("queued settle failure");
            }
        })));
        PublicationBehavior::QueuedSettleAppEdit
    } else {
        PublicationBehavior::QueuedGrantAppEdit(edit)
    };
    let observer = PublicationObserver::new(&store, behavior);
    store.set_observer(Some(Rc::clone(&observer) as Rc<dyn TextStoreObserver>));
    let failure = publication_failure(catch(|| {
        fixture.app_replace_all("new😀");
    }));
    fixture.set_owner_hook(None);
    store.set_observer(None);
    ensure_eq(
        failure.as_deref(),
        Some(if in_settle {
            "queued settle failure"
        } else {
            "queued grant failure"
        }),
        "the first queued failure after an application edit",
    )?;
    ensure_eq(
        observer.completed_before_return.get(),
        Some(if in_settle { 2 } else { 1 }),
        "healthy tail completion before publication returns",
    )?;
    let lengths: Vec<(&str, usize)> = observer
        .events
        .borrow()
        .iter()
        .map(|(phase, len, _, _)| (*phase, len.get()))
        .collect();
    ensure_eq(
        lengths,
        vec![
            ("will", 3),
            ("text did", 5),
            ("selection did", 5),
            ("will", if in_settle { 6 } else { 5 }),
            ("text did", 6),
            ("selection did", 6),
        ],
        "the newer application document is announced before the healthy platform write",
    )?;
    expect_text(fixture, &store, range(0, 7), "latest!")
}

fn app_edits_reach_the_observer_with_utf16_ranges(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let store_observation = observe(&store);
    fixture.app_replace_all("x😀");
    store.set_observer(None);
    ensure_eq(
        store_observation.changes.borrow().clone(),
        vec![TextChange {
            start: at(0),
            old_end: at(CORPUS_LEN),
            new_end: at(3),
        }],
        "the observer's text changes for an app edit",
    )?;
    ensure_eq(
        store_observation.refused_inside_notification.get(),
        0,
        "notifications made while the store was locked",
    )
}

fn app_edits_inside_a_transaction_reach_the_observer_after_it(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, CORPUS);
    let store_observation = observe(&store);
    let mut heard_inside = None;
    within_transaction(&store, || {
        fixture.app_replace_all("x😀");
        heard_inside =
            Some(store_observation.changes.borrow().len() + store_observation.selections.get());
    });
    fixture.pump();
    store.set_observer(None);
    ensure_eq(
        heard_inside,
        Some(0),
        "notifications sent while the frame transaction was open",
    )?;
    ensure_eq(
        store_observation.changes.borrow().clone(),
        vec![TextChange {
            start: at(0),
            old_end: at(CORPUS_LEN),
            new_end: at(3),
        }],
        "the observer's text changes once the transaction closed",
    )?;
    ensure_eq(
        store_observation.refused_inside_notification.get(),
        0,
        "notifications during which the store refused a sync lock",
    )
}

fn one_session_is_one_owner_notification(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "");
    let before = fixture.owner_notifications();
    edit(&store, |session| {
        for text in ["a", "b", "c"] {
            let _ = session.insert_at_selection(text);
        }
    })?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications for one session of three edits",
    )
}

// ============================================================================
// Composition and the owner (version 2)
// ============================================================================

fn composition_over_a_selection_replaces_the_selection(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "abcd");
    let selected = edit(&store, |session| {
        session.set_selection(Selection {
            anchor: at(3),
            active: at(1),
        })
    })?;
    ensure_eq(selected, Ok(()), "set_selection(3 -> 1)")?;
    let (change, composed) = edit(&store, |session| {
        let change = session.insert_at_selection("か");
        let composed = session.set_composition(Some(Composition {
            range: range(1, 2),
            hides_caret: false,
        }));
        (change, composed)
    })?;
    ensure_eq(
        change,
        Ok(TextChange {
            start: at(1),
            old_end: at(3),
            new_end: at(2),
        }),
        "the composition's text inserted over the selection 1..3",
    )?;
    ensure_eq(composed, Ok(()), "set_composition(1..2)")?;
    let (composition, selection, len) = read(&store, |session| {
        (
            session.composition(),
            session.selection(),
            session.document_len(),
        )
    })?;
    ensure_eq(
        composition,
        Some(Composition {
            range: range(1, 2),
            hides_caret: false,
        }),
        "the composition that replaced the selection",
    )?;
    ensure_eq(
        selection,
        Selection::collapsed(at(2)),
        "the caret after the composed text",
    )?;
    ensure_eq(len, at(3), "the length once the selection was replaced")?;
    expect_text(fixture, &store, range(0, 3), "aかd")
}

fn composition_only_sessions_do_not_notify_the_owner(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "ab");
    let before = fixture.owner_notifications();
    let composing = |start, end| {
        Some(Composition {
            range: range(start, end),
            hides_caret: false,
        })
    };
    let started = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.insert_at_selection("とうきょう")?;
        session.set_composition(composing(2, 7))
    })?;
    ensure_eq(started, Ok(()), "the session starting a composition")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications after a session that only composed",
    )?;
    let converted = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.replace(range(2, 7), "東京")?;
        session.set_composition(composing(2, 4))
    })?;
    ensure_eq(converted, Ok(()), "the session converting the composition")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications after a conversion that is still composing",
    )?;
    let committed = edit(&store, |session| session.set_composition(None))?;
    ensure_eq(committed, Ok(()), "the session committing the composition")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications once the composition was committed",
    )?;
    expect_text(fixture, &store, range(0, 4), "ab東京")?;
    let cancelled = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.insert_at_selection("x")?;
        session.set_composition(composing(4, 5))?;
        session.replace(range(4, 5), "")?;
        session.set_composition(None)
    })?;
    ensure_eq(cancelled, Ok(()), "a session composing then removing \"x\"")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications after a cancelled composition",
    )?;
    expect_text(fixture, &store, range(0, 4), "ab東京")
}

/// Reconversion: the input method marks text the user already committed as
/// its composition and converts it again. Until it commits, the committed
/// text is still what the composition replaced, so the owner hears nothing;
/// the commit is one notification.
fn reconverting_committed_text_notifies_only_on_commit(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "東京");
    let before = fixture.owner_notifications();
    let composing = |end| {
        Some(Composition {
            range: range(0, end),
            hides_caret: false,
        })
    };
    let marked = edit(&store, move |session| session.set_composition(composing(2)))?;
    ensure_eq(
        marked,
        Ok(()),
        "marking the committed \"東京\" as the composition",
    )?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications after a session that only marked committed text",
    )?;
    let reconverted = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.replace(range(0, 2), "とうきょう")?;
        session.set_composition(composing(5))
    })?;
    ensure_eq(
        reconverted,
        Ok(()),
        "the session replacing the reconverted text",
    )?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications while the reconversion is still composing",
    )?;
    let committed = edit(&store, |session| session.set_composition(None))?;
    ensure_eq(committed, Ok(()), "the session committing the reconversion")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications once the reconversion was committed",
    )?;
    expect_text(fixture, &store, range(0, 5), "とうきょう")
}

/// A read-write grant that marks committed text and then panics: whatever
/// the store keeps of the session, its composition and what that stands for
/// agree, so ending the composition later is no committed-text change.
fn a_grant_that_panics_after_marking_leaves_the_committed_text(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "東京");
    let before = fixture.owner_notifications();
    let marked = Rc::new(Cell::new(false));
    let ran = Rc::clone(&marked);
    let unwound = catch(|| {
        let _ = store.request_lock(
            LockGrant::read_write(move |session| {
                let _ = session.set_composition(Some(Composition {
                    range: range(0, 2),
                    hides_caret: false,
                }));
                ran.set(true);
                panic!("the kit's grant failing after it marked the text");
            }),
            LockTiming::Sync,
        );
    });
    match unwound {
        Err(caught) if marked.get() => drop(caught),
        Err(caught) => caught.raise(),
        Ok(()) => return Err("a panicking grant did not unwind out of request_lock".to_owned()),
    }
    fixture.pump();
    let ended = edit(&store, |session| session.set_composition(None))?;
    ensure_eq(
        ended,
        Ok(()),
        "ending whatever composition the failed grant left",
    )?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications after a failed grant and an end of composition that changed no committed text",
    )?;
    expect_text(fixture, &store, range(0, 2), "東京")
}

/// An input method reconverts "abc", then moves its composition to the
/// adjacent "def": the two ranges only touch, so "def" stands for itself,
/// not for "abc" as well, and the committed text never changes.
fn moving_a_composition_to_adjacent_text_keeps_each_origin_apart(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let store = fresh(fixture, "abcdef");
    let before = fixture.owner_notifications();
    let composing = |start, end| {
        Some(Composition {
            range: range(start, end),
            hides_caret: false,
        })
    };
    let moved = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.set_composition(composing(0, 3))?;
        session.set_composition(composing(3, 6))
    })?;
    ensure_eq(moved, Ok(()), "marking 0..3, then the adjacent 3..6")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications after a session that only marked committed text",
    )?;
    let ended = edit(&store, |session| session.set_composition(None))?;
    ensure_eq(ended, Ok(()), "ending the composition over 3..6")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before,
        "owner notifications once the unchanged composition ended",
    )?;
    expect_text(fixture, &store, range(0, 6), "abcdef")
}

/// An input method reconverts "abcdef", then narrows its composition to
/// "abc", in the same session and in a later one: "def" leaves the
/// composition as the committed text it already was, so the composition
/// stands for "abc" alone and the committed text never changes.
fn narrowing_a_reconversion_keeps_the_committed_text(
    fixture: &mut dyn TextStoreFixture,
) -> Outcome {
    let composing = |start, end| {
        Some(Composition {
            range: range(start, end),
            hides_caret: false,
        })
    };
    for split in [false, true] {
        let store = fresh(fixture, "abcdef");
        let before = fixture.owner_notifications();
        if split {
            let marked = edit(&store, move |session| {
                session.set_composition(composing(0, 6))
            })?;
            ensure_eq(marked, Ok(()), "marking 0..6")?;
            fixture.pump();
        }
        let narrowed = edit(&store, move |session| -> Result<(), TextStoreError> {
            if !split {
                session.set_composition(composing(0, 6))?;
            }
            session.set_composition(composing(0, 3))
        })?;
        ensure_eq(narrowed, Ok(()), "narrowing the composition to 0..3")?;
        fixture.pump();
        ensure_eq(
            fixture.owner_notifications(),
            before,
            &format!("owner notifications after narrowing (split sessions: {split})"),
        )?;
        let ended = edit(&store, |session| session.set_composition(None))?;
        ensure_eq(ended, Ok(()), "ending the narrowed composition")?;
        fixture.pump();
        ensure_eq(
            fixture.owner_notifications(),
            before,
            &format!("owner notifications once it ended (split sessions: {split})"),
        )?;
        expect_text(fixture, &store, range(0, 6), "abcdef")?;
    }
    Ok(())
}

/// An input method inserts "abcd", composes "ab", then moves its
/// composition to the adjacent "cd", in one session: "ab" is committed, and
/// "cd", which the session inserted, is still new preedit, so the owner
/// hears of "ab" now and of "cd" once it commits.
fn marking_part_of_new_text_leaves_the_rest_new(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "");
    let before = fixture.owner_notifications();
    let composing = |start, end| {
        Some(Composition {
            range: range(start, end),
            hides_caret: false,
        })
    };
    let moved = edit(&store, move |session| -> Result<(), TextStoreError> {
        session.insert_at_selection("abcd")?;
        session.set_composition(composing(0, 2))?;
        session.set_composition(composing(2, 4))
    })?;
    ensure_eq(moved, Ok(()), "insert \"abcd\", mark 0..2, then 2..4")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications once \"ab\" was committed",
    )?;
    let ended = edit(&store, |session| session.set_composition(None))?;
    ensure_eq(ended, Ok(()), "committing \"cd\"")?;
    fixture.pump();
    ensure_eq(
        fixture.owner_notifications(),
        before + 2,
        "owner notifications once \"cd\" was committed",
    )?;
    expect_text(fixture, &store, range(0, 4), "abcd")
}

fn owner_notification_runs_after_release(fixture: &mut dyn TextStoreFixture) -> Outcome {
    let store = fresh(fixture, "");
    let outcomes = Rc::new(RefCell::new(Vec::new()));
    let (sink, weak) = (Rc::clone(&outcomes), Rc::downgrade(&store));
    fixture.set_owner_hook(Some(Rc::new(move || {
        if let Some(store) = weak.upgrade() {
            let outcome = store.request_lock(LockGrant::read(|_| {}), LockTiming::Sync);
            sink.borrow_mut().push(outcome);
        }
    })));
    let before = fixture.owner_notifications();
    let edited = edit(&store, |session| {
        session.insert_at_selection("a").map(|_| ())
    });
    // Taken before any anchor: the owner hears of the session before the
    // request that ran it returns.
    let heard = outcomes.take();
    fixture.set_owner_hook(None);
    ensure_eq(edited?, Ok(()), "insert_at_selection(\"a\")")?;
    ensure_eq(
        fixture.owner_notifications(),
        before + 1,
        "owner notifications for one committed edit",
    )?;
    ensure_eq(
        heard,
        vec![Ok(LockOutcome::Granted)],
        "sync lock requests made inside the owner notification, before the session's request returned",
    )
}

// ============================================================================
// Geometry
// ============================================================================

fn scalar_rects(store: &Rc<dyn TextStore>) -> Result<Vec<(Utf16Offset, Bounds<f64>)>, String> {
    let boundaries = scalar_boundaries(CORPUS);
    read(store, move |session| {
        boundaries
            .windows(2)
            .map(|pair| {
                let rect = session
                    .rect_for_range(Utf16Range::try_new(pair[0], pair[1]).expect("BUG: ascending"))
                    .map_err(|error| format!("rect_for_range({pair:?}): {error}"))?;
                Ok((pair[0], rect.bounds))
            })
            .collect::<Result<Vec<_>, String>>()
    })?
}

fn rects_advance_left_to_right(fixture: &mut dyn TextStoreFixture) -> Outcome {
    if !fixture.capabilities().geometry {
        return Ok(());
    }
    let store = fresh(fixture, CORPUS);
    let rects = scalar_rects(&store)?;
    for pair in rects.windows(2) {
        let ((first, a), (second, b)) = (pair[0], pair[1]);
        ensure(b.origin.x + 0.01 >= a.origin.x, || {
            format!("the rect at {second:?} ({b:?}) starts left of the one at {first:?} ({a:?})")
        })?;
    }
    let whole = read(&store, |session| {
        session.rect_for_range(range(0, CORPUS_LEN))
    })?
    .map_err(|error| format!("rect_for_range(whole): {error}"))?;
    ensure(whole.bounds.size.width > 0.0, || {
        format!("the whole text's rect has no width: {whole:?}")
    })
}

fn index_at_point_round_trips_rect_for_range(fixture: &mut dyn TextStoreFixture) -> Outcome {
    if !fixture.capabilities().geometry {
        return Ok(());
    }
    let store = fresh(fixture, CORPUS);
    let rects = scalar_rects(&store)?;
    for &(start, bounds) in &rects {
        // A scalar a layout draws with no width of its own has no interior
        // point to ask about.
        if bounds.size.width < 0.5 {
            continue;
        }
        let point = centre(bounds);
        let found = read(&store, move |session| {
            session.index_at_point(point, PointMode::EXACT)
        })?
        .map_err(|error| format!("index_at_point({point:?}) for {start:?}: {error}"))?;
        // The character the store names must be at or before the one asked
        // about (a layout may draw a cluster as one glyph), and its own rect
        // must contain the point.
        let Some(&(_, named)) = rects.iter().find(|(offset, _)| *offset == found) else {
            return Err(format!(
                "index_at_point({point:?}) for {start:?} answered {found:?}, not a scalar start"
            ));
        };
        ensure(found <= start, || {
            format!("index_at_point for {start:?} answered the later {found:?}")
        })?;
        ensure(
            named.origin.x <= point.x + 0.01 && point.x <= right(named) + 0.01,
            || {
                format!(
                    "index_at_point for {start:?} answered {found:?}, whose rect {named:?} misses {point:?}"
                )
            },
        )?;
    }
    Ok(())
}

/// Every combination of [`PointMode`]'s two choices, which TSF sets
/// independently.
const POINT_MODES: [PointMode; 4] = [
    PointMode::EXACT,
    PointMode {
        round_to_nearest_edge: true,
        nearest_when_outside: false,
    },
    PointMode {
        round_to_nearest_edge: false,
        nearest_when_outside: true,
    },
    PointMode::NEAREST,
];

/// Rounding decides a point inside a character's box, and only that; the
/// nearest-position choice decides a point outside every box, and only that.
fn index_at_point_reads_its_two_choices_apart(fixture: &mut dyn TextStoreFixture) -> Outcome {
    if !fixture.capabilities().geometry {
        return Ok(());
    }
    let store = fresh(fixture, CORPUS);
    let rects = scalar_rects(&store)?;
    let &(first, a) = rects.first().ok_or("the corpus has no scalar")?;
    let next = rects.get(1).map_or(at(CORPUS_LEN), |&(offset, _)| offset);
    let y = centre(a).y;
    // Three quarters across the first character: its end is the nearer edge.
    let inside = Point::new(a.origin.x + a.size.width * 0.75, y);
    let bounds = read(&store, |session| session.document_bounds())?
        .map_err(|error| format!("document_bounds: {error}"))?;
    let outside = Point::new(bounds.origin.x - 5.0, y);
    for mode in POINT_MODES {
        let found = read(&store, move |session| session.index_at_point(inside, mode))?;
        let wanted = if mode.round_to_nearest_edge {
            next
        } else {
            first
        };
        ensure_eq(
            found,
            Ok(wanted),
            &format!("inside the first box, {mode:?}"),
        )?;
        let found = read(&store, move |session| session.index_at_point(outside, mode))?;
        let wanted = if mode.nearest_when_outside {
            Ok(first)
        } else {
            Err(TextStoreError::PointOutside)
        };
        ensure_eq(found, wanted, &format!("left of the text, {mode:?}"))?;
    }
    Ok(())
}

fn index_at_point_never_splits_a_surrogate_pair(fixture: &mut dyn TextStoreFixture) -> Outcome {
    if !fixture.capabilities().geometry {
        return Ok(());
    }
    let store = fresh(fixture, CORPUS);
    let boundaries = scalar_boundaries(CORPUS);
    let bounds = read(&store, |session| session.document_bounds())?
        .map_err(|error| format!("document_bounds: {error}"))?;
    let y = centre(bounds).y;
    let (left, width) = (bounds.origin.x, bounds.size.width);
    for step in 0..=40_u8 {
        let x = left - 5.0 + (width + 10.0) * f64::from(step) / 40.0;
        let point = Point::new(x, y);
        for mode in POINT_MODES {
            let found = read(&store, move |session| session.index_at_point(point, mode))?;
            match found {
                Ok(offset) => ensure(boundaries.contains(&offset), || {
                    format!("index_at_point({point:?}, {mode:?}) = {offset:?}, inside a scalar")
                })?,
                Err(TextStoreError::PointOutside) if !mode.nearest_when_outside => {}
                Err(error) => return Err(format!("index_at_point({point:?}, {mode:?}): {error}")),
            }
        }
    }
    Ok(())
}

// ============================================================================
// Protected
// ============================================================================

fn protected_store_refuses_text_reads(fixture: &mut dyn TextStoreFixture) -> Outcome {
    if !fixture.capabilities().protected {
        return Ok(());
    }
    let store = fresh(fixture, CORPUS);
    ensure(store.status().protected, || {
        "a protected fixture's status is not protected".to_owned()
    })?;
    let (text, len) = read(&store, |session| {
        (session.text(range(0, 1)), session.document_len())
    })?;
    ensure_eq(
        text,
        Err(TextStoreError::Protected),
        "a protected text read",
    )?;
    ensure_eq(len, at(CORPUS_LEN), "a protected store's length")?;
    let replaced = edit(&store, |session| {
        session.replace(range(0, 1), "b").map(|_| ())
    })?;
    ensure_eq(replaced, Ok(()), "an edit on a protected store")
}
