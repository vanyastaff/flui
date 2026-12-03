//! The orders card: the header with the column titles, and one row per shown order, every one a
//! real view. The list scenario reuses the header and the row.

use std::rc::Rc;

use flui::painting::styling::BoxDecoration;
use flui::prelude::*;
use flui::view::ValueKey;

use crate::spec::{self, Order};
use crate::style::{self, REGULAR, SEMIBOLD, avatar, card, color, filled, pill, sized, text};
use crate::{AppData, AppSignals};

const ORDER_WIDTH: f64 = (spec::COL_CUSTOMER - spec::COL_ORDER) as f64;
const CUSTOMER_WIDTH: f64 = (spec::COL_STATUS - spec::COL_CUSTOMER) as f64;
const STATUS_WIDTH: f64 = (spec::COL_PROGRESS - spec::COL_STATUS) as f64;

/// The card of the overview with the orders that pass the filters and the search.
#[derive(Clone, StatelessView)]
pub struct OrdersCard {
    pub signals: AppSignals,
    pub data: Rc<AppData>,
}

impl StatelessView for OrdersCard {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let s = self.signals;
        let (shown, search, sorted) = (s.shown.get(ctx), s.search.get(ctx), s.sorted.get(ctx));
        let source = if sorted {
            &self.data.sorted
        } else {
            &self.data.orders
        };
        let passing: Vec<&Rc<Order>> = source
            .iter()
            .filter(|order| spec::visible(order, &shown, &search))
            .collect();
        let mut rows: Vec<BoxedView> = Vec::with_capacity(passing.len() + 1);
        rows.push(header(sorted, s.sorted, f64::from(spec::CARD_RADIUS)).boxed());
        let last = passing.len().saturating_sub(1);
        for (i, order) in passing.into_iter().enumerate() {
            rows.push(
                OrderRow {
                    key: ValueKey::new(order.number),
                    order: Rc::clone(order),
                    last: i == last,
                }
                .boxed(),
            );
        }
        Container::new()
            .decoration(card())
            .child(Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

/// Returns the header: the column titles above a 1 px rule, its top corners rounded by
/// `radius`. The amount title sorts the orders and is `PRIMARY` while they are sorted.
pub fn header(sorted: bool, signal: Signal<bool>, radius: f64) -> Container {
    let title = |label: &'static str| text(label, 12.0, spec::MUTED, SEMIBOLD);
    let [order, customer, status, progress, amount] = spec::COLUMNS;
    let sort = GestureDetector::new()
        .behavior(HitTestBehavior::Opaque)
        .on_tap(move |ctx| signal.update(ctx, |s| *s = !*s))
        .child(SizedBox::width(f64::from(spec::SORT_WIDTH)).child(
            Align::new(Alignment::CENTER_RIGHT).child(text(
                amount,
                12.0,
                if sorted { spec::PRIMARY } else { spec::MUTED },
                SEMIBOLD,
            )),
        ));
    let titles = Padding::new(EdgeInsets::symmetric(0.0, f64::from(spec::COL_ORDER))).child(
        Row::new((
            SizedBox::width(ORDER_WIDTH).child(title(order)),
            SizedBox::width(CUSTOMER_WIDTH).child(title(customer)),
            SizedBox::width(STATUS_WIDTH).child(title(status)),
            title(progress),
            Spacer::new(),
            sort,
        ))
        .cross_axis_alignment(CrossAxisAlignment::Center),
    );
    let decoration = if radius > 0.0 {
        filled(spec::TABLE_HEADER_BG, 0.0).set_border_radius(Some(style::top_radius(radius)))
    } else {
        filled(spec::TABLE_HEADER_BG, 0.0)
    };
    Container::new()
        .height(f64::from(spec::TABLE_HEADER_HEIGHT))
        .decoration(decoration)
        .child(Column::new((
            Expanded::new(Align::new(Alignment::CENTER_LEFT).child(titles)),
            SizedBox::height(1.0).child(ColoredBox::new(color(spec::RULE))),
        )))
}

/// One order row, which keeps its own hover state.
#[derive(Clone, PartialEq, StatefulView)]
pub struct OrderRow {
    #[view(key)]
    pub key: ValueKey<u32>,
    pub order: Rc<Order>,
    /// The last row of a card rounds its bottom corners like the card.
    pub last: bool,
}

pub struct OrderRowState {
    hovered: Signal<bool>,
}

impl StatefulView for OrderRow {
    type State = OrderRowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> OrderRowState {
        OrderRowState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<OrderRow> for OrderRowState {
    fn build(&self, view: &OrderRow, ctx: &dyn BuildContext) -> impl IntoView {
        let hovered = self.hovered;
        let order = &view.order;
        let (pill_bg, pill_fg) = order.status.colors();
        let fill = spec::PROGRESS_WIDTH as f64 * f64::from(order.progress) / 100.0;
        let half = f64::from(spec::PROGRESS_HEIGHT) / 2.0;
        let progress = Container::new()
            .width(f64::from(spec::PROGRESS_WIDTH))
            .height(f64::from(spec::PROGRESS_HEIGHT))
            .alignment(Alignment::CENTER_LEFT)
            .decoration(filled(spec::TRACK, half))
            .child(sized(
                fill,
                f64::from(spec::PROGRESS_HEIGHT),
                filled(spec::PRIMARY, half),
            ));
        let cells =
            Padding::new(EdgeInsets::symmetric(0.0, f64::from(spec::COL_ORDER))).child(Row::new((
                SizedBox::width(ORDER_WIDTH).child(text(
                    order.number_text(),
                    14.0,
                    spec::MUTED,
                    REGULAR,
                )),
                SizedBox::width(CUSTOMER_WIDTH).child(Row::new((
                    avatar(&order.initials, f64::from(spec::AVATAR), 11.0, order.avatar),
                    SizedBox::width(40.0 - f64::from(spec::AVATAR)),
                    text(order.customer.clone(), 14.0, spec::TEXT, REGULAR),
                ))),
                SizedBox::width(STATUS_WIDTH).child(
                    Align::new(Alignment::CENTER_LEFT).child(pill(
                        order.status.label(),
                        22.0,
                        10.0,
                        pill_bg,
                        pill_fg,
                    )),
                ),
                progress,
                Expanded::new(Align::new(Alignment::CENTER_RIGHT).child(text(
                    order.amount(),
                    14.0,
                    spec::TEXT,
                    SEMIBOLD,
                ))),
            )));
        let mut decoration = if hovered.get(ctx) {
            BoxDecoration::with_color(color(spec::ROW_HOVER))
        } else {
            BoxDecoration::new()
        };
        if view.last {
            decoration = decoration
                .set_border_radius(Some(style::bottom_radius(f64::from(spec::CARD_RADIUS))));
        }
        let row = MouseRegion::new()
            .on_enter(move |ctx, _, _| hovered.set(ctx, true))
            .on_exit(move |ctx, _, _| hovered.set(ctx, false))
            .child(
                Container::new()
                    .height(f64::from(spec::ORDER_ROW_HEIGHT))
                    .decoration(decoration)
                    .child(Column::new((
                        Expanded::new(Align::new(Alignment::CENTER_LEFT).child(cells)),
                        SizedBox::height(1.0).child(ColoredBox::new(color(spec::ROW_RULE))),
                    ))),
            );
        style::tuned(row)
    }
}
