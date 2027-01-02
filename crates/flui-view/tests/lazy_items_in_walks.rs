//! The items a lazy list holds are elements of the tree to whatever walks all of it: a rebuild of
//! everything and an observer that attaches to a running tree.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::ElementId;
use flui_foundation::geometry::Size;
use flui_foundation::observe::{ElementMounted, TreeObserver};
use flui_objects::RenderSizedBox;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::lazy::LazySlot;
use flui_rendering::parent_data::SliverSlot;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::SceneHost;
use flui_view::__runtime::WidgetsBinding;
use flui_view::element::SliverList;
use flui_view::prelude::*;
use flui_view::{BoxedView, RenderView, ViewExt};

use crate::lazy_update_containment::{ITEM_EXTENT, LazyViewport};

const ITEMS: usize = 3;

/// The box an item shows.
#[derive(Clone)]
struct Tile;

impl RenderView for Tile {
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

impl View for Tile {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// An item that counts its builds.
#[derive(Clone, StatelessView)]
struct Item {
    builds: Rc<Cell<usize>>,
}

impl StatelessView for Item {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.builds.set(self.builds.get() + 1);
        Tile
    }
}

/// A binding over a viewport of one lazy list, after its first frame, and the builds of its items.
fn shown_list() -> (WidgetsBinding, Rc<Cell<usize>>) {
    let builds = Rc::new(Cell::new(0));
    let item = Item {
        builds: Rc::clone(&builds),
    };
    let delegate = Rc::new(move |index: usize| -> Option<BoxedView> {
        (index < ITEMS).then(|| item.clone().boxed())
    });
    let viewport = LazyViewport {
        pixels: 0.0,
        slivers: vec![SliverList::new(ITEMS, ITEM_EXTENT, delegate)],
    };
    let pipeline = PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    ));
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(pipeline.clone());
    binding
        .attach_root_widget(&viewport)
        .expect("the viewport attaches");
    binding.draw_frame();
    let root = binding.root_element().expect("the viewport is mounted");
    let render_root = binding
        .with_element_tree(|tree| tree.get(root).and_then(|node| node.element().render_id()))
        .expect("the viewport owns a render object");
    pipeline.with_mut(|owner| {
        owner.set_root_id(Some(render_root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 200.0))));
    });
    SceneHost::new()
        .drive_cell(&pipeline, |writer| {
            binding.run_frame_with_layout_builders(&pipeline, writer)
        })
        .0
        .expect("the frame completes");
    assert_eq!(builds.get(), ITEMS, "the first frame builds each item");
    (binding, builds)
}

/// A rebuild of the whole tree builds the items of a lazy list again, though its delegate is the
/// one it had.
#[test]
fn a_rebuild_of_everything_builds_the_items_of_a_lazy_list() {
    let (binding, builds) = shown_list();
    binding.schedule_root_rebuild();
    binding.draw_frame();
    assert_eq!(builds.get(), 2 * ITEMS);
}

/// The mounts an observer was told of: the element, its parent and its slot.
#[derive(Default)]
struct MountLog(RefCell<Vec<(ElementId, Option<ElementId>, usize)>>);

impl TreeObserver for MountLog {
    fn element_mounted(&self, event: &ElementMounted) {
        self.0
            .borrow_mut()
            .push((event.element, event.parent, event.slot));
    }
}

/// An observer that attaches to a running tree is told of every mounted element, each after its
/// parent, the items of a lazy list and what they hold among them.
#[test]
fn an_observer_attached_to_a_running_tree_is_told_of_the_items_of_a_lazy_list() {
    let (binding, _) = shown_list();
    let mount_log = Rc::new(MountLog::default());
    binding.install_tree_observer(mount_log.clone());
    let told = mount_log.0.take();
    let mounted = binding.with_element_tree(|tree| {
        tree.iter_nodes()
            .map(|(id, node)| (id, node.parent(), node.slot()))
            .collect::<Vec<_>>()
    });
    assert_eq!(told.len(), mounted.len());
    assert_eq!(
        told.len(),
        3 + 2 * ITEMS,
        "the root, the viewport, its list, the items and their boxes"
    );
    for each in mounted {
        assert!(told.contains(&each), "{each:?} is told of");
    }
    for (at, (_, parent, _)) in told.iter().enumerate() {
        let known = |parent| told[..at].iter().any(|&(id, ..)| id == parent);
        assert!(parent.is_none_or(known), "a parent comes before its child");
    }
    let list = told
        .iter()
        .map(|&(_, parent, _)| parent)
        .find(|&parent| told.iter().filter(|told| told.1 == parent).count() == ITEMS)
        .expect("the list is the parent of the items");
    let items: Vec<ElementId> = told
        .iter()
        .filter(|told| told.1 == list)
        .map(|told| {
            assert_eq!(told.2, 0, "the position of an item is its list's");
            told.0
        })
        .collect();
    let positions = binding.with_element_tree(|tree| {
        let list = tree
            .get(list.expect("the list has a parent"))
            .expect("the list is mounted")
            .element();
        items
            .iter()
            .map(|&item| list.lazy_slot_of(item))
            .collect::<Vec<_>>()
    });
    let expected: Vec<_> = (0..ITEMS)
        .map(|index| Some(LazySlot::Index(SliverSlot::identity(index))))
        .collect();
    assert_eq!(positions, expected, "the items come in their order");
}
