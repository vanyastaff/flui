//! The rules every host that mirrors a field shares, over a host that only
//! writes down what it was told.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Point;
use flui_platform::text::store::{
    CommitGate, Composition, CompositionEnd, LockGrant, LockOutcome, LockTiming, PressTarget,
    TextChange, TextStore, TextStoreError, TextStoreHostError, TextStoreObserver, TextStoreStatus,
    utf16::{Utf16Offset, Utf16Range},
};
use flui_testing::text_store_kit::InMemoryTextStore;

use super::{
    MirrorHost, MirrorHostOp, commit_and_tell, complete, drain_now, focus, retire, serve_anew,
};
use crate::text::host_queue::HostQueue;

/// What the application does from inside a step of the host, once.
type Reentry = Box<dyn FnOnce(&Desk)>;

/// A host over fields named by their first text: what it was told, in order.
struct Desk {
    queue: HostQueue<MirrorHostOp>,
    retired: Cell<bool>,
    ready: Cell<bool>,
    focused: RefCell<Option<Rc<dyn TextStore>>>,
    told: Rc<RefCell<Vec<&'static str>>>,
    /// Run at the next step of this name.
    at: RefCell<Option<(&'static str, Reentry)>>,
    end: Cell<CompositionEnd>,
}

impl Desk {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            queue: HostQueue::new(),
            retired: Cell::new(false),
            ready: Cell::new(true),
            focused: RefCell::new(None),
            told: Rc::default(),
            at: RefCell::new(None),
            end: Cell::new(CompositionEnd::Abandoned),
        })
    }

    fn step(&self, name: &'static str) {
        self.told.borrow_mut().push(name);
        let due = self.at.borrow_mut().take_if(|(at, _)| *at == name);
        if let Some((_, reentry)) = due {
            reentry(self);
        }
    }

    fn at(&self, step: &'static str, reentry: impl FnOnce(&Self) + 'static) {
        *self.at.borrow_mut() = Some((step, Box::new(reentry)));
    }

    fn told(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.told.borrow_mut())
    }

    fn serves(&self, store: &Rc<dyn TextStore>) -> bool {
        self.focused()
            .is_some_and(|focused| Rc::ptr_eq(&focused, store))
    }
}

impl MirrorHost for Desk {
    fn queue(&self) -> &HostQueue<MirrorHostOp> {
        &self.queue
    }

    fn is_retired(&self) -> bool {
        self.retired.get()
    }

    fn is_ready(&self) -> bool {
        self.ready.get()
    }

    fn focused(&self) -> Option<Rc<dyn TextStore>> {
        self.focused.borrow().clone()
    }

    fn leave(&self) {
        *self.focused.borrow_mut() = None;
        self.step("leave");
    }

    fn serve(&self, store: Rc<dyn TextStore>) {
        *self.focused.borrow_mut() = Some(Rc::clone(&store));
        store.set_observer(Some(Rc::new(Told(Rc::downgrade(&self.told)))));
        self.step("serve");
    }

    fn focus_moved(&self, left: bool) {
        self.step(if left { "moved" } else { "entered" });
    }

    fn end_composition(&self, _: &Rc<dyn TextStore>) -> CompositionEnd {
        self.step("end");
        self.end.get()
    }
}

/// The host's observer: a field it still watches writes to it.
struct Told(Weak<RefCell<Vec<&'static str>>>);

impl TextStoreObserver for Told {
    fn text_changed(&self, _: TextChange) {
        if let Some(told) = self.0.upgrade() {
            told.borrow_mut().push("text");
        }
    }

    fn composition_changed(&self) {
        if let Some(told) = self.0.upgrade() {
            told.borrow_mut().push("composition");
        }
    }

    fn selection_changed(&self) {}

    fn layout_changed(&self) {}

    fn status_changed(&self) {}
}

/// A field holding "ab", its last character composing.
fn composing() -> (Rc<InMemoryTextStore>, Rc<dyn TextStore>) {
    let field = InMemoryTextStore::new("ab");
    let store: Rc<dyn TextStore> = Rc::clone(&field) as Rc<dyn TextStore>;
    store
        .edit_now(|session| {
            session.set_composition(Some(Composition {
                range: Utf16Range::try_new(Utf16Offset::new(1), Utf16Offset::new(2))
                    .expect("ordered"),
                hides_caret: false,
            }))
        })
        .expect("a free store edits at once")
        .expect("the composition lies in the text");
    (field, store)
}

fn field(text: &str) -> Rc<dyn TextStore> {
    InMemoryTextStore::new(text)
}

#[test]
fn a_field_that_loses_the_focus_keeps_no_composition() {
    let desk = Desk::new();
    let (left, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    assert_eq!(desk.told(), ["serve", "entered"]);

    let next = field("next");
    focus(&*desk, Some(Rc::clone(&next)));
    assert_eq!(left.composition(), None, "committed in place");
    assert_eq!(left.text(), "ab", "what was composed stays as text");
    assert_eq!(
        desk.told(),
        ["leave", "serve", "moved"],
        "the platform hears nothing of a field it left"
    );
    assert!(desk.serves(&next));

    focus(&*desk, Some(next));
    assert!(desk.told().is_empty(), "the focused field is no move");
    focus(&*desk, None);
    assert_eq!(desk.told(), ["leave", "moved"]);
}

/// The application asks for another field while the host moves to the first:
/// the newer request is the one that stays.
#[test]
fn a_request_made_inside_a_move_runs_after_it() {
    let desk = Desk::new();
    let (first, second) = (field("first"), field("second"));
    let wanted = Rc::clone(&second);
    desk.at("serve", move |desk| focus(desk, Some(wanted)));
    focus(&*desk, Some(first));
    assert_eq!(desk.told(), ["serve", "entered", "leave", "serve", "moved"]);
    assert!(desk.serves(&second));
}

/// A field whose frame holds the completion back commits it once the frame lets
/// go, and says nothing to the platform where another field has the focus then.
#[test]
fn a_commit_the_store_held_back_tells_nothing_over_the_next_field() {
    for moves_on in [false, true] {
        let desk = Desk::new();
        let (held, store) = composing();
        let gate = CommitGate::new();
        held.set_commit_gate(gate.clone());
        focus(&*desk, Some(Rc::clone(&store)));

        gate.set_open(false);
        let told = Rc::new(RefCell::new(Vec::new()));
        let tells = Rc::clone(&told);
        let asked = commit_and_tell(&Rc::downgrade(&desk), &store, move |_, field, composed| {
            assert_eq!(field.composition(), None, "told once it is committed");
            tells
                .borrow_mut()
                .push((composed, field.document_len().get()));
        });
        assert_eq!(asked, Ok(LockOutcome::Deferred));
        if moves_on {
            focus(&*desk, Some(field("next")));
        }
        assert!(told.borrow().is_empty(), "the frame holds the field");

        gate.set_open(true);
        let _ = held.run_deferred_grants();
        assert_eq!(held.composition(), None, "the commit stands");
        let expected: &[(bool, usize)] = if moves_on { &[] } else { &[(true, 2)] };
        assert_eq!(*told.borrow(), expected, "moved on: {moves_on}");
    }
}

/// A step that panics ends neither its move nor what waits behind it, and the
/// panic reaches the caller once all of it ran.
#[test]
fn a_panic_strands_no_request() {
    let desk = Desk::new();
    let (left, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    let next = field("next");
    {
        let _call = desk.queue.enter();
        focus(&*desk, Some(Rc::clone(&next)));
        assert_eq!(
            complete(&*desk, &store),
            Err(TextStoreHostError::NotFocused),
            "the waiting request gives the focus to another field"
        );
        assert_eq!(complete(&*desk, &next), Ok(CompositionEnd::Deferred));
        assert_eq!(
            desk.told(),
            ["serve", "entered"],
            "nothing runs inside a call"
        );
    }
    desk.at("leave", |_| panic!("the platform refuses"));
    let raised = catch_unwind(AssertUnwindSafe(|| drain_now(&*desk)));
    assert!(raised.is_err(), "the caller hears of it");
    assert_eq!(desk.told(), ["leave", "serve", "moved", "end"]);
    assert_eq!(left.composition(), None);
    assert!(desk.serves(&next));
}

/// Application code asks for a field from inside a call and panics: the request it
/// left waiting is older than the one the application makes next.
#[test]
fn a_request_left_behind_a_panic_runs_before_the_next() {
    let desk = Desk::new();
    let (first, second) = (field("first"), field("second"));
    let raised = catch_unwind(AssertUnwindSafe(|| {
        let _call = desk.queue.enter();
        focus(&*desk, Some(Rc::clone(&first)));
        panic!("application code");
    }));
    assert!(raised.is_err(), "the caller hears of it");
    focus(&*desk, Some(Rc::clone(&second)));
    assert_eq!(desk.told(), ["serve", "entered", "leave", "serve", "moved"]);
    assert!(desk.serves(&second));
}

/// A completion accepted before the window closed is still owed: it commits in
/// place, though the platform is asked nothing more.
#[test]
fn a_window_that_closes_commits_what_it_accepted() {
    let desk = Desk::new();
    let (composed, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    {
        let _call = desk.queue.enter();
        assert_eq!(complete(&*desk, &store), Ok(CompositionEnd::Deferred));
        focus(&*desk, Some(field("late")));
        desk.retired.set(true);
        retire(&*desk);
        assert_eq!(composed.composition(), None, "let go with the window");
        store
            .edit_now(|session| {
                session.set_composition(Some(Composition {
                    range: Utf16Range::try_new(Utf16Offset::ZERO, Utf16Offset::new(2))
                        .expect("ordered"),
                    hides_caret: false,
                }))
            })
            .expect("a free store edits at once")
            .expect("the composition lies in the text");
        assert_eq!(desk.told(), ["serve", "entered", "leave"]);
    }
    drain_now(&*desk);
    assert_eq!(composed.composition(), None, "the accepted completion ran");
    assert!(desk.told().is_empty(), "and no field was served again");
    assert_eq!(
        complete(&*desk, &store),
        Err(flui_platform::Unsupported::new(flui_platform::UnsupportedReason::NoWindow).into())
    );
}

/// A window that closes lets go of a field it is asked to serve meanwhile.
/// Red-check: leave that request in the queue, and the host keeps the field for as long
/// as it lives itself.
/// ```diff
/// src/text/mirror_host.rs
///          let_go(host, &mut failure);
///      }
/// -    drain(host, &mut failure);
/// ```
#[test]
fn a_window_that_closes_keeps_no_field_asked_for_meanwhile() {
    let desk = Desk::new();
    focus(&*desk, Some(field("first")));
    let late = field("late");
    let kept = Rc::downgrade(&late);
    desk.at("leave", move |desk| focus(desk, Some(late)));
    desk.retired.set(true);
    retire(&*desk);
    assert!(desk.focused().is_none());
    assert!(kept.upgrade().is_none(), "nothing asks for it again");
}

/// A listener of the field that loses the focus may close the window: the field
/// the focus was moving to is not served by it.
#[test]
fn a_window_closed_inside_a_move_serves_no_field() {
    let close = |desk: &Desk| {
        desk.retired.set(true);
        retire(desk);
    };
    let desk = Desk::new();
    focus(&*desk, Some(field("first")));
    desk.at("leave", close);
    focus(&*desk, Some(field("next")));
    assert!(desk.focused().is_none(), "nothing would let it go again");
    assert_eq!(desk.told(), ["serve", "entered", "leave", "moved"]);

    let desk = Desk::new();
    focus(&*desk, Some(field("anew")));
    desk.at("leave", close);
    serve_anew(&*desk);
    assert!(desk.focused().is_none());

    // One that a waiting request closes ends no composition either.
    let desk = Desk::new();
    let store = field("late");
    let raised = catch_unwind(AssertUnwindSafe(|| {
        let _call = desk.queue.enter();
        focus(&*desk, Some(Rc::clone(&store)));
        panic!("application code");
    }));
    assert!(raised.is_err());
    desk.at("serve", |desk| desk.retired.set(true));
    assert_eq!(
        complete(&*desk, &store),
        Err(flui_platform::Unsupported::new(flui_platform::UnsupportedReason::NoWindow).into())
    );
}

/// A waiting request that takes the focus from every field counts as one that
/// gives it to another: the composition is no longer the host's to end.
#[test]
fn a_field_a_waiting_request_leaves_is_not_focused() {
    let desk = Desk::new();
    let (_, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    let _call = desk.queue.enter();
    focus(&*desk, None);
    assert_eq!(
        complete(&*desk, &store),
        Err(TextStoreHostError::NotFocused)
    );
}

/// What a host asks of a store, written beside what the host was told.
struct Asked {
    store: Rc<InMemoryTextStore>,
    told: Rc<RefCell<Vec<&'static str>>>,
}

impl TextStore for Asked {
    fn status(&self) -> TextStoreStatus {
        self.store.status()
    }

    fn press_target_at(&self, position: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.store.press_target_at(position)
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        self.told.borrow_mut().push("lock");
        self.store.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.store.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.store.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        self.store.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        let step = if observer.is_some() {
            "watched"
        } else {
            "unwatched"
        };
        self.told.borrow_mut().push(step);
        self.store.set_observer(observer);
    }
}

/// The host stops watching a field before the field commits: what a listener
/// changes there as it does is not written to the platform.
#[test]
fn a_field_commits_once_nothing_watches_it() {
    let desk = Desk::new();
    let (composed, _) = composing();
    let store: Rc<dyn TextStore> = Rc::new(Asked {
        store: Rc::clone(&composed),
        told: Rc::clone(&desk.told),
    });
    focus(&*desk, Some(store));
    assert_eq!(desk.told(), ["watched", "serve", "entered"]);
    focus(&*desk, None);
    assert_eq!(desk.told(), ["leave", "unwatched", "lock", "moved"]);
    assert_eq!(composed.composition(), None);
}

/// The platform's answer decides who commits: what it abandons, a completion
/// that waited commits in place, and one asked for now leaves to its caller.
#[test]
fn a_composition_the_platform_abandons_is_committed() {
    let desk = Desk::new();
    let (composed, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    assert_eq!(complete(&*desk, &store), Ok(CompositionEnd::Abandoned));
    assert!(composed.composition().is_some(), "the caller commits it");
    {
        let _call = desk.queue.enter();
        assert_eq!(complete(&*desk, &store), Ok(CompositionEnd::Deferred));
    }
    drain_now(&*desk);
    assert_eq!(composed.composition(), None, "nobody else owes it");

    desk.ready.set(false);
    assert_eq!(
        complete(&*desk, &store),
        Err(flui_platform::Unsupported::new(flui_platform::UnsupportedReason::Unavailable).into())
    );
}

/// A field served anew stays the focused one, its composition committed once
/// with the copy that held it.
#[test]
fn a_field_served_anew_keeps_the_focus() {
    let desk = Desk::new();
    serve_anew(&*desk);
    assert!(desk.told().is_empty(), "no field, nothing to serve");
    let (composed, store) = composing();
    focus(&*desk, Some(Rc::clone(&store)));
    let _entered = desk.told();
    serve_anew(&*desk);
    assert_eq!(desk.told(), ["leave", "serve"]);
    assert_eq!(composed.composition(), None);
    assert!(desk.serves(&store));
}
