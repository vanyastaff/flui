//! A lazy sliver's keyed residents through a reconcile: their keys stay on
//! their elements, read where they are compared, never copied for the pass.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::Size;
use flui_foundation::{RebuildReason, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::SceneHost;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::element::SliverList;
use flui_view::{BoxedView, RenderView, View, ViewExt};

use crate::lazy_update_containment::{
    ITEM_EXTENT, LazyViewport, residents, run_frame, sliver_host, update_root,
};

const ITEM_COUNT: usize = 3;

/// A key that counts the copies made of it, so a test sees each
/// `ViewKey::clone_key` the framework asks for (its `Clone`, which a view
/// needs, counts nothing).
#[derive(Clone)]
struct CountedKey {
    id: usize,
    copies: Rc<Cell<usize>>,
}

impl ViewKey for CountedKey {
    fn key_eq(&self, other: &dyn ViewKey) -> bool {
        (other as &dyn Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| other.id == self.id)
    }

    fn key_hash(&self) -> u64 {
        u64::try_from(self.id).expect("BUG: a test item index fits in u64")
    }

    fn clone_key(&self) -> Box<dyn ViewKey> {
        self.copies.set(self.copies.get() + 1);
        Box::new(Self {
            id: self.id,
            copies: Rc::clone(&self.copies),
        })
    }

    fn debug_fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CountedKey({})", self.id)
    }
}

/// An item carrying its index as a [`CountedKey`].
#[derive(Clone)]
struct KeyedItem {
    key: CountedKey,
}

impl RenderView for KeyedItem {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderSizedBox::new(None, Some(ITEM_EXTENT))
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

impl View for KeyedItem {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A viewport over `item_count` keyed items, every key counting into `copies`.
fn keyed_viewport(item_count: usize, copies: &Rc<Cell<usize>>) -> LazyViewport {
    let copies = Rc::clone(copies);
    let builder = Rc::new(move |index: usize| -> Option<BoxedView> {
        (index < item_count).then(|| {
            KeyedItem {
                key: CountedKey {
                    id: index,
                    copies: Rc::clone(&copies),
                },
            }
            .boxed()
        })
    });
    LazyViewport {
        sliver: SliverList::new(item_count, ITEM_EXTENT, builder),
    }
}

/// A reconcile that evicts every keyed resident (the list emptied) updates
/// none of them, so any copy of a key in that frame is the reconcile's own.
pub(crate) fn evicting_keyed_residents_copies_no_key() {
    let mut scene = SceneHost::new();
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let mut owner = BuildOwner::new();
    let mut tree = ElementTree::new();
    let copies = Rc::new(Cell::new(0));
    let root = tree.mount_root_with_pipeline_owner(
        &keyed_viewport(ITEM_COUNT, &copies).boxed(),
        Some(pipeline.clone()),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let render_root = tree
        .get(root)
        .and_then(|node| node.element().render_id())
        .expect("the viewport owns its render object");
    pipeline.with_mut(|pipeline_owner| {
        pipeline_owner.set_root_id(Some(render_root));
        pipeline_owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 200.0))));
    });
    run_frame(&mut scene, &mut tree, &mut owner, &pipeline);
    let host = sliver_host(&tree, root);
    assert_eq!(
        residents(&tree, host).len(),
        ITEM_COUNT,
        "the band mounts every keyed item"
    );

    copies.set(0);
    update_root(&mut tree, &mut owner, root, &keyed_viewport(0, &copies));
    run_frame(&mut scene, &mut tree, &mut owner, &pipeline);

    assert!(
        residents(&tree, host).is_empty(),
        "the emptied list evicts every resident"
    );
    assert_eq!(
        copies.get(),
        0,
        "the reconcile reads each resident's key from its element"
    );
}
