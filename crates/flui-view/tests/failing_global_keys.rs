//! The check for duplicate `GlobalKey`s at the end of a frame, while the user code it runs panics: a
//! key as it is compared, described or dropped, a `tracing` subscriber told of a duplicate, or the
//! state of an element that leaves the tree before the check.

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::panic::payload_text;
use flui_foundation::{ElementId, ViewKey};
use flui_view::{
    BoxedView, BuildContext, IntoView, LifecycleContext, RebuildReason, StatefulView, View,
    ViewExt, ViewState,
};

use crate::first_build::{Row, Trees};
use crate::panicking_subscriber::with_a_subscriber_that_fails_at;

/// What of a [`Key`] or of the component under it panics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Hash,
    Equality,
    Debug,
    /// The destructor of a copy.
    Copy,
    /// The destructor of the component's state.
    State,
}

/// A `GlobalKey` that panics once, itself or a copy of it, in the part `fails` names.
struct Key {
    id: u64,
    fails: Rc<Cell<Option<Part>>>,
    /// How many copies of the keys of a frame are alive.
    copies: Rc<Cell<usize>>,
    is_copy: bool,
}

impl Key {
    fn new(id: u64, copies: &Rc<Cell<usize>>) -> Rc<Self> {
        Rc::new(Self {
            id,
            fails: Rc::default(),
            copies: Rc::clone(copies),
            is_copy: false,
        })
    }

    fn reach(&self, part: Part) {
        if self.fails.get() == Some(part) {
            self.fails.set(None);
            panic!("the key fails");
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        if self.is_copy {
            self.copies.set(self.copies.get() - 1);
            self.reach(Part::Copy);
        }
    }
}

impl ViewKey for Key {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        self.reach(Part::Equality);
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| self.id == other.id)
    }

    fn key_hash(&self) -> u64 {
        self.reach(Part::Hash);
        self.id
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        self.copies.set(self.copies.get() + 1);
        Box::new(Self {
            id: self.id,
            fails: Rc::clone(&self.fails),
            copies: Rc::clone(&self.copies),
            is_copy: true,
        })
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.reach(Part::Debug);
        write!(f, "key {}", self.id)
    }

    fn is_global_key(&self) -> bool {
        true
    }
}

/// A component under a [`Key`].
#[derive(Clone)]
struct Keyed(Rc<Key>);

/// The state of a [`Keyed`].
struct Holding(Rc<Key>);

impl Drop for Holding {
    fn drop(&mut self) {
        self.0.reach(Part::State);
    }
}

impl StatefulView for Keyed {
    type State = Holding;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Holding {
        Holding(Rc::clone(&self.0))
    }
}

impl ViewState<Keyed> for Holding {
    fn build(&self, _view: &Keyed, _ctx: &dyn BuildContext) -> impl IntoView {
        Row::default().boxed()
    }
}

impl View for Keyed {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&*self.0)
    }
}

/// Gives the row `id` the children `keyed`, and nothing to the other rows.
fn declare_in(trees: &mut Trees, id: ElementId, keyed: &[&Rc<Key>]) {
    trees
        .tree
        .update(id, &row(keyed), &mut trees.owner.element_owner_mut());
    trees
        .owner
        .schedule_build_for(id, 1, RebuildReason::ParentUpdate);
}

fn row(keyed: &[&Rc<Key>]) -> Row {
    let children = keyed.iter().map(|&key| Keyed(Rc::clone(key)).boxed());
    Row {
        children: children.collect::<Vec<BoxedView>>(),
    }
}

/// The key a report names, with its hash.
type Reported = (&'static str, u64);

/// A frame with three duplicates: two keys declared by two rows each, and one that a row takes from
/// another, which does not rebuild. One panic costs at most the report it interrupts, the first
/// goes on, every copy of a key is dropped, and the next frame starts with no claim of this one.
#[test]
fn a_panic_in_the_check_for_duplicates_hides_no_other_duplicate() {
    const TAKEN: Reported = ("key 1", 1);
    const FIRST: Reported = ("key 2", 2);
    const SECOND: Reported = ("key 3", 3);
    const UNNAMED: Reported = ("<a key that panicked>", 0);
    let key = Some("the key fails");
    let subscriber = Some("the subscriber fails");
    let all = &[FIRST, SECOND, TAKEN][..];
    // The part of the first duplicate key that panics, whether the state of a removed component does,
    // whether the subscriber does, the panic that goes on, and what is reported.
    let cases: [(Option<Part>, bool, bool, Option<&str>, &[Reported]); 9] = [
        (None, false, false, None, all),
        (Some(Part::Hash), false, false, key, &[SECOND, TAKEN]),
        (Some(Part::Equality), false, false, key, &[SECOND, TAKEN]),
        (
            Some(Part::Debug),
            false,
            false,
            key,
            &[UNNAMED, SECOND, TAKEN],
        ),
        (Some(Part::Copy), false, false, key, all),
        (None, false, true, subscriber, all),
        (Some(Part::Copy), false, true, subscriber, all),
        (None, true, false, key, all),
        (None, true, true, key, all),
    ];
    let mut copies_of_a_healthy_frame = None;
    for (part, state_fails, subscriber_fails, first, reported) in cases {
        let case = (part, state_fails, subscriber_fails);
        let copies = Rc::default();
        let [taken, one, two, removed] = [1, 2, 3, 4].map(|id| Key::new(id, &copies));
        let mut trees = Trees::new();
        let none = || row(&[]).boxed();
        trees.declare(vec![
            row(&[&taken]).boxed(),
            row(&[&removed]).boxed(),
            none(),
            none(),
            none(),
            none(),
        ]);
        trees.build();
        trees.owner.finalize_tree(&mut trees.tree);
        assert_eq!(trees.owner.take_global_key_diagnostics(), []);
        let rows = trees.children(trees.root);
        declare_in(&mut trees, rows[1], &[&taken]);
        for (row, key) in rows[2..].iter().zip([&one, &one, &two, &two]) {
            declare_in(&mut trees, *row, &[key]);
        }
        trees.build();

        one.fails.set(part);
        removed.fails.set(state_fails.then_some(Part::State));
        let told =
            move |name: &str| subscriber_fails && name.starts_with("duplicate GlobalKey: one key");
        let mut went_on = None;
        with_a_subscriber_that_fails_at(told, || {
            went_on = catch_unwind(AssertUnwindSafe(|| {
                trees.owner.finalize_tree(&mut trees.tree);
            }))
            .err();
        });

        let went_on = went_on
            .as_deref()
            .map(|payload| payload_text(payload).expect("a panic of the fixture has a text"));
        assert_eq!(went_on, first, "the panic that goes on: {case:?}");
        let reports = trees.owner.take_global_key_diagnostics();
        let named: Vec<_> = reports
            .iter()
            .map(|report| (report.key.as_str(), report.key_hash))
            .collect();
        assert_eq!(named, reported, "{case:?}");
        let copies = *copies_of_a_healthy_frame.get_or_insert(copies.get()) == copies.get();
        assert!(copies, "every copy of the ledger is dropped: {case:?}");
        trees.owner.finalize_tree(&mut trees.tree);
        assert_eq!(trees.owner.take_global_key_diagnostics(), [], "{case:?}");
    }
}
