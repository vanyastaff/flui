//! A `SliverDataTable` of 300 and of 3 000 rows: a filter, a return to its page and a scroll cost
//! the same over both (ADR-0538). Beside them, `dashboard_*` runs the steps over a table that
//! builds every row.
//!
//! What the application does itself, choosing the rows a filter keeps, is done before the window.

use std::rc::Rc;

use flui::material::{
    DataCell, DataColumn, DataRow, RowSelection, SliverDataTable, TextButton, Theme, ThemeData,
};
use flui::prelude::*;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::perf::WindowMeasure;
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::{UnobservedTester, aim, baselines, measured, paragraphs, tap_and_settle};

/// A page of orders under two buttons: one keeps every other order, one hides the page's table and
/// shows it again.
#[derive(Clone, StatefulView)]
struct Orders {
    all: Rc<[u32]>,
    every_other: Rc<[u32]>,
}

struct OrdersState {
    kept: Signal<Rc<[u32]>>,
    is_shown: Signal<bool>,
}

impl StatefulView for Orders {
    type State = OrdersState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> OrdersState {
        OrdersState {
            kept: ctx.signal(Rc::clone(&self.all)),
            is_shown: ctx.signal(true),
        }
    }
}

impl ViewState<Orders> for OrdersState {
    fn build(&self, view: &Orders, ctx: &dyn BuildContext) -> impl IntoView {
        let (kept, is_shown) = (self.kept, self.is_shown);
        let every_other = Rc::clone(&view.every_other);
        let filter = TextButton::new(Text::new("Filter"))
            .on_pressed(move |ctx| kept.set(ctx, Rc::clone(&every_other)));
        let turn = TextButton::new(Text::new("Turn the page"))
            .on_pressed(move |ctx| is_shown.update(ctx, |is_shown| *is_shown = !*is_shown));
        let page = if is_shown.get(ctx) {
            CustomScrollView::new((table(kept.get(ctx)),)).boxed()
        } else {
            Text::new("Another page").boxed()
        };
        Column::new((Row::new((filter, turn)), Expanded::new(page)))
    }
}

/// `orders` in three columns, each as wide as its content, with a checkbox in each row.
fn table(orders: Rc<[u32]>) -> SliverDataTable {
    let columns = vec![
        DataColumn::new(Text::new("Order")),
        DataColumn::new(Text::new("State")),
        DataColumn::new(Text::new("Total")).numeric(true),
    ];
    SliverDataTable::new(columns, orders.len(), move |index| {
        let order = orders[index];
        let state = ["Paid", "Sent", "Returned"][(order % 3) as usize];
        DataRow::new(vec![
            DataCell::new(Text::new(format!("No. {}", 1_000 + order))),
            DataCell::new(Text::new(state)),
            DataCell::new(Text::new(format!("{}.00", 100 + order * 7 % 900))),
        ])
        .key(ValueKey::new(order))
        .on_select_changed(|_, _| {})
    })
    .selection(RowSelection::None)
}

/// The page over `rows` orders in the dashboard's window, settled.
fn settled(rows: u32) -> UnobservedTester {
    let page = Orders {
        all: (0..rows).collect(),
        every_other: (0..rows).step_by(2).collect(),
    };
    let window = TestWindow::new(WindowSpec::new(1280, 800));
    let mut t = Tester::mount_unobserved(Theme::new(ThemeData::light(), page), window);
    t.settle();
    t
}

fn shows(t: &mut UnobservedTester, text: &str) -> bool {
    paragraphs(t).iter().any(|(_, shown)| shown == text)
}

/// Holds `steps` over 300 rows and over 3 000 to the same work and cost.
fn hold_flat(names: [&str; 2], steps: fn(&str, u32) -> WindowMeasure) {
    let [small, large] = [300, 3_000];
    let (small, large) = (steps(names[0], small), steps(names[1], large));
    let host = "the tester's window has a host at both ends of the window";
    let _held = baselines().hold_scaling(
        (
            names[0],
            &small.report().expect(host).counters(),
            &small.cost(),
        ),
        (
            names[1],
            &large.report().expect(host).counters(),
            &large.cost(),
        ),
    );
}

/// A filter that drops every other row of the table.
#[test]
fn perf_scaling_a_filter_of_a_lazy_table_costs_the_same_over_any_table() {
    hold_flat(
        ["lazy_table_filter_300", "lazy_table_filter_3000"],
        |name, rows| {
            let mut t = settled(rows);
            let at = aim(&mut t, "Filter");
            let window = measured(&mut t, name, |t| tap_and_settle(t, at));
            assert!(shows(&mut t, "No. 1002"));
            assert!(!shows(&mut t, "No. 1001"), "every other row is dropped");
            t.finish();
            window
        },
    );
}

/// The page with the table is shown again after another one.
#[test]
fn perf_scaling_a_return_to_a_lazy_table_costs_the_same_over_any_table() {
    hold_flat(
        ["lazy_table_returns_300", "lazy_table_returns_3000"],
        |name, rows| {
            let mut t = settled(rows);
            let at = aim(&mut t, "Turn the page");
            tap_and_settle(&mut t, at);
            assert!(shows(&mut t, "Another page"));
            let window = measured(&mut t, name, |t| tap_and_settle(t, at));
            assert!(shows(&mut t, "No. 1000"), "the table is back");
            t.finish();
            window
        },
    );
}

/// Ten ticks of a wheel, a third of the window each, over rows that were not built.
#[test]
fn perf_scaling_a_scroll_of_a_lazy_table_costs_the_same_over_any_table() {
    hold_flat(
        ["lazy_table_scroll_300", "lazy_table_scroll_3000"],
        |name, rows| {
            let mut t = settled(rows);
            let over = LogicalPoint::new(640.0, 400.0);
            t.perform(&Gesture::new().pointer(Pointer::mouse(over)).build());
            t.settle();
            let window = measured(&mut t, name, |t| {
                for _ in 0..10 {
                    t.perform(
                        &Gesture::new()
                            .wheel(Wheel::at(over).scroll(0.0, 250.0))
                            .build(),
                    );
                    t.settle();
                }
            });
            assert!(!shows(&mut t, "No. 1000"), "the first row left the window");
            t.finish();
            window
        },
    );
}
