use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(SignalBuilder);

/// A basket whose parts each read what they show: a press on a plus rebuilds its count and the
/// total, and the line about the delivery once the total reaches it. The basket itself is built
/// once.
#[derive(Clone, StatefulView)]
struct Basket;

struct BasketState {
    apples: Signal<u32>,
    pears: Signal<u32>,
    total: ReadSignal<u32>,
    is_delivery_free: ReadSignal<bool>,
}

impl StatefulView for Basket {
    type State = BasketState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let (apples, pears) = (ctx.signal(1), ctx.signal(1));
        let total = ctx.computed(move |s| apples.get(s) * 2 + pears.get(s) * 3);
        BasketState {
            apples,
            pears,
            total,
            is_delivery_free: ctx.computed(move |s| total.get(s) >= 10),
        }
    }
}

impl ViewState<Basket> for BasketState {
    fn build(&self, _view: &Basket, _ctx: &dyn BuildContext) -> impl IntoView {
        let (total, is_delivery_free) = (self.total, self.is_delivery_free);
        Column::new((
            counted("Apples at 2", self.apples),
            counted("Pears at 3", self.pears),
            SignalBuilder::new(move |ctx| Text::new(format!("Total {}", total.get(ctx)))),
            SignalBuilder::new(move |ctx| {
                Text::new(if is_delivery_free.get(ctx) {
                    "Delivery is free"
                } else {
                    "Free delivery from 10"
                })
            }),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
    }
}

/// A label, the count beside it and a button that adds one.
fn counted(label: &'static str, count: Signal<u32>) -> BoxedView {
    Row::new((
        SizedBox::width(96.0).child(Text::new(label)),
        SizedBox::width(32.0).child(SignalBuilder::new(move |ctx| {
            Text::new(count.get(ctx).to_string())
        })),
        RawButton::new(Text::new("Add")).on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
    ))
    .boxed()
}

const TABLES: u32 = 6;

/// Tables to pick one of. Each asks whether it is the picked one, so a pick rebuilds the table
/// that was picked and the one that is.
#[derive(Clone, StatefulView)]
struct Tables;

struct TablesState {
    picked: SelectedKey<u32>,
}

impl StatefulView for Tables {
    type State = TablesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        TablesState {
            picked: ctx.selected_key(Some(2)),
        }
    }
}

impl ViewState<Tables> for TablesState {
    fn build(&self, _view: &Tables, _ctx: &dyn BuildContext) -> impl IntoView {
        let picked = self.picked;
        let tables = (1..=TABLES).map(move |table| {
            let mark = SignalBuilder::new(move |ctx| {
                let ink = if picked.is(ctx, &table) {
                    swatch::SUBJECT
                } else {
                    swatch::GROUND
                };
                stage::tile(ink, 24.0, 24.0)
            });
            Column::new((
                mark,
                RawButton::new(Text::new(format!("Table {table}")))
                    .on_pressed(move |ctx| picked.select(ctx, table).map(drop)),
            ))
            .boxed()
        });
        Wrap::new(tables.collect::<Vec<_>>())
            .spacing(8.0)
            .run_spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "signal-builder",
    title: "SignalBuilder",
    summary: "Builds its child in an element of its own, so a signal it reads rebuilds nothing else.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Counts, and a total worked out from them",
            build: || Basket.boxed(),
        },
        Story {
            name: "One picked table of six",
            build: || Tables.boxed(),
        },
    ],
};
