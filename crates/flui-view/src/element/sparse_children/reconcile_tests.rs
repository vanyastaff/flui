//! The two-phase reconcile's bookkeeping, at the element tier: the
//! scenarios the in-place remap could not survive (a shift of two keyed
//! residents, a swap), the children kept outside the band (the render
//! object's kept index, a hold taken after the kept set formed), plus the
//! panic boundary.

use std::rc::Rc;

use flui_foundation::{ValueKey, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};

use super::{ReconcileSource, SparseChildren, item_exists};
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
    sparse: SparseChildren,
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
    Fixture {
        tree,
        owner,
        pipeline,
        host,
        sparse: SparseChildren::new(),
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
        let mut element_owner = fx.owner.element_owner_mut();
        out.push(fx.sparse.ensure(
            index,
            &KeyedBox::new(id).boxed(),
            fx.host,
            &mut fx.tree,
            &mut element_owner,
            &fx.pipeline,
        ));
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
    let plain = {
        let mut element_owner = fx.owner.element_owner_mut();
        [0usize, 1].map(|index| {
            fx.sparse.ensure(
                index,
                &PlainBox.boxed(),
                fx.host,
                &mut fx.tree,
                &mut element_owner,
                &fx.pipeline,
            )
        })
    };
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
    let outcome = {
        let mut element_owner = fx.owner.element_owner_mut();
        let kept = fx.sparse.kept_outside_band(None, &fx.tree, &element_owner);
        fx.sparse.reconcile(
            ReconcileSource {
                builder: &*builder,
                find_index_by_key: Some(&find),
                item_count: 100,
                retain_band: (4, 8),
                kept: &kept,
            },
            fx.host,
            &mut fx.tree,
            &mut element_owner,
            &fx.pipeline,
        )
    };
    assert!(outcome.did_work);
    let built = built.borrow();
    assert!(
        !built.contains(&0) && !built.contains(&1),
        "the builder must not run for keyless residents outside the band; built={built:?}"
    );
    assert_eq!(
        fx.sparse.get(0),
        Some(plain[0]),
        "carried over, not evicted here"
    );
    assert_eq!(
        fx.sparse.get(1),
        Some(plain[1]),
        "carried over, not evicted here"
    );
    assert_eq!(fx.sparse.get(2), None, "the keyed resident left index 2");
    assert_eq!(
        fx.sparse.get(5),
        Some(keyed),
        "the keyed resident moved into the band"
    );
    assert_eq!(index_of(&fx, keyed), Some(5));
    assert_eq!(
        fx.sparse.len(),
        3,
        "nothing mounted fresh: index 2 was out of band"
    );
}

/// A render view whose `create_render_object` panics — the user code
/// `ElementTree::insert` reaches through `RenderBehavior::on_mount`, one
/// level past the builder boundary.
#[derive(Clone)]
struct PanicsOnCreate;

impl RenderView for PanicsOnCreate {
    type Protocol = flui_rendering::protocol::BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        panic!("create_render_object boom")
    }
    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for PanicsOnCreate {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::render_variable(self)
    }
}

/// The type of the view an element was mounted from.
fn view_type_of(fx: &Fixture, id: flui_foundation::ElementId) -> std::any::TypeId {
    fx.tree
        .get(id)
        .expect("a live element")
        .element()
        .view_type_id()
}

/// The boundary one level up from the builder: a panic inside the item's
/// own `create_render_object` substitutes the error view at that index and
/// leaves every other index mounted. Without it the panic unwinds out of
/// `reconcile`, through the service pass, and takes the frame down.
/// Mount `view` at `index` the way the band walker does.
fn ensure_at(fx: &mut Fixture, index: usize, view: &BoxedView) -> flui_foundation::ElementId {
    let mut element_owner = fx.owner.element_owner_mut();
    fx.sparse.ensure(
        index,
        view,
        fx.host,
        &mut fx.tree,
        &mut element_owner,
        &fx.pipeline,
    )
}

fn a_child_panicking_in_create_render_object_is_replaced_at_that_index_only() {
    let mut fx = fixture();
    ensure_at(&mut fx, 0, &KeyedBox::new(0).boxed());
    ensure_at(&mut fx, 1, &PanicsOnCreate.boxed());
    ensure_at(&mut fx, 2, &KeyedBox::new(2).boxed());

    assert_eq!(fx.sparse.len(), 3, "every index is resident");
    let failed = fx.sparse.get(1).expect("index 1 is resident");
    assert_eq!(
        view_type_of(&fx, failed),
        std::any::TypeId::of::<crate::view::ErrorView>(),
        "the failing index carries the error view"
    );
    for index in [0, 2] {
        let ok = fx.sparse.get(index).expect("neighbour is resident");
        assert_eq!(
            view_type_of(&fx, ok),
            std::any::TypeId::of::<KeyedBox>(),
            "a neighbour of the failing index is untouched"
        );
    }

    let recovered_panics = fx.owner.take_recovered_panics();
    assert_eq!(
        recovered_panics.len(),
        1,
        "exactly one panic must be recorded for the one failing mount"
    );
    assert_eq!(recovered_panics[0].hook, crate::owner::LifecycleHook::Mount);
    // A window-level record, not a behavior-level one:
    // `RenderBehavior::on_mount` does not catch/record its own panic
    // (unlike `StatefulBehavior::on_activate`), so the staged handoff
    // stays unset and `mount_or_substitute` pushes this `Substituted`
    // record itself.
    match recovered_panics[0].at {
        crate::owner::RecoveredAt::Substituted {
            element,
            substitute,
            parent,
            slot,
            ..
        } => {
            assert_eq!(parent, fx.host);
            assert_eq!(slot, 1);
            assert_eq!(
                substitute, failed,
                "the substitute named in the record is the ErrorView actually mounted at \
                     that index"
            );
            assert!(
                element.is_some(),
                "create_render_object panics after the child is minted (`InsertedChild::Minted`), \
                     so there is a stranded element to name"
            );
        }
        other => panic!(
            "expected a Substituted record for a window-level create_render_object panic, \
                 got {other:?}"
        ),
    }
}

fn a_panicking_builder_counts_as_present_for_that_index_only() {
    let builder: Rc<dyn Fn(usize) -> Option<BoxedView>> = Rc::new(|i| {
        assert!(i != 1, "boom");
        (i < 3).then(|| BoxedView::new(KeyedBox::new(i as u32)))
    });
    assert!(item_exists(&*builder, 0));
    assert!(
        item_exists(&*builder, 1),
        "a panicking index is present: it renders an error view, and the list is not truncated there"
    );
    assert!(!item_exists(&*builder, 3), "past the end is absent");
}

/// Reconciles `fx`'s residents against `builder` with `[4, 8)` as the band
/// and `kept_index` as the index the render object keeps outside it.
fn reconcile_keeping(
    fx: &mut Fixture,
    kept_index: Option<usize>,
    builder: &dyn Fn(usize) -> Option<BoxedView>,
) {
    let mut element_owner = fx.owner.element_owner_mut();
    let kept = fx
        .sparse
        .kept_outside_band(kept_index, &fx.tree, &element_owner);
    let _outcome = fx.sparse.reconcile(
        ReconcileSource {
            builder,
            find_index_by_key: None,
            item_count: 100,
            retain_band: (4, 8),
            kept: &kept,
        },
        fx.host,
        &mut fx.tree,
        &mut element_owner,
        &fx.pipeline,
    );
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
    assert_eq!(fx.sparse.get(0), Some(plain[0]), "updated in place");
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
    let new = fx
        .sparse
        .get(0)
        .expect("the kept index holds the view built for it");
    assert_ne!(new, old, "the resident of the old type is replaced");
    assert_eq!(view_type_of(&fx, new), std::any::TypeId::of::<KeyedBox>());
}

/// A fixture whose host is a lazy list, so a keep-alive hold on one of
/// its children resolves to that child.
fn sparse_host_fixture() -> Fixture {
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
        sparse: SparseChildren::new(),
    }
}

/// A hold taken after the kept set formed, as a `did_update_view` in the
/// reconcile takes one, keeps its child through the band eviction: the
/// eviction resolves the holds itself. The unheld child beside it goes.
fn the_band_eviction_spares_a_child_held_after_the_kept_set_formed() {
    let mut fx = sparse_host_fixture();
    let held = ensure_at(&mut fx, 0, &PlainBox.boxed());
    ensure_at(&mut fx, 1, &PlainBox.boxed());
    let handle = fx.owner.keep_alive.handle(held);
    let mut element_owner = fx.owner.element_owner_mut();
    let kept = fx.sparse.kept_outside_band(None, &fx.tree, &element_owner);
    let _lease = handle.hold();
    let evicted = fx
        .sparse
        .retain_band(4, 8, &kept, &mut fx.tree, &mut element_owner);
    assert!(evicted, "the unheld child outside the band is evicted");
    assert_eq!(fx.sparse.get(0), Some(held), "the held child is kept");
    assert_eq!(fx.sparse.get(1), None);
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
                "a_child_panicking_in_create_render_object_is_replaced_at_that_index_only",
                a_child_panicking_in_create_render_object_is_replaced_at_that_index_only as fn(),
            ),
            (
                "a_panicking_builder_counts_as_present_for_that_index_only",
                a_panicking_builder_counts_as_present_for_that_index_only as fn(),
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
                "the_band_eviction_spares_a_child_held_after_the_kept_set_formed",
                the_band_eviction_spares_a_child_held_after_the_kept_set_formed as fn(),
            ),
        ],
    );
}
