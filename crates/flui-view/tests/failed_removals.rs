//! A removal in which destructors panic: the state of an element, the value of a signal it owns,
//! or a copy of its `GlobalKey`. Each element leaves the tree all the same, every destructor runs,
//! and the first panic goes on once the removal is over.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::ViewKey;
use flui_foundation::panic::payload_text;
use flui_view::{
    BoxedView, BuildContext, BuildContextExt, IntoView, LifecycleContext, Signal, StatefulView,
    View, ViewExt, ViewState,
};

use crate::first_build::{BuildLog, Row, Trees};

/// Logs its name when dropped and then panics with it, once, while `armed`.
struct Bomb {
    name: &'static str,
    armed: Rc<Cell<bool>>,
    log: BuildLog,
}

impl Drop for Bomb {
    fn drop(&mut self) {
        if self.armed.replace(false) {
            self.log.borrow_mut().push(self.name);
            panic!("{}", self.name);
        }
    }
}

/// What of an element holds the [`Bomb`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeldBy {
    State,
    Signal,
    /// A copy of the element's `GlobalKey`.
    Key,
}

/// A `GlobalKey` whose copies hold a [`Bomb`].
struct BombKey {
    name: &'static str,
    armed: Rc<Cell<bool>>,
    log: BuildLog,
    _bomb: Option<Bomb>,
}

impl ViewKey for BombKey {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| Rc::ptr_eq(&self.armed, &other.armed))
    }

    fn key_hash(&self) -> u64 {
        1
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        Box::new(Self {
            name: self.name,
            armed: Rc::clone(&self.armed),
            log: Rc::clone(&self.log),
            _bomb: Some(Bomb {
                name: self.name,
                armed: Rc::clone(&self.armed),
                log: Rc::clone(&self.log),
            }),
        })
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }

    fn is_global_key(&self) -> bool {
        true
    }
}

/// A component over `child` whose element holds a [`Bomb`].
#[derive(Clone)]
struct Holds {
    held_by: HeldBy,
    name: &'static str,
    armed: Rc<Cell<bool>>,
    log: BuildLog,
    key: Option<Rc<BombKey>>,
    child: BoxedView,
    /// Another component, whose bomb the state of this one holds as well.
    beside: Option<Box<Holds>>,
}

impl Holds {
    fn new(held_by: HeldBy, name: &'static str, log: &BuildLog, child: BoxedView) -> Self {
        Self {
            held_by,
            name,
            armed: Rc::default(),
            log: Rc::clone(log),
            key: None,
            child,
            beside: None,
        }
    }

    fn bomb(&self) -> Bomb {
        Bomb {
            name: self.name,
            armed: Rc::clone(&self.armed),
            log: Rc::clone(&self.log),
        }
    }

    /// The same component under a `GlobalKey` of its own.
    fn keyed(mut self) -> Self {
        let armed = match self.held_by {
            HeldBy::Key => Rc::clone(&self.armed),
            HeldBy::State | HeldBy::Signal => Rc::default(),
        };
        self.key = Some(Rc::new(BombKey {
            name: self.name,
            armed,
            log: Rc::clone(&self.log),
            _bomb: None,
        }));
        self
    }
}

/// The state of a [`Holds`].
struct Holding {
    _bomb: Option<Bomb>,
    _signal: Option<Signal<Bomb>>,
}

impl StatefulView for Holds {
    type State = Holding;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Holding {
        let held_by_state = match &self.beside {
            Some(beside) => Some(&**beside),
            None => (self.held_by == HeldBy::State).then_some(self),
        };
        Holding {
            _bomb: held_by_state.map(Self::bomb),
            _signal: (self.held_by == HeldBy::Signal).then(|| ctx.signal(self.bomb())),
        }
    }
}

impl ViewState<Holds> for Holding {
    fn build(&self, view: &Holds, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

impl View for Holds {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        self.key.as_deref().map(|key| key as &dyn ViewKey)
    }
}

/// Runs `remove`, which panics, and asserts that every one of `bombs` went off and that the panic
/// is the one of the first.
#[track_caller]
fn assert_first_goes_on(bombs: &[&Holds], log: &BuildLog, remove: impl FnOnce()) {
    for bomb in bombs {
        bomb.armed.set(true);
    }
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(remove))
        .expect_err("the panic goes on");
    let dropped = log.borrow();
    assert_eq!(dropped.len(), bombs.len(), "each was dropped: {dropped:?}");
    assert_eq!(payload_text(payload.as_ref()), Some(dropped[0]));
}

/// A subtree the parent gives up is gone when the panic goes on, and the next build finds an empty
/// parent.
#[test]
fn a_destructor_that_panics_leaves_nothing_of_its_subtree() {
    for held_by in [HeldBy::State, HeldBy::Signal] {
        let log = BuildLog::default();
        let inner = Holds::new(held_by, "inner", &log, Row::default().boxed());
        let outer = Holds::new(held_by, "outer", &log, inner.clone().boxed());
        let mut trees = Trees::new();
        trees.declare(vec![
            Row {
                children: vec![Row::default().boxed(), outer.clone().boxed()],
            }
            .boxed(),
        ]);
        trees.build();
        assert_eq!(trees.tree.len(), 6);

        trees.declare(Vec::new());
        assert_first_goes_on(&[&inner, &outer], &log, || trees.build());

        assert_eq!(*log.borrow(), ["inner", "outer"], "deepest first");
        assert_eq!(trees.tree.len(), 1, "the root alone: {held_by:?}");
        assert_eq!(trees.render_children(trees.root), []);
        trees.build();
        assert_eq!(trees.children(trees.root), []);
        assert_eq!(trees.owner.dirty_count(), 0);
    }
}

/// An element of which two destructors panic is gone as well, and the second panic hides no first.
#[test]
fn a_second_destructor_of_one_element_that_panics_hides_no_first() {
    let log = BuildLog::default();
    let state = Holds::new(HeldBy::State, "state", &log, Row::default().boxed());
    let signal = Holds {
        beside: Some(Box::new(state.clone())),
        ..Holds::new(HeldBy::Signal, "signal", &log, Row::default().boxed())
    };
    let mut trees = Trees::new();
    trees.declare(vec![signal.clone().boxed()]);
    trees.build();

    trees.declare(Vec::new());
    assert_first_goes_on(&[&signal, &state], &log, || trees.build());

    assert_eq!(*log.borrow(), ["signal", "state"]);
    assert_eq!(trees.tree.len(), 1, "the root alone");
}

/// Nor does a destructor stop the sweep that ends the frame, which unmounts what left the tree
/// under a `GlobalKey` and was not taken back.
#[test]
fn a_destructor_that_panics_stops_no_sweep() {
    for held_by in [HeldBy::State, HeldBy::Signal, HeldBy::Key] {
        let log = BuildLog::default();
        let bombs = ["one", "two"]
            .map(|name| Holds::new(held_by, name, &log, Row::default().boxed()).keyed());
        let mut trees = Trees::new();
        trees.declare(bombs.iter().map(|bomb| bomb.clone().boxed()).collect());
        trees.build();
        trees.declare(Vec::new());
        trees.build();
        assert_eq!(trees.tree.len(), 5, "both and their rows wait: {held_by:?}");

        // Whichever is dropped first, the other one follows.
        assert_first_goes_on(&[&bombs[0], &bombs[1]], &log, || {
            trees.owner.finalize_tree(&mut trees.tree);
        });

        assert_eq!(trees.tree.len(), 1, "the root alone: {held_by:?}");
        for bomb in &bombs {
            let key = bomb.key().expect("the component is keyed");
            assert_eq!(trees.owner.element_for_global_key(key), None);
        }
    }
}

/// Nor does a wake of the host, which comes as the render object of a keyed child leaves its place:
/// a child the parent gave up is unmounted with the frame, and one another parent took is mounted
/// there anew by the next build.
#[test]
fn a_wake_that_panics_strands_no_keyed_child() {
    let log = BuildLog::default();
    let keyed = Holds::new(HeldBy::State, "keyed", &log, Row::default().boxed()).keyed();
    let row = |children: Vec<BoxedView>| Row { children }.boxed();
    let given_up = || vec![row(Vec::new()), row(Vec::new())];
    // The parent that takes the child is built before the one that has it.
    let taken = || vec![row(vec![keyed.clone().boxed()]), row(Vec::new())];
    for (declared, stands) in [(given_up(), false), (taken(), true)] {
        let wake_panics = Arc::new(AtomicBool::new(false));
        let mut trees = Trees::new();
        trees.declare(vec![row(Vec::new()), row(vec![keyed.clone().boxed()])]);
        trees.build();
        let child = trees.children(trees.children(trees.root)[1])[0];
        trees.lay_out_for_a_host_that_fails(&wake_panics);

        trees.declare(declared);
        wake_panics.store(true, Ordering::Relaxed);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| trees.build()))
            .expect_err("the panic goes on");
        assert_eq!(
            payload_text(payload.as_ref()),
            Some("the host cannot wake"),
            "the child stands after: {stands}"
        );

        wake_panics.store(false, Ordering::Relaxed);
        trees.build();
        trees.owner.finalize_tree(&mut trees.tree);

        assert!(trees.tree.get(child).is_none(), "the child was unmounted");
        let left = 3 + if stands { 2 } else { 0 };
        assert_eq!(
            trees.tree.len(),
            left,
            "the root, its rows and what stands in them"
        );
        let [first, second] = trees.children(trees.root)[..] else {
            panic!("the root holds two rows");
        };
        assert_eq!(trees.children(second), []);
        assert_eq!(trees.children(first).len(), usize::from(stands));
        for row in [first, second] {
            trees.assert_render_children_follow_slots(row);
        }
        let key = keyed.key().expect("the component is keyed");
        assert_eq!(
            trees.owner.element_for_global_key(key),
            trees.children(first).first().copied()
        );
    }
}
