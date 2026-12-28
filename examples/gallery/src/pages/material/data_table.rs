//! Material tables of data.

use std::collections::BTreeSet;
use std::rc::Rc;

use flui::material::{DataCell, DataColumn, DataRow, RowSelection};
use flui::prelude::*;

use crate::page::{Family, Page, Story};
use crate::pages::stage;

shows!(DataTable, SliverDataTable);

/// The family's heading on the home and its pages.
pub(super) const FAMILY: Family = Family {
    title: "Data",
    pages: &[&PAGE],
};

const ORDERS: usize = 3_000;

fn columns() -> Vec<DataColumn> {
    vec![
        DataColumn::new(Text::new("Order")),
        DataColumn::new(Text::new("Customer")),
        DataColumn::new(Text::new("Total")).numeric(true),
    ]
}

fn order(index: usize) -> DataRow {
    let customer = ["Ada Lovelace", "Grace Hopper", "Katherine Johnson"][index % 3];
    DataRow::new(vec![
        DataCell::new(Text::new(format!("No. {}", 1_000 + index))),
        DataCell::new(Text::new(customer)),
        DataCell::new(Text::new(format!("{}.00", 5 + index * 7 % 90))),
    ])
}

/// Orders of which some are selected, by a checkbox in each row and one in the heading.
#[derive(Clone, StatefulView)]
struct SelectableOrders;

struct Selected {
    orders: Signal<Rc<BTreeSet<usize>>>,
}

impl StatefulView for SelectableOrders {
    type State = Selected;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Selected {
            orders: ctx.signal(Rc::new(BTreeSet::from([1]))),
        }
    }
}

impl ViewState<SelectableOrders> for Selected {
    fn build(&self, _view: &SelectableOrders, ctx: &dyn BuildContext) -> impl IntoView {
        let orders = self.orders;
        let selected = orders.get(ctx);
        let selection = match selected.len() {
            0 => RowSelection::None,
            ORDERS => RowSelection::All,
            _ => RowSelection::Some,
        };
        let table = SliverDataTable::new(columns(), ORDERS, move |index| {
            order(index)
                .selected(selected.contains(&index))
                .on_select_changed(move |ctx, select| {
                    orders.update(ctx, |orders| {
                        let orders = Rc::make_mut(orders);
                        if select {
                            orders.insert(index);
                        } else {
                            orders.remove(&index);
                        }
                    })
                })
        })
        .selection(selection)
        .on_select_all(move |ctx, select| {
            let every = if select { 0..ORDERS } else { 0..0 };
            orders.set(ctx, Rc::new(every.collect()))
        });
        CustomScrollView::new((table,))
    }
}

const PAGE: Page = Page {
    slug: "data-table",
    title: "DataTable",
    summary: "Rows of data under column headings: a few inside a card, or thousands among the \
              slivers of a page.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "DataTable: every row is built, and the table is as tall as its rows",
            build: || stage::left(DataTable::new(columns(), (0..3).map(order).collect())),
        },
        Story {
            name: "SliverDataTable: 3 000 rows under a heading that stays, with a selection",
            build: || SizedBox::height(320.0).child(SelectableOrders).boxed(),
        },
    ],
};
