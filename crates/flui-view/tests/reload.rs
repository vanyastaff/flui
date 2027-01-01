//! Adoption of an element into the image now loaded (ADR-0394 §2), within one image: what
//! `adopt` decides from the element alone, and that every way to implement `View` writes the
//! `adopt_element` of the element it mounts.

use std::any::Any;
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, Listenable};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::WidgetsBinding;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::dev_reload::{
    Adopter, AdopterEntry, AdopterTable, CodeAddress, ImageCode, ReassembleImage,
};
use flui_view::element::{ElementKind, StatefulBehavior, StatefulElement, StatelessElement};
use flui_view::prelude::*;
use flui_view::reload::{Adoption, adopt};
use flui_view::{
    AnimatedView, BoxedView, ElementBase, InheritedView, LifecycleContext, Memo, ParentDataView,
    ProxyView, RenderObjectContext, RenderView, RenderViewState, StatefulRenderView, View, ViewExt,
    ViewState,
};

#[derive(Clone, PartialEq, StatelessView)]
struct Label;

impl StatelessView for Label {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// A generic view type, which the image's adopter table has no entry for: its parent's view
/// adopts its element.
#[derive(Clone, StatelessView)]
struct Tagged<T: Clone + 'static> {
    tag: T,
}

impl<T: Clone + 'static> StatelessView for Tagged<T> {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

#[derive(Clone, StatefulView)]
struct Counter {
    start: u32,
}

struct CounterState;

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> CounterState {
        CounterState
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
        Label
    }

    fn did_update_view(&mut self, _old_view: &Counter, _new_view: &Counter) {
        COUNTER_UPDATES.set(COUNTER_UPDATES.get() + 1);
    }
}

thread_local! {
    /// How many times a `Counter`'s state saw its view updated on this test's thread.
    static COUNTER_UPDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
struct Theme {
    child: BoxedView,
}

impl InheritedView for Theme {
    type Data = u32;

    fn data(&self) -> &u32 {
        &7
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

flui_view::impl_inherited_view!(Theme);

#[derive(Clone)]
struct Pass {
    child: BoxedView,
}

impl ProxyView for Pass {
    fn child(&self) -> &BoxedView {
        &self.child
    }
}

flui_view::impl_proxy_view!(Pass);

#[derive(Clone)]
struct SitedChild {
    child: BoxedView,
}

impl ParentDataView for SitedChild {
    type ParentData = BoxParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> BoxParentData {
        BoxParentData::default()
    }

    fn apply_parent_data(&self, _parent_data: &mut BoxParentData) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_parent_data_view!(SitedChild);

#[derive(Clone)]
struct Pulse {
    ticks: Rc<ChangeNotifier>,
}

struct PulseState;

impl StatefulView for Pulse {
    type State = PulseState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PulseState {
        PulseState
    }
}

impl ViewState<Pulse> for PulseState {
    fn build(&self, _view: &Pulse, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

impl AnimatedView for Pulse {
    fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.ticks) as Rc<dyn Listenable>
    }
}

flui_view::impl_animated_view!(Pulse);

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_render_view!(Leaf);

#[derive(Clone)]
struct Gauge;

struct GaugeState;

impl StatefulRenderView for Gauge {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = GaugeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> GaugeState {
        GaugeState
    }

    fn create_render_object(
        &self,
        _state: &GaugeState,
        _ctx: &RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }
}

impl RenderViewState<Gauge> for GaugeState {
    fn update_render_object(
        &self,
        _view: &Gauge,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn child(&self, _view: &Gauge, _ctx: &dyn BuildContext) -> impl Into<flui_view::Child> {
        Leaf
    }
}

flui_view::impl_stateful_render_view!(Gauge);

/// A view written by hand, which takes the default `adopt_element`.
#[derive(Clone)]
struct ByHand;

impl StatelessView for ByHand {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

impl View for ByHand {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}

/// The address of the element's allocation.
fn address(element: &ElementKind) -> *const () {
    std::ptr::from_ref::<dyn ElementBase>(element.element()).cast::<()>()
}

/// The derives and every `impl_*_view!` macro write the `adopt_element` of the element they
/// mount: each adopts the element its own view built, as the same allocation in the same
/// variant, and hands back another view type's. A view written by hand keeps the default, which
/// hands back even its own.
#[test]
fn each_way_to_implement_view_adopts_its_own_element() {
    let child = || Leaf.boxed();
    let rows: [(&str, Rc<dyn View>, bool); 12] = [
        ("derive(StatelessView)", Rc::new(Label), true),
        (
            "derive(StatelessView) of a generic type",
            Rc::new(Tagged { tag: 3_u8 }),
            true,
        ),
        ("a BoxedView, as its view", Rc::new(Label.boxed()), true),
        (
            "a generic framework view written by hand (Memo)",
            Rc::new(Memo::new(Label)),
            true,
        ),
        ("derive(StatefulView)", Rc::new(Counter { start: 0 }), true),
        (
            "impl_inherited_view!",
            Rc::new(Theme { child: child() }),
            true,
        ),
        ("impl_proxy_view!", Rc::new(Pass { child: child() }), true),
        (
            "impl_parent_data_view!",
            Rc::new(SitedChild { child: child() }),
            true,
        ),
        (
            "impl_animated_view!",
            Rc::new(Pulse {
                ticks: Rc::new(ChangeNotifier::new()),
            }),
            true,
        ),
        ("impl_render_view!", Rc::new(Leaf), true),
        ("impl_stateful_render_view!", Rc::new(Gauge), true),
        ("a hand-written View", Rc::new(ByHand), false),
    ];
    for (way, view, adopts) in rows {
        let element = Rc::clone(&view).create_element();
        let (variant, at) = (element.variant_name(), address(&element));
        match view.adopt_element(element) {
            Adoption::Adopted(adopted) if adopts => {
                assert_eq!(adopted.variant_name(), variant, "{way}: the variant");
                assert_eq!(address(&adopted), at, "{way}: the allocation");
            }
            Adoption::NotThis(_) if !adopts => {}
            other => panic!("{way}: {other:?}"),
        }
        let other: Rc<dyn View> = if adopts {
            Rc::new(ByHand)
        } else {
            Rc::new(Label)
        };
        let element = other.create_element();
        assert!(
            matches!(view.adopt_element(element), Adoption::NotThis(_)),
            "{way}: another view type's element"
        );
    }
}

/// An adopted element is the allocation it arrived in, with everything the element holds:
/// mounted where it was, on the view it was built from, which is neither copied nor dropped.
/// (A state its first build creates sits in the same allocation; across two images `flui-cli`'s
/// live scenario `an_edited_counter_keeps_its_count_across_two_images` reads one.)
#[test]
fn an_adopted_element_keeps_its_state_and_its_allocation() {
    let view = Rc::new(Counter { start: 41 });
    let mut element = StatefulElement::new(Rc::clone(&view), StatefulBehavior::new());
    let mut owner = BuildOwner::new();
    element.mount(None, 3, &mut owner.element_owner_mut());
    let element = ElementKind::Stateful(Box::new(element));
    let (at, lifecycle) = (address(&element), element.lifecycle());

    let Adoption::Adopted(adopted) = adopt::<StatefulElement<Counter>>(element) else {
        panic!("an element of the type is adopted");
    };
    assert_eq!(address(&adopted), at, "the same allocation");
    assert_eq!(adopted.lifecycle(), lifecycle, "still mounted");
    assert_eq!(
        Rc::strong_count(&view),
        2,
        "the view is neither copied nor dropped"
    );
    let ElementKind::Stateful(adopted) = adopted else {
        panic!(
            "stored in its family's variant, not {}",
            adopted.variant_name()
        );
    };
    let adopted: Box<dyn Any> = adopted;
    let adopted = adopted
        .downcast::<StatefulElement<Counter>>()
        .expect("the element's type");
    assert!(
        std::ptr::eq(adopted.core().view(), Rc::as_ptr(&view)),
        "on the view it was built from"
    );
    assert_eq!(adopted.core().view().start, 41);
}

/// An element of another type is handed back untouched, whatever its family: another view type
/// of the same family, or of another.
#[test]
fn an_element_of_another_type_is_handed_back() {
    for element in [
        Rc::new(ByHand).create_element(),
        Rc::new(Counter { start: 0 }).create_element(),
        Rc::new(Leaf).create_element(),
    ] {
        let (variant, at) = (element.variant_name(), address(&element));
        let Adoption::NotThis(back) = adopt::<StatelessElement<Label>>(element) else {
            panic!("a {variant} element of another type is not adopted");
        };
        assert_eq!((back.variant_name(), address(&back)), (variant, at));
    }
}

/// A loader's answer that treats the elements at `behind` as built by an earlier image, and
/// holds an adopter for `Label` and a wrong one for `Counter`.
struct EarlierImage {
    behind: Vec<CodeAddress>,
}

impl ImageCode for EarlierImage {
    fn is_current(&self, code: CodeAddress) -> bool {
        !self.behind.contains(&code)
    }

    fn adopter(&self, view: &'static str) -> Option<Adopter> {
        // Label's adopter is its own; Pass's is a wrong one, which hands its element back;
        // Counter's refuses, as one whose layout changed would; Leaf has none.
        if view == std::any::type_name::<Label>() || view == std::any::type_name::<Pass>() {
            Some(Adopter::new(adopt::<StatelessElement<Label>>))
        } else if view == std::any::type_name::<Counter>() {
            Some(Adopter::new(Adoption::Refused))
        } else {
            None
        }
    }
}

/// A reassemble adopts each element whose code is an earlier image's through the adopter the
/// image's table holds for its view type, before it marks the tree for the build: an element with no
/// adopter, whose adopter hands it back or whose adopter refuses it stays behind and is named
/// once, the first refused named as such; an element whose code is current is not offered to any
/// adopter.
#[test]
fn a_reassemble_adopts_each_element_behind_by_its_type() {
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(
        &Pass {
            child: Counter { start: 0 }.boxed(),
        }
        .boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let address_of = |view: &str| {
        tree.iter_nodes()
            .map(|(_, node)| node.element())
            .find(|element| element.view_type_name() == view)
            .map_or_else(|| panic!("an element of {view}"), ElementBase::code_address)
    };
    let names = [
        std::any::type_name::<Pass>(),
        std::any::type_name::<Counter>(),
        std::any::type_name::<Label>(),
        std::any::type_name::<Leaf>(),
    ];
    let image = EarlierImage {
        behind: names.iter().map(|name| address_of(name)).collect(),
    };
    let addresses = tree
        .iter_nodes()
        .map(|(_, node)| std::ptr::from_ref::<dyn ElementBase>(node.element()).cast::<()>())
        .collect::<Vec<*const ()>>();

    let adoptions = owner.reassemble(&mut tree, ReassembleImage::Lent(Rc::new(image)));

    let mut behind = adoptions.behind().to_vec();
    behind.sort_unstable();
    let mut expected = vec![names[0], names[1], names[3]];
    expected.sort_unstable();
    assert_eq!(
        behind, expected,
        "no adopter, an adopter that hands back and one that refuses"
    );
    assert_eq!(adoptions.refused(), Some(names[1]));
    let mut merged = flui_view::dev_reload::Adoptions::default();
    merged.merge(adoptions.clone());
    merged.merge(adoptions.clone());
    assert_eq!(
        merged, adoptions,
        "two presentations' reassembles name each view type once"
    );
    assert_eq!(
        tree.iter_nodes()
            .map(|(_, node)| std::ptr::from_ref::<dyn ElementBase>(node.element()).cast::<()>())
            .collect::<Vec<*const ()>>(),
        addresses,
        "every element is put back in its node, the adopted one in its own allocation"
    );
    assert!(
        owner.dirty_count() >= 4,
        "then every element is marked for the build"
    );
    let mut again = owner
        .reassemble(&mut tree, ReassembleImage::Kept)
        .behind()
        .to_vec();
    again.sort_unstable();
    assert_eq!(
        again, expected,
        "a reassemble that keeps the image adopts into the one the owner kept"
    );
    assert!(
        owner
            .reassemble(&mut tree, ReassembleImage::Without)
            .behind()
            .is_empty(),
        "a reassemble to a version with no image adopts nothing"
    );
    assert!(
        owner
            .reassemble(&mut tree, ReassembleImage::Kept)
            .behind()
            .is_empty(),
        "and the owner keeps no earlier version's image after it"
    );
}

/// A loader's answer that treats the code at `behind` as an earlier image's and holds no
/// adopter, so an element behind is adopted only by the view of the current image that updates
/// it.
struct NoAdopters {
    behind: Vec<CodeAddress>,
}

impl ImageCode for NoAdopters {
    fn is_current(&self, code: CodeAddress) -> bool {
        !self.behind.contains(&code)
    }

    fn adopter(&self, _view: &'static str) -> Option<Adopter> {
        None
    }
}

/// After the reassemble the owner keeps the image: an element an update finds behind is adopted
/// by the parent's view when that view is the current image's, and stays behind when the view
/// is an earlier image's too; an element a mount finds behind is adopted by its type, here by
/// no adopter, so it stays behind.
#[test]
fn an_element_found_behind_after_the_pass_is_adopted_by_its_parents_view() {
    let names = [
        std::any::type_name::<Pass>(),
        std::any::type_name::<Counter>(),
        std::any::type_name::<Label>(),
        std::any::type_name::<Leaf>(),
    ];
    for earlier_views in [false, true] {
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let root = tree.mount_root(
            &Pass {
                child: Counter { start: 0 }.boxed(),
            }
            .boxed(),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        let mut behind: Vec<CodeAddress> = tree
            .iter_nodes()
            .map(|(_, node)| node.element().code_address())
            .collect();
        if earlier_views {
            behind.extend([View::code_address(&Label), View::code_address(&Leaf)]);
        }
        let pass = owner.reassemble(
            &mut tree,
            ReassembleImage::Lent(Rc::new(NoAdopters { behind })),
        );
        let mut found = pass.behind().to_vec();
        found.sort_unstable();
        let mut all = names.to_vec();
        all.sort_unstable();
        assert_eq!(found, all, "no adopter adopts in the pass");
        assert_eq!(
            owner.take_adoptions(),
            pass,
            "the owner's copy of the reassemble is the pass's"
        );

        owner.build_scope(&mut tree);
        let mut after = owner.take_adoptions().behind().to_vec();
        after.sort_unstable();
        let expected: &[&str] = if earlier_views {
            &[names[2], names[3]]
        } else {
            &[]
        };
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(
            after, expected,
            "each element its parent updated is adopted by the parent's view, unless that view \
             is an earlier image's (earlier views: {earlier_views})"
        );
    }

    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    let root = tree.mount_root(&Leaf.boxed(), &mut owner.element_owner_mut());
    let behind = vec![
        tree.get(root)
            .expect("the root is mounted")
            .element()
            .code_address(),
    ];
    let _ = owner.reassemble(
        &mut tree,
        ReassembleImage::Lent(Rc::new(NoAdopters { behind })),
    );
    let _ = owner.take_adoptions();
    let _child = tree.insert(&Leaf.boxed(), root, 0, &mut owner.element_owner_mut());
    assert_eq!(
        owner.take_adoptions().behind(),
        [names[3]],
        "a mounted element behind is offered to its type's adopter"
    );
}

/// An element an update finds behind whose view is an earlier image's and whose adopter refuses
/// it is not updated: it keeps the view its memory matches until the restart, and the refusal is
/// named. With the view of the current image the same element is adopted by it and updated.
#[test]
fn an_element_refused_at_an_update_is_not_updated() {
    for view_is_current in [false, true] {
        let mut tree = ElementTree::new();
        let mut owner = BuildOwner::new();
        let root = tree.mount_root(
            &Counter { start: 0 }.boxed(),
            &mut owner.element_owner_mut(),
        );
        owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
        owner.build_scope(&mut tree);
        let element = tree.get(root).expect("the root is mounted").element();
        let mut behind = vec![element.code_address()];
        if !view_is_current {
            behind.push(View::code_address(&Counter { start: 0 }));
        }
        let pass = owner.reassemble(
            &mut tree,
            ReassembleImage::Lent(Rc::new(EarlierImage { behind })),
        );
        assert_eq!(pass.refused(), Some(std::any::type_name::<Counter>()));
        let _ = owner.take_adoptions();
        owner.build_scope(&mut tree);
        COUNTER_UPDATES.set(0);

        tree.update(
            root,
            &Counter { start: 7 }.boxed(),
            &mut owner.element_owner_mut(),
        );

        let after = owner.take_adoptions();
        if view_is_current {
            assert_eq!(
                COUNTER_UPDATES.get(),
                1,
                "adopted by its view, then updated"
            );
            assert_eq!(after.refused(), None);
        } else {
            assert_eq!(COUNTER_UPDATES.get(), 0, "a refused element is not updated");
            assert_eq!(after.refused(), Some(std::any::type_name::<Counter>()));
        }
    }
}

/// A loader's answer that treats the code at `behind` as an earlier image's and holds `adopter`
/// for the view type named `view`.
struct OneAdopter {
    behind: CodeAddress,
    view: &'static str,
    adopter: Adopter,
}

impl ImageCode for OneAdopter {
    fn is_current(&self, code: CodeAddress) -> bool {
        code != self.behind
    }

    fn adopter(&self, view: &'static str) -> Option<Adopter> {
        (view == self.view).then_some(self.adopter)
    }
}

/// A loader's answer that panics when it is asked about any element.
struct PanickingImage;

impl ImageCode for PanickingImage {
    fn is_current(&self, _code: CodeAddress) -> bool {
        panic!("the loader's image panicked")
    }

    fn adopter(&self, _view: &'static str) -> Option<Adopter> {
        None
    }
}

/// A root mounted after a reassemble, as the root of a presentation installed then is, is adopted
/// into the image the owner keeps by its type before it mounts, as an inserted child is: one no
/// adopter names stays behind, one whose adopter refuses it is named refused, and a loader's image
/// that panics leaves no node in the tree.
#[test]
fn a_root_mounted_after_a_reassemble_is_adopted_by_its_type() {
    let leaf = std::any::type_name::<Leaf>();
    let behind_of = |tree: &ElementTree| {
        let root = tree.root().expect("the root is mounted");
        tree.get(root)
            .expect("the root's node")
            .element()
            .code_address()
    };
    let mut first = ElementTree::new();
    let mut owner = BuildOwner::new();
    let _root = first.mount_root(&Leaf.boxed(), &mut owner.element_owner_mut());
    let behind = behind_of(&first);

    let _ = owner.reassemble(
        &mut ElementTree::new(),
        ReassembleImage::Lent(Rc::new(NoAdopters {
            behind: vec![behind],
        })),
    );
    let _ = owner.take_adoptions();
    let mut installed = ElementTree::new();
    let _root = installed.mount_root(&Leaf.boxed(), &mut owner.element_owner_mut());
    assert_eq!(
        owner.take_adoptions().behind(),
        [leaf],
        "a root no adopter names stays behind"
    );

    let _ = owner.reassemble(
        &mut ElementTree::new(),
        ReassembleImage::Lent(Rc::new(OneAdopter {
            behind,
            view: leaf,
            adopter: Adopter::new(Adoption::Refused),
        })),
    );
    let _ = owner.take_adoptions();
    let mut refused = ElementTree::new();
    let _root = refused.mount_root(&Leaf.boxed(), &mut owner.element_owner_mut());
    assert_eq!(
        owner.take_adoptions().refused(),
        Some(leaf),
        "a root its adopter refuses is named refused, which raises to a restart"
    );

    let _ = owner.reassemble(
        &mut ElementTree::new(),
        ReassembleImage::Lent(Rc::new(PanickingImage)),
    );
    let mut stranded = ElementTree::new();
    let mut panic = flui_foundation::panic::FirstPanic::new();
    panic.contain(|| stranded.mount_root(&Leaf.boxed(), &mut owner.element_owner_mut()));
    assert_eq!(
        panic
            .held()
            .and_then(|payload| payload.downcast_ref::<&str>())
            .copied(),
        Some("the loader's image panicked"),
    );
    if let Some(payload) = panic.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
    assert!(
        stranded.is_empty() && stranded.root().is_none(),
        "the panic leaves no node in the tree"
    );
}

/// The adopt of a render view's element moves its render object too: the same allocation, put
/// back in its node of the render tree behind the adopting image's vtable and marked for layout,
/// which that image's code may answer differently. Both render families do.
#[test]
fn an_adopted_render_views_element_moves_its_render_object() {
    /// The render object of the element of `view`: its id, its allocation, and whether it needs
    /// layout.
    fn render_of(
        binding: &WidgetsBinding,
        view: &str,
    ) -> (flui_foundation::RenderId, *const RenderSizedBox, bool) {
        let id = binding
            .with_element_tree(|tree| {
                tree.iter_nodes()
                    .map(|(_, node)| node.element())
                    .find(|element| element.view_type_name() == view)
                    .and_then(ElementBase::render_id)
            })
            .expect("the view's render object");
        let pipeline = binding
            .pipeline_owner()
            .expect("the binding has a pipeline");
        pipeline.with(|pipeline| {
            let object = pipeline
                .render_object::<RenderSizedBox>(id)
                .expect("a sized box");
            let needs_layout = pipeline
                .render_tree()
                .get(id)
                .expect("its node")
                .needs_layout();
            (id, std::ptr::from_ref(object), needs_layout)
        })
    }

    let rows: [(&str, BoxedView, &'static str, Adopter); 2] = [
        (
            "impl_render_view!",
            Leaf.boxed(),
            std::any::type_name::<Leaf>(),
            Adopter::new(|element| Leaf.adopt_element(element)),
        ),
        (
            "impl_stateful_render_view!",
            Gauge.boxed(),
            std::any::type_name::<Gauge>(),
            Adopter::new(|element| Gauge.adopt_element(element)),
        ),
    ];
    for (way, root, view, adopter) in rows {
        let binding = WidgetsBinding::new();
        binding.set_pipeline_owner(flui_rendering::pipeline::PipelineCell::new(
            flui_rendering::pipeline::PipelineOwner::new(
                flui_rendering::TextContextHandle::standalone(),
            ),
        ));
        binding
            .attach_root_widget(&root)
            .expect("a fresh binding attaches");
        binding.draw_frame();
        binding
            .pipeline_owner()
            .expect("the binding has a pipeline")
            .with_mut(|owner| {
                owner.set_root_constraints(Some(
                    flui_rendering::constraints::BoxConstraints::tight(
                        flui_foundation::geometry::Size::new(100.0, 100.0),
                    ),
                ));
                flui_rendering::testing::SceneHost::new()
                    .run_frame(owner)
                    .expect("the frame lays the tree out");
            });
        let (id, before, dirty) = render_of(&binding, view);
        assert!(!dirty, "{way}: laid out by the frame");
        let behind = binding
            .with_element_tree(|tree| {
                tree.iter_nodes()
                    .map(|(_, node)| node.element())
                    .find(|element| element.view_type_name() == view)
                    .map(ElementBase::code_address)
            })
            .expect("the root view's element");

        let adoptions = binding.perform_reassemble(ReassembleImage::Lent(Rc::new(OneAdopter {
            behind,
            view,
            adopter,
        })));

        assert!(
            adoptions.behind().is_empty(),
            "{way}: {:?}",
            adoptions.behind()
        );
        let (after_id, after, dirty) = render_of(&binding, view);
        assert_eq!(
            (after_id, after),
            (id, before),
            "{way}: the same node and allocation"
        );
        assert!(
            dirty,
            "{way}: marked for layout with the adopting image's code"
        );
        let moved = binding
            .pipeline_owner()
            .expect("the binding has a pipeline")
            .with_mut(|owner| {
                 owner.rebox_render_object::<BoxProtocol, flui_rendering::layout::Mounted<flui_objects::RenderFlex>>(id)
            });
        assert!(
            !moved,
            "{way}: a render object of another type is left as it was"
        );
    }
}

/// A render view with one child, for a parent-data view under a render parent.
#[derive(Clone)]
struct Frame {
    child: BoxedView,
}

impl RenderView for Frame {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

flui_view::impl_render_view!(Frame);

/// The adopt of a parent-data view's element moves the parent data it wrote on its render
/// child too: the same allocation, put back behind the adopting image's vtable, and the render
/// parent that reads it is marked for layout. Both ways an element is adopted do: by its type in
/// the reassemble's pass, and by its parent's view when the parent updates it after the pass.
#[test]
fn an_adopted_parent_data_views_element_moves_the_parent_data_it_wrote() {
    for by_type in [true, false] {
        adopt_a_parent_data_views_element(by_type);
    }
}

fn adopt_a_parent_data_views_element(by_type: bool) {
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(flui_rendering::pipeline::PipelineCell::new(
        flui_rendering::pipeline::PipelineOwner::new(
            flui_rendering::TextContextHandle::standalone(),
        ),
    ));
    let root = Frame {
        child: SitedChild {
            child: Leaf.boxed(),
        }
        .boxed(),
    };
    binding
        .attach_root_widget(&root.boxed())
        .expect("a fresh binding attaches");
    binding.draw_frame();
    let pipeline = binding
        .pipeline_owner()
        .expect("the binding has a pipeline");
    pipeline.with_mut(|owner| {
        owner.set_root_constraints(Some(flui_rendering::constraints::BoxConstraints::tight(
            flui_foundation::geometry::Size::new(100.0, 100.0),
        )));
        flui_rendering::testing::SceneHost::new()
            .run_frame(owner)
            .expect("the frame lays the tree out");
    });
    let render_of = |view: &str| {
        binding
            .with_element_tree(|tree| {
                tree.iter_nodes()
                    .map(|(_, node)| node.element())
                    .find(|element| element.view_type_name() == view)
                    .and_then(ElementBase::render_id)
            })
            .expect("the view's render object")
    };
    let (frame, leaf) = (
        render_of(std::any::type_name::<Frame>()),
        render_of(std::any::type_name::<Leaf>()),
    );
    let read = || {
        pipeline.with(|owner| {
            let tree = owner.render_tree();
            let parent_data = tree
                .get(leaf)
                .and_then(|node| node.parent_data())
                .expect("the leaf's parent data");
            (
                std::ptr::from_ref(parent_data).cast::<()>(),
                tree.get(frame).expect("the frame's node").needs_layout(),
            )
        })
    };
    let (before, dirty) = read();
    assert!(!dirty, "laid out by the frame");
    let behind = binding
        .with_element_tree(|tree| {
            tree.iter_nodes()
                .map(|(_, node)| node.element())
                .find(|element| element.view_type_name() == std::any::type_name::<SitedChild>())
                .map(ElementBase::code_address)
        })
        .expect("the parent-data view's element");

    let image: Rc<dyn ImageCode> = if by_type {
        Rc::new(OneAdopter {
            behind,
            view: std::any::type_name::<SitedChild>(),
            adopter: Adopter::new(|element| {
                SitedChild {
                    child: Leaf.boxed(),
                }
                .adopt_element(element)
            }),
        })
    } else {
        Rc::new(NoAdopters {
            behind: vec![behind],
        })
    };

    let pass = binding.perform_reassemble(ReassembleImage::Lent(image));
    assert_eq!(
        binding.take_adoptions(),
        pass,
        "the owner's copy of the reassemble is the pass's"
    );
    binding.draw_frame();
    let after_the_pass = binding.take_adoptions();
    assert!(
        after_the_pass.behind().is_empty(),
        "{:?}",
        after_the_pass.behind()
    );

    if by_type {
        assert!(pass.behind().is_empty(), "{:?}", pass.behind());
    }
    let (after, dirty) = read();
    assert_eq!(after, before, "the same allocation (by type: {by_type})");
    assert!(
        dirty,
        "the render parent that reads it is marked for layout (by type: {by_type})"
    );
}

/// The adopter table of this test's image names each concrete view type its derives and macros
/// implement, and each adopter adopts an element of its type. A generic view type has no entry,
/// so a lookup of its name misses and its element is left to its parent's view.
#[test]
fn the_images_adopter_table_names_each_concrete_view_type() {
    let table = AdopterTable::new(flui_view::__adopter_table!());
    /// A view type's name, and the element a fresh one of its views mounts.
    type Row = (&'static str, fn() -> ElementKind);
    let concrete: [Row; 11] = [
        (std::any::type_name::<SitedLeaf>(), || {
            Rc::new(SitedLeaf {
                site: flui_foundation::CreationSite::unknown(),
            })
            .create_element()
        }),
        (std::any::type_name::<SitedGauge>(), || {
            Rc::new(SitedGauge {
                site: flui_foundation::CreationSite::unknown(),
            })
            .create_element()
        }),
        (std::any::type_name::<Label>(), || {
            Rc::new(Label).create_element()
        }),
        (std::any::type_name::<Counter>(), || {
            Rc::new(Counter { start: 0 }).create_element()
        }),
        (std::any::type_name::<Theme>(), || {
            Rc::new(Theme {
                child: Leaf.boxed(),
            })
            .create_element()
        }),
        (std::any::type_name::<Pass>(), || {
            Rc::new(Pass {
                child: Leaf.boxed(),
            })
            .create_element()
        }),
        (std::any::type_name::<SitedChild>(), || {
            Rc::new(SitedChild {
                child: Leaf.boxed(),
            })
            .create_element()
        }),
        (std::any::type_name::<Pulse>(), || {
            Rc::new(Pulse {
                ticks: Rc::new(ChangeNotifier::new()),
            })
            .create_element()
        }),
        (std::any::type_name::<Leaf>(), || {
            Rc::new(Leaf).create_element()
        }),
        (std::any::type_name::<Gauge>(), || {
            Rc::new(Gauge).create_element()
        }),
        (std::any::type_name::<Frame>(), || {
            Rc::new(Frame {
                child: Leaf.boxed(),
            })
            .create_element()
        }),
    ];
    for (view, element) in concrete {
        let adopter = table
            .adopter(view)
            .unwrap_or_else(|| panic!("the table names {view}"));
        assert!(
            matches!(adopter.adopt(element()), Adoption::Adopted(_)),
            "the adopter of {view} adopts its element"
        );
    }
    assert!(
        table.adopter(std::any::type_name::<Tagged<u8>>()).is_none(),
        "a generic view type has no entry"
    );
}

/// `type_name` is not promised to be unique: a name two entries state adopts no element, which
/// refuses it, so the reassemble is raised to a restart rather than one of them picked.
#[test]
fn a_name_two_adopter_entries_state_refuses_its_elements() {
    fn label() -> &'static str {
        "the same name"
    }
    let entries = [
        AdopterEntry::NONE,
        AdopterEntry::new(label, Adopter::new(adopt::<StatelessElement<Label>>)),
        AdopterEntry::new(label, Adopter::new(adopt::<StatelessElement<Label>>)),
    ];
    let one = AdopterTable::new(&entries[..2]);
    assert_eq!(one.len(), 1, "the empty entry is skipped");
    assert!(matches!(
        one.adopter(label())
            .expect("one entry names it")
            .adopt(Rc::new(Label).create_element()),
        Adoption::Adopted(_)
    ));
    let two = AdopterTable::new(&entries);
    assert!(
        matches!(
            two.adopter(label())
                .expect("the name is in the table")
                .adopt(Rc::new(Label).create_element()),
            Adoption::Refused(_)
        ),
        "an ambiguous name refuses"
    );
}

/// `impl_render_view!`'s `site =` form, which writes its own adopter entry.
#[derive(Clone)]
struct SitedLeaf {
    site: flui_foundation::CreationSite,
}

impl RenderView for SitedLeaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui_view::impl_render_view!(SitedLeaf, site = site);

/// `impl_stateful_render_view!`'s `site =` form.
#[derive(Clone)]
struct SitedGauge {
    site: flui_foundation::CreationSite,
}

impl StatefulRenderView for SitedGauge {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = GaugeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> GaugeState {
        GaugeState
    }

    fn create_render_object(
        &self,
        _state: &GaugeState,
        _ctx: &RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }
}

impl RenderViewState<SitedGauge> for GaugeState {
    fn update_render_object(
        &self,
        _view: &SitedGauge,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn child(&self, _view: &SitedGauge, _ctx: &dyn BuildContext) -> impl Into<flui_view::Child> {
        Leaf
    }
}

flui_view::impl_stateful_render_view!(SitedGauge, site = site);

/// What is behind once a frame ends is read from the tree as it stands, through the image the
/// owner keeps: an element whose code the image does not run is named by its view type, one that
/// left the tree is not, and an owner that keeps no image names none (ADR-0394 §2).
#[test]
fn what_is_behind_is_read_from_the_tree_as_it_stands() {
    let mut tree = ElementTree::new();
    let mut owner = BuildOwner::new();
    assert!(
        owner.behind(&tree).behind().is_empty(),
        "no image, nothing behind"
    );
    let root = tree.mount_root(
        &Pass {
            child: Leaf.boxed(),
        }
        .boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let leaf = tree
        .iter_nodes()
        .find(|(_, node)| node.element().view_type_name() == std::any::type_name::<Leaf>())
        .map(|(id, node)| (id, node.element().code_address()))
        .expect("the leaf is mounted");
    let _ = owner.reassemble(
        &mut tree,
        ReassembleImage::Lent(Rc::new(NoAdopters {
            behind: vec![leaf.1],
        })),
    );
    assert_eq!(
        owner.behind(&tree).behind(),
        [std::any::type_name::<Leaf>()]
    );
    tree.remove(leaf.0, &mut owner.element_owner_mut());
    assert!(
        owner.behind(&tree).behind().is_empty(),
        "an element that left the tree is not behind"
    );
}
