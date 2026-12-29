//! The check for duplicate `GlobalKey`s at the end of a frame, while user code panics in it or in the
//! sweep before it: a key as it is hashed, compared, described or dropped, a `tracing` subscriber
//! told of either, or the state of an element that leaves the tree.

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

/// What panics at the end of a frame, and what comes of it.
#[derive(Clone, Copy, Debug)]
struct Case {
    /// The part of the first key declared twice that does.
    declared: Option<Part>,
    /// The part of the key taken from a row that does.
    taken: Option<Part>,
    /// The part of the key of a removed component that does.
    removed: Option<Part>,
    /// The start of the first message at which the subscriber does.
    message: Option<&'static str>,
    /// The panic that goes on.
    goes_on: Option<&'static str>,
    reported: &'static [Reported],
}

/// A frame with three duplicates: two keys declared by two rows each, and one that a row takes from
/// another, which does not rebuild. One panic costs at most the report it interrupts, the first
/// goes on, every copy of a key is dropped, and the next frame starts with no claim of this one.
#[test]
fn a_panic_in_the_check_for_duplicates_hides_no_other_duplicate() {
    const TAKEN: Reported = ("key 1", 1);
    const FIRST: Reported = ("key 2", 2);
    const SECOND: Reported = ("key 3", 3);
    const UNNAMED: Reported = ("<a key that panicked>", 0);
    const ALL: &[Reported] = &[FIRST, SECOND, TAKEN];
    const HEALTHY: Case = Case {
        declared: None,
        taken: None,
        removed: None,
        message: None,
        goes_on: None,
        reported: ALL,
    };
    const DUPLICATE: Option<&str> = Some("duplicate GlobalKey: one key");
    let key_fails = Case {
        goes_on: Some("the key fails"),
        ..HEALTHY
    };
    let subscriber_fails = Case {
        goes_on: Some("the subscriber fails"),
        ..HEALTHY
    };
    let declared = |part, reported| Case {
        declared: Some(part),
        reported,
        ..key_fails
    };
    let taken = |part, reported| Case {
        taken: Some(part),
        reported,
        ..key_fails
    };
    let cases = [
        HEALTHY,
        // The claim of the first row is lost, and the robbery of that row tells of the duplicate.
        declared(Part::Hash, &[SECOND, TAKEN, FIRST]),
        declared(Part::Equality, &[SECOND, TAKEN]),
        declared(Part::Debug, &[UNNAMED, SECOND, TAKEN]),
        declared(Part::Copy, ALL),
        taken(Part::Hash, ALL),
        taken(Part::Equality, ALL),
        taken(Part::Debug, &[FIRST, SECOND, UNNAMED]),
        taken(Part::Copy, ALL),
        Case {
            removed: Some(Part::State),
            ..key_fails
        },
        Case {
            removed: Some(Part::State),
            message: DUPLICATE,
            ..key_fails
        },
        Case {
            message: DUPLICATE,
            ..subscriber_fails
        },
        Case {
            message: DUPLICATE,
            declared: Some(Part::Copy),
            ..subscriber_fails
        },
        Case {
            message: Some("Finalizing tree"),
            ..subscriber_fails
        },
        Case {
            message: Some("Inactive-element sweep complete"),
            ..subscriber_fails
        },
    ];
    let mut copies_of_a_healthy_frame = None;
    for case in cases {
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

        one.fails.set(case.declared);
        taken.fails.set(case.taken);
        removed.fails.set(case.removed);
        let told = move |message: &str| {
            let fails_at = case.message;
            fails_at.is_some_and(|start| message.starts_with(start))
        };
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
        assert_eq!(went_on, case.goes_on, "{case:?}");
        let reports = trees.owner.take_global_key_diagnostics();
        let named: Vec<_> = reports
            .iter()
            .map(|report| (report.key.as_str(), report.key_hash))
            .collect();
        assert_eq!(named, case.reported, "{case:?}");
        let copies = *copies_of_a_healthy_frame.get_or_insert(copies.get()) == copies.get();
        assert!(copies, "every copy of the ledger is dropped: {case:?}");
        trees.owner.finalize_tree(&mut trees.tree);
        assert_eq!(trees.owner.take_global_key_diagnostics(), [], "{case:?}");
    }
}

/// The frame's layout settles, and a state then panics as it is dropped. The frame ends there, so
/// its declarations have their verdict there too, and the next frame starts with none of them.
#[test]
fn a_frame_that_a_destructor_ends_reports_its_duplicates() {
    let copies = Rc::default();
    let [one, removed] = [1, 2].map(|id| Key::new(id, &copies));
    let mut trees = Trees::new();
    trees.declare(vec![row(&[]).boxed(), row(&[&removed]).boxed()]);
    trees.build();
    trees.owner.finalize_tree(&mut trees.tree);
    let rows = trees.children(trees.root);
    declare_in(&mut trees, rows[0], &[&one]);
    declare_in(&mut trees, rows[1], &[&one]);
    trees.build();

    removed.fails.set(Some(Part::State));
    let pipeline = trees.pipeline.clone();
    let ended = catch_unwind(AssertUnwindSafe(|| {
        trees
            .owner
            .settle_layout_with_builders(&mut trees.tree, &pipeline)
    }));

    let payload = ended.expect_err("the destructor's panic goes on");
    assert_eq!(payload_text(&*payload), Some("the key fails"));
    let reports = trees.owner.take_global_key_diagnostics();
    let hashes: Vec<_> = reports.iter().map(|report| report.key_hash).collect();
    assert_eq!(hashes, [1]);
}
