//! The list scenario: the header of the orders over the full width, and FLUI's virtual list of
//! order rows below it, of which only the rows in and near the window exist.

use std::rc::Rc;

use flui::prelude::*;
use flui::view::ValueKey;

use crate::orders::{OrderRow, header};
use crate::spec;
use crate::style::color;

/// The window of the list scenario.
#[derive(Clone, StatefulView)]
pub struct OrderList {
    pub count: usize,
}

pub struct OrderListState {
    sorted: Signal<bool>,
}

impl StatefulView for OrderList {
    type State = OrderListState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> OrderListState {
        OrderListState {
            sorted: ctx.signal(false),
        }
    }
}

impl ViewState<OrderList> for OrderListState {
    fn build(&self, view: &OrderList, ctx: &dyn BuildContext) -> impl IntoView {
        let sorted = self.sorted.get(ctx);
        let rows: Rc<[u32]> = spec::list_order(view.count, sorted).into();
        let list = ListView::builder(
            view.count,
            f64::from(spec::ORDER_ROW_HEIGHT),
            move |index| {
                let i = *rows.get(index)?;
                let order = Rc::new(spec::order(i as usize));
                Some(
                    OrderRow {
                        key: ValueKey::new(order.number),
                        order,
                        last: false,
                    }
                    .boxed(),
                )
            },
        );
        ColoredBox::new(color(spec::CARD_BG)).child(Column::new((
            header(sorted, self.sorted, 0.0),
            Expanded::new(list),
        )))
    }
}
