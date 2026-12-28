//! A presentation's text-input owner driving a pull-model host (ADR-0135):
//! which store the host serves, in what order, and how a composition is
//! committed when the host can or cannot do it.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point, Size};
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    ClientToken, TextInputBackend, TextInputClient, TextInputError, TextInputHandle, TextInputOwner,
};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    CommitGate, CompositionEnd, DEFERRED_LOCK_CAPACITY, LockGrant, LockOutcome, LockTiming,
    PressTarget, TextChange, TextStore, TextStoreError, TextStoreHost, TextStoreHostError,
    TextStoreObserver, TextStoreStatus, commit_composition_in_place, project_ime_event,
};
use flui_platform::{ImeEvent, PlatformTextInput, Unsupported, UnsupportedReason};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// A host that logs every call, answers completions as told, and can run a
/// callback inside its first focus call or completion, as a text service reaching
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
    inside_complete: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Whether it commits in place what a field still composes as it stops serving it, as the hosts do that keep a
    /// copy of the text.
    commits_as_it_leaves: Cell<bool>,
    /// Whether it ends a composition by a grant of its own, as a host does that answers a text service.
    commits_by_grant: Cell<bool>,
    /// Calls (`"focus"`, `"complete"`) that panic once each, after their
    /// effect, as a host whose text service reached failing code does.
    panics: RefCell<Vec<&'static str>>,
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
            inside_complete: RefCell::new(None),
            commits_as_it_leaves: Cell::new(false),
            commits_by_grant: Cell::new(false),
            panics: RefCell::new(Vec::new()),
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
        let left = std::mem::replace(&mut *self.focused.borrow_mut(), store);
        if let Some(left) = left
            && self.commits_as_it_leaves.get()
        {
            // A field of a window that closed refuses it.
            let committed = commit_composition_in_place(&*left, |refused| panic!("{refused}"));
            assert!(
                matches!(committed, Ok(_) | Err(TextStoreError::Detached)),
                "{committed:?}"
            );
        }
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
        let inside = self.inside_complete.borrow_mut().take();
        if let Some(inside) = inside {
            inside();
        }
        self.panic_if_told("complete");
        if self.commits_by_grant.get() {
            let committed = commit_composition_in_place(&**store, |refused| panic!("{refused}"));
            assert!(committed.is_ok(), "{committed:?}");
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

type MakesOwner = fn() -> Rc<TextInputOwner>;

/// Who writes the commit of a field that is left.
const WRITERS: [(&str, MakesOwner); 3] = [
    ("in place", || {
        let (owner, host, _log) = pull_owner();
        host.answer.set(Ok(CompositionEnd::Abandoned));
        owner
    }),
    ("by the host's grant", || {
        let (owner, host, _log) = pull_owner();
        host.commits_by_grant.set(true);
        owner
    }),
    ("push", || {
        TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())))
    }),
];

/// A field of `owner` that composes and has the input. Answers its text.
fn focused(owner: &Rc<TextInputOwner>) -> Rc<InMemoryTextStore> {
    let text = composing_store();
    let field = Field {
        text: Rc::clone(&text),
        owner: owner.handle(),
    };
    let attached = owner.handle().attach(TextInputClient::new(Rc::new(field)));
    attached.expect("attach");
    text
}

/// Another field of `owner` takes the input.
fn leave(owner: &Rc<TextInputOwner>) {
    let next = InMemoryTextStore::new("");
    owner
        .handle()
        .attach(client(&next))
        .expect("a failure is kept for the owner's turn");
}

/// Application code that is due in the store of a field that loses the input fails: a grant queued before, or
/// the observer of an edit not yet reported. Its composition is committed in the same turn all the same, however
/// often that code fails and whoever writes the commit, and the first failure is reported at the owner's next
/// turn.
fn a_field_that_is_left_commits_behind_code_that_fails() {
    fn one_grant(store: &InMemoryTextStore) {
        failing_grant(store, "the first");
    }
    fn a_queue_full_of_grants(store: &InMemoryTextStore) {
        failing_grant(store, "the first");
        for _ in 1..DEFERRED_LOCK_CAPACITY {
            failing_grant(store, "a later one");
        }
    }
    fn an_edit_and_a_grant(store: &InMemoryTextStore) {
        store.set_observer(Some(Rc::new(FailsOnce(Cell::new(false)))));
        store.app_replace(Utf16Range::collapsed(Utf16Offset::new(0)), "A");
        failing_grant(store, "a later one");
    }
    type Ahead = fn(&InMemoryTextStore);
    let ahead: [(&str, Ahead); 3] = [
        ("one grant", one_grant),
        ("a queue full of grants", a_queue_full_of_grants),
        ("an edit not yet reported", an_edit_and_a_grant),
    ];
    for (writer, owner) in WRITERS {
        for (name, fails) in ahead {
            let row = format!("{writer}, {name}");
            let owner = owner();
            let left = focused(&owner);
            let gate = CommitGate::new();
            left.set_commit_gate(gate.clone());
            gate.set_open(false);
            fails(&left);
            gate.set_open(true);

            leave(&owner);
            assert_eq!(left.composition(), None, "{row}");
            expect_panic("the first", || {
                let _ = owner.run_deferred_grants();
            });
            assert_eq!(owner.run_deferred_grants(), 0, "{row}: nothing is left");
        }
    }
}

/// The field is left from inside a grant of its own, which then fails: what commits it waits in the store, and
/// the owner runs it at its next anchor, whoever queued it.
fn a_field_left_from_inside_a_failing_grant_commits_at_the_anchor() {
    for (writer, owner) in WRITERS {
        let owner = owner();
        let left = focused(&owner);
        expect_panic("the grant", || {
            let owner = Rc::clone(&owner);
            let leaves = LockGrant::read(move |_| {
                leave(&owner);
                panic!("the grant");
            });
            let _ = left.request_lock(leaves, LockTiming::Sync);
        });
        assert!(left.composition().is_some(), "{writer}: the commit waits");
        let _ = owner.run_deferred_grants();
        assert_eq!(left.composition(), None, "{writer}");
    }
}

/// A frame holds the end of a composition back, and grants that fail wait ahead of it. The next anchor gets
/// through them, and so does a close in its place.
fn a_composition_ended_in_a_frame_is_committed_behind_grants_that_fail() {
    type Ends = fn(&TextInputOwner);
    let ends: [(&str, Ends); 2] = [
        ("the anchor", |owner| {
            owner.set_transaction_open(false);
            let _ = owner.run_deferred_grants();
        }),
        ("a close", |owner| owner.close()),
    ];
    for (writer, owner) in WRITERS {
        for (name, end) in ends {
            let owner = owner();
            let left = focused(&owner);
            owner.set_transaction_open(true);
            failing_grant(&left, "the first");
            failing_grant(&left, "the second");
            owner.complete_composition();
            assert!(left.composition().is_some(), "the frame is open");
            expect_panic("the first", || end(&owner));
            assert_eq!(left.composition(), None, "{writer}, {name}");
        }
    }
}

/// Queue `body` in the store as a grant that a frame held back and no anchor ran: it waits, with the gate open,
/// ahead of whatever the owner asks for next.
fn queue_ahead(owner: &TextInputOwner, store: &InMemoryTextStore, body: impl FnOnce() + 'static) {
    owner.set_transaction_open(true);
    let queued = store.request_lock(LockGrant::read(move |_| body()), LockTiming::Async);
    assert_eq!(queued, Ok(LockOutcome::Deferred));
    owner.set_transaction_open(false);
}

/// A grant ahead of a completion closes the owner: the store commits in place, for the work was accepted while the
/// owner was open. A host was told by then that no field has the focus, and is asked for nothing more.
fn a_close_ahead_of_a_completion_leaves_it_to_the_store() {
    let (pull, _host, log) = pull_owner();
    let push = TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())));
    for owner in [pull, push] {
        let left = focused(&owner);
        let closes = Rc::clone(&owner);
        queue_ahead(&owner, &left, move || closes.close());
        owner.complete_composition();
        assert_eq!(left.composition(), None, "{owner:?}");
    }
    assert_eq!(calls(&log), ["focus", "unfocus"]);
}

/// A grant ahead of a completion begins a frame, in which no host is called: it is asked at the anchor.
fn a_host_waits_for_a_frame_begun_ahead_of_its_completion() {
    let (owner, host, log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Abandoned));
    let left = focused(&owner);
    let begins = Rc::clone(&owner);
    queue_ahead(&owner, &left, move || begins.set_transaction_open(true));

    owner.complete_composition();
    assert_eq!(calls(&log), ["focus"]);
    assert!(left.composition().is_some(), "the frame is open");
    owner.set_transaction_open(false);
    let _ = owner.run_deferred_grants();
    assert_eq!(calls(&log), ["focus", "complete"]);
    assert_eq!(left.composition(), None);
}

/// The window begins to close from inside a grant ahead of a completion, and a frame begins there: the commit waits
/// behind the frame, and the close that follows runs it.
fn a_commit_of_an_owner_that_was_withdrawn_is_run_by_its_close() {
    let (pull, _host, _log) = pull_owner();
    let push = TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())));
    for owner in [pull, push] {
        let left = focused(&owner);
        let closing = Rc::clone(&owner);
        queue_ahead(&owner, &left, move || {
            flui_interaction::__runtime::withdraw_text_input(&closing);
            closing.set_transaction_open(true);
        });
        owner.complete_composition();
        assert!(left.composition().is_some(), "the frame is open");
        owner.close();
        assert_eq!(left.composition(), None, "{owner:?}");
    }
}

/// A host that is inside a call of the platform puts the end of a composition off until that call returns. No turn
/// follows a close, so the store commits in place then.
fn a_close_does_not_wait_for_a_host_that_puts_a_completion_off() {
    let (owner, host, log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Deferred));
    let left = focused(&owner);
    owner.set_transaction_open(true);
    owner.complete_composition();
    owner.close();
    assert_eq!(calls(&log), ["focus", "complete", "unfocus"]);
    assert_eq!(left.composition(), None);
}

/// The host puts the end of a composition off, and the window closes before the platform's call returns: the close
/// commits it, now or, where a grant runs on the store, right behind that grant. A store gone by then is passed over.
fn a_completion_put_off_before_a_close_is_committed_by_it() {
    let (owner, host, log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Deferred));
    let gone = focused(&owner);
    owner.complete_composition();
    let left = focused(&owner);
    host.completed.borrow_mut().clear();
    let held = Rc::downgrade(&gone);
    drop(gone);
    assert!(held.upgrade().is_none(), "nobody holds the first field");
    owner.complete_composition();
    owner.complete_composition();
    assert!(left.composition().is_some(), "the host still owes it");
    let closing = Rc::clone(&owner);
    let read = Rc::downgrade(&left);
    let grant = LockGrant::read(move |_| {
        closing.close();
        let left = read.upgrade().expect("the test keeps the store");
        assert!(left.composition().is_some(), "a grant is running");
    });
    let granted = left.request_lock(grant, LockTiming::Sync);
    assert_eq!(granted, Ok(LockOutcome::Granted));
    assert_eq!(left.composition(), None);
    assert_eq!(calls(&log).last(), Some(&"unfocus"));
}

/// The owner closes from inside the host's call, which answers after that that it puts the completion off.
fn a_completion_put_off_as_the_owner_closes_is_committed() {
    let (owner, host, _log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Deferred));
    let left = focused(&owner);
    let closing = Rc::clone(&owner);
    *host.inside_complete.borrow_mut() = Some(Box::new(move || closing.close()));
    owner.complete_composition();
    assert_eq!(left.composition(), None);
}

/// Application code that fails takes no word put off with it, be it a grant ahead in the same store or the completion of
/// another field, asked for later.
fn a_failure_at_a_close_takes_no_word_the_host_had_put_off() {
    let fails_ahead = |owner: &TextInputOwner, _: &Host, left: &InMemoryTextStore| {
        owner.set_transaction_open(true);
        failing_grant(left, "ahead");
    };
    let fails_after = |owner: &Rc<TextInputOwner>, host: &Host| {
        let _next = focused(owner);
        owner.set_transaction_open(true);
        owner.complete_composition();
        host.panics.borrow_mut().push("complete");
    };
    for ahead in [true, false] {
        let (owner, host, _log) = pull_owner();
        host.answer.set(Ok(CompositionEnd::Deferred));
        let left = focused(&owner);
        owner.complete_composition();
        if ahead {
            fails_ahead(&owner, &host, &left);
        } else {
            fails_after(&owner, &host);
        }
        expect_panic(if ahead { "ahead" } else { "complete" }, || owner.close());
        assert_eq!(left.composition(), None, "the grant ahead: {ahead}");
    }
}

/// The completion is put off from inside a grant that fails, with another that fails behind it: the close runs what
/// the store owes, and then commits.
fn a_word_put_off_inside_a_grant_that_fails_is_committed_by_the_close() {
    let (owner, host, _log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Deferred));
    let left = focused(&owner);
    let (asks, inside) = (Rc::clone(&owner), Rc::downgrade(&left));
    let grant = LockGrant::read(move |_| {
        failing_grant(&inside.upgrade().expect("the test keeps it"), "behind");
        asks.complete_composition();
        panic!("the grant");
    });
    expect_panic("the grant", || {
        let _ = left.request_lock(grant, LockTiming::Sync);
    });
    assert!(left.composition().is_some(), "nobody ended it yet");
    expect_panic("behind", || owner.close());
    assert_eq!(left.composition(), None);
}

/// Anchors pass between the host's answer and the close, one of them from inside a grant on the store, where nobody
/// can ask it whether it still composes: the word is still owed.
fn a_word_put_off_is_owed_past_an_anchor() {
    let (owner, host, _log) = pull_owner();
    host.answer.set(Ok(CompositionEnd::Deferred));
    let left = focused(&owner);
    owner.complete_composition();
    let _ = owner.run_deferred_grants();
    let anchor = Rc::clone(&owner);
    let grant = LockGrant::read(move |_| {
        let _ = anchor.run_deferred_grants();
    });
    let granted = left.request_lock(grant, LockTiming::Sync);
    assert_eq!(granted, Ok(LockOutcome::Granted));
    assert!(left.composition().is_some());
    owner.close();
    assert_eq!(left.composition(), None);
}

/// Once the host ended what it had put off, which an anchor finds or a later completion says, the close owes the
/// field nothing: an edit of the platform that waits in it is dropped, as in any other field.
fn a_completion_the_host_made_good_is_forgotten() {
    for at_an_anchor in [true, false] {
        let (owner, host, _log) = pull_owner();
        host.answer.set(Ok(CompositionEnd::Deferred));
        let field = focused(&owner);
        owner.complete_composition();
        let ended = commit_composition_in_place(&*field, |refused| panic!("{refused}"));
        assert!(ended.is_ok(), "the host ends it: {ended:?}");
        if at_an_anchor {
            let _ = owner.run_deferred_grants();
        } else {
            host.answer.set(Ok(CompositionEnd::Committed));
            owner.complete_composition();
        }
        let ran = Rc::new(Cell::new(false));
        let runs = Rc::clone(&ran);
        queue_ahead(&owner, &field, move || runs.set(true));
        owner.close();
        assert!(!ran.get(), "at an anchor: {at_an_anchor}");
    }
}

/// A field gives the input up from inside a grant of its own, which then fails, and the host commits in place what
/// the field still composes: that commit waits in the store, and the owner runs it at its next anchor. A field
/// another one replaces is completed first, and is left composing where the host fails at that.
fn a_commit_the_host_queues_as_it_leaves_is_run_at_the_anchor() {
    type Leaves = fn(&Rc<TextInputOwner>, ClientToken);
    let ways: [(Leaves, Option<&'static str>); 2] = [
        (
            |owner, token| {
                let _ = owner.handle().detach(token);
            },
            None,
        ),
        (|owner, _| leave(owner), Some("complete")),
    ];
    for (leaves, fails) in ways {
        let (owner, host, _log) = pull_owner();
        host.commits_as_it_leaves.set(true);
        host.panics.borrow_mut().extend(fails);
        let store = composing_store();
        let token = owner.handle().attach(client(&store)).expect("attach");
        expect_panic("the grant", || {
            let owner = Rc::clone(&owner);
            let grant = LockGrant::read(move |_| {
                leaves(&owner, token);
                panic!("the grant");
            });
            let _ = store.request_lock(grant, LockTiming::Sync);
        });
        assert!(store.composition().is_some(), "{fails:?}: the commit waits");
        let anchor = || {
            let _ = owner.run_deferred_grants();
        };
        match fails {
            Some(failure) => expect_panic(failure, anchor),
            None => anchor(),
        }
        assert_eq!(store.composition(), None, "{fails:?}");
    }
}

/// A close is no turn of the platform's: an edit it queued in the field that has the input is dropped, also where
/// the host ends what the field composes as the close takes the focus from it.
fn a_close_runs_no_edit_that_waits_in_the_field_with_the_input() {
    let (owner, host, _log) = pull_owner();
    host.commits_as_it_leaves.set(true);
    let field = focused(&owner);
    let ran = Rc::new(Cell::new(false));
    let runs = Rc::clone(&ran);
    queue_ahead(&owner, &field, move || runs.set(true));
    owner.close();
    assert!(!ran.get());
}

/// Queue a grant in `store` that panics with `name`.
fn failing_grant(store: &InMemoryTextStore, name: &'static str) {
    let fails = LockGrant::read(move |_| panic!("{name}"));
    let queued = store.request_lock(fails, LockTiming::Async);
    assert_eq!(queued, Ok(LockOutcome::Deferred));
}

/// Fails the first time it hears of the text.
struct FailsOnce(Cell<bool>);

impl TextStoreObserver for FailsOnce {
    fn text_changed(&self, _: TextChange) {
        assert!(self.0.replace(true), "the first");
    }

    fn selection_changed(&self) {}

    fn layout_changed(&self) {}

    fn status_changed(&self) {}
}

/// A store that fails whenever it is run is given up after as many runs as its queue is long, and an anchor goes
/// on with the field after it.
fn a_store_that_always_fails_is_given_up() {
    let bound = DEFERRED_LOCK_CAPACITY + 1;
    let owner = TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())));
    let broken = Rc::new(Broken {
        text: composing_store(),
        runs: Cell::new(0),
    });
    let store: Rc<dyn TextStore> = broken.clone();
    owner
        .handle()
        .attach(TextInputClient::new(store))
        .expect("attach");
    expect_panic("the store", || owner.complete_composition());
    assert_eq!(broken.runs.take(), bound, "a completion");

    let next = focused(&owner);
    owner.set_transaction_open(true);
    owner.complete_composition();
    owner.set_transaction_open(false);
    broken.runs.set(0);
    expect_panic("the store", || {
        let _ = owner.run_deferred_grants();
    });
    assert_eq!(broken.runs.take(), bound, "an anchor");
    assert_eq!(next.composition(), None, "the field after it is served");

    expect_panic("the store", || owner.close());
    assert_eq!(broken.runs.take(), bound, "a close");
}

/// A store whose queue fails however often it is run.
struct Broken {
    text: Rc<InMemoryTextStore>,
    runs: Cell<usize>,
}

impl TextStore for Broken {
    fn status(&self) -> TextStoreStatus {
        self.text.status()
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        self.text.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.runs.set(self.runs.get() + 1);
        panic!("the store");
    }

    fn pending_grants(&self) -> usize {
        1
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.text.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.text.set_observer(observer);
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.text.press_target_at(point)
    }
}

/// The store of a field closes the owner as it takes the commit, in a frame: the close finds nobody owed a run yet,
/// and the commit is written all the same.
fn a_commit_whose_store_closes_the_owner_is_written() {
    let (owner, text) = meddled(TextInputOwner::close, || {});
    owner.set_transaction_open(true);
    owner.complete_composition();
    assert_eq!(text.composition(), None);
}

/// A store that fails to say how many grants wait in it is owed a run: one of them may be the commit. A close
/// runs what is owed and cancels the rest.
fn a_store_that_fails_to_count_its_grants_is_run_at_the_close() {
    let fails = Cell::new(true);
    let (owner, text) = meddled(|_| {}, move || assert!(!fails.take(), "the count"));
    owner.set_transaction_open(true);
    expect_panic("the count", || owner.complete_composition());
    owner.close();
    assert_eq!(text.composition(), None);
}

/// An owner whose field composes in a store with code of its own: `taken` runs once the store took a lock's grant, and
/// `counted` as it is asked how many of them wait.
fn meddled(
    taken: impl Fn(&TextInputOwner) + 'static,
    counted: impl Fn() + 'static,
) -> (Rc<TextInputOwner>, Rc<InMemoryTextStore>) {
    let owner = TextInputOwner::new(TextInputBackend::Push(Rc::new(Push::default())));
    let text = composing_store();
    let asked = Rc::downgrade(&owner);
    let meddling = Meddling {
        text: Rc::clone(&text),
        taken: Box::new(move || {
            if let Some(owner) = asked.upgrade() {
                taken(&owner);
            }
        }),
        counted: Box::new(counted),
    };
    let client = TextInputClient::new(Rc::new(meddling));
    owner.handle().attach(client).expect("attach");
    (owner, text)
}

struct Meddling {
    text: Rc<InMemoryTextStore>,
    taken: Box<dyn Fn()>,
    counted: Box<dyn Fn()>,
}

impl TextStore for Meddling {
    fn status(&self) -> TextStoreStatus {
        self.text.status()
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        let outcome = self.text.request_lock(grant, timing);
        (self.taken)();
        outcome
    }

    fn run_deferred_grants(&self) -> usize {
        self.text.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        (self.counted)();
        self.text.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.text.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.text.set_observer(observer);
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.text.press_target_at(point)
    }
}

/// A field's store as a widget's is: it takes locks for as long as its owner serves it.
struct Field {
    text: Rc<InMemoryTextStore>,
    owner: TextInputHandle,
}

impl TextStore for Field {
    fn status(&self) -> TextStoreStatus {
        self.text.status()
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        let served = self.owner.ensure_serving();
        served.map_err(|_| TextStoreError::Detached)?;
        self.text.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        match self.owner.ensure_serving() {
            Ok(()) => self.text.run_deferred_grants(),
            Err(_) => 0,
        }
    }

    fn pending_grants(&self) -> usize {
        self.text.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.text.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.text.set_observer(observer);
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.text.press_target_at(point)
    }
}

/// A host that fails before its store was asked for a commit leaves none waiting there: a close
/// cancels what the platform queued in that store behind the frame, as it does in any other.
fn a_host_that_fails_leaves_no_commit_owed() {
    let (owner, host, _log) = pull_owner();
    let store = composing_store();
    owner.handle().attach(client(&store)).expect("attach");
    host.panics.borrow_mut().push("complete");
    expect_panic("complete", || owner.complete_composition());

    owner.set_transaction_open(true);
    let written = store.request_lock(
        LockGrant::read_write(|session| {
            session.set_composition(None).expect("the lock writes");
        }),
        LockTiming::Async,
    );
    assert_eq!(written, Ok(LockOutcome::Deferred), "the frame is open");
    owner.close();
    assert!(store.composition().is_some(), "the platform's write ran");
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
            "a commit behind code that fails",
            a_field_that_is_left_commits_behind_code_that_fails,
        ),
        (
            "a field left from inside a failing grant",
            a_field_left_from_inside_a_failing_grant_commits_at_the_anchor,
        ),
        (
            "a composition ended in a frame",
            a_composition_ended_in_a_frame_is_committed_behind_grants_that_fail,
        ),
        (
            "a store that always fails",
            a_store_that_always_fails_is_given_up,
        ),
        (
            "a close ahead of a completion",
            a_close_ahead_of_a_completion_leaves_it_to_the_store,
        ),
        (
            "a store that closes its owner",
            a_commit_whose_store_closes_the_owner_is_written,
        ),
        (
            "a store that fails to count",
            a_store_that_fails_to_count_its_grants_is_run_at_the_close,
        ),
        (
            "a frame ahead of a completion",
            a_host_waits_for_a_frame_begun_ahead_of_its_completion,
        ),
        (
            "a commit as the host leaves",
            a_commit_the_host_queues_as_it_leaves_is_run_at_the_anchor,
        ),
        (
            "an edit that waits at a close",
            a_close_runs_no_edit_that_waits_in_the_field_with_the_input,
        ),
        (
            "a commit of a withdrawn owner",
            a_commit_of_an_owner_that_was_withdrawn_is_run_by_its_close,
        ),
        (
            "a close and a completion put off",
            a_close_does_not_wait_for_a_host_that_puts_a_completion_off,
        ),
        (
            "a completion put off before a close",
            a_completion_put_off_before_a_close_is_committed_by_it,
        ),
        (
            "a completion put off as the owner closes",
            a_completion_put_off_as_the_owner_closes_is_committed,
        ),
        (
            "a failure beside a completion put off",
            a_failure_at_a_close_takes_no_word_the_host_had_put_off,
        ),
        (
            "a completion the host made good",
            a_completion_the_host_made_good_is_forgotten,
        ),
        (
            "a word put off inside a grant that fails",
            a_word_put_off_inside_a_grant_that_fails_is_committed_by_the_close,
        ),
        (
            "a word put off past an anchor",
            a_word_put_off_is_owed_past_an_anchor,
        ),
        (
            "a failing host owes no commit",
            a_host_that_fails_leaves_no_commit_owed,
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

/// A store that saves its installed `CommitGate` and optionally parks a failure in that gate
/// when dropped.
struct GateCapturingStore {
    inner: Rc<InMemoryTextStore>,
    gate: Rc<RefCell<Option<CommitGate>>>,
    park_on_drop: Option<&'static str>,
}

impl Drop for GateCapturingStore {
    fn drop(&mut self) {
        if let Some(msg) = self.park_on_drop
            && let Some(gate) = self.gate.borrow().as_ref()
        {
            gate.defer_failure(Box::new(msg));
        }
    }
}

impl TextStore for GateCapturingStore {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }
    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }
    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        self.inner.request_lock(grant, timing)
    }
    fn run_deferred_grants(&self) -> usize {
        self.inner.run_deferred_grants()
    }
    fn pending_grants(&self) -> usize {
        self.inner.pending_grants()
    }
    fn set_commit_gate(&self, gate: CommitGate) {
        *self.gate.borrow_mut() = Some(gate.clone());
        self.inner.set_commit_gate(gate);
    }
    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }
}

/// On a push backend, `complete_composition` must resume a failure parked in the presentation's
/// gate before the call, matching its documented contract.
#[test]
fn push_complete_composition_resumes_earlier_parked_failure() {
    #[derive(Default)]
    struct DummyPush;
    impl PlatformTextInput for DummyPush {
        fn set_ime_allowed(&self, _: bool) {}
        fn set_ime_cursor_area(&self, _: Bounds<f64>) {}
        fn set_field_status(&self, _: TextStoreStatus) {}
        fn discard_composition(&self) {}
    }

    let owner = TextInputOwner::new(TextInputBackend::Push(Rc::new(DummyPush)));
    let captured_gate = Rc::new(RefCell::new(None));
    let store: Rc<dyn TextStore> = Rc::new(GateCapturingStore {
        inner: composing_store(),
        gate: Rc::clone(&captured_gate),
        park_on_drop: None,
    });
    owner
        .handle()
        .attach(TextInputClient::new(store))
        .expect("attach");
    captured_gate
        .borrow()
        .as_ref()
        .expect("gate installed")
        .defer_failure(Box::new("earlier-parked"));
    assert!(owner.holds_failure());

    expect_panic("earlier-parked", || owner.complete_composition());
    assert!(!owner.holds_failure());
}

/// During `close_host`, retiring a queued `HostOp` while already preserving an earlier failure
/// must use `close_retire` so a later failure parked by that store's destructor cannot overwrite
/// the earlier failure via `failure.keep_earlier(parked)`.
#[test]
fn close_host_preserving_retire_keeps_earlier_failure_ahead_of_drop_parked() {
    let (owner, host, _log) = pull_owner();
    let handle = owner.handle();
    let captured_gate = Rc::new(RefCell::new(None));
    let store_a = composing_store();
    let store_b: Rc<dyn TextStore> = Rc::new(GateCapturingStore {
        inner: composing_store(),
        gate: Rc::clone(&captured_gate),
        park_on_drop: Some("later-drop-parked"),
    });
    let dropped_inside_close_host = Rc::new(Cell::new(false));

    // Attach `store_a` outside any frame transaction so `state.retired` stays empty.
    // Inside `host.focus_store(Some(store_a))` (`host_depth > 0`), queue `HostOp`s owning
    // `store_b` (attach `store_b` then detach it) and close the owner immediately. `host_ops`
    // is the sole owner of `store_b`, so `GateCapturingStore::drop` runs inside `close_host`
    // while `failure.preserving()` is true after `Complete(store_a)` panics.
    let owner_cb = Rc::clone(&owner);
    let host_cb = Rc::clone(&host);
    let handle_cb = handle.clone();
    let dropped_flag = Rc::clone(&dropped_inside_close_host);
    *host.inside_focus.borrow_mut() = Some(Box::new(move || {
        let tok_b = handle_cb
            .attach(TextInputClient::new(store_b))
            .expect("attach b while host_depth > 0");
        let _ = handle_cb
            .detach(tok_b)
            .expect("detach b while host_depth > 0");
        host_cb.panics.borrow_mut().push("complete");
        expect_panic("complete", || owner_cb.close());
        dropped_flag.set(true);
    }));
    let _ = handle.attach(client(&store_a));
    assert!(
        dropped_inside_close_host.get(),
        "nested close inside focus_store must have run"
    );
}

/// During `close_with_mode_entered`, retiring `backend` (a pull host still holding the last
/// `Rc<dyn TextStore>`) must also go through `close_retire` so a failure parked on backend drop
/// cannot overwrite an earlier close failure via `keep_earlier`.
#[test]
fn close_backend_retire_keeps_earlier_failure_ahead_of_drop_parked() {
    struct StickyHost {
        held: RefCell<Option<Rc<dyn TextStore>>>,
        fail_next_focus: Cell<bool>,
    }

    impl TextStoreHost for StickyHost {
        fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
            // Panic without replacing `self.held`, leaving `StickyHost` as the sole
            // owner of the previous store until `backend` itself is retired at close.
            assert!(!self.fail_next_focus.replace(false), "earlier-focus");
            *self.held.borrow_mut() = store;
        }
        fn complete_composition(
            &self,
            _: &Rc<dyn TextStore>,
        ) -> Result<CompositionEnd, TextStoreHostError> {
            Ok(CompositionEnd::Committed)
        }
        fn show_keyboard(&self, _: &Rc<dyn TextStore>) {}
    }

    let host = Rc::new(StickyHost {
        held: RefCell::new(None),
        fail_next_focus: Cell::new(false),
    });
    let owner = TextInputOwner::new(TextInputBackend::Pull(host.clone()));
    let handle = owner.handle();
    let captured_gate = Rc::new(RefCell::new(None));
    let store_a: Rc<dyn TextStore> = Rc::new(GateCapturingStore {
        inner: composing_store(),
        gate: Rc::clone(&captured_gate),
        park_on_drop: Some("later-backend-drop-parked"),
    });
    let tok_a = handle
        .attach(TextInputClient::new(store_a))
        .expect("attach a");
    host.fail_next_focus.set(true);
    // Detach outside a frame transaction; `focus_store(None)` panics, leaving `host.held` as
    // the sole owner of `store_a`.
    expect_panic("earlier-focus", || {
        let _ = handle.detach(tok_a);
    });

    // Queue one more focus in a transaction and make it panic on close; then `backend` drop
    // drops `store_a` and parks `"later-backend-drop-parked"`.
    let store_b = composing_store();
    owner.set_transaction_open(true);
    let _ = handle.attach(client(&store_b)).expect("attach b");
    host.fail_next_focus.set(true);
    // Drop our local `Rc<StickyHost>` so `owner.backend` is the last strong owner of `host`.
    drop(host);
    expect_panic("earlier-focus", || owner.close());
}
