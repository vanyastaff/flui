//! The acceptance application's build for the gui-bench harness.
//!
//! The harness (<https://blog.zortax.de/posts/benchmarking-gui-frameworks>) starts one binary per
//! framework with `--scenario app|list --rows N`, injects input into a 1280×800 window at fixed
//! points and reads the pixels of fixed regions for the response. This module is the command line
//! ([`parse`]) and a page with that geometry: the sidebar, the top bar, the metric cards, the chart,
//! the filters and the orders of the `app` scenario, the feed of messages, and the `list`
//! scenario's orders in a virtual list.
//!
//! The layout follows the harness's positions, sizes and probe regions, written down again here;
//! no code of the harness is used. Chrome colours and text sizes follow the harness's table,
//! and the texts, order and message data are the dashboard's generator ([`crate::dashboard`]),
//! not the harness's functions, so the work per row is close to the reference, not equal. The
//! generator's order 1 is refunded, which the harness's filter probe needs (it hides the refunded
//! orders and expects the first of them in the second row).
//!
//! State is written the way the documentation teaches it: signals created in `create_state`, a
//! row keyed by its number holding its own hover.
#![allow(
    clippy::unreadable_literal,
    reason = "colours are written as 0xrrggbb, the form of the harness's own table"
)]

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui::animation::curves;
use flui::foundation::ValueKey;
use flui::geometry::{Angle, Offset, Radius};
use flui::material::{Checkbox, InputDecoration};
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color,
};
use flui::painting::typography::{FontWeight, TextStyle};
use flui::prelude::*;
use flui::widgets::{AnimatedRotation, MotionBuilder};

use crate::dashboard::{Live, Message, Order, Status, dollars, mix};

/// The window size the harness uses, in logical pixels.
pub const WINDOW: (u32, u32) = (1280, 800);

/// The fewest rows of either scenario.
pub const MIN_ROWS: u32 = 1;
/// The most orders and messages of the `app` scenario, all of them real elements.
pub const MAX_APP_ROWS: u32 = 100_000;
/// The most rows of the `list` scenario.
pub const MAX_LIST_ROWS: u32 = 1_000_000;
/// The rows of a scenario started without `--rows`.
pub const DEFAULT_ROWS: u32 = 100;

/// The usage line of the binary.
pub const USAGE: &str = "[--scenario app|list] [--rows N]";

/// A scenario of the harness and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// The workbench: `rows` orders and as many messages, all real elements.
    App {
        /// The number of orders and of messages.
        rows: u32,
    },
    /// The orders alone, in a virtual list of `rows` rows.
    List {
        /// The number of rows of data.
        rows: u32,
    },
}

impl Scenario {
    /// The window title of the scenario.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::App { .. } => "gui-bench app",
            Self::List { .. } => "gui-bench list",
        }
    }
}

/// A command line that names no scenario.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliError {
    /// An option is the last argument and has no value.
    MissingValue(&'static str),
    /// `--rows` is not a whole number.
    NotANumber(String),
    /// `--rows` is outside the scenario's range.
    OutOfRange {
        /// The scenario's name.
        scenario: &'static str,
        /// The rows given.
        rows: u32,
        /// The most rows the scenario takes.
        max: u32,
    },
    /// A scenario the binary does not have.
    UnknownScenario(String),
    /// An argument the binary does not take.
    UnknownArgument(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingValue(option) => write!(f, "{option} needs a value"),
            Self::NotANumber(text) => write!(f, "--rows takes a whole number, got `{text}`"),
            Self::OutOfRange {
                scenario,
                rows,
                max,
            } => write!(
                f,
                "--rows {rows}: the {scenario} scenario takes {MIN_ROWS} to {max}"
            ),
            Self::UnknownScenario(name) => write!(f, "unknown scenario `{name}`"),
            Self::UnknownArgument(argument) => write!(f, "unknown argument `{argument}`"),
        }
    }
}

impl std::error::Error for CliError {}

/// The scenario the arguments after the program name name: `--scenario NAME` (`app` by default)
/// and `--rows N` (100 by default), each as `--option value` or `--option=value`.
///
/// # Errors
///
/// [`CliError`] for a missing value, a row count that is not a number or lies outside the
/// scenario's range, and a scenario or an argument that is not known.
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Scenario, CliError> {
    let mut scenario = String::from("app");
    let mut rows = DEFAULT_ROWS;
    while let Some(argument) = args.next() {
        let (option, inline) = match argument.split_once('=') {
            Some((option, value)) => (option.to_owned(), Some(value.to_owned())),
            None => (argument.clone(), None),
        };
        let mut value = |name: &'static str| {
            inline
                .clone()
                .or_else(|| args.next())
                .ok_or(CliError::MissingValue(name))
        };
        match option.as_str() {
            "--scenario" => scenario = value("--scenario")?,
            "--rows" => {
                let text = value("--rows")?;
                rows = text.parse().map_err(|_| CliError::NotANumber(text))?;
            }
            _ => return Err(CliError::UnknownArgument(argument)),
        }
    }
    let (name, max) = match scenario.as_str() {
        "app" => ("app", MAX_APP_ROWS),
        "list" => ("list", MAX_LIST_ROWS),
        _ => return Err(CliError::UnknownScenario(scenario)),
    };
    if !(MIN_ROWS..=max).contains(&rows) {
        return Err(CliError::OutOfRange {
            scenario: name,
            rows,
            max,
        });
    }
    Ok(if name == "app" {
        Scenario::App { rows }
    } else {
        Scenario::List { rows }
    })
}

/// How the native launcher opens a scenario: in a window of the size the harness uses, without a
/// frame. The harness reads pixels from the top left corner of the window, and a compositor that
/// leaves decorations to the client would put a title bar there.
pub fn launch(scenario: Scenario) -> flui::Application {
    flui::Application::new().config(
        flui::app::AppConfig::new()
            .title(scenario.title())
            .size(WINDOW.0, WINDOW.1)
            .frame(flui::platform::WindowFrame::None),
    )
}

// ---- Geometry and colours -------------------------------------------------------------------

const SIDEBAR_WIDTH: f64 = 240.0;
const TOP_BAR_HEIGHT: f64 = 64.0;
const NAV_TOP: f64 = 80.0;
const NAV_STRIDE: f64 = 44.0;
const NAV_ITEMS: [&str; 9] = [
    "Overview",
    "Orders",
    "Customers",
    "Products",
    "Analytics",
    "Reports",
    "Messages",
    "Settings",
    "Help",
];
/// The nav item of the messages page, which also carries the unread badge.
const MESSAGES_ITEM: usize = 6;
const ORDER_ROW_HEIGHT: f64 = 52.0;
const TABLE_HEADER_HEIGHT: f64 = 44.0;
/// Where the amount column ends, from the right edge of the orders.
const AMOUNT_RIGHT: f64 = 24.0;
const SORT_WIDTH: f64 = 120.0;
const CHART_SLOT: f64 = 25.0;
const CHART_BARS: usize = 24;
const PLOT_HEIGHT: f64 = 228.0;
const LIVE_STEP: f64 = 36.0;
const LIVE_TICK: Duration = Duration::from_millis(100);

fn rgb(hex: u32) -> Color {
    Color::rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const PAGE_BG: u32 = 0xf3f4f6;
const CARD_BG: u32 = 0xffffff;
const TEXT: u32 = 0x111827;
const MUTED: u32 = 0x6b7280;
const RULE: u32 = 0xe5e7eb;
const SIDEBAR_BG: u32 = 0x111827;
const SIDEBAR_TEXT: u32 = 0xd1d5db;
const SIDEBAR_MUTED: u32 = 0x9ca3af;
const SIDEBAR_RULE: u32 = 0x1f2937;
const NAV_ACTIVE: u32 = 0x1f2937;
const NAV_HOVER: u32 = 0x374151;
const NAV_ICON: u32 = 0x4b5563;
const NAV_ICON_ACTIVE: u32 = 0x818cf8;
const LOGO: u32 = 0x6366f1;
const BADGE_BG: u32 = 0xef4444;
const PRIMARY: u32 = 0x4f46e5;
const USER_COLOR: u32 = 0xf59e0b;
const SPARK: u32 = 0xc7d2fe;
const SEGMENT_TRACK: u32 = 0xf3f4f6;
const GRID: u32 = 0xeef0f3;
const BAR: u32 = 0x6366f1;
const BAR_PREVIOUS: u32 = 0xc7d2fe;
const TABLE_HEADER_BG: u32 = 0xf9fafb;
const ROW_RULE: u32 = 0xf3f4f6;
const ROW_HOVER: u32 = 0xeef2ff;
const MENU_HOVER: u32 = 0xf3f4f6;
const AVATAR_COLORS: [u32; 8] = [
    0xf87171, 0xfb923c, 0xfbbf24, 0x34d399, 0x22d3ee, 0x60a5fa, 0xa78bfa, 0xf472b6,
];

fn text(label: impl Into<String>, size: f64, color: u32, weight: FontWeight) -> Text {
    Text::new(label.into()).style(
        TextStyle::new()
            .with_font_size(size)
            .with_font_weight(weight)
            .with_color(rgb(color)),
    )
}

fn plain(label: impl Into<String>, size: f64, color: u32) -> Text {
    text(label, size, color, FontWeight::W400)
}

fn bold(label: impl Into<String>, size: f64, color: u32) -> Text {
    text(label, size, color, FontWeight::W600)
}

/// A box of `color` and `radius`, `width` by `height`.
fn swatch(width: f64, height: f64, color: u32, radius: f64) -> BoxedView {
    Container::new()
        .width(width)
        .height(height)
        .decoration(
            BoxDecoration::with_color(rgb(color))
                .set_border_radius(Some(BorderRadius::circular(radius))),
        )
        .boxed()
}

/// A child placed at `left`, `top` of the stack it is in.
fn at(left: f64, top: f64, child: impl IntoView) -> BoxedView {
    Positioned::new(child).left(left).top(top).boxed()
}

/// A child of `width` by `height` at `left`, `top`.
fn placed(left: f64, top: f64, width: f64, height: f64, child: impl IntoView) -> BoxedView {
    Positioned::new(child)
        .left(left)
        .top(top)
        .width(width)
        .height(height)
        .boxed()
}

/// A child pinned to the four edges of its stack, so it follows the window.
fn edges(left: f64, top: f64, right: f64, bottom: f64, child: impl IntoView) -> BoxedView {
    Positioned::new(child)
        .left(left)
        .top(top)
        .right(right)
        .bottom(bottom)
        .boxed()
}

/// A text of height `height` centred on its box, placed at `left`, `top`.
fn centered_text(left: f64, top: f64, height: f64, label: Text) -> BoxedView {
    Positioned::new(Align::new(Alignment::CENTER_LEFT).child(label))
        .left(left)
        .top(top)
        .height(height)
        .boxed()
}

/// The card look: white, radius 12, a soft shadow.
fn card_decoration() -> BoxDecoration {
    BoxDecoration::with_color(rgb(CARD_BG))
        .set_border_radius(Some(BorderRadius::circular(12.0)))
        .set_box_shadow(Some(vec![BoxShadow::new(
            Color::rgba(0x11, 0x18, 0x27, 26),
            Offset::new(0.0, 4.0),
            12.0,
            0.0,
        )]))
}

/// A card of `height` over the width it is given, holding the `children` of a stack.
fn card(height: f64, children: Vec<BoxedView>) -> BoxedView {
    Container::new()
        .height(height)
        .decoration(card_decoration())
        .child(Stack::new(children))
        .boxed()
}

/// A filled pill of `height` that wraps `label`.
fn pill(height: f64, background: Color, label: Text) -> BoxedView {
    Container::new()
        .height(height)
        .padding(EdgeInsets::symmetric(0.0, 8.0))
        .alignment(Alignment::CENTER)
        .decoration(
            BoxDecoration::with_color(background)
                .set_border_radius(Some(BorderRadius::circular(height / 2.0))),
        )
        .child(label)
        .boxed()
}

/// A circle of `size` with `initials`.
fn avatar(size: f64, color: u32, initials: &str, font: f64) -> BoxedView {
    Container::new()
        .width(size)
        .height(size)
        .alignment(Alignment::CENTER)
        .decoration(
            BoxDecoration::with_color(rgb(color))
                .set_border_radius(Some(BorderRadius::circular(size / 2.0))),
        )
        .child(bold(initials, font, 0xffffff))
        .boxed()
}

// ---- Data -----------------------------------------------------------------------------------

/// The order on row `row`: the dashboard's generator. Its row 1 is refunded, as the harness's filter
/// probe needs (the first refunded order in the second row); the filter row of `gui_bench_rows`
/// holds that.
fn order(row: u32) -> Order {
    Order::generate(row)
}

fn avatar_color(order: &Order) -> u32 {
    AVATAR_COLORS[(order.number % 8) as usize]
}

/// The statuses the orders show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StatusFilter(u8);

impl StatusFilter {
    const EVERY: Self = Self(0b1111);

    fn bit(status: Status) -> u8 {
        1 << Status::ALL
            .iter()
            .position(|candidate| *candidate == status)
            .expect("BUG: every status is in Status::ALL")
    }

    fn shows(self, status: Status) -> bool {
        self.0 & Self::bit(status) != 0
    }

    fn toggled(self, status: Status) -> Self {
        Self(self.0 ^ Self::bit(status))
    }
}

/// The rows of the data the page shows: the filter and the search applied, in the chosen order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sort {
    Data,
    AmountDescending,
}

fn visible_orders(rows: u32, status_filter: StatusFilter, query: &str, sort: Sort) -> Vec<Order> {
    let query = query.to_lowercase();
    let mut orders = (0..rows)
        .map(order)
        .filter(|order| status_filter.shows(order.status))
        .filter(|order| query.is_empty() || order.customer().to_lowercase().contains(&query))
        .collect::<Vec<Order>>();
    if sort == Sort::AmountDescending {
        orders.sort_by_key(|order| std::cmp::Reverse(order.amount_cents));
    }
    orders
}

/// The height in px of chart bar `index` of series `series`.
fn bar_height(series: u64, index: usize) -> f64 {
    40.0 + (mix(series * 1_000 + index as u64) % 180) as f64
}

/// What the metric cards show at tick `tick`.
fn kpi_value(card: usize, tick: u64) -> String {
    const BASE: [u64; 4] = [48_250, 3_172, 912, 1_846];
    let value = BASE[card] + tick * (card as u64 + 1);
    match card {
        0 => format!("${value}"),
        _ => value.to_string(),
    }
}

const KPIS: [(&str, &str, bool); 4] = [
    ("Total revenue", "+12.4%", true),
    ("Orders", "+3.1%", true),
    ("Refunds", "-1.8%", false),
    ("Customers", "+5.6%", true),
];

// ---- The page -------------------------------------------------------------------------------

/// The `app` and `list` scenarios of the harness.
#[derive(Clone, StatelessView)]
pub struct BenchApp {
    scenario: Scenario,
}

impl BenchApp {
    /// The page the arguments named.
    #[must_use]
    pub fn new(scenario: Scenario) -> Self {
        Self { scenario }
    }
}

impl StatelessView for BenchApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let scenario = self.scenario;
        MaterialApp::router(Router::new(
            BenchRoute::Page,
            move |_route: &BenchRoute, _ctx| BenchPage { scenario }.boxed(),
        ))
    }
}

#[derive(Routable, Clone, Debug, PartialEq)]
enum BenchRoute {
    #[route("/")]
    Page,
}

#[derive(Clone, StatefulView)]
struct BenchPage {
    scenario: Scenario,
}

struct BenchPageState {
    rows: u32,
    messages: Rc<[Message]>,
    nav_active: Signal<usize>,
    nav_hover: Signal<Option<usize>>,
    compare: Signal<bool>,
    segment: Signal<usize>,
    status_filter: Signal<StatusFilter>,
    sort: Signal<Sort>,
    search: Signal<String>,
    menu_open: Signal<bool>,
    live: Signal<bool>,
    ticks: Signal<u64>,
    search_field: TextEditingController,
    ticking: Live,
}

impl StatefulView for BenchPage {
    type State = BenchPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let rows = match self.scenario {
            Scenario::App { rows } | Scenario::List { rows } => rows,
        };
        let messages = match self.scenario {
            Scenario::App { .. } => (0..rows).map(Message::generate).collect(),
            Scenario::List { .. } => Rc::default(),
        };
        let ticks = ctx.signal(0);
        BenchPageState {
            rows,
            messages,
            nav_active: ctx.signal(0),
            nav_hover: ctx.signal(None),
            compare: ctx.signal(false),
            segment: ctx.signal(0),
            status_filter: ctx.signal(StatusFilter::EVERY),
            sort: ctx.signal(Sort::Data),
            search: ctx.signal(String::new()),
            menu_open: ctx.signal(false),
            live: ctx.signal(false),
            ticks,
            search_field: TextEditingController::new(),
            ticking: Live {
                ticks,
                writer: ctx.writer_source(),
                driver: ctx.async_driver(),
                task: Rc::default(),
            },
        }
    }
}

impl ViewState<BenchPage> for BenchPageState {
    fn build(&self, view: &BenchPage, ctx: &dyn BuildContext) -> impl IntoView {
        let body = match view.scenario {
            Scenario::App { .. } => self.app(ctx),
            Scenario::List { .. } => self.list(ctx),
        };
        Scaffold::new().body(Stack::new(body))
    }
}

impl BenchPageState {
    /// The children of the `app` window, in paint order.
    fn app(&self, ctx: &dyn BuildContext) -> Vec<BoxedView> {
        let active = self.nav_active.get(ctx);
        let mut children = vec![
            edges(
                SIDEBAR_WIDTH,
                TOP_BAR_HEIGHT,
                0.0,
                0.0,
                Container::new().color(rgb(PAGE_BG)).child(match active {
                    0 => self.overview(),
                    MESSAGES_ITEM => self.messages_page(),
                    _ => empty_page(),
                }),
            ),
            Positioned::new(self.sidebar(ctx))
                .left(0.0)
                .top(0.0)
                .bottom(0.0)
                .width(SIDEBAR_WIDTH)
                .boxed(),
            Positioned::new(self.top_bar(ctx, active))
                .left(SIDEBAR_WIDTH)
                .top(0.0)
                .right(0.0)
                .height(TOP_BAR_HEIGHT)
                .boxed(),
        ];
        if self.menu_open.get(ctx) {
            children.push(self.export_menu());
        }
        children
    }

    fn sidebar(&self, ctx: &dyn BuildContext) -> BoxedView {
        let active = self.nav_active.get(ctx);
        let hovered = self.nav_hover.get(ctx);
        let mut children = vec![
            at(20.0, 18.0, swatch(28.0, 28.0, LOGO, 8.0)),
            centered_text(60.0, 18.0, 28.0, bold("Acme Analytics", 16.0, 0xffffff)),
        ];
        for (index, label) in NAV_ITEMS.iter().enumerate() {
            children.push(self.nav_item(index, label, active, hovered));
        }
        children.extend([
            placed(
                0.0,
                720.0,
                SIDEBAR_WIDTH,
                1.0,
                ColoredBox::new(rgb(SIDEBAR_RULE)),
            ),
            at(20.0, 740.0, avatar(32.0, USER_COLOR, "AL", 12.0)),
            at(64.0, 740.0, bold("Ada Lovelace", 14.0, 0xffffff)),
            at(64.0, 758.0, plain("Admin", 12.0, SIDEBAR_MUTED)),
        ]);
        Container::new()
            .color(rgb(SIDEBAR_BG))
            .child(Stack::new(children))
            .boxed()
    }

    fn nav_item(
        &self,
        index: usize,
        label: &'static str,
        active: usize,
        hovered: Option<usize>,
    ) -> BoxedView {
        let background = if index == active {
            Some(NAV_ACTIVE)
        } else if hovered == Some(index) {
            Some(NAV_HOVER)
        } else {
            None
        };
        let icon = if index == active {
            NAV_ICON_ACTIVE
        } else {
            NAV_ICON
        };
        let mut inside = vec![
            at(16.0, 12.0, swatch(16.0, 16.0, icon, 4.0)),
            centered_text(44.0, 0.0, 40.0, plain(label, 14.0, SIDEBAR_TEXT)),
        ];
        if index == MESSAGES_ITEM {
            inside.push(
                Positioned::new(pill(20.0, rgb(BADGE_BG), bold("3", 12.0, 0xffffff)))
                    .right(12.0)
                    .top(10.0)
                    .boxed(),
            );
        }
        let (select, enter, leave) = (self.nav_active, self.nav_hover, self.nav_hover);
        placed(
            12.0,
            NAV_TOP + NAV_STRIDE * index as f64,
            216.0,
            40.0,
            MouseRegion::new()
                .on_enter(move |ctx, _source, _at| enter.set(ctx, Some(index)))
                .on_exit(move |ctx, _source, _at| {
                    let _gone = leave.update(ctx, |hovered| {
                        if *hovered == Some(index) {
                            *hovered = None;
                        }
                    });
                })
                .child(
                    GestureDetector::new()
                        .on_tap(move |ctx| select.set(ctx, index))
                        .child({
                            let item = Container::new().decoration(
                                BoxDecoration::with_color(
                                    background.map_or(Color::rgba(0, 0, 0, 0), rgb),
                                )
                                .set_border_radius(Some(BorderRadius::circular(8.0))),
                            );
                            item.child(Stack::new(inside))
                        }),
                ),
        )
    }

    fn top_bar(&self, ctx: &dyn BuildContext, active: usize) -> BoxedView {
        let live = self.live.get(ctx);
        let (live_signal, ticking, ticks) = (self.live, self.ticking.clone(), self.ticks);
        let search = self.search;
        let menu = self.menu_open;
        let mut children = vec![
            placed(0.0, 63.0, 1040.0, 1.0, ColoredBox::new(rgb(RULE))),
            centered_text(
                24.0,
                0.0,
                64.0,
                bold(NAV_ITEMS[active.min(NAV_ITEMS.len() - 1)], 20.0, TEXT),
            ),
            placed(
                436.0,
                14.0,
                280.0,
                36.0,
                TextField::new(self.search_field.clone())
                    .decoration(InputDecoration {
                        hint_text: Some("Search customers".to_owned()),
                        ..InputDecoration::default()
                    })
                    .on_changed(move |ctx, text| search.set(ctx, text.to_owned())),
            ),
            placed(
                736.0,
                21.0,
                40.0,
                22.0,
                Switch::new(live).on_changed(move |ctx, on| {
                    ticking.switch(on);
                    let _gone = live_signal.set(ctx, on);
                    if !on {
                        let _gone = ticks.set(ctx, 0);
                    }
                }),
            ),
            placed(
                860.0,
                14.0,
                96.0,
                36.0,
                GestureDetector::new()
                    .on_tap(move |ctx| menu.update(ctx, |open| *open = !*open))
                    .child(button("Export", true)),
            ),
            at(980.0, 14.0, avatar(36.0, USER_COLOR, "AL", 13.0)),
        ];
        if live {
            let turned = Angle::from_degrees(self.ticks.get(ctx) as f64 * LIVE_STEP);
            children.push(at(
                800.0,
                20.0,
                AnimatedRotation::new(turned)
                    .duration(LIVE_TICK)
                    .curve(curves::LINEAR)
                    .child(swatch(24.0, 24.0, PRIMARY, 6.0)),
            ));
        }
        Container::new()
            .color(rgb(CARD_BG))
            .child(Stack::new(children))
            .boxed()
    }

    fn export_menu(&self) -> BoxedView {
        let close = self.menu_open;
        let items = ["Export CSV", "Export PDF", "Print"]
            .into_iter()
            .map(|label| {
                GestureDetector::new()
                    .on_tap(move |ctx| close.set(ctx, false))
                    .child(MenuItem { label })
                    .boxed()
            })
            .collect::<Vec<BoxedView>>();
        placed(
            1100.0,
            54.0,
            160.0,
            120.0,
            Container::new()
                .padding(EdgeInsets::all(4.0))
                .decoration(
                    BoxDecoration::with_color(rgb(CARD_BG))
                        .set_border_radius(Some(BorderRadius::circular(8.0)))
                        .set_box_shadow(Some(vec![BoxShadow::new(
                            Color::rgba(0x11, 0x18, 0x27, 26),
                            Offset::new(0.0, 4.0),
                            12.0,
                            0.0,
                        )])),
                )
                .child(Column::new(items)),
        )
    }

    fn overview(&self) -> BoxedView {
        let live = self.ticks;
        SingleChildScrollView::new()
            .child(
                Padding::all(24.0).child(
                    Column::new((
                        MetricCards { ticks: live },
                        Chart {
                            compare: self.compare,
                            segment: self.segment,
                            status_filter: self.status_filter,
                            search: self.search,
                            search_field: self.search_field.clone(),
                        },
                        OrdersCard {
                            rows: self.rows,
                            status_filter: self.status_filter,
                            sort: self.sort,
                            search: self.search,
                        },
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(16.0),
                ),
            )
            .boxed()
    }

    fn messages_page(&self) -> BoxedView {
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
                    Column::new(cards)
                        .cross_axis_alignment(CrossAxisAlignment::Stretch)
                        .spacing(12.0),
                ),
            )
            .boxed()
    }

    /// The children of the `list` window: the header over the virtual list.
    fn list(&self, ctx: &dyn BuildContext) -> Vec<BoxedView> {
        let sort = self.sort.get(ctx);
        let sorted = self.sort;
        let rows = self.rows;
        // The order is computed when the list is built sorted, once per build, not per row.
        let order_of: Rc<dyn Fn(usize) -> Order> = Rc::new(|row| order(row as u32));
        let order_at: Rc<dyn Fn(usize) -> Order> = match sort {
            Sort::Data => order_of,
            Sort::AmountDescending => {
                let by_amount = sorted_rows(rows);
                Rc::new(move |row| order(by_amount[row]))
            }
        };
        let list = ListView::builder(rows as usize, ORDER_ROW_HEIGHT, move |row| {
            let order = order_at(row);
            Some(
                OrderRow {
                    key: ValueKey::new(order.number),
                    order,
                }
                .boxed(),
            )
        });
        vec![
            edges(
                0.0,
                TABLE_HEADER_HEIGHT,
                0.0,
                0.0,
                Container::new().color(rgb(CARD_BG)).child(list),
            ),
            Positioned::new(table_header(sorted, sort, false))
                .left(0.0)
                .top(0.0)
                .right(0.0)
                .height(TABLE_HEADER_HEIGHT)
                .boxed(),
        ]
    }
}

/// The row numbers of `rows` orders, largest amount first.
fn sorted_rows(rows: u32) -> Rc<[u32]> {
    let mut by_amount = (0..rows).collect::<Vec<u32>>();
    by_amount.sort_by_cached_key(|row| std::cmp::Reverse(order(*row).amount_cents));
    by_amount.into()
}

fn empty_page() -> BoxedView {
    Align::new(Alignment::TOP_CENTER)
        .child(Padding::only(0.0, 72.0, 0.0, 0.0).child(plain("Nothing here yet", 14.0, MUTED)))
        .boxed()
}

/// A button of the top bar and the filters: a label on a filled or outlined box.
fn button(label: &str, primary: bool) -> BoxedView {
    let (background, ink) = if primary {
        (PRIMARY, 0xffffff)
    } else {
        (CARD_BG, TEXT)
    };
    let mut decoration = BoxDecoration::with_color(rgb(background))
        .set_border_radius(Some(BorderRadius::circular(8.0)));
    if !primary {
        decoration = decoration.set_border(Some(Border::all(BorderSide::new(
            rgb(0xd1d5db),
            1.0,
            BorderStyle::Solid,
        ))));
    }
    Container::new()
        .alignment(Alignment::CENTER)
        .decoration(decoration)
        .child(bold(label, 14.0, ink))
        .boxed()
}

#[derive(Clone, StatelessView)]
struct MenuItem {
    label: &'static str,
}

impl StatelessView for MenuItem {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        HoverBox::new(36.0, MENU_HOVER, plain(self.label, 14.0, TEXT))
    }
}

/// A box that takes `hover` under the pointer, its child 12 from the left.
#[derive(Clone, StatefulView)]
struct HoverBox {
    height: f64,
    hover: u32,
    label: Text,
}

impl HoverBox {
    fn new(height: f64, hover: u32, label: Text) -> Self {
        Self {
            height,
            hover,
            label,
        }
    }
}

struct HoverBoxState {
    hovered: Signal<bool>,
}

impl StatefulView for HoverBox {
    type State = HoverBoxState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HoverBoxState {
            hovered: ctx.signal(false),
        }
    }
}

impl ViewState<HoverBox> for HoverBoxState {
    fn build(&self, view: &HoverBox, ctx: &dyn BuildContext) -> impl IntoView {
        let hovered = self.hovered.get(ctx);
        let (enter, leave) = (self.hovered, self.hovered);
        MouseRegion::new()
            .on_enter(move |ctx, _source, _at| enter.set(ctx, true))
            .on_exit(move |ctx, _source, _at| leave.set(ctx, false))
            .child(
                Container::new()
                    .height(view.height)
                    .padding(EdgeInsets::symmetric(0.0, 12.0))
                    .alignment(Alignment::CENTER_LEFT)
                    .decoration(
                        BoxDecoration::with_color(if hovered {
                            rgb(view.hover)
                        } else {
                            rgb(CARD_BG)
                        })
                        .set_border_radius(Some(BorderRadius::circular(6.0))),
                    )
                    .child(view.label.clone()),
            )
    }
}

/// The four metric cards, which read the tick themselves; equal cards skip a rebuild of the page
/// around them (ADR-0412).
#[derive(Clone, PartialEq, StatelessView)]
struct MetricCards {
    ticks: Signal<u64>,
}

impl StatelessView for MetricCards {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let tick = self.ticks.get(ctx);
        let cards = KPIS
            .iter()
            .enumerate()
            .map(|(index, (label, delta, up))| {
                let (background, ink) = if *up {
                    (Color::rgb(0xdc, 0xfc, 0xe7), 0x166534)
                } else {
                    (Color::rgb(0xfe, 0xe2, 0xe2), 0x991b1b)
                };
                let mut inside = vec![
                    at(20.0, 18.0, plain(*label, 13.0, MUTED)),
                    at(
                        20.0,
                        40.0,
                        text(kpi_value(index, tick), 24.0, TEXT, FontWeight::W700),
                    ),
                    at(20.0, 78.0, pill(22.0, background, bold(*delta, 12.0, ink))),
                ];
                for bar in 0..12 {
                    let height = 12.0 + (mix(index as u64 * 12 + bar) % 40) as f64;
                    inside.push(at(
                        216.0 - 6.0 - 9.0 * (11 - bar) as f64,
                        92.0 - height,
                        swatch(6.0, height, SPARK, 2.0),
                    ));
                }
                Expanded::new(card(112.0, inside)).boxed()
            })
            .collect::<Vec<BoxedView>>();
        Row::new(cards).spacing(16.0)
    }
}

/// The chart card and the filter card beside it.
#[derive(Clone, StatelessView)]
struct Chart {
    compare: Signal<bool>,
    segment: Signal<usize>,
    status_filter: Signal<StatusFilter>,
    search: Signal<String>,
    search_field: TextEditingController,
}

impl StatelessView for Chart {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let compare = self.compare.get(ctx);
        let segment = self.segment.get(ctx);
        let mut inside = vec![at(20.0, 20.0, bold("Revenue", 16.0, TEXT))];
        inside.push(placed(
            424.0,
            16.0,
            196.0,
            32.0,
            Container::new()
                .padding(EdgeInsets::all(2.0))
                .decoration(
                    BoxDecoration::with_color(rgb(SEGMENT_TRACK))
                        .set_border_radius(Some(BorderRadius::circular(8.0))),
                )
                .child(Row::new(
                    ["Day", "Week", "Month"]
                        .into_iter()
                        .enumerate()
                        .map(|(index, label)| {
                            let select = self.segment;
                            GestureDetector::new()
                                .on_tap(move |ctx| select.set(ctx, index))
                                .child(
                                    Container::new()
                                        .width(64.0)
                                        .height(28.0)
                                        .alignment(Alignment::CENTER)
                                        .decoration(
                                            BoxDecoration::with_color(if index == segment {
                                                rgb(CARD_BG)
                                            } else {
                                                rgb(SEGMENT_TRACK)
                                            })
                                            .set_border_radius(Some(BorderRadius::circular(6.0))),
                                        )
                                        .child(bold(
                                            label,
                                            13.0,
                                            if index == segment { TEXT } else { MUTED },
                                        )),
                                )
                                .boxed()
                        })
                        .collect::<Vec<BoxedView>>(),
                )),
        ));
        for line in [84.0, 138.0, 192.0, 246.0] {
            inside.push(placed(20.0, line, 600.0, 1.0, ColoredBox::new(rgb(GRID))));
        }
        let series = segment as u64;
        for slot in 0..CHART_BARS {
            let x = 20.0 + CHART_SLOT * slot as f64;
            if compare {
                let previous = bar_height(series + 10, slot);
                let current = bar_height(series, slot);
                inside.push(at(
                    x + 3.0,
                    72.0 + PLOT_HEIGHT - previous,
                    swatch(8.0, previous, BAR_PREVIOUS, 4.0),
                ));
                inside.push(at(
                    x + 13.0,
                    72.0 + PLOT_HEIGHT - current,
                    swatch(8.0, current, BAR, 4.0),
                ));
            } else {
                let height = bar_height(series, slot);
                inside.push(at(
                    x + 4.0,
                    72.0 + PLOT_HEIGHT - height,
                    swatch(17.0, height, BAR, 4.0),
                ));
            }
        }
        Row::new((
            Expanded::new(card(320.0, inside)),
            SizedBox::width(336.0).child(Filters {
                compare: self.compare,
                segment: self.segment,
                status_filter: self.status_filter,
                search: self.search,
                search_field: self.search_field.clone(),
            }),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(16.0)
    }
}

/// The filter card: the status checkboxes, the compare switch, Reset and Apply.
#[derive(Clone, StatelessView)]
struct Filters {
    compare: Signal<bool>,
    segment: Signal<usize>,
    status_filter: Signal<StatusFilter>,
    search: Signal<String>,
    search_field: TextEditingController,
}

impl StatelessView for Filters {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let status_filter = self.status_filter.get(ctx);
        let compare = self.compare.get(ctx);
        let mut inside = vec![at(20.0, 20.0, bold("Filters", 16.0, TEXT))];
        for (row, status) in Status::ALL.into_iter().enumerate() {
            let top = 56.0 + 32.0 * row as f64;
            let signal = self.status_filter;
            inside.push(placed(
                20.0,
                top + 7.0,
                18.0,
                18.0,
                Checkbox::new(status_filter.shows(status))
                    .on_changed(move |ctx, _on| signal.update(ctx, |s| *s = s.toggled(status))),
            ));
            inside.push(centered_text(
                48.0,
                top,
                32.0,
                plain(status.label(), 14.0, TEXT),
            ));
        }
        let toggle = self.compare;
        inside.push(centered_text(
            20.0,
            196.0,
            28.0,
            plain("Compare to previous period", 14.0, TEXT),
        ));
        inside.push(placed(
            276.0,
            199.0,
            40.0,
            22.0,
            Switch::new(compare).on_changed(move |ctx, on| toggle.set(ctx, on)),
        ));
        let (reset_shown, reset_compare, reset_segment) =
            (self.status_filter, self.compare, self.segment);
        let (reset_search, reset_field) = (self.search, self.search_field.clone());
        inside.push(placed(
            104.0,
            264.0,
            100.0,
            36.0,
            GestureDetector::new()
                .on_tap(move |ctx| {
                    // Refused only once the page's runtime has gone.
                    let _gone = reset_shown.set(ctx, StatusFilter::EVERY);
                    let _gone = reset_compare.set(ctx, false);
                    let _gone = reset_segment.set(ctx, 0);
                    let _gone = reset_search.set(ctx, String::new());
                    reset_field.clear();
                })
                .child(button("Reset", false)),
        ));
        inside.push(placed(216.0, 264.0, 100.0, 36.0, button("Apply", true)));
        card(320.0, inside)
    }
}

/// The orders: the header and one keyed row for every order the filters and the search leave.
/// Its fields are all its `build` reads, so a rebuild of the page that changes none of them (a
/// hover in the sidebar, the export menu) skips the table (ADR-0412).
#[derive(Clone, PartialEq, StatelessView)]
struct OrdersCard {
    rows: u32,
    status_filter: Signal<StatusFilter>,
    sort: Signal<Sort>,
    search: Signal<String>,
}

impl StatelessView for OrdersCard {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let status_filter = self.status_filter.get(ctx);
        let sort = self.sort.get(ctx);
        let query = self.search.with(ctx, String::clone);
        let mut children = vec![table_header(self.sort, sort, true)];
        children.extend(
            visible_orders(self.rows, status_filter, &query, sort)
                .into_iter()
                .map(|order| {
                    OrderRow {
                        key: ValueKey::new(order.number),
                        order,
                    }
                    .boxed()
                }),
        );
        Container::new()
            .decoration(card_decoration())
            .child(Column::new(children).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

/// The header of the orders: its column titles, and the amount title that sorts.
fn table_header(sort_signal: Signal<Sort>, sort: Sort, rounded: bool) -> BoxedView {
    let amount = if sort == Sort::AmountDescending {
        PRIMARY
    } else {
        MUTED
    };
    let radius = if rounded {
        BorderRadius::only(
            Radius::circular(12.0),
            Radius::circular(12.0),
            Radius::circular(0.0),
            Radius::circular(0.0),
        )
    } else {
        BorderRadius::circular(0.0)
    };
    let title =
        |left: f64, label: &'static str| centered_text(left, 0.0, 43.0, bold(label, 12.0, MUTED));
    Container::new()
        .height(TABLE_HEADER_HEIGHT)
        .decoration(BoxDecoration::with_color(rgb(TABLE_HEADER_BG)).set_border_radius(Some(radius)))
        .child(Stack::new(vec![
            title(24.0, "ORDER"),
            title(140.0, "CUSTOMER"),
            title(440.0, "STATUS"),
            title(600.0, "PROGRESS"),
            placed(
                0.0,
                43.0,
                // Over the whole width; the stack is as wide as the card.
                4_000.0,
                1.0,
                ColoredBox::new(rgb(RULE)),
            ),
            Positioned::new(
                GestureDetector::new()
                    .on_tap(move |ctx| {
                        let _gone = sort_signal.update(ctx, |sort| {
                            *sort = match sort {
                                Sort::Data => Sort::AmountDescending,
                                Sort::AmountDescending => Sort::Data,
                            };
                        });
                    })
                    .child(
                        Container::new()
                            .alignment(Alignment::CENTER_RIGHT)
                            .child(bold("AMOUNT", 12.0, amount)),
                    ),
            )
            .right(AMOUNT_RIGHT)
            .top(0.0)
            .width(SORT_WIDTH)
            .height(43.0)
            .boxed(),
        ]))
        .boxed()
}

/// One order. Keyed by its number, so a sort moves its element; it holds its own hover, so the
/// pointer entering it rebuilds it alone, and a row whose order is equal skips the rebuild of the
/// card around it (ADR-0412).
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
        let (enter, leave) = (self.hovered, self.hovered);
        let (pill_color, ink) = order.status.colors();
        let fill = 120.0 * order.progress;
        MouseRegion::new()
            .on_enter(move |ctx, _source, _at| enter.set(ctx, true))
            .on_exit(move |ctx, _source, _at| leave.set(ctx, false))
            .child(
                SizedBox::height(ORDER_ROW_HEIGHT).child(
                    Container::new()
                        .color(rgb(if hovered { ROW_HOVER } else { CARD_BG }))
                        .child(Stack::new(vec![
                            centered_text(
                                24.0,
                                0.0,
                                51.0,
                                plain(format!("#{}", order.number), 14.0, MUTED),
                            ),
                            at(
                                140.0,
                                12.0,
                                avatar(28.0, avatar_color(order), &order.initials(), 11.0),
                            ),
                            centered_text(180.0, 0.0, 51.0, plain(order.customer(), 14.0, TEXT)),
                            Positioned::new(pill(
                                22.0,
                                pill_color,
                                bold(order.status.label(), 12.0, color_hex(ink)),
                            ))
                            .left(440.0)
                            .top(14.0)
                            .boxed(),
                            at(600.0, 22.0, swatch(120.0, 6.0, 0xe5e7eb, 3.0)),
                            at(600.0, 22.0, swatch(fill.max(0.0), 6.0, PRIMARY, 3.0)),
                            Positioned::new(Align::new(Alignment::CENTER_RIGHT).child(bold(
                                dollars(order.amount_cents),
                                14.0,
                                TEXT,
                            )))
                            .right(AMOUNT_RIGHT)
                            .top(0.0)
                            .height(51.0)
                            .boxed(),
                            placed(0.0, 51.0, 4_000.0, 1.0, ColoredBox::new(rgb(ROW_RULE))),
                        ])),
                ),
            )
    }
}

/// `color` as the `0xrrggbb` the helpers take.
fn color_hex(color: Color) -> u32 {
    let [red, green, blue, _alpha] = color.to_rgba8();
    (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue)
}

/// One message: an avatar, the author and the time on a line, and the body wrapped to the card.
#[derive(Clone, StatelessView)]
struct MessageCard {
    #[view(key)]
    key: ValueKey<u32>,
    message: Message,
}

impl StatelessView for MessageCard {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let message = &self.message;
        let initials = message
            .author
            .split(' ')
            .filter_map(|part| part.chars().next())
            .collect::<String>();
        Container::new()
            .padding(EdgeInsets::symmetric(16.0, 20.0))
            .decoration(card_decoration())
            .child(
                Row::new((
                    avatar(
                        36.0,
                        AVATAR_COLORS[(message.number % 8) as usize],
                        &initials,
                        13.0,
                    ),
                    SizedBox::width(12.0),
                    Expanded::new(
                        Column::new((
                            Row::new((
                                bold(message.author.clone(), 14.0, TEXT),
                                SizedBox::width(8.0),
                                plain(format!("{} min ago", message.number % 59 + 1), 13.0, MUTED),
                            )),
                            plain(message.body.clone(), 14.0, TEXT),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start),
                    ),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start),
            )
    }
}
