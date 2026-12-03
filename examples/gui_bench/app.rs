//! The app scenario's window: the shared state, the layout of the window and the page that the
//! active nav item picks.

use std::rc::Rc;

use flui::prelude::*;

use crate::spec::{self, Order, Page};
use crate::style::{self, REGULAR, SEMIBOLD, color, text};
use crate::{orders, overview, sidebar, topbar};

/// The state every part reads: one signal per value of the spec's app.
#[derive(Clone, Copy)]
pub(crate) struct AppSignals {
    /// The active nav item, which picks the page.
    pub nav: Signal<usize>,
    /// The text of the search input.
    pub search: Signal<String>,
    /// The selected segment of the chart.
    pub segment: Signal<usize>,
    /// The compare switch.
    pub compare: Signal<bool>,
    /// The status checkboxes, in the order of `Status::ALL`.
    pub shown: Signal<[bool; 4]>,
    /// Whether the orders are sorted by amount.
    pub sorted: Signal<bool>,
    /// Whether the export menu is open.
    pub menu: Signal<bool>,
    /// The live switch.
    pub live: Signal<bool>,
    /// The tick of the live values, 0 while live is off.
    pub tick: Signal<u64>,
}

/// The data of the app, made once at startup.
pub(crate) struct AppData {
    /// The orders in the order of the data.
    pub orders: Rc<[Rc<Order>]>,
    /// The same orders by amount, largest first.
    pub sorted: Rc<[Rc<Order>]>,
    /// The messages of the feed.
    pub messages: Rc<[spec::Message]>,
    /// The controller of the search input, which Reset clears.
    pub search_field: TextEditingController,
}

/// The window of the app scenario.
#[derive(Clone, StatefulView)]
pub struct Dashboard {
    pub count: usize,
}

pub struct DashboardState {
    signals: AppSignals,
    data: Rc<AppData>,
}

impl StatefulView for Dashboard {
    type State = DashboardState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> DashboardState {
        let orders: Rc<[Rc<Order>]> = spec::orders(self.count).into_iter().map(Rc::new).collect();
        let mut by_amount: Vec<Rc<Order>> = orders.to_vec();
        by_amount.sort_by_key(|order| std::cmp::Reverse(order.cents));
        DashboardState {
            signals: AppSignals {
                nav: ctx.signal(0),
                search: ctx.signal(String::new()),
                segment: ctx.signal(0),
                compare: ctx.signal(false),
                shown: ctx.signal([true; 4]),
                sorted: ctx.signal(false),
                menu: ctx.signal(false),
                live: ctx.signal(false),
                tick: ctx.signal(0),
            },
            data: Rc::new(AppData {
                orders,
                sorted: by_amount.into(),
                messages: spec::messages(self.count).into(),
                search_field: TextEditingController::new(),
            }),
        }
    }
}

impl ViewState<Dashboard> for DashboardState {
    fn build(&self, _view: &Dashboard, _ctx: &dyn BuildContext) -> impl IntoView {
        let signals = self.signals;
        let window = Row::new((
            sidebar::Sidebar { nav: signals.nav },
            Expanded::new(Column::new((
                topbar::Topbar {
                    signals,
                    data: Rc::clone(&self.data),
                },
                Expanded::new(Content {
                    signals,
                    data: Rc::clone(&self.data),
                }),
            ))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch);
        ColoredBox::new(color(spec::PAGE_BG)).child(Stack::new((
            Positioned::fill(window),
            topbar::MenuLayer { signals },
        )))
    }
}

/// The scroll container of the content, with the page of the active nav item.
#[derive(Clone, StatelessView)]
struct Content {
    signals: AppSignals,
    data: Rc<AppData>,
}

impl StatelessView for Content {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page: BoxedView = match spec::page(self.signals.nav.get(ctx)) {
            Page::Overview => Column::new((
                overview::Kpis {
                    live: self.signals.live,
                    tick: self.signals.tick,
                },
                SizedBox::height(f64::from(spec::GAP)),
                SizedBox::height(f64::from(spec::ROW2_HEIGHT)).child(Row::new((
                    Expanded::new(overview::Chart {
                        segment: self.signals.segment,
                        compare: self.signals.compare,
                    }),
                    SizedBox::width(f64::from(spec::GAP)),
                    overview::Filters {
                        signals: self.signals,
                        data: Rc::clone(&self.data),
                    },
                ))),
                SizedBox::height(f64::from(spec::GAP)),
                orders::OrdersCard {
                    signals: self.signals,
                    data: Rc::clone(&self.data),
                },
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .boxed(),
            Page::Messages => messages(&self.data.messages).boxed(),
            Page::Empty => Padding::new(EdgeInsets::only_top(f64::from(
                spec::EMPTY_TOP - spec::CONTENT_PADDING,
            )))
            .child(Align::new(Alignment::TOP_CENTER).child(text(
                spec::EMPTY_LABEL,
                14.0,
                spec::MUTED,
                REGULAR,
            )))
            .boxed(),
        };
        SingleChildScrollView::new()
            .child(Padding::new(EdgeInsets::all(f64::from(spec::CONTENT_PADDING))).child(page))
    }
}

/// Returns the feed of message cards.
fn messages(messages: &[spec::Message]) -> Column<Vec<BoxedView>> {
    let mut cards = Vec::with_capacity(messages.len() * 2);
    for (i, message) in messages.iter().enumerate() {
        if i > 0 {
            cards.push(SizedBox::height(f64::from(spec::MESSAGE_GAP)).boxed());
        }
        cards.push(message_card(message).boxed());
    }
    Column::new(cards).cross_axis_alignment(CrossAxisAlignment::Stretch)
}

/// Returns one message card: the avatar, the author and time, and the wrapping body.
fn message_card(message: &spec::Message) -> BoxedView {
    let (down, across) = spec::MESSAGE_PADDING;
    let gap = f64::from(spec::MESSAGE_TEXT_X - spec::MESSAGE_PADDING.1 - spec::MESSAGE_AVATAR);
    let line = f64::from(spec::MESSAGE_LINE);
    Container::new()
        .decoration(style::card())
        .padding(EdgeInsets::symmetric(f64::from(down), f64::from(across)))
        .child(
            Row::new((
                style::avatar(
                    &message.initials,
                    f64::from(spec::MESSAGE_AVATAR),
                    13.0,
                    message.avatar,
                ),
                SizedBox::width(gap),
                Expanded::new(
                    Column::new((
                        SizedBox::height(line).child(Row::new((
                            text(message.author.clone(), 14.0, spec::TEXT, SEMIBOLD),
                            SizedBox::width(8.0),
                            text(message.time.clone(), 13.0, spec::MUTED, REGULAR),
                        ))),
                        Text::new(message.body.clone()).style(
                            flui::painting::typography::TextStyle::new()
                                .with_font_size(14.0)
                                .with_height(line / 14.0)
                                .with_color(color(spec::TEXT)),
                        ),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Start),
                ),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start),
        )
        .boxed()
}
