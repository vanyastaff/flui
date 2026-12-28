//! Where a child of a lazy host stands: the host holds its position, and the render objects under
//! it carry the position in their parent data, which every operation that moves one writes anew.

use std::any::TypeId;
use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::{ElementId, RebuildReason, ValueKey, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::lazy::LazySlot;
use flui_rendering::parent_data::SliverSlot;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::{ElementKind, ItemBuilder};
use flui_view::testing::lazy_page::LazyPage;
use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
use flui_view::{BoxedView, ErrorView, GlobalKey, RenderObjectContext, RenderView, View, ViewExt};

use crate::lazy_rows::{Component, Leases, Row, RowKey, Shown, datum_at, numbered, rows};

/// A sliver of `count` rows that commits `window`.
fn sliver(window: LazyWindow, count: usize, builder: ItemBuilder<usize>) -> BoxedView {
    lazy_window(window, count, builder).boxed()
}

/// Asserts that every resident of the host at `place` has its index stamped on the render object
/// it brings, and that the host's render children are in the order of their indices.
#[track_caller]
fn assert_stamped(page: &LazyPage, place: usize) {
    let residents = page.residents(place);
    let host = page.render_id(page.host(place)).expect("a render object");
    let mut expected = Vec::new();
    for (index, child) in residents {
        let Some(LazySlot::Index(slot)) = page.stamp(child) else {
            panic!("the child at {index} brings a stamped render object");
        };
        assert_eq!(slot.logical, index, "the stamp follows the map");
        expected.push(page.render_id(child).expect("a render object"));
    }
    let children = page
        .pipeline
        .with(|pipeline| pipeline.render_tree().children(host).to_vec());
    assert_eq!(children, expected, "the render children are in index order");
}

/// A child mounted by a service creates its render object in a build after it, directly or under
/// components: the object takes the position the host answers then.
#[test]
fn a_render_object_created_under_a_resident_is_stamped_with_the_hosts_answer() {
    let builder: ItemBuilder<usize> = Rc::new(|index| {
        let shown = Shown { datum: index }.boxed();
        Some(match index % 3 {
            0 => shown,
            1 => Component::over(shown).boxed(),
            _ => Component::over(Component::over(shown).boxed()).boxed(),
        })
    });
    let mut page = LazyPage::new(vec![sliver(LazyWindow::new(4..10), 10, builder)]);
    page.layout();
    page.service();
    assert_eq!(page.rows(0), [4, 5, 6, 7, 8, 9]);
    assert_stamped(&page, 0);
}

/// Rows whose data moved take their elements along, and the stamps and the render children's order
/// follow.
#[test]
fn a_moved_lazy_child_is_restamped_with_its_new_key() {
    let leases = Leases::default();
    let show = |data: &[usize]| vec![sliver(LazyWindow::new(0..4), 4, rows(data, true, &leases))];
    let mut page = LazyPage::new(show(&[10, 11, 12, 13]));
    page.frame();
    let before = page.residents(0);

    page.show(show(&[12, 10, 13, 11]));
    page.frame();

    let after: Vec<ElementId> = page.residents(0).into_iter().map(|(_, id)| id).collect();
    let moved = [2, 0, 3, 1].map(|from: usize| before[from].1);
    assert_eq!(after, moved, "each element follows its datum");
    assert_stamped(&page, 0);
}

/// The row that carries a `GlobalKey`, in a list or under a component of one.
fn global_row(key: &GlobalKey<crate::lazy_rows::RowState>, datum: usize) -> BoxedView {
    Row {
        datum,
        key: Some(RowKey::Global(key.clone())),
        ..Row::default()
    }
    .boxed()
}

/// A list of numbered rows but for `index`, which shows `row`.
fn numbered_but(index: usize, row: BoxedView) -> ItemBuilder<usize> {
    let numbered = numbered();
    Rc::new(move |at| {
        if at == index {
            Some(row.clone())
        } else {
            numbered(at)
        }
    })
}

/// A row another list held arrives with its render object, which is stamped with the index it is
/// built at and goes between the children on its two sides.
#[test]
fn a_keyed_child_grafted_into_a_lazy_host_takes_the_slot_its_host_states() {
    let key = GlobalKey::new();
    let whole = || LazyWindow::new(0..4);
    let mut page = LazyPage::new(vec![
        sliver(whole(), 4, numbered_but(0, global_row(&key, 70))),
        sliver(whole(), 4, numbered()),
    ]);
    page.frame();
    let grafted = page.residents(0)[0].1;
    let render = page.render_id(grafted);

    page.show(vec![
        sliver(whole(), 4, numbered()),
        sliver(whole(), 4, numbered_but(2, global_row(&key, 70))),
    ]);
    page.frame();

    assert_eq!(page.residents(1)[2], (2, grafted), "the element moved");
    assert_eq!(page.render_id(grafted), render, "with its render object");
    assert_stamped(&page, 0);
    assert_stamped(&page, 1);
}

/// A subtree that arrives somewhere under a resident takes the resident's position.
#[test]
fn a_subtree_grafted_under_a_resident_takes_the_residents_slot() {
    let key = GlobalKey::new();
    let whole = || LazyWindow::new(0..4);
    let wrapped = |row: BoxedView| Component::over(row).boxed();
    let plain = || Shown { datum: 2 }.boxed();
    let mut page = LazyPage::new(vec![
        sliver(whole(), 4, numbered_but(0, global_row(&key, 70))),
        sliver(whole(), 4, numbered_but(2, wrapped(plain()))),
    ]);
    page.frame();
    let (grafted, resident) = (page.residents(0)[0].1, page.residents(1)[2].1);

    page.show(vec![
        sliver(whole(), 4, numbered()),
        sliver(whole(), 4, numbered_but(2, wrapped(global_row(&key, 70)))),
    ]);
    page.frame();

    assert_eq!(page.residents(1)[2], (2, resident), "the resident stayed");
    assert_eq!(page.element(resident).child_ids(), [grafted]);
    assert_stamped(&page, 1);
}

/// A keyed render view whose render object cannot be updated while `fails` is set.
#[derive(Clone)]
struct Fragile {
    key: ValueKey<usize>,
    fails: Rc<Cell<bool>>,
}

impl RenderView for Fragile {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::new(None, None)
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        assert!(!self.fails.get(), "the row cannot be updated");
        RenderUpdateImpact::NONE
    }
}

impl View for Fragile {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        Some(&self.key)
    }
}

/// A row that moved, and whose own build fails in a later frame, is replaced where it sits now,
/// not where it was mounted.
#[test]
fn a_failed_resident_that_moved_is_replaced_where_it_sits() {
    let fails = Rc::new(Cell::new(false));
    let list = |data: [usize; 4]| {
        let fails = Rc::clone(&fails);
        let builder: ItemBuilder<usize> = Rc::new(move |index| {
            let row = Fragile {
                key: ValueKey::new(*data.get(index)?),
                fails: Rc::clone(&fails),
            };
            Some(row.boxed())
        });
        vec![sliver(LazyWindow::new(0..4), 4, builder)]
    };
    let mut page = LazyPage::new(list([10, 11, 12, 13]));
    page.frame();
    let (_, moved) = page.residents(0)[0];
    page.show(list([11, 12, 13, 10]));
    page.frame();
    let before = page.residents(0);
    assert_eq!(before[3], (3, moved));

    fails.set(true);
    let depth = page.element(moved).depth();
    page.tree.mark_needs_build(moved);
    page.owner
        .schedule_build_for(moved, depth, RebuildReason::StateChange);
    page.owner.build_scope(&mut page.tree);
    fails.set(false);
    page.frame();

    let after = page.residents(0);
    assert_eq!(page.rows(0), [0, 1, 2, 3]);
    assert_eq!(after[..3], before[..3], "its siblings stay");
    assert_eq!(
        page.element(after[3].1).element().view_type_id(),
        TypeId::of::<ErrorView>()
    );
    assert!(page.tree.get(moved).is_none(), "the failed row left");
    assert_stamped(&page, 0);
    assert_eq!(page.owner.take_recovered_panics().len(), 1);
}

/// The tree lists no lazy child and holds no position of one: its slot is 0, and the host answers
/// where it sits.
#[test]
fn the_tree_slot_of_a_lazy_child_is_zero_and_the_host_answers_its_position() {
    let mut page = LazyPage::new(vec![sliver(LazyWindow::new(3..6), 9, numbered())]);
    page.frame();
    let host = page.host(0);
    assert_eq!(page.element(host).child_ids(), []);
    let sliver = page.element(host).element();
    for (index, child) in page.residents(0) {
        assert_eq!(page.element(child).slot(), 0);
        assert_eq!(datum_at(&page, child), index);
        assert_eq!(
            sliver.lazy_slot_of(child),
            Some(LazySlot::Index(SliverSlot {
                logical: index,
                semantic: Some(index),
            }))
        );
    }
    assert_eq!(sliver.lazy_slot_of(host), None, "no resident of itself");
}
