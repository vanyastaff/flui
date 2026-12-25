//! The two-phase reconcile's bookkeeping, at the element tier: the
//! scenarios the in-place remap could not survive (a shift of two keyed
//! residents, a swap), the children kept outside the band (the render
//! object's kept index, a hold taken during the reconcile), plus the
//! panic boundary.

use std::rc::Rc;

use flui_foundation::{ValueKey, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::lazy::IndexBand;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};

use super::tests::{Request, build_at, child_at, in_service};
use super::{KeyLookup, LazyChildren, ServiceScope};
use crate::view::{RenderView, View, ViewExt};
use crate::{BoxedView, owner::BuildOwner, tree::ElementTree};

#[derive(Clone)]
struct KeyedBox {
    key: ValueKey<u32>,
}

impl KeyedBox {
    fn new(id: u32) -> Self {
        Self {
            key: ValueKey::new(id),
        }
    }
}

impl RenderView for KeyedBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::new(Some(10.0), Some(10.0))
    }
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for KeyedBox {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

#[derive(Clone)]
struct HostBox;
impl RenderView for HostBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::new(Some(100.0), Some(100.0))
    }
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}
impl View for HostBox {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
}

struct Fixture {
    tree: ElementTree,
    owner: BuildOwner,
    pipeline: PipelineCell,
    host: flui_foundation::ElementId,
    children: LazyChildren<usize>,
}

fn fixture() -> Fixture {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let host = tree.mount_root_with_pipeline_owner(
        &HostBox.boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    owner.build_alone(&mut tree, host);
    Fixture {
        tree,
        owner,
        pipeline,
        host,
        children: LazyChildren::new(),
    }
}

fn index_of(fx: &Fixture, id: flui_foundation::ElementId) -> Option<usize> {
    let render_id = fx.tree.get(id)?.element().render_id()?;
    fx.pipeline.with(|owner| {
        owner
            .render_tree()
            .get(render_id)?
            .parent_data()?
            .downcast_ref::<SliverMultiBoxAdaptorParentData>()
            .map(|pd| pd.index)
    })
}

fn seed(fx: &mut Fixture, ids: &[(usize, u32)]) -> Vec<flui_foundation::ElementId> {
    let mut out = Vec::new();
    for &(index, id) in ids {
        let id = ensure_at(fx, index, &KeyedBox::new(id).boxed());
        fx.owner.build_alone(&mut fx.tree, id);
        out.push(id);
    }
    out
}

#[derive(Clone)]
struct PlainBox;
impl RenderView for PlainBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::new(Some(10.0), Some(10.0))
    }
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}
impl View for PlainBox {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
}

/// A scroll that rebuilds the host must not call the builder for the
/// keyless residents the band is about to drop: they are carried over
/// for the band eviction, untouched. A keyed resident outside the band
/// is still reconciled — here its data moved into the band, so it is
/// relocated rather than rebuilt fresh. Nothing is mounted outside the
/// band, even when the builder has a view for the index.
fn keyless_residents_outside_the_band_are_carried_over_not_rebuilt() {
    let mut fx = fixture();
    // Keyless residents at 0 and 1, a keyed one (id 7) at 2; the band
    // moves to [4, 8) and the keyed item's data moves to index 5.
    let plain = [0usize, 1].map(|index| ensure_at(&mut fx, index, &PlainBox.boxed()));
    let keyed = seed(&mut fx, &[(2, 7)])[0];
    let built = Rc::new(std::cell::RefCell::new(Vec::<usize>::new()));
    let builder: Rc<dyn Fn(usize) -> Option<BoxedView>> = {
        let built = Rc::clone(&built);
        Rc::new(move |i| {
            built.borrow_mut().push(i);
            match i {
                5 => Some(BoxedView::new(KeyedBox::new(7))),
                _ => Some(BoxedView::new(PlainBox)),
            }
        })
    };
    let find = |key: &dyn ViewKey| (key.key_eq(&ValueKey::new(7u32))).then_some(5);
    let did_work = reconcile_from(&mut fx, None, &*builder, Some(&find));
    assert!(did_work);
    let built = built.borrow();
    assert!(
        !built.contains(&0) && !built.contains(&1),
        "the builder must not run for keyless residents outside the band; built={built:?}"
    );
    assert_eq!(
        child_at(&fx.children, 0),
        Some(plain[0]),
        "carried over, not evicted here"
    );
    assert_eq!(
        child_at(&fx.children, 1),
        Some(plain[1]),
        "carried over, not evicted here"
    );
    assert_eq!(
        child_at(&fx.children, 2),
        None,
        "the keyed resident left index 2"
    );
    assert_eq!(
        child_at(&fx.children, 5),
        Some(keyed),
        "the keyed resident moved into the band"
    );
    assert_eq!(index_of(&fx, keyed), Some(5));
    assert_eq!(
        fx.children.len(),
        3,
        "nothing mounted fresh: index 2 was out of band"
    );
}

/// A keyed resident may move to the index of a keyless one outside the band,
/// which the band eviction was to drop. The mover takes the index, and the
/// other one leaves the tree in this pass: no child stands where the residency
/// map does not know it.
fn a_keyed_resident_moves_onto_the_index_of_a_carried_over_one() {
    let mut fx = fixture();
    let plain = [0, 1].map(|index| ensure_at(&mut fx, index, &PlainBox.boxed()));
    let keyed = seed(&mut fx, &[(2, 7)])[0];
    let builder = |index: usize| -> Option<BoxedView> {
        Some(if index == 1 {
            BoxedView::new(KeyedBox::new(7))
        } else {
            BoxedView::new(PlainBox)
        })
    };
    let find = |key: &dyn ViewKey| (key.key_eq(&ValueKey::new(7u32))).then_some(1);
    reconcile_from(&mut fx, None, &builder, Some(&find));

    assert_eq!(child_at(&fx.children, 0), Some(plain[0]), "carried over");
    assert_eq!(
        child_at(&fx.children, 1),
        Some(keyed),
        "the keyed resident moved"
    );
    assert_eq!(child_at(&fx.children, 2), None);
    assert!(
        fx.tree.get(plain[1]).is_none(),
        "its predecessor is evicted"
    );
    assert_eq!(index_of(&fx, keyed), Some(1));
}

/// An item equal to the one it follows, whose update leaves its element clean.
#[derive(Clone)]
struct EqualBox {
    key: ValueKey<u32>,
}

impl RenderView for EqualBox {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::new(Some(10.0), Some(10.0))
    }
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for EqualBox {
    fn create_element(self: Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
    fn should_skip_rebuild(&self, _previous: &Self) -> bool {
        true
    }
}

/// The sliver is laid out again after a reconcile that did something: one that
/// moved or evicted a resident, and not one that found every resident in its
/// place with an equal view.
fn a_reconcile_reports_what_changes_the_layout() {
    let mut fx = fixture();
    let before = [(4, 1), (5, 2)].map(|(index, id)| {
        let key = ValueKey::new(id);
        let child = ensure_at(&mut fx, index, &EqualBox { key }.boxed());
        fx.owner.build_alone(&mut fx.tree, child);
        child
    });
    let mut reconciles_to = |shown: &[(usize, u32)]| {
        let builder = |index: usize| {
            let &(_, id) = shown.iter().find(|(at, _)| *at == index)?;
            let key = ValueKey::new(id);
            Some(EqualBox { key }.boxed())
        };
        let find = |key: &dyn ViewKey| {
            let mut shown = shown.iter();
            shown
                .find(|(_, id)| key.key_eq(&ValueKey::new(*id)))
                .map(|(index, _)| *index)
        };
        let did_work = reconcile_from(&mut fx, None, &builder, Some(&find));
        let residents: Vec<_> = (0..10)
            .filter_map(|index| Some((index, child_at(&fx.children, index)?)))
            .collect();
        (did_work, residents)
    };

    assert_eq!(
        reconciles_to(&[(4, 1), (5, 2)]),
        (false, vec![(4, before[0]), (5, before[1])])
    );
    assert_eq!(
        reconciles_to(&[(5, 1), (6, 2)]),
        (true, vec![(5, before[0]), (6, before[1])])
    );
    assert_eq!(reconciles_to(&[(5, 1)]), (true, vec![(5, before[0])]));
}

/// A view no element can be made from.
#[derive(Clone)]
struct Unmountable;

impl View for Unmountable {
    fn create_element(self: Rc<Self>) -> crate::element::ElementKind {
        panic!("no element can be made")
    }
}

/// A reconcile that stops at an index, whose item cannot be mounted and has no
/// error view, has given every survivor its new index in the render tree as
/// well as in the map, so the layout that comes before the retry finds one
/// child an index.
fn a_reconcile_that_stops_has_moved_every_survivor() {
    let mut fx = fixture();
    let moved = seed(&mut fx, &[(4, 1), (5, 2), (6, 3)]);
    fx.owner.capabilities_mut().error_view_builder = Some(|_| panic!("no error view can be made"));
    let builder = |index: usize| -> Option<BoxedView> {
        match index {
            4 => Some(Unmountable.boxed()),
            5..=7 => Some(BoxedView::new(KeyedBox::new(
                u32::try_from(index - 4).expect("BUG: a test index fits in u32"),
            ))),
            _ => None,
        }
    };
    let find = |key: &dyn ViewKey| {
        (5..=7).find(|&index| {
            let id = u32::try_from(index - 4).expect("BUG: a test index fits in u32");
            key.key_eq(&ValueKey::new(id))
        })
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reconcile_from(&mut fx, None, &builder, Some(&find));
    }))
    .expect_err("the panic of the factory goes on");

    for (index, child) in (5..).zip(moved) {
        assert_eq!(child_at(&fx.children, index), Some(child));
        assert_eq!(index_of(&fx, child), Some(index));
    }
    assert_eq!(fx.children.len(), 3, "the index that failed is vacant");
}

/// The type of the view an element was mounted from.
fn view_type_of(fx: &Fixture, id: flui_foundation::ElementId) -> std::any::TypeId {
    fx.tree
        .get(id)
        .expect("a live element")
        .element()
        .view_type_id()
}

/// Mount `view` at `index` as a service that wants it does.
fn ensure_at(fx: &mut Fixture, index: usize, view: &BoxedView) -> flui_foundation::ElementId {
    build_at(
        &mut fx.children,
        index,
        view,
        fx.host,
        &mut fx.tree,
        &mut fx.owner,
    )
}

/// Reconciles `fx`'s residents against `builder` with `[4, 8)` as the band
/// and `kept_index` as the index the render object keeps outside it.
fn reconcile_keeping(
    fx: &mut Fixture,
    kept_index: Option<usize>,
    builder: &dyn Fn(usize) -> Option<BoxedView>,
) {
    reconcile_from(fx, kept_index, builder, None);
}

/// [`reconcile_keeping`] of a delegate that finds a moved item with `find`. Says whether the
/// reconcile did work.
fn reconcile_from(
    fx: &mut Fixture,
    kept_index: Option<usize>,
    builder: &dyn Fn(usize) -> Option<BoxedView>,
    find: Option<&KeyLookup<'_, usize>>,
) -> bool {
    let request = Request {
        region: IndexBand::new(4..8).keeping(kept_index),
        wanted: &[],
        builder,
        find,
    };
    in_service(
        &mut fx.children,
        fx.host,
        &mut fx.tree,
        &mut fx.owner,
        &request,
        |children, region, source, scope: &mut ServiceScope<'_, '_>| {
            children.resolve_held(scope);
            children.reconcile(region, source, scope)
        },
    )
}

/// The keyless resident at the render object's kept index is reconciled
/// like an in-band one, so its data reaches it; its keyless neighbour
/// outside the band is carried over, unbuilt.
fn the_kept_index_is_rebuilt_not_carried_over() {
    let mut fx = fixture();
    let plain = [0, 1].map(|index| ensure_at(&mut fx, index, &PlainBox.boxed()));
    let built = Rc::new(std::cell::RefCell::new(Vec::<usize>::new()));
    let builder = {
        let built = Rc::clone(&built);
        move |index: usize| -> Option<BoxedView> {
            built.borrow_mut().push(index);
            Some(BoxedView::new(PlainBox))
        }
    };
    reconcile_keeping(&mut fx, Some(0), &builder);
    assert_eq!(
        *built.borrow(),
        [0],
        "the kept index is built, the carried-over neighbour is not"
    );
    assert_eq!(
        child_at(&fx.children, 0),
        Some(plain[0]),
        "updated in place"
    );
}

/// A view of another type at the kept index replaces its resident in the
/// pass that built it, though the index lies outside the band: the eviction
/// spares the kept index, so the view is mounted as an in-band one is.
fn the_kept_index_is_mounted_outside_the_band() {
    let mut fx = fixture();
    let old = ensure_at(&mut fx, 0, &PlainBox.boxed());
    let builder = |index: usize| -> Option<BoxedView> {
        Some(BoxedView::new(KeyedBox::new(
            u32::try_from(index).expect("BUG: a test index fits in u32"),
        )))
    };
    reconcile_keeping(&mut fx, Some(0), &builder);
    let new = child_at(&fx.children, 0).expect("the kept index holds the view built for it");
    assert_ne!(new, old, "the resident of the old type is replaced");
    assert_eq!(view_type_of(&fx, new), std::any::TypeId::of::<KeyedBox>());
}

/// A fixture whose host is a lazy list, so a keep-alive hold on one of
/// its children resolves to that child.
fn lazy_host_fixture() -> Fixture {
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let list = crate::element::SliverList::new(0usize, 10.0, Rc::new(|_| None));
    let host = tree.mount_root_with_pipeline_owner(
        &list.boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    Fixture {
        tree,
        owner,
        pipeline,
        host,
        children: LazyChildren::new(),
    }
}

/// A hold taken while the reconcile runs, as a `did_update_view` or a build takes one, keeps its
/// child through the eviction of the same service: the eviction resolves the holds again. The
/// unheld child beside it goes.
fn the_eviction_spares_a_child_held_during_the_reconcile() {
    let mut fx = lazy_host_fixture();
    let held = ensure_at(&mut fx, 0, &PlainBox.boxed());
    ensure_at(&mut fx, 1, &PlainBox.boxed());
    ensure_at(&mut fx, 4, &PlainBox.boxed());
    let handle = fx.owner.keep_alive.handle(held);
    let lease = std::cell::RefCell::new(None);
    let request = Request {
        region: IndexBand::new(4..8),
        wanted: &[],
        builder: &|index| {
            assert_eq!(index, 4, "the others are carried over");
            lease.replace(Some(handle.hold()));
            Some(PlainBox.boxed())
        },
        find: None,
    };
    fx.children.mark_stale();
    let worked = in_service(
        &mut fx.children,
        fx.host,
        &mut fx.tree,
        &mut fx.owner,
        &request,
        LazyChildren::serve,
    );
    assert!(worked, "the unheld child outside the region is evicted");
    assert_eq!(
        child_at(&fx.children, 0),
        Some(held),
        "the held child is kept"
    );
    assert_eq!(child_at(&fx.children, 1), None);
}

#[test]
fn sparse_reconcile_containment_matrix() {
    crate::table_test::run_table(
        "sparse_reconcile_containment_matrix",
        &[
            (
                "keyless_residents_outside_the_band_are_carried_over_not_rebuilt",
                keyless_residents_outside_the_band_are_carried_over_not_rebuilt as fn(),
            ),
            (
                "a_keyed_resident_moves_onto_the_index_of_a_carried_over_one",
                a_keyed_resident_moves_onto_the_index_of_a_carried_over_one as fn(),
            ),
            (
                "a_reconcile_that_stops_has_moved_every_survivor",
                a_reconcile_that_stops_has_moved_every_survivor as fn(),
            ),
            (
                "a_reconcile_reports_what_changes_the_layout",
                a_reconcile_reports_what_changes_the_layout as fn(),
            ),
            (
                "the_kept_index_is_rebuilt_not_carried_over",
                the_kept_index_is_rebuilt_not_carried_over as fn(),
            ),
            (
                "the_kept_index_is_mounted_outside_the_band",
                the_kept_index_is_mounted_outside_the_band as fn(),
            ),
            (
                "the_eviction_spares_a_child_held_during_the_reconcile",
                the_eviction_spares_a_child_held_during_the_reconcile as fn(),
            ),
        ],
    );
}
