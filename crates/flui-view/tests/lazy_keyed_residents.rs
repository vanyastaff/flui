//! A lazy sliver's keyed items through mounts, updates, moves and evictions:
//! each key stays on the view that carries it and is read there, never copied.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::{ElementId, ViewKey};
use flui_objects::RenderSizedBox;
use flui_rendering::protocol::BoxProtocol;
use flui_view::element::SliverList;
use flui_view::{BoxedView, RenderView, View, ViewExt};

use crate::lazy_update_containment::{ITEM_EXTENT, LazyList, LazyViewport};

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

/// The order a viewport lays its keyed items out in.
#[derive(Clone, Copy)]
enum Order {
    /// Item `i` carries key `i`.
    Forward,
    /// Item `i` carries key `item_count - 1 - i`.
    Reversed,
}

/// A viewport over `item_count` keyed items in `order`, every key counting
/// into `copies`.
fn keyed_viewport(item_count: usize, order: Order, copies: &Rc<Cell<usize>>) -> LazyViewport {
    let copies = Rc::clone(copies);
    let builder = Rc::new(move |index: usize| -> Option<BoxedView> {
        (index < item_count).then(|| {
            let id = match order {
                Order::Forward => index,
                Order::Reversed => item_count - 1 - index,
            };
            KeyedItem {
                key: CountedKey {
                    id,
                    copies: Rc::clone(&copies),
                },
            }
            .boxed()
        })
    });
    LazyViewport {
        pixels: 0.0,
        slivers: vec![SliverList::new(item_count, ITEM_EXTENT, builder)],
    }
}

/// The elements of `list`, by logical index.
fn elements(list: &LazyList) -> Vec<ElementId> {
    list.residents().into_iter().map(|(_, id, _)| id).collect()
}

/// Mounting keyed items, updating them in place and moving them by key all
/// read each key from the view that carries it: no step copies one.
pub(crate) fn keyed_lazy_items_mount_update_and_move_without_copying_a_key() {
    let copies = Rc::new(Cell::new(0));
    let mut mounted = LazyList::over(&keyed_viewport(ITEM_COUNT, Order::Forward, &copies));
    let mounted_ids = elements(&mounted);
    assert_eq!(mounted_ids.len(), ITEM_COUNT, "the band mounts every item");
    assert_eq!(copies.get(), 0, "a mount reads the key from its view");

    mounted.show(&keyed_viewport(ITEM_COUNT, Order::Forward, &copies));
    assert_eq!(
        elements(&mounted),
        mounted_ids,
        "each item updates its element in place"
    );
    assert_eq!(copies.get(), 0, "an update reads the key from its view");

    mounted.show(&keyed_viewport(ITEM_COUNT, Order::Reversed, &copies));
    let reversed: Vec<ElementId> = mounted_ids.iter().rev().copied().collect();
    assert_eq!(
        elements(&mounted),
        reversed,
        "each element follows its key to the reversed index"
    );
    assert_eq!(copies.get(), 0, "a move by key reads the keys in place");
}

/// A reconcile that evicts every keyed resident (the list emptied) updates
/// none of them, so any copy of a key in that frame is the reconcile's own.
pub(crate) fn evicting_keyed_residents_copies_no_key() {
    let copies = Rc::new(Cell::new(0));
    let mut mounted = LazyList::over(&keyed_viewport(ITEM_COUNT, Order::Forward, &copies));
    assert_eq!(
        elements(&mounted).len(),
        ITEM_COUNT,
        "the band mounts every keyed item"
    );

    copies.set(0);
    mounted.show(&keyed_viewport(0, Order::Forward, &copies));

    assert!(
        elements(&mounted).is_empty(),
        "the emptied list evicts every resident"
    );
    assert_eq!(
        copies.get(),
        0,
        "the reconcile reads each resident's key from its element"
    );
}
