//! What an element owns apart from its view drops in the removal, for each kind of element that
//! owns something, and the view drops with the element (ADR-0541 §1).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::panic::CaughtPanic;
use flui_foundation::{ChangeNotifier, Listenable};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::{
    AnimatedView, BoxedView, BuildContext, BuildContextExt, FieldMask, InheritedView, IntoView,
    LifecycleContext, Observable, ProvidedSlot, ProvidedValue, RebuildReason, RenderObjectContext,
    RenderViewState, StatefulRenderView, StatefulView, StatelessView, ViewExt, ViewState,
};

type Log = Rc<RefCell<Vec<&'static str>>>;

/// Pushes its entry when it drops, and panics with it then where it is to.
struct Dropped {
    log: Log,
    entry: &'static str,
    panics: bool,
}

impl Drop for Dropped {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.entry);
        assert!(!self.panics, "{}", self.entry);
    }
}

impl ProvidedValue for Dropped {
    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

/// A second provided type, since an element publishes one value of each.
struct Another(#[expect(dead_code, reason = "held for its destructor")] Dropped);

impl ProvidedValue for Another {
    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

/// What each view of this file holds: its log, a value of its own and whether its state and what it provides panic in their drop.
#[derive(Clone)]
struct DropProbe {
    log: Log,
    panics: bool,
    _view: Rc<Dropped>,
}

impl DropProbe {
    fn new(log: &Log, panics: bool) -> Self {
        let view = Dropped {
            log: Rc::clone(log),
            entry: "view",
            panics: false,
        };
        Self {
            log: Rc::clone(log),
            panics,
            _view: Rc::new(view),
        }
    }

    fn state(&self) -> State {
        State(Dropped {
            log: Rc::clone(&self.log),
            entry: "state",
            panics: self.panics,
        })
    }

    fn provide(&self, values: &mut ProvidedSlot<'_>) {
        let provided = |entry| Dropped {
            log: Rc::clone(&self.log),
            entry,
            panics: self.panics,
        };
        values.value(provided("provided"));
        values.value(Another(provided("another")));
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
struct Stateless(DropProbe);

impl StatelessView for Stateless {
    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        self.0.provide(values);
    }

    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Nothing
    }
}

#[derive(Clone, StatefulView)]
struct Stateful(DropProbe);

impl StatefulView for Stateful {
    type State = State;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> State {
        self.0.state()
    }
}

impl ViewState<Stateful> for State {
    fn provide(&self, view: &Stateful, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        view.0.provide(values);
    }

    fn build(&self, _view: &Stateful, _ctx: &dyn BuildContext) -> impl IntoView {
        Nothing
    }
}

#[derive(Clone)]
struct Animated(DropProbe);

impl StatefulView for Animated {
    type State = State;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> State {
        self.0.state()
    }
}

impl ViewState<Animated> for State {
    fn provide(&self, view: &Animated, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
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
struct StatefulRender(DropProbe);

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

    fn provide(
        &self,
        view: &StatefulRender,
        _ctx: &dyn BuildContext,
        values: &mut ProvidedSlot<'_>,
    ) {
        view.0.provide(values);
    }
}

flui_view::impl_stateful_render_view!(StatefulRender);

type MakeView = fn(DropProbe) -> BoxedView;

const KINDS: [(&str, MakeView, bool); 4] = [
    (
        "stateless",
        |drop_probe| Stateless(drop_probe).boxed(),
        false,
    ),
    ("stateful", |drop_probe| Stateful(drop_probe).boxed(), true),
    ("animated", |drop_probe| Animated(drop_probe).boxed(), true),
    (
        "stateful render",
        |drop_probe| StatefulRender(drop_probe).boxed(),
        true,
    ),
];

/// Mounts and builds the view that `make` gives, and removes it: what the log says while the
/// element that left waits to be freed, the text of the panic it raised, and the log at the end.
fn remove(make: MakeView, panics: bool) -> (Vec<&'static str>, Option<String>, Vec<&'static str>) {
    remove_view(panics, make)
}

/// [`remove`] of a view that `make` closes over.
fn remove_view(
    panics: bool,
    make: impl FnOnce(DropProbe) -> BoxedView,
) -> (Vec<&'static str>, Option<String>, Vec<&'static str>) {
    let log = Log::default();
    let view = make(DropProbe::new(&log, panics));
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&view, &mut owner.element_owner_mut());
    drop(view);
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    assert_eq!(*log.borrow(), [""; 0], "nothing drops while it is mounted");
    let removed =
        flui_foundation::panic::catch(|| tree.remove(root, &mut owner.element_owner_mut()));
    let in_removal = log.borrow().clone();
    let raised = removed
        .as_ref()
        .err()
        .and_then(CaughtPanic::text)
        .map(str::to_owned);
    while let Some(element) = owner.take_retired() {
        drop(flui_foundation::panic::catch(|| drop(element)));
    }
    let at_the_end = log.borrow().clone();
    (in_removal, raised, at_the_end)
}

#[test]
fn a_state_and_what_it_provided_drop_in_the_removal_and_the_view_after_it() {
    for (kind, make, has_state) in KINDS {
        let mut expected = vec!["provided", "another"];
        if has_state {
            expected.insert(0, "state");
        }
        let (in_removal, raised, at_the_end) = remove(make, false);
        assert_eq!((&in_removal, raised), (&expected, None), "{kind}");
        expected.push("view");
        assert_eq!(at_the_end, expected, "{kind}");
    }
}

/// Destructors of the state and of each provided value that all panic leave the order as it is, and
/// the removal raises the first panic once everything has dropped.
#[test]
fn destructors_that_panic_leave_the_removal_whole() {
    for (kind, make, has_state) in KINDS {
        let (in_removal, raised, at_the_end) = remove(make, true);
        let first = if has_state { "state" } else { "provided" };
        assert_eq!(raised.as_deref(), Some(first), "{kind}");
        assert!(!in_removal.contains(&"view"), "{kind}");
        let states = usize::from(!has_state);
        assert_eq!(
            at_the_end,
            ["state", "provided", "another", "view"][states..],
            "{kind}"
        );
    }
}

/// What [`Shaded`] provides. Not `Clone`: the element reads it from the view it holds.
#[derive(PartialEq, Observable)]
struct Shade {
    tone: u32,
}

/// Provides a shade, and tells what its child reads.
#[derive(Clone)]
struct Shaded {
    shade: Rc<Shade>,
    _drop_probe: DropProbe,
    child: BoxedView,
}

impl InheritedView for Shaded {
    type Data = Shade;

    fn data(&self) -> &Shade {
        &self.shade
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.shade != old.shade
    }

    fn changed_fields(&self, old: &Self) -> FieldMask<Shade> {
        self.data().changed_fields(old.data())
    }
}

flui_view::impl_inherited_view!(Shaded);

#[derive(Clone, StatelessView)]
struct ReadsTone(Rc<Cell<Option<u32>>>);

impl StatelessView for ReadsTone {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0
            .set(ctx.depend_on_field::<Shaded, _, _>(Shade::FIELD_TONE, |tone| *tone));
        Nothing
    }
}

/// An inherited element owns nothing apart from its view: the removal drops nothing.
#[test]
fn an_inherited_element_keeps_its_data_in_the_view_it_drops_with() {
    let read = Rc::new(Cell::new(None));
    let child = ReadsTone(Rc::clone(&read)).boxed();
    let removed = remove_view(false, |drop_probe| {
        Shaded {
            shade: Rc::new(Shade { tone: 7 }),
            _drop_probe: drop_probe,
            child,
        }
        .boxed()
    });
    assert_eq!(read.get(), Some(7));
    assert_eq!(removed, (vec![], None, vec!["view"]));
}
