//! The element-level harness over a lazy sliver, whose children have one tree slot and a position
//! only their host states.

use std::any::TypeId;
use std::rc::Rc;

use flui_testing::widgets::harness::mount;
use flui_view::testing::lazy_window::{LazyWindow, LazyWindowSliver, lazy_window};
use flui_view::{IntoView, View, ViewExt};
use flui_widgets::{CustomScrollView, SizedBox};

/// A scroll view of three lazy rows, which hold `window` of them.
fn page(window: LazyWindow) -> impl View {
    let row = Rc::new(|_| Some(SizedBox::new(10.0, 1.0).into_view().boxed()));
    CustomScrollView::new(vec![lazy_window(window, 3, row).boxed()])
}

/// Rows mounted at 2, 0 and 1 are read back in the order of their indices.
#[test]
fn children_of_a_lazy_host_are_in_key_order() {
    let mut laid = mount(page(LazyWindow::new(2..3)));
    laid.tick();
    let host = laid.elements_of_type(TypeId::of::<LazyWindowSliver>())[0];
    let last = laid.only_child(host);

    laid.swap_root(page(LazyWindow::new(0..1).keeping(2)));
    laid.tick();
    let with_first = laid.children_of(host);
    let [first, kept] = with_first[..] else {
        panic!("two rows are mounted: {with_first:?}")
    };
    assert_eq!(kept, last);

    laid.swap_root(page(LazyWindow::new(0..3)));
    laid.tick();
    let rows = laid.children_of(host);
    assert_eq!(rows.len(), 3);
    assert_eq!([rows[0], rows[2]], [first, last]);
    assert!(rows[1] != first && rows[1] != last, "the row mounted last");
}
