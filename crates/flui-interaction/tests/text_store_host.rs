//! A presentation's text-input owner driving a pull-model host (ADR-0135):
//! which store the host serves, in what order, and how a composition is
//! committed when the host can or cannot do it.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point, Size};
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    TextInputBackend, TextInputClient, TextInputError, TextInputOwner,
};
use flui_platform::text::store::{
    CommitGate, CompositionEnd, LockGrant, LockOutcome, LockTiming, TextStore, TextStoreHost,
    TextStoreHostError, commit_composition_in_place, project_ime_event,
};
use flui_platform::{ImeEvent, PlatformTextInput, Unsupported, UnsupportedReason};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// A host that logs every call, answers completions as told, and can run a
/// callback inside its first focus call, as a text service reaching
/// application code does.
struct Host {
    log: Log,
    focused: RefCell<Option<Rc<dyn TextStore>>>,
    /// The stores whose composition the host ended, in order.
    completed: RefCell<Vec<Rc<dyn TextStore>>>,
    depth: Cell<u32>,
    nested: Cell<bool>,
    answer: Cell<Result<CompositionEnd, TextStoreHostError>>,
    inside_focus: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Calls (`"focus"`, `"complete"`) that panic once each, after their
    /// effect, as a host whose text service reached failing code does.
    panics: RefCell<Vec<&'static str>>,
    /// Whether a completion commits by a grant the host requests, as Android's does.
    commits_itself: Cell<bool>,
}

impl Host {
    fn new(log: &Log) -> Rc<Self> {
        Rc::new(Self {
            log: Rc::clone(log),
            focused: RefCell::new(None),
            completed: RefCell::new(Vec::new()),
            depth: Cell::new(0),
            nested: Cell::new(false),
            answer: Cell::new(Ok(CompositionEnd::Committed)),
            inside_focus: RefCell::new(None),
            panics: RefCell::new(Vec::new()),
            commits_itself: Cell::new(false),
        })
    }

    fn panic_if_told(&self, call: &'static str) {
        let told = {
            let mut panics = self.panics.borrow_mut();
            let position = panics.iter().position(|&panic| panic == call);
            position.map(|position| panics.remove(position))
        };
        if let Some(call) = told {
            std::panic::panic_any(call);
        }
    }

    fn enter(&self, call: &'static str) {
        if self.depth.get() > 0 {
            self.nested.set(true);
        }
        self.depth.set(self.depth.get() + 1);
        self.log.borrow_mut().push(call);
    }

    fn leave(&self) {
        self.depth.set(self.depth.get() - 1);
    }

    fn focuses(&self, store: &Rc<InMemoryTextStore>) -> bool {
        let store: Rc<dyn TextStore> = store.clone(); // compared through the erased contract the host holds.
        self.focused
            .borrow()
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, &store))
    }

    fn completed(&self, store: &Rc<InMemoryTextStore>) -> usize {
        let store: Rc<dyn TextStore> = store.clone();
        self.completed
            .borrow()
            .iter()
            .filter(|completed| Rc::ptr_eq(completed, &store))
            .count()
    }
}

impl TextStoreHost for Host {
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        self.enter(if store.is_some() { "focus" } else { "unfocus" });
        *self.focused.borrow_mut() = store;
        let inside = self.inside_focus.borrow_mut().take();
        if let Some(inside) = inside {
            inside();
        }
        self.leave();
        self.panic_if_told("focus");
    }

    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        self.enter("complete");
        self.leave();
        let focused = self
            .focused
            .borrow()
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, store));
        if !focused {
            return Err(TextStoreHostError::NotFocused);
        }
        self.completed.borrow_mut().push(Rc::clone(store));
        self.panic_if_told("complete");
        if self.commits_itself.get() {
            let _ = commit_composition_in_place(&**store, |_| {}).expect("the store takes it");
        }
        self.answer.get()
    }

    fn show_keyboard(&self, _: &Rc<dyn TextStore>) {
        self.enter("show keyboard");
        self.leave();
    }
}

fn pull_owner() -> (Rc<TextInputOwner>, Rc<Host>, Log) {
    let log = Log::default();
    let host = Host::new(&log);
    let backend = TextInputBackend::Pull(host.clone());
    (TextInputOwner::new(backend), host, log)
}

fn client(store: &Rc<InMemoryTextStore>) -> TextInputClient {
    TextInputClient::new(store.clone())
}

/// Type "かな" after "ab" through the push projection, leaving it composing.
fn composing_store() -> Rc<InMemoryTextStore> {
    let store = InMemoryTextStore::new("ab");
    store.set_commit_gate(CommitGate::new());
    let applied = project_ime_event(
        &*store,
        &ImeEvent::Preedit {
            text: "かな".to_owned(),
            cursor: Some((0, 0)),
        },
        drop,
    );
    assert_eq!(applied, Ok(LockOutcome::Granted), "preedit applies");
    assert!(store.composition().is_some(), "test setup composes");
    store
}

fn calls(log: &Log) -> Vec<&'static str> {
    log.borrow().clone()
}

fn attach_replace_and_detach_move_the_host_focus() {
    let (owner, host, log) = pull_owner();
    let handle = owner.handle();
    let (a, b) = (InMemoryTextStore::new("a"), InMemoryTextStore::new("b"));
    handle.attach(client(&a)).expect("pull owner attaches");
    assert!(host.focuses(&a));
    let token = handle.attach(client(&b)).expect("replacement");
    assert!(host.focuses(&b));
    handle
        .set_cursor_area(Bounds::new(Point::new(1.0, 2.0), Size::new(3.0, 4.0)))
        .expect("a pull owner accepts the area and has nowhere to send it");
    let _ = handle.detach(token).expect("detach");
    assert!(host.focused.borrow().is_none());
    assert_eq!(
        calls(&log),
        ["focus", "complete", "focus", "unfocus"],
        "a replacement completes the outgoing composition before the incoming focus"
    );
}

fn host_operations_in_a_frame_wait_for_the_anchor_and_run_first() {
    let (owner, host, log) = pull_owner();
    let store = InMemoryTextStore::new("");
    owner.set_transaction_open(true);
    owner
        .handle()
        .attach(client(&store))
        .expect("attach in frame");
    let granted = Rc::clone(&log);
    let outcome = store
        .request_lock(
            LockGrant::read(move |_| granted.borrow_mut().push("grant")),
            LockTiming::Async,
        )
        .expect("queued behind the frame");
    assert_eq!(outcome, LockOutcome::Deferred);
    assert!(calls(&log).is_empty(), "nothing reaches the host mid-frame");
    owner.set_transaction_open(false);
    owner.run_deferred_grants();
    assert_eq!(calls(&log), ["focus", "grant"]);
    assert!(host.focuses(&store));
}

fn an_abandoned_completion_commits_the_composition_in_place() {
    for answer in [
        Ok(CompositionEnd::Abandoned),
        Err(TextStoreHostError::Unsupported(Unsupported::new(
            UnsupportedReason::NoWindow,
        ))),
    ] {
        let (owner, host, log) = pull_owner();
        let store = composing_store();
        let text = store.text();
        owner.handle().attach(client(&store)).expect("attach");
        host.answer.set(answer);
        owner.complete_composition();
        assert_eq!(calls(&log), ["focus", "complete"], "{answer:?}");
        assert_eq!(store.composition(), None, "{answer:?}: committed in place");
        assert_eq!(store.text(), text, "{answer:?}: the composed text stays");
    }
}

fn a_committed_or_deferred_completion_is_left_to_the_host() {
    for answer in [CompositionEnd::Committed, CompositionEnd::Deferred] {
        let (owner, host, log) = pull_owner();
        let store = composing_store();
        owner.handle().attach(client(&store)).expect("attach");
        host.answer.set(Ok(answer));
        owner.complete_composition();
        assert_eq!(calls(&log), ["focus", "complete"], "{answer:?}");
        assert!(
            store.composition().is_some(),
            "{answer:?}: the host owns the outcome"
        );
    }
}

fn a_completion_queued_in_a_frame_keeps_its_store_after_detach() {
    let (owner, host, log) = pull_owner();
    let handle = owner.handle();
    let store = composing_store();
    let token = handle.attach(client(&store)).expect("attach");
    host.answer.set(Ok(CompositionEnd::Abandoned));
    owner.set_transaction_open(true);
    handle.complete_composition(token).expect("owner open");
    let _ = handle.detach(token).expect("detach in frame");
    assert_eq!(calls(&log), ["focus"]);
    owner.set_transaction_open(false);
    owner.run_deferred_grants();
    assert_eq!(calls(&log), ["focus", "complete", "unfocus"]);
    assert_eq!(
        store.composition(),
        None,
        "the detached field's composition is still committed"
    );
}

fn a_host_call_reaching_the_owner_is_queued_until_it_returns() {
    let (owner, host, log) = pull_owner();
    let handle = owner.handle();
    let (a, b) = (InMemoryTextStore::new("a"), InMemoryTextStore::new("b"));
    let reentrant = handle.clone();
    let weak = Rc::downgrade(&owner);
    let second = b.clone();
    *host.inside_focus.borrow_mut() = Some(Box::new(move || {
        weak.upgrade().expect("owner alive").complete_composition();
        reentrant.attach(client(&second)).expect("reentrant attach");
    }));
    handle.attach(client(&a)).expect("attach");
    assert!(!host.nested.get(), "no host call ran inside another");
    // The reentrant completion, then the replacement's own completion of
    // the outgoing store, then the incoming focus.
    assert_eq!(calls(&log), ["focus", "complete", "complete", "focus"]);
    assert!(host.focuses(&b));
}

fn close_completes_queued_compositions_then_unfocuses() {
    let (owner, _host, log) = pull_owner();
    let handle = owner.handle();
    let store = composing_store();
    let token = handle.attach(client(&store)).expect("attach");
    owner.set_transaction_open(true);
    owner.complete_composition();
    owner.close();
    assert_eq!(calls(&log), ["focus", "complete", "unfocus"]);
    assert_eq!(
        handle.complete_composition(token),
        Err(TextInputError::Closed)
    );
}

/// Focus moves from C to A and A's composition is completed, all inside one
/// frame, and the window closes before the anchor: the close applies the
/// queued operations in order, so C's composition is completed by the
/// replacement before A's focus, and A's completion reaches A.
fn close_applies_a_queued_focus_change_before_its_completion() {
    let (owner, host, log) = pull_owner();
    let handle = owner.handle();
    let (c, a) = (composing_store(), composing_store());
    handle.attach(client(&c)).expect("attach C");
    owner.set_transaction_open(true);
    handle.attach(client(&a)).expect("move to A in the frame");
    owner.complete_composition();
    owner.close();
    assert_eq!(
        calls(&log),
        ["focus", "complete", "focus", "complete", "unfocus"]
    );
    assert_eq!(host.completed(&a), 1, "A's composition is completed");
    assert_eq!(host.completed(&c), 1, "C's is completed once, by the move");
}

/// A push platform that logs its calls.
#[derive(Default)]
struct Push(RefCell<Vec<&'static str>>);

impl PlatformTextInput for Push {
    fn set_ime_allowed(&self, allowed: bool) {
        self.0
            .borrow_mut()
            .push(if allowed { "enable" } else { "disable" });
    }
    fn set_ime_cursor_area(&self, _: Bounds<f64>) {}
    fn set_field_status(&self, _status: flui_platform::text::store::TextStoreStatus) {}

    fn discard_composition(&self) {
        self.0.borrow_mut().push("discard");
    }
}

/// A push platform's composition is committed in place, and the platform is
/// told to forget its own copy, so its input method never commits it again.
fn push_and_storeless_backends_commit_in_place() {
    let platform = Rc::new(Push::default());
    let owner = TextInputOwner::new(TextInputBackend::Push(platform.clone()));
    let handle = owner.handle();
    let store = composing_store();
    let text = store.text();
    let token = handle.attach(client(&store)).expect("attach");
    owner.complete_composition();
    assert_eq!(store.composition(), None);
    assert_eq!(store.text(), text);
    let _ = handle.detach(token).expect("detach");
    assert_eq!(
        handle.complete_composition(token),
        Ok(()),
        "a stale token is a no-op"
    );
    assert_eq!(*platform.0.borrow_mut(), ["enable", "discard", "disable"]);

    let none = TextInputOwner::new(TextInputBackend::Unsupported);
    assert_eq!(
        none.handle().attach(client(&InMemoryTextStore::new(""))),
        Err(TextInputError::Unsupported)
    );
}

/// A grant ahead of the commit in place fails, as the field loses the input: the commit waits in the
/// store's queue, and the owner runs it at its next anchor.
fn a_commit_behind_a_failing_grant_runs_for_a_field_that_was_left() {
    let (pull, host, _log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Abandoned));
    let push = TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())));
    for (model, owner) in [("pull", pull), ("push", push)] {
        let left = composing_store();
        owner.handle().attach(client(&left)).expect("attach");
        let gate = CommitGate::new();
        left.set_commit_gate(gate.clone());
        gate.set_open(false);
        let _ = left
            .request_lock(
                LockGrant::read(|_| panic!("the grant ahead")),
                LockTiming::Async,
            )
            .expect("the queue has room");
        gate.set_open(true);

        let next = InMemoryTextStore::new("");
        owner
            .handle()
            .attach(client(&next))
            .expect("the failure is kept for the owner's turn");
        assert!(left.composition().is_some(), "{model}: the commit waits");
        expect_panic("the grant ahead", || {
            let _ = owner.run_deferred_grants();
        });
        assert_eq!(left.composition(), None, "{model}");
    }
}

/// A host that fails is asked once more, and has its store commit where it fails again. The commit
/// is made then and owes nothing: a close cancels what the platform queued in that store behind a
/// later frame, as it does in any other.
fn a_host_that_fails_is_asked_once_more_before_its_store_commits() {
    for failures in [1, 2] {
        let (owner, host, log) = pull_owner();
        host.commits_itself.set(true);
        let store = composing_store();
        let text = store.text();
        owner.handle().attach(client(&store)).expect("attach");
        host.panics.borrow_mut().extend(vec!["complete"; failures]);
        expect_panic("complete", || owner.complete_composition());
        assert_eq!(calls(&log), ["focus", "complete", "complete"]);
        assert_eq!(store.composition(), None, "{failures}");
        assert_eq!(store.text(), text);

        owner.set_transaction_open(true);
        let ran = Rc::new(Cell::new(false));
        let platform = Rc::clone(&ran);
        let write = LockGrant::read_write(move |_| platform.set(true));
        assert_eq!(
            store.request_lock(write, LockTiming::Async),
            Ok(LockOutcome::Deferred),
            "the frame is open"
        );
        owner.close();
        assert!(!ran.get(), "{failures}: the platform's write ran");
    }
}

/// A host commits by a grant of its own, and grants ahead of it fail out of its request: the next
/// request runs what the failed one queued, the host's second or the owner's, and where all three
/// fail the next anchor does.
fn a_commit_a_failing_host_queued_runs_for_a_field_that_was_left() {
    for failing in [1, 2, 3] {
        let (owner, host, _log) = pull_owner();
        host.commits_itself.set(true);
        let left = composing_store();
        owner.handle().attach(client(&left)).expect("attach");
        let gate = CommitGate::new();
        left.set_commit_gate(gate.clone());
        gate.set_open(false);
        for _ in 0..failing {
            let _ = left
                .request_lock(
                    LockGrant::read(|_| panic!("the grant ahead")),
                    LockTiming::Async,
                )
                .expect("the queue has room");
        }
        gate.set_open(true);

        owner
            .handle()
            .attach(client(&InMemoryTextStore::new("")))
            .expect("the failure is kept for the owner's turn");
        assert_eq!(left.composition().is_some(), failing == 3, "{failing}");
        expect_panic("the grant ahead", || {
            let _ = owner.run_deferred_grants();
        });
        assert_eq!(left.composition(), None, "{failing}");
    }
}

#[test]
fn the_owner_drives_its_text_store_host() {
    let cases: &[(&str, fn())] = &[
        (
            "focus follows attach",
            attach_replace_and_detach_move_the_host_focus,
        ),
        (
            "frame defers host operations",
            host_operations_in_a_frame_wait_for_the_anchor_and_run_first,
        ),
        (
            "abandoned completion",
            an_abandoned_completion_commits_the_composition_in_place,
        ),
        (
            "host-owned completion",
            a_committed_or_deferred_completion_is_left_to_the_host,
        ),
        (
            "queued completion keeps its store",
            a_completion_queued_in_a_frame_keeps_its_store_after_detach,
        ),
        (
            "reentry is queued",
            a_host_call_reaching_the_owner_is_queued_until_it_returns,
        ),
        ("close", close_completes_queued_compositions_then_unfocuses),
        (
            "close applies a queued focus change",
            close_applies_a_queued_focus_change_before_its_completion,
        ),
        ("push and none", push_and_storeless_backends_commit_in_place),
        (
            "a commit behind a failing grant",
            a_commit_behind_a_failing_grant_runs_for_a_field_that_was_left,
        ),
        (
            "a failing host is asked again",
            a_host_that_fails_is_asked_once_more_before_its_store_commits,
        ),
        (
            "a failing host had queued its own commit",
            a_commit_a_failing_host_queued_runs_for_a_field_that_was_left,
        ),
    ];
    run_rows(cases);
}

/// Run `run`, which must propagate the panic `expected`.
fn expect_panic(expected: &str, run: impl FnOnce()) {
    let payload = catch_unwind(AssertUnwindSafe(run)).expect_err("the panic propagates");
    assert_eq!(
        flui_foundation::panic::payload_text(&*payload),
        Some(expected)
    );
    flui_foundation::panic::discard_payload(payload);
}

/// Both queued host operations would panic during a close: the first
/// failure propagates, the completion behind it is retired rather than run,
/// and the host is still told `None`. A close keeps its own containment
/// (ADR-0123); the host calls the owner makes otherwise are rows of the
/// owner-code matrix (`owner_code_is_contained_at_every_point`).
#[test]
fn two_panicking_host_operations_in_a_close_still_unfocus() {
    let (owner, host, log) = pull_owner();
    let handle = owner.handle();
    let a = composing_store();
    owner.set_transaction_open(true);
    handle.attach(client(&a)).expect("focus A in the frame");
    owner.complete_composition();
    host.panics.borrow_mut().extend(["focus", "complete"]);
    expect_panic("focus", || owner.close());
    assert_eq!(calls(&log), ["focus", "unfocus"]);
    assert_eq!(host.completed(&a), 0);
    assert!(host.focused.borrow().is_none());
    assert_eq!(
        handle.attach(client(&InMemoryTextStore::new(""))),
        Err(TextInputError::Closed),
        "the next operation sees the close"
    );
}

fn run_rows(cases: &[(&str, fn())]) {
    let mut failed = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(case)) {
            failed.push(name);
            flui_foundation::panic::discard_payload(payload);
        }
    }
    assert!(failed.is_empty(), "failed cases: {failed:?}");
}
