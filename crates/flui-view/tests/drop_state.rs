//! What an element owns apart from its view drops in the removal, for each kind of element that
//! owns something, and the view drops with the element (ADR-0541 §1).

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, Listenable};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::{
    AnimatedView, BoxedView, BuildContext, IntoView, LifecycleContext, Provided, ProvidedValue,
    RebuildReason, RenderObjectContext, RenderViewState, StatefulRenderView, StatefulView,
    StatelessView, ViewExt, ViewState,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// Pushes its entry when it drops, and panics then where it is to.
struct Dropped {
    log: Log,
    entry: &'static str,
    panics: bool,
}

impl Drop for Dropped {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.entry);
        assert!(!self.panics, "the destructor fails");
    }
}

impl ProvidedValue for Dropped {
    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

/// What each view of this file holds: its log, a value of its own and whether its state panics.
#[derive(Clone)]
struct Held {
    log: Log,
    state_panics: bool,
    _view: Rc<Dropped>,
}

impl Held {
    fn new(log: &Log, state_panics: bool) -> Self {
        let view = Dropped {
            log: Rc::clone(log),
            entry: "view",
            panics: false,
        };
        Self {
            log: Rc::clone(log),
            state_panics,
            _view: Rc::new(view),
        }
    }

    fn state(&self) -> State {
        State(Dropped {
            log: Rc::clone(&self.log),
            entry: "state",
            panics: self.state_panics,
        })
    }

    fn provide(&self, values: &mut Provided<'_>) {
        values.value(Dropped {
            log: Rc::clone(&self.log),
            entry: "provided",
            panics: false,
        });
    }
}

struct State(#[expect(dead_code, reason = "held for its destructor")] Dropped);

/// A view with nothing in it.
#[derive(Clone, StatelessView)]
struct Nothing;

impl StatelessView for Nothing {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_view::ErrorView::new("nothing")
    }
}

#[derive(Clone, StatelessView)]
struct Stateless(Held);

impl StatelessView for Stateless {
    fn provide(&self, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        self.0.provide(values);
    }

    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Nothing
    }
}

#[derive(Clone, StatefulView)]
struct Stateful(Held);

impl StatefulView for Stateful {
    type State = State;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> State {
        self.0.state()
    }
}

impl ViewState<Stateful> for State {
    fn provide(&self, view: &Stateful, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        view.0.provide(values);
    }

    fn build(&self, _view: &Stateful, _ctx: &dyn BuildContext) -> impl IntoView {
        Nothing
    }
}

#[derive(Clone)]
struct Animated(Held);

impl StatefulView for Animated {
    type State = State;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> State {
        self.0.state()
    }
}

impl ViewState<Animated> for State {
    fn provide(&self, view: &Animated, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        view.0.provide(values);
    }

    fn build(&self, _view: &Animated, _ctx: &dyn BuildContext) -> impl IntoView {
        Nothing
    }
}

impl AnimatedView for Animated {
    fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::new(ChangeNotifier::new())
    }
}

flui_view::impl_animated_view!(Animated);

#[derive(Clone)]
struct StatefulRender(Held);

impl StatefulRenderView for StatefulRender {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = State;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> State {
        self.0.state()
    }

    fn create_render_object(
        &self,
        _state: &State,
        _ctx: &RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }
}

impl RenderViewState<StatefulRender> for State {
    fn update_render_object(
        &self,
        _view: &StatefulRender,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn provide(&self, view: &StatefulRender, _ctx: &dyn BuildContext, values: &mut Provided<'_>) {
        view.0.provide(values);
    }
}

flui_view::impl_stateful_render_view!(StatefulRender);

type MakeView = fn(Held) -> BoxedView;

const KINDS: [(&str, MakeView, bool); 4] = [
    ("stateless", |held| Stateless(held).boxed(), false),
    ("stateful", |held| Stateful(held).boxed(), true),
    ("animated", |held| Animated(held).boxed(), true),
    ("stateful render", |held| StatefulRender(held).boxed(), true),
];

/// Mounts and builds the view that `make` gives, and removes it: what the log says while the
/// element that left is still held, whether the removal panicked, and the log at the end.
fn remove(make: MakeView, state_panics: bool) -> (Vec<&'static str>, bool, Vec<&'static str>) {
    let log = Log::default();
    let view = make(Held::new(&log, state_panics));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view, &mut owner.element_owner_mut());
    drop(view);
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(*log.borrow(), [""; 0], "nothing drops while it is mounted");
    let removed = catch_unwind(AssertUnwindSafe(|| {
        tree.remove(root, &mut owner.element_owner_mut())
    }));
    let in_removal = log.borrow().clone();
    let has_panicked = removed.is_err();
    drop(removed);
    let at_the_end = log.borrow().clone();
    (in_removal, has_panicked, at_the_end)
}

#[test]
fn a_state_and_what_it_provided_drop_in_the_removal_and_the_view_after_it() {
    for (kind, make, has_state) in KINDS {
        let mut expected = vec!["provided"];
        if has_state {
            expected.insert(0, "state");
        }
        let (in_removal, has_panicked, at_the_end) = remove(make, false);
        assert_eq!((&in_removal, has_panicked), (&expected, false), "{kind}");
        expected.push("view");
        assert_eq!(at_the_end, expected, "{kind}");
    }
}

/// A state whose destructor panics leaves the order as it is: the removal raises the panic once
/// everything has dropped.
#[test]
fn a_state_that_panics_in_its_drop_takes_what_it_provided_with_it() {
    for (kind, make, _) in KINDS.into_iter().filter(|(.., has_state)| *has_state) {
        let (in_removal, has_panicked, _) = remove(make, true);
        assert!(has_panicked, "{kind}");
        assert_eq!(in_removal, ["state", "provided", "view"], "{kind}");
    }
}
