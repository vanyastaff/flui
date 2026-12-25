//! The acceptance application's dashboard: an admin screen that grows with
//! its data, for the perf scenarios that measure how a frame's cost scales.
//!
//! A sidebar 240 wide with the navigation, a top bar 64 high with the search
//! field, the "live" switch and the export menu, and under them one of two
//! sections. Overview holds four metric cards, a bar chart with a compare
//! toggle, a card of status filters and a table of every order, each a real
//! keyed row (no lazy list). Messages holds a reply field and a card for every
//! message, its text wrapped to the card's width. The window it is laid out for
//! is 1280×800.
//!
//! The number of orders and of messages is [`Rows`], fixed when the
//! application is built, and the data is generated from each row's number, so
//! every run builds the same tree. The state is written the way FLUI's
//! documentation teaches it, with nothing an author would add to make it
//! faster: the page's signals are created in `create_state`, each widget reads
//! the signals it shows, a row and a card are keyed by their number and are
//! `PartialEq`, so a rebuild of their list skips the equal ones (ADR-0412), a
//! row holds its own hover, and no cache or `RepaintBoundary` is added beyond what
//! the catalog's widgets place themselves.
//!
//! "Live" is off when the page mounts. While it is on, a task ticks every
//! 100 ms and the metric cards show the tick, and a spinner exists in the top
//! bar; turning it off drops the task and the spinner.
//!
//! Its own root, beside the notes app's in `app.rs`: a run that copies `app.rs`
//! alone still builds.

use std::cell::RefCell;
use std::fmt;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::str::FromStr;
use std::time::Duration;

use flui::foundation::ValueKey;
use flui::material::{CircularProgressIndicator, InputDecoration, LinearProgressIndicator};
use flui::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui::painting::typography::{FontWeight, TextStyle};
use flui::prelude::*;
use flui::scheduler::{AsyncDriver, TaskToken};
use flui::view::WriterSource;
use flui::widgets::{CustomScrollView, DecoratedSliver, SliverFixedExtentList, SliverList, SliverMainAxisGroup, SliverPadding, SliverToBoxAdapter};

/// The window the dashboard is laid out for, in logical pixels.
pub const WINDOW_WIDTH: u32 = 1280;
/// See [`WINDOW_WIDTH`].
pub const WINDOW_HEIGHT: u32 = 800;

const SIDEBAR_WIDTH: f64 = 240.0;
const TOP_BAR_HEIGHT: f64 = 64.0;
const ROW_HEIGHT: f64 = 48.0;
/// The period of the "live" tick: 10 Hz.
const LIVE_TICK: Duration = Duration::from_millis(100);

/// How many orders the table and how many messages the feed hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rows(NonZeroU32);

impl Rows {
    /// The fewest rows a dashboard holds.
    pub const MIN: u32 = 1;
    /// The most rows a dashboard holds.
    pub const MAX: u32 = 100_000;
    /// The rows a launcher opens with when it is given none.
    pub const DEFAULT: Self = Self(NonZeroU32::new(300).expect("BUG: 300 is not zero"));

    /// `count` rows, refused outside [`MIN`](Self::MIN)..=[`MAX`](Self::MAX).
    ///
    /// # Errors
    ///
    /// [`RowsOutOfRange`] when `count` is outside the range.
    pub fn try_new(count: u32) -> Result<Self, RowsOutOfRange> {
        match NonZeroU32::new(count) {
            Some(rows) if count <= Self::MAX => Ok(Self(rows)),
            _ => Err(RowsOutOfRange(count.to_string())),
        }
    }

    /// The number of rows.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0.get()
    }
}

impl FromStr for Rows {
    type Err = RowsOutOfRange;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse::<u32>()
            .map_err(|_| RowsOutOfRange(text.to_owned()))
            .and_then(Self::try_new)
    }
}

/// A row count that is not a number from [`Rows::MIN`] to [`Rows::MAX`], as it
/// was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowsOutOfRange(pub String);

impl fmt::Display for RowsOutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} is not a row count from {} to {}",
            self.0,
            Rows::MIN,
            Rows::MAX
        )
    }
}

impl std::error::Error for RowsOutOfRange {}

/// How the native launcher opens the dashboard: in a window of its layout's
/// size.
pub fn launch() -> flui::Application {
    flui::Application::new().config(
        flui::app::AppConfig::new()
            .title("Dashboard")
            .size(WINDOW_WIDTH, WINDOW_HEIGHT),
    )
}

/// The dashboard's root view: a Material app whose one route is the page.
#[derive(Clone, StatelessView)]
pub struct DashboardApp {
    rows: Rows,
}

impl DashboardApp {
    /// The dashboard over `rows` orders and as many messages.
    #[must_use]
    pub fn new(rows: Rows) -> Self {
        Self { rows }
    }
}

impl StatelessView for DashboardApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let rows = self.rows;
        MaterialApp::router(Router::new(
            DashboardRoute::Dashboard,
            move |_route: &DashboardRoute, _ctx| DashboardPage { rows }.boxed(),
        ))
    }
}

/// The dashboard's one location; its sections are a signal of the page.
#[derive(Routable, Clone, Debug, PartialEq)]
enum DashboardRoute {
    #[route("/")]
    Dashboard,
}

/// Where an order is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Paid,
    Pending,
    Shipped,
    Refunded,
}

impl Status {
    pub(crate) const ALL: [Self; 4] = [Self::Paid, Self::Pending, Self::Shipped, Self::Refunded];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Paid => "Paid",
            Self::Pending => "Pending",
            Self::Shipped => "Shipped",
            Self::Refunded => "Refunded",
        }
    }

    /// The pill's background and text colours.
    pub(crate) fn colors(self) -> (Color, Color) {
        match self {
            Self::Paid => (Color::rgb(220, 252, 231), Color::rgb(22, 101, 52)),
            Self::Pending => (Color::rgb(254, 249, 195), Color::rgb(133, 77, 14)),
            Self::Shipped => (Color::rgb(219, 234, 254), Color::rgb(30, 64, 175)),
            Self::Refunded => (Color::rgb(254, 226, 226), Color::rgb(153, 27, 27)),
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// The statuses the table shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StatusFilter(u8);

impl StatusFilter {
    const EVERY: Self = Self(0b1111);

    fn shows(self, status: Status) -> bool {
        self.0 & status.bit() != 0
    }

    fn toggled(self, status: Status) -> Self {
        Self(self.0 ^ status.bit())
    }
}

/// The table's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SortKey {
    /// The orders' own order, by number.
    Unsorted,
    AmountAscending,
    AmountDescending,
}

impl SortKey {
    /// The order a tap on the "Amount" header switches to.
    fn next(self) -> Self {
        match self {
            Self::Unsorted | Self::AmountDescending => Self::AmountAscending,
            Self::AmountAscending => Self::AmountDescending,
        }
    }
}

/// The section under the top bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Overview,
    Messages,
}

const FIRST_NAMES: [&str; 16] = [
    "Ada", "Bruno", "Chloe", "Dmitri", "Elena", "Farid", "Grace", "Hiro", "Isla", "Jonas", "Keiko",
    "Liam", "Maya", "Nadia", "Omar", "Priya",
];
const LAST_NAMES: [&str; 16] = [
    "Abbott", "Becker", "Costa", "Dubois", "Eriksen", "Fischer", "Garcia", "Hansen", "Ito",
    "Jensen", "Kowalski", "Larsen", "Moreau", "Novak", "Okafor", "Petrov",
];
const SENTENCES: [&str; 8] = [
    "The shipment left the warehouse this morning and should arrive by Friday.",
    "Could you confirm the billing address before we send the invoice?",
    "Thanks for the quick reply.",
    "We noticed a duplicate charge on the last order and refunded it.",
    "The new pricing applies from the first of next month for every plan.",
    "Please let me know if the tracking link does not open.",
    "Our team is reviewing the request and will follow up shortly.",
    "Everything looks good on our side.",
];

/// The splitmix64 finalizer: a well-spread number for each row number, so
/// the generated data is the same on every run and looks unordered.
pub(crate) fn mix(seed: u64) -> u64 {
    let mut x = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// The pick of `mix(seed)` among `len` choices.
pub(crate) fn pick(seed: u64, len: usize) -> usize {
    // `len` is a small constant array's length, so both conversions are exact.
    (mix(seed) % len as u64) as usize
}

/// One order of the table.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Order {
    pub(crate) number: u32,
    pub(crate) first: &'static str,
    pub(crate) last: &'static str,
    pub(crate) status: Status,
    pub(crate) amount_cents: u64,
    /// How far the order is fulfilled, from 0 to 1.
    pub(crate) progress: f64,
}

impl Order {
    /// The order on row `row` (0-based).
    pub(crate) fn generate(row: u32) -> Self {
        let seed = u64::from(row) * 5;
        Self {
            number: 10_001 + row,
            first: FIRST_NAMES[pick(seed, FIRST_NAMES.len())],
            last: LAST_NAMES[pick(seed + 1, LAST_NAMES.len())],
            status: Status::ALL[pick(seed + 2, Status::ALL.len())],
            amount_cents: 1_500 + mix(seed + 3) % 250_000,
            progress: (mix(seed + 4) % 101) as f64 / 100.0,
        }
    }

    pub(crate) fn customer(&self) -> String {
        format!("{} {}", self.first, self.last)
    }

    pub(crate) fn initials(&self) -> String {
        self.first
            .chars()
            .take(1)
            .chain(self.last.chars().take(1))
            .collect()
    }
}

/// `cents` as dollars with two decimals.
pub(crate) fn dollars(cents: u64) -> String {
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// One message of the feed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    pub(crate) number: u32,
    pub(crate) author: String,
    pub(crate) body: String,
}

impl Message {
    /// The message on row `row` (0-based): one to five sentences.
    pub(crate) fn generate(row: u32) -> Self {
        let seed = u64::from(row) * 4 + 1_000_003;
        let sentences = 1 + pick(seed, 5);
        let body = (0..sentences)
            .map(|sentence| SENTENCES[pick(seed + 1 + sentence as u64, SENTENCES.len())])
            .collect::<Vec<&str>>()
            .join(" ");
        Self {
            number: row + 1,
            author: format!(
                "{} {}",
                FIRST_NAMES[pick(seed + 7, FIRST_NAMES.len())],
                LAST_NAMES[pick(seed + 8, LAST_NAMES.len())]
            ),
            body,
        }
    }
}

fn caption() -> TextStyle {
    TextStyle::new()
        .with_font_size(12.0)
        .with_color(Color::rgb(100, 116, 139))
}

fn heading() -> TextStyle {
    TextStyle::new()
        .with_font_size(16.0)
        .with_font_weight(FontWeight::W600)
}

/// A card with 16 of padding around `child`.
fn panel(child: impl IntoView) -> Card {
    Card::new().child(Padding::all(16.0).child(child))
}

/// The page: the sidebar and, beside it, the top bar over the current section.
#[derive(Clone, StatefulView)]
struct DashboardPage {
    rows: Rows,
}

struct DashboardPageState {
    orders: Signal<Rc<[Order]>>,
    messages: Rc<[Message]>,
    sort: Signal<SortKey>,
    filter: Signal<StatusFilter>,
    search: Signal<String>,
    section: Signal<Section>,
    compare: Signal<bool>,
    live: Signal<bool>,
    /// How many times "live" has ticked.
    ticks: Signal<u64>,
    search_field: TextEditingController,
    reply_field: TextEditingController,
    writer: WriterSource,
    driver: Option<AsyncDriver>,
    /// The ticking task while "live" is on; dropping it stops the ticks.
    ticking: Rc<RefCell<Option<TaskToken>>>,
}

impl StatefulView for DashboardPage {
    type State = DashboardPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let rows = self.rows.get();
        DashboardPageState {
            orders: ctx.signal((0..rows).map(Order::generate).collect::<Rc<[Order]>>()),
            messages: (0..rows).map(Message::generate).collect::<Rc<[Message]>>(),
            sort: ctx.signal(SortKey::Unsorted),
            filter: ctx.signal(StatusFilter::EVERY),
            search: ctx.signal(String::new()),
            section: ctx.signal(Section::Overview),
            compare: ctx.signal(false),
            live: ctx.signal(false),
            ticks: ctx.signal(0),
            search_field: TextEditingController::new(),
            reply_field: TextEditingController::new(),
            writer: ctx.writer_source(),
            driver: ctx.async_driver(),
            ticking: Rc::default(),
        }
    }
}

impl ViewState<DashboardPage> for DashboardPageState {
    fn build(&self, _view: &DashboardPage, ctx: &dyn BuildContext) -> impl IntoView {
        let section = self.section.get(ctx);
        let content = match section {
            Section::Overview => self.overview(),
            Section::Messages => self.messages(),
        };
        Scaffold::new().body(Row::new((
            Sidebar {
                section: self.section,
            },
            Expanded::new(Column::new((
                TopBar {
                    section,
                    live: self.live,
                    search: self.search,
                    search_field: self.search_field.clone(),
                    ticking: Live {
                        ticks: self.ticks,
                        writer: self.writer.clone(),
                        driver: self.driver.clone(),
                        task: Rc::clone(&self.ticking),
                    },
                },
                Expanded::new(content),
            ))),
        )))
    }
}

impl DashboardPageState {
    fn overview(&self) -> BoxedView {
        if lazy_rows() {
            return self.lazy_overview();
        }
        SingleChildScrollView::new()
            .child(
                Padding::all(24.0).child(
                    Column::new((
                        MetricCards {
                            ticks: self.ticks,
                            orders: self.orders,
                        },
                        Row::new((
                            Expanded::new(Chart {
                                compare: self.compare,
                            })
                            .flex(2),
                            Expanded::new(Filters {
                                filter: self.filter,
                            }),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(16.0),
                        OrdersTable {
                            orders: self.orders,
                            sort: self.sort,
                            filter: self.filter,
                            search: self.search,
                        },
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(16.0),
                ),
            )
            .boxed()
    }

    fn messages(&self) -> BoxedView {
        if lazy_rows() {
            return self.lazy_messages();
        }
        let cards = self
            .messages
            .iter()
            .map(|message| {
                MessageCard {
                    key: ValueKey::new(message.number),
                    message: message.clone(),
                }
                .boxed()
            })
            .collect::<Vec<BoxedView>>();
        SingleChildScrollView::new()
            .child(
                Padding::all(24.0).child(
                    Column::new((
                        TextField::new(self.reply_field.clone()).decoration(InputDecoration {
                            hint_text: Some("Write a reply".to_owned()),
                            ..InputDecoration::default()
                        }),
                        Column::new(cards)
                            .cross_axis_alignment(CrossAxisAlignment::Stretch)
                            .spacing(8.0),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(16.0),
                ),
            )
            .boxed()
    }
}

/// The navigation: the brand and one item per destination.
#[derive(Clone, StatelessView)]
struct Sidebar {
    section: Signal<Section>,
}

const DESTINATIONS: [(&str, Option<Section>); 6] = [
    ("Overview", Some(Section::Overview)),
    ("Orders", None),
    ("Customers", None),
    ("Messages", Some(Section::Messages)),
    ("Reports", None),
    ("Settings", None),
];

impl StatelessView for Sidebar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let current = self.section.get(ctx);
        let mut items = vec![
            Padding::symmetric(16.0, 20.0)
                .child(Text::new("Acme Admin").style(heading()))
                .boxed(),
        ];
        items.extend(DESTINATIONS.iter().map(|&(label, target)| {
            let section = self.section;
            let selected = target == Some(current);
            let item = TextButton::new(Align::new(Alignment::CENTER_LEFT).child(
                Text::new(label).style(if selected {
                    TextStyle::new().with_font_weight(FontWeight::W600)
                } else {
                    TextStyle::new()
                }),
            ))
            .on_pressed(move |ctx| {
                if let Some(target) = target {
                    section
                        .set(ctx, target)
                        .expect("BUG: the page's signals outlive its sidebar");
                }
            });
            Container::new()
                .height(40.0)
                .margin(EdgeInsets::symmetric(2.0, 8.0))
                .decoration(
                    BoxDecoration::new()
                        .set_color(selected.then_some(Color::rgb(226, 232, 240)))
                        .set_border_radius(Some(BorderRadius::circular(8.0))),
                )
                .child(item)
                .boxed()
        }));
        Container::new()
            .width(SIDEBAR_WIDTH)
            .color(Color::rgb(248, 250, 252))
            .child(Column::new(items).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

/// What the "live" switch starts and stops: a task that counts ticks.
#[derive(Clone)]
pub(crate) struct Live {
    pub(crate) ticks: Signal<u64>,
    pub(crate) writer: WriterSource,
    pub(crate) driver: Option<AsyncDriver>,
    pub(crate) task: Rc<RefCell<Option<TaskToken>>>,
}

impl Live {
    /// Start ticking when `on`, stop when not. A switch turned on twice keeps
    /// one task: the new one replaces the old.
    pub(crate) fn switch(&self, on: bool) {
        let started = on.then(|| self.start()).flatten();
        // Taken out of the cell before it drops: the task's destructor drops
        // its captures, and the cell is free while it does.
        let stopped = self.task.replace(started);
        drop(stopped);
    }

    fn start(&self) -> Option<TaskToken> {
        let driver = self.driver.as_ref()?;
        let timer = driver.timer();
        let (ticks, writer) = (self.ticks, self.writer.clone());
        Some(driver.spawn_local(Box::pin(async move {
            loop {
                timer.sleep(LIVE_TICK).await;
                // Refused once the page's UI runtime has gone: the task ends.
                if writer
                    .write(|ctx| ticks.update(ctx, |ticks| *ticks += 1))
                    .is_err()
                {
                    return;
                }
            }
        })))
    }
}

/// The bar over the section: its title, the search field, "live" and the
/// export menu.
#[derive(Clone, StatelessView)]
struct TopBar {
    section: Section,
    live: Signal<bool>,
    search: Signal<String>,
    search_field: TextEditingController,
    ticking: Live,
}

impl StatelessView for TopBar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("BUG: the dashboard is a page of the Router");
        let live = self.live.get(ctx);
        let (live_signal, ticking, search) = (self.live, self.ticking.clone(), self.search);
        let mut bar = vec![
            Expanded::new(
                Text::new(match self.section {
                    Section::Overview => "Overview",
                    Section::Messages => "Messages",
                })
                .style(heading()),
            )
            .boxed(),
            SizedBox::width(280.0)
                .child(
                    TextField::new(self.search_field.clone())
                        .decoration(InputDecoration {
                            hint_text: Some("Search orders".to_owned()),
                            ..InputDecoration::default()
                        })
                        .on_changed(move |ctx, text| search.set(ctx, text.to_owned())),
                )
                .boxed(),
            Text::new("Live").boxed(),
            Switch::new(live)
                .on_changed(move |ctx, on| {
                    ticking.switch(on);
                    live_signal.set(ctx, on)
                })
                .boxed(),
        ];
        if live {
            bar.push(
                SizedBox::square(20.0)
                    .child(CircularProgressIndicator::new())
                    .boxed(),
            );
        }
        bar.push(
            TextButton::new(Text::new("Export"))
                .on_pressed(move |_ctx| {
                    // Refused only once the page has left its navigator.
                    let _menu = page.push_popup(
                        PopupRoute::<()>::new(|ctx, _animation, _secondary| export_menu(ctx))
                            .barrier_dismissible(true),
                    );
                })
                .boxed(),
        );
        Container::new()
            .height(TOP_BAR_HEIGHT)
            .padding(EdgeInsets::symmetric(0.0, 24.0))
            .decoration(BoxDecoration::with_color(Color::rgb(255, 255, 255)))
            .child(Row::new(bar).spacing(12.0))
    }
}

/// The export menu, under the top bar's right end; each choice closes it.
fn export_menu(ctx: &dyn BuildContext) -> BoxedView {
    let menu = PageHandle::of(ctx).expect("BUG: the menu is a route");
    let choices = ["Export as CSV", "Export as PDF", "Export as JSON"]
        .into_iter()
        .map(|label| {
            let menu = menu.clone();
            TextButton::new(Text::new(label))
                .on_pressed(move |_ctx| {
                    // Refused only once the menu has left its navigator.
                    let _closed = menu.pop();
                })
                .boxed()
        })
        .collect::<Vec<BoxedView>>();
    Align::new(Alignment::TOP_RIGHT)
        .child(
            Padding::only(0.0, TOP_BAR_HEIGHT, 24.0, 0.0).child(
                SizedBox::width(200.0).child(
                    Card::new().child(
                        Column::new(choices)
                            .main_axis_size(MainAxisSize::Min)
                            .cross_axis_alignment(CrossAxisAlignment::Stretch),
                    ),
                ),
            ),
        )
        .boxed()
}

/// The four metric cards. They read the tick themselves, so a tick rebuilds
/// them and nothing else of the page.
#[derive(Clone, StatelessView)]
struct MetricCards {
    ticks: Signal<u64>,
    orders: Signal<Rc<[Order]>>,
}

impl StatelessView for MetricCards {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let ticks = self.ticks.get(ctx);
        let (count, revenue) = self.orders.with(ctx, |orders| {
            (
                orders.len() as u64,
                orders.iter().map(|order| order.amount_cents).sum::<u64>(),
            )
        });
        let metrics = [
            ("Revenue", dollars(revenue + ticks * 1_337)),
            ("Orders", (count + ticks).to_string()),
            ("Visitors", (12_408 + ticks * 7).to_string()),
            (
                "Conversion",
                format!("{:.2}%", 3.2 + (ticks % 50) as f64 / 100.0),
            ),
        ];
        Row::new(
            metrics
                .into_iter()
                .map(|(label, value)| {
                    Expanded::new(panel(
                        Column::new((
                            Text::new(label).style(caption()),
                            Text::new(value).style(
                                TextStyle::new()
                                    .with_font_size(24.0)
                                    .with_font_weight(FontWeight::W600),
                            ),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(4.0),
                    ))
                    .boxed()
                })
                .collect::<Vec<BoxedView>>(),
        )
        .spacing(16.0)
    }
}

/// Monthly revenue as bars, with last year's beside each when comparing.
#[derive(Clone, StatelessView)]
struct Chart {
    compare: Signal<bool>,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl StatelessView for Chart {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let compare = self.compare.get(ctx);
        let toggle = self.compare;
        let bar = |height: u64, color: Color| {
            // Heights are from 40 to 139, exact in f64.
            Container::new()
                .width(12.0)
                .height(height as f64)
                .decoration(
                    BoxDecoration::with_color(color)
                        .set_border_radius(Some(BorderRadius::circular(3.0))),
                )
                .boxed()
        };
        let months = MONTHS
            .iter()
            .enumerate()
            .map(|(month, label)| {
                let month = month as u64;
                let mut bars = vec![bar(40 + mix(month) % 100, Color::rgb(79, 70, 229))];
                if compare {
                    bars.push(bar(40 + mix(month + 100) % 100, Color::rgb(203, 213, 225)));
                }
                Expanded::new(
                    Column::new((
                        Row::new(bars)
                            .main_axis_alignment(MainAxisAlignment::Center)
                            .cross_axis_alignment(CrossAxisAlignment::End)
                            .spacing(2.0),
                        Text::new(*label).style(caption()),
                    ))
                    .main_axis_alignment(MainAxisAlignment::End)
                    .spacing(4.0),
                )
                .boxed()
            })
            .collect::<Vec<BoxedView>>();
        panel(
            Column::new((
                Row::new((
                    Expanded::new(Text::new("Revenue by month").style(heading())),
                    FilterChip::new(Text::new("Compare"))
                        .selected(compare)
                        .on_selected(move |ctx, selected| toggle.set(ctx, selected)),
                )),
                SizedBox::height(170.0)
                    .child(Row::new(months).cross_axis_alignment(CrossAxisAlignment::End)),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .spacing(12.0),
        )
    }
}

/// One chip per status; a deselected status is hidden from the table.
#[derive(Clone, StatelessView)]
struct Filters {
    filter: Signal<StatusFilter>,
}

impl StatelessView for Filters {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let filter = self.filter.get(ctx);
        let chips = Status::ALL
            .into_iter()
            .map(|status| {
                let signal = self.filter;
                FilterChip::new(Text::new(status.label()))
                    .selected(filter.shows(status))
                    .on_selected(move |ctx, _selected| {
                        signal.update(ctx, |filter| *filter = filter.toggled(status))
                    })
                    .boxed()
            })
            .collect::<Vec<BoxedView>>();
        panel(
            Column::new((
                Text::new("Filters").style(heading()),
                Text::new("Status").style(caption()),
                Wrap::new(chips).spacing(8.0).run_spacing(8.0),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(12.0),
        )
    }
}

/// The orders the filters and the search leave, in the chosen order, one
/// keyed row each.
#[derive(Clone, StatelessView)]
struct OrdersTable {
    orders: Signal<Rc<[Order]>>,
    sort: Signal<SortKey>,
    filter: Signal<StatusFilter>,
    search: Signal<String>,
}

/// The table's columns, by width; `None` takes the rest.
const COLUMNS: [(&str, Option<f64>); 5] = [
    ("Customer", None),
    ("Order", Some(90.0)),
    ("Status", Some(100.0)),
    ("Amount", Some(110.0)),
    ("Fulfilled", Some(120.0)),
];

/// A cell of `width`, or the rest of the row.
fn cell(width: Option<f64>, child: impl IntoView) -> BoxedView {
    match width {
        Some(width) => SizedBox::width(width).child(child).boxed(),
        None => Expanded::new(child).boxed(),
    }
}

impl StatelessView for OrdersTable {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let (mut rows, shown) = self.parts(ctx);
        rows.extend(shown.into_iter().map(|order| {
            OrderRow {
                key: ValueKey::new(order.number),
                order,
            }
            .boxed()
        }));
        panel(Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

impl OrdersTable {
    fn parts(&self, ctx: &dyn BuildContext) -> (Vec<BoxedView>, Vec<Order>) {
        let sort = self.sort.get(ctx);
        let filter = self.filter.get(ctx);
        let query = self.search.with(ctx, |search| search.to_lowercase());
        let mut shown = self.orders.with(ctx, |orders| {
            orders
                .iter()
                .filter(|order| filter.shows(order.status))
                .filter(|order| {
                    query.is_empty() || order.customer().to_lowercase().contains(&query)
                })
                .copied()
                .collect::<Vec<Order>>()
        });
        match sort {
            SortKey::Unsorted => {}
            SortKey::AmountAscending => shown.sort_by_key(|order| order.amount_cents),
            SortKey::AmountDescending => {
                shown.sort_by_key(|order| std::cmp::Reverse(order.amount_cents));
            }
        }
        let sort_signal = self.sort;
        let header = COLUMNS
            .iter()
            .map(|&(label, width)| {
                let title = Text::new(label).style(caption());
                if label == "Amount" {
                    cell(
                        width,
                        TextButton::new(title).on_pressed(move |ctx| {
                            sort_signal.update(ctx, |sort| *sort = sort.next())
                        }),
                    )
                } else {
                    cell(width, title)
                }
            })
            .collect::<Vec<BoxedView>>();
        let count = shown.len();
        let rows = vec![
            Row::new((
                Expanded::new(Text::new("Recent orders").style(heading())),
                Text::new(format!("{count} orders")).style(caption()),
            ))
            .boxed(),
            SizedBox::height(ROW_HEIGHT).child(Row::new(header)).boxed(),
        ];
        (rows, shown)
    }
}

/// One order: avatar and customer, number, status pill, amount and how far it
/// is fulfilled. Keyed by its number, so a sort moves its element; equal to the
/// row it replaces when its order is, so the table's rebuild skips it
/// (ADR-0412); it holds its own hover, so the pointer entering it rebuilds it
/// alone.
#[derive(Clone, PartialEq, StatefulView)]
struct OrderRow {
    #[view(key)]
    key: ValueKey<u32>,
    order: Order,
}

struct OrderRowState {
    hovered: Signal<bool>,
}

impl StatefulView for OrderRow {
    type State = OrderRowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OrderRowState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<OrderRow> for OrderRowState {
    fn build(&self, view: &OrderRow, ctx: &dyn BuildContext) -> impl IntoView {
        let order = &view.order;
        let hovered = self.hovered.get(ctx);
        let (enter, exit) = (self.hovered, self.hovered);
        let (pill, ink) = order.status.colors();
        let avatar = Container::new()
            .width(32.0)
            .height(32.0)
            .decoration(
                BoxDecoration::with_color(Color::rgb(224, 231, 255))
                    .set_border_radius(Some(BorderRadius::circular(16.0))),
            )
            .child(Center::new().child(Text::new(order.initials()).style(caption())));
        let status = Container::new()
            .padding(EdgeInsets::symmetric(2.0, 8.0))
            .decoration(
                BoxDecoration::with_color(pill)
                    .set_border_radius(Some(BorderRadius::circular(10.0))),
            )
            .child(
                Text::new(order.status.label())
                    .style(TextStyle::new().with_font_size(12.0).with_color(ink)),
            );
        let [customer, number, state, amount, fulfilled] = COLUMNS.map(|(_, width)| width);
        MouseRegion::new()
            .on_enter(move |ctx, _source, _at| enter.set(ctx, true))
            .on_exit(move |ctx, _source, _at| exit.set(ctx, false))
            .child(
                Container::new()
                    .height(ROW_HEIGHT)
                    .color(if hovered {
                        Color::rgb(241, 245, 249)
                    } else {
                        Color::rgb(255, 255, 255)
                    })
                    .child(Row::new(vec![
                        cell(
                            customer,
                            Row::new((avatar, Expanded::new(Text::new(order.customer()))))
                                .spacing(12.0),
                        ),
                        cell(number, Text::new(format!("#{}", order.number))),
                        cell(state, Align::new(Alignment::CENTER_LEFT).child(status)),
                        cell(amount, Text::new(dollars(order.amount_cents))),
                        cell(
                            fulfilled,
                            LinearProgressIndicator::new().value(Some(order.progress)),
                        ),
                    ])),
            )
    }
}

/// One message, its text wrapped to the card. Keyed by its number, and equal
/// to the card it replaces when its message is (ADR-0412).
#[derive(Clone, PartialEq, StatelessView)]
struct MessageCard {
    #[view(key)]
    key: ValueKey<u32>,
    message: Message,
}

impl StatelessView for MessageCard {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        panel(
            Column::new((
                Text::new(self.message.author.clone()).style(heading()),
                Text::new(self.message.body.clone()),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .spacing(4.0),
        )
    }
}

/// WIP: whether the rows and the cards are lazy children of the page's viewport.
fn lazy_rows() -> bool {
    std::env::var_os("WIP_ROWS").is_some()
}

fn gap(height: f64) -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::height(height))
        .boxed()
}

impl DashboardPageState {
    fn lazy_overview(&self) -> BoxedView {
        let top = Column::new((
            MetricCards {
                ticks: self.ticks,
                orders: self.orders,
            },
            Row::new((
                Expanded::new(Chart {
                    compare: self.compare,
                })
                .flex(2),
                Expanded::new(Filters {
                    filter: self.filter,
                }),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(16.0),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .spacing(16.0);
        CustomScrollView::new(vec![
            SliverPadding::new(EdgeInsets::all(24.0))
                .child(SliverMainAxisGroup::new((
                    SliverToBoxAdapter::new().child(top),
                    gap(16.0),
                    {
                        let table = OrdersTable {
                            orders: self.orders,
                            sort: self.sort,
                            filter: self.filter,
                            search: self.search,
                        };
                        if content_columns() {
                            ContentOrders { table }.boxed()
                        } else {
                            LazyOrders { table }.boxed()
                        }
                    },
                )))
                .boxed(),
        ])
        .boxed()
    }

    fn lazy_messages(&self) -> BoxedView {
        let messages = Rc::clone(&self.messages);
        CustomScrollView::new(vec![
            SliverPadding::new(EdgeInsets::all(24.0))
                .child(SliverMainAxisGroup::new((
                    SliverToBoxAdapter::new().child(
                        TextField::new(self.reply_field.clone()).decoration(InputDecoration {
                            hint_text: Some("Write a reply".to_owned()),
                            ..InputDecoration::default()
                        }),
                    ),
                    gap(16.0),
                    SliverList::new(
                        messages.len(),
                        80.0,
                        Rc::new(move |index| {
                            let message = messages.get(index)?;
                            Some(
                                Padding::only(0.0, 0.0, 0.0, 8.0)
                                    .child(MessageCard {
                                        key: ValueKey::new(message.number),
                                        message: message.clone(),
                                    })
                                    .boxed(),
                            )
                        }),
                    ),
                )))
                .boxed(),
        ])
        .boxed()
    }
}

/// The orders as a sliver: the header and one lazy row per order.
#[derive(Clone, StatelessView)]
struct LazyOrders {
    table: OrdersTable,
}

impl StatelessView for LazyOrders {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let (header, shown) = self.table.parts(ctx);
        let shown: Rc<[Order]> = shown.into();
        let count = shown.len();
        DecoratedSliver::new(
            BoxDecoration::with_color(Color::rgb(255, 255, 255))
                .set_border_radius(Some(BorderRadius::circular(12.0))),
        )
        .child(
            SliverPadding::new(EdgeInsets::all(16.0)).child(SliverMainAxisGroup::new((
                SliverToBoxAdapter::new().child(
                    Column::new(header).cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
                SliverFixedExtentList::builder(ROW_HEIGHT, count, move |index| {
                    let order = *shown.get(index)?;
                    Some(
                        OrderRow {
                            key: ValueKey::new(order.number),
                            order,
                        }
                        .boxed(),
                    )
                }),
            ))),
        )
    }
}

/// WIP: whether the lazy rows share content-sized columns.
fn content_columns() -> bool {
    std::env::var("WIP_ROWS").is_ok_and(|mode| mode == "content")
}

/// WIP: one row of the lazy table, laid out by the columns every row shares.
fn table_row(
    content: &Rc<flui::rendering::objects::ColumnContent>,
    measures: bool,
    cells: Vec<BoxedView>,
) -> BoxedView {
    use flui::rendering::objects::TrackSize;
    use flui::widgets::{Table, TableRow};
    let sizes = cells.iter().enumerate().map(|(column, _)| {
        let size = if column == 0 {
            TrackSize::Flex(1.0)
        } else {
            TrackSize::Intrinsic { flex: None }
        };
        (column, size)
    });
    Table::new(vec![TableRow::new(cells.clone())])
        .column_widths(sizes.collect::<Vec<_>>())
        .content(Rc::clone(content), measures)
        .boxed()
}

fn order_cells(order: &Order) -> Vec<BoxedView> {
    vec![
        Text::new(order.customer()).boxed(),
        Padding::symmetric(0.0, 8.0).child(Text::new(format!("#{}", order.number))).boxed(),
        Padding::symmetric(0.0, 8.0).child(Text::new(order.status.label())).boxed(),
        Padding::symmetric(0.0, 8.0).child(Text::new(dollars(order.amount_cents))).boxed(),
    ]
}

/// The table with content-sized columns: a sample of its rows measures them unshown.
#[derive(Clone, StatefulView)]
struct ContentOrders {
    table: OrdersTable,
}

struct ContentOrdersState {
    content: Rc<flui::rendering::objects::ColumnContent>,
}

impl StatefulView for ContentOrders {
    type State = ContentOrdersState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ContentOrdersState {
            content: Rc::default(),
        }
    }
}

impl ViewState<ContentOrders> for ContentOrdersState {
    fn build(&self, view: &ContentOrders, ctx: &dyn BuildContext) -> impl IntoView {
        let (_, shown) = view.table.parts(ctx);
        let shown: Rc<[Order]> = shown.into();
        let count = shown.len();
        let mut heading: Vec<BoxedView> = shown
            .iter()
            .take(if std::env::var_os("WIP_CLOSED").is_some() { 16 } else { 0 })
            .map(|order| {
                flui::widgets::Offstage::new()
                    .child(table_row(&self.content, true, order_cells(order)))
                    .boxed()
            })
            .collect();
        heading.push(table_row(
            &self.content,
            true,
            ["Customer", "Order", "Status", "Amount"]
                .map(|title| Text::new(title).boxed())
                .into(),
        ));
        let content = Rc::clone(&self.content);
        SliverMainAxisGroup::new((
            SliverToBoxAdapter::new()
                .child(Column::new(heading).cross_axis_alignment(CrossAxisAlignment::Stretch)),
            SliverFixedExtentList::builder(ROW_HEIGHT, count, move |index| {
                Some(table_row(&content, std::env::var_os("WIP_CLOSED").is_none(), order_cells(shown.get(index)?)))
            }),
        ))
    }
}
