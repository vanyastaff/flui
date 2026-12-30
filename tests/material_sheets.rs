//! The look of the Material catalog: a sheet for each family of controls, in the light and the
//! dark theme, held pixel for pixel (ADR-0400 §6).
//!
//! A sheet shows a family's variants beside their disabled, selected and failed forms, and holds
//! a pointer over one control and the keyboard's focus on another, so a change of a colour, a
//! size, a shape or a state layer moves its picture. What a control does is held by the suites of
//! `flui-material`.
//!
//! `FLUI_SHEETS=<dir>` also writes each sheet there as a PNG, whatever the adapter.

use std::path::Path;
use std::time::Duration;

use flui::geometry::DevicePixelRatio;
use flui::material::{
    AlertDialog, AppBar, Card, Checkbox, Chip, CircularProgressIndicator,
    CircularWavyProgressIndicator, DataCell, DataColumn, DataRow, DataTable, Divider, Drawer,
    ElevatedButton, FilledButton, FilterChip, FloatingActionButton, IconButton, InputDecoration,
    LinearProgressIndicator, LinearWavyProgressIndicator, ListTile, MaterialApp, NavigationBar,
    NavigationDestination, OutlinedButton, Radio, Scaffold, ScaffoldMessengerScope, ScaffoldScope,
    SnackBar, SnackBarAction, Switch, Tab, TabBar, TabController, TextButton, TextField, ThemeData,
    ThemeMode, show_dialog,
};
use flui::prelude::*;
use flui::testing::golden;
use flui::testing::scenario::{Find, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui::view::BoxedView;

/// How long a sheet runs before its frame is held: longer than any transition of the catalog, and
/// the instant a repeating motion is held at.
const HELD_AT: Duration = Duration::from_millis(1_500);

/// Holds `screen` in a window of `size` as the goldens `material_<name>_light` and
/// `material_<name>_dark`, after `hands` did to it what the sheet shows.
#[track_caller]
fn hold(name: &str, size: (u32, u32), screen: fn() -> BoxedView, hands: fn(&mut Tester)) {
    let goldens = golden::goldens!();
    let two = DevicePixelRatio::try_new(2.0).expect("2 is a device pixel ratio");
    for (mode, theme) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        let name = format!("material_{name}_{theme}");
        let app = MaterialApp::new(screen())
            .theme(ThemeData::light())
            .dark_theme(ThemeData::dark())
            .theme_mode(mode);
        let window = TestWindow::new(WindowSpec::new(size.0, size.1).scale(two));
        let mut t = Tester::mount_in(app, window);
        hands(&mut t);
        let mut held = t.freeze_at(HELD_AT);
        if let (Some(dir), Some(renderer)) = (std::env::var_os("FLUI_SHEETS"), goldens.renderer()) {
            held.screenshot(renderer)
                .save_png(Path::new(&dir).join(format!("{name}.png")))
                .expect("the sheet is written");
        }
        held.golden(&goldens, &name);
    }
}

/// An icon of the Material face.
fn icon(code_point: u32) -> Icon {
    Icon::new(IconData::new(code_point).with_font_family("Material Icons"))
}

const ADD: u32 = 0xE145;
const FAVORITE: u32 = 0xE87D;
const FAVORITE_BORDER: u32 = 0xE87E;
const HOME: u32 = 0xE88A;
const MENU: u32 = 0xE5D2;
const PERSON: u32 = 0xE7FD;
const SEARCH: u32 = 0xE8B6;
const SETTINGS: u32 = 0xE8B8;

/// `rows` one under another on a scaffold's surface.
fn page(rows: Vec<BoxedView>) -> BoxedView {
    Scaffold::new()
        .body(
            Padding::all(16.0).child(
                Column::new(rows)
                    .spacing(16.0)
                    .main_axis_size(MainAxisSize::Min)
                    .cross_axis_alignment(CrossAxisAlignment::Start),
            ),
        )
        .boxed()
}

/// `controls` side by side.
fn row(controls: Vec<BoxedView>) -> BoxedView {
    Row::new(controls)
        .spacing(12.0)
        .main_axis_size(MainAxisSize::Min)
        .boxed()
}

/// Rests a mouse over the control `find` finds.
fn hover(t: &mut Tester, find: &Find) {
    let at = t.rect(find).center();
    HeldPointer::mouse().move_to(t, at);
}

fn buttons() -> BoxedView {
    page(vec![
        row(vec![
            ElevatedButton::new(Text::new("Elevated"))
                .on_pressed(|_ctx| {})
                .boxed(),
            ElevatedButton::new(Text::new("Disabled")).boxed(),
        ]),
        row(vec![
            FilledButton::new(Text::new("Filled"))
                .on_pressed(|_ctx| {})
                .boxed(),
            FilledButton::new(Text::new("Hovered"))
                .on_pressed(|_ctx| {})
                .boxed(),
            FilledButton::new(Text::new("Disabled")).boxed(),
        ]),
        row(vec![
            FilledButton::tonal(Text::new("Tonal"))
                .on_pressed(|_ctx| {})
                .boxed(),
            FilledButton::tonal(Text::new("Disabled")).boxed(),
        ]),
        row(vec![
            OutlinedButton::new(Text::new("Outlined"))
                .on_pressed(|_ctx| {})
                .boxed(),
            OutlinedButton::new(Text::new("Focused"))
                .on_pressed(|_ctx| {})
                .boxed(),
            OutlinedButton::new(Text::new("Disabled")).boxed(),
        ]),
        row(vec![
            TextButton::new(Text::new("Text"))
                .on_pressed(|_ctx| {})
                .boxed(),
            TextButton::new(Text::new("Disabled")).boxed(),
        ]),
    ])
}

fn icon_buttons() -> BoxedView {
    page(vec![
        row(vec![
            IconButton::new(icon(SETTINGS))
                .on_pressed(|_ctx| {})
                .boxed(),
            IconButton::new(icon(SEARCH))
                .on_pressed(|_ctx| {})
                .identifier("hovered")
                .boxed(),
            IconButton::new(icon(FAVORITE_BORDER))
                .selected_icon(icon(FAVORITE))
                .selected(true)
                .on_pressed(|_ctx| {})
                .boxed(),
            IconButton::new(icon(SETTINGS)).boxed(),
        ]),
        row(vec![
            FloatingActionButton::new()
                .child(icon(ADD))
                .on_pressed(|_ctx| {})
                .boxed(),
            FloatingActionButton::new().child(icon(ADD)).boxed(),
        ]),
    ])
}

fn selection_controls() -> BoxedView {
    let checkbox = |value| Checkbox::tristate(value).on_changed(|_ctx, _| {});
    let radio = |value: u8| Radio::new(value, Some(1)).on_changed(|_ctx, _| {});
    page(vec![
        row(vec![
            checkbox(Some(true)).boxed(),
            checkbox(None).boxed(),
            checkbox(Some(false)).identifier("hovered").boxed(),
            checkbox(Some(true)).is_error(true).boxed(),
            checkbox(Some(false)).is_error(true).boxed(),
        ]),
        row(vec![
            Checkbox::new(true).boxed(),
            Checkbox::tristate(None).boxed(),
            Checkbox::new(false).boxed(),
        ]),
        row(vec![
            radio(1).boxed(),
            radio(2).boxed(),
            Radio::new(1, Some(1)).boxed(),
            Radio::new(2, Some(1)).boxed(),
        ]),
        row(vec![
            Switch::new(true).on_changed(|_ctx, _| {}).boxed(),
            Switch::new(false).on_changed(|_ctx, _| {}).boxed(),
            Switch::new(true).boxed(),
            Switch::new(false).boxed(),
        ]),
    ])
}

fn chips() -> BoxedView {
    let filter = |label: &'static str| FilterChip::new(Text::new(label));
    page(vec![
        row(vec![
            Chip::new(Text::new("Plain")).boxed(),
            Chip::new(Text::new("Assist"))
                .avatar(icon(PERSON))
                .on_pressed(|_ctx| {})
                .boxed(),
            Chip::new(Text::new("Input")).on_deleted(|_ctx| {}).boxed(),
        ]),
        row(vec![
            Chip::new(Text::new("Disabled"))
                .avatar(icon(PERSON))
                .on_deleted(|_ctx| {})
                .enabled(false)
                .boxed(),
            Chip::new(Text::new("Hovered"))
                .on_pressed(|_ctx| {})
                .boxed(),
        ]),
        row(vec![
            filter("Off").on_selected(|_ctx, _| {}).boxed(),
            filter("On")
                .selected(true)
                .on_selected(|_ctx, _| {})
                .boxed(),
            filter("Avatar")
                .avatar(icon(PERSON))
                .selected(true)
                .on_selected(|_ctx, _| {})
                .boxed(),
        ]),
        row(vec![
            filter("Disabled").boxed(),
            filter("Disabled, on").selected(true).boxed(),
        ]),
    ])
}

fn cards_and_lists() -> BoxedView {
    let tile = || {
        ListTile::new()
            .leading(icon(PERSON))
            .title(Text::new("Ada Lovelace"))
            .trailing(icon(SETTINGS))
    };
    page(vec![
        Card::new()
            .child(
                Column::new(vec![
                    ListTile::new().title(Text::new("One line")).boxed(),
                    Divider::new().boxed(),
                    tile().subtitle(Text::new("Hovered")).on_tap(|_ctx| {}).boxed(),
                    tile().subtitle(Text::new("Selected")).selected(true).boxed(),
                    tile().subtitle(Text::new("Disabled")).enabled(false).boxed(),
                    Divider::new().indent(16.0).end_indent(16.0).boxed(),
                    ListTile::new()
                        .leading(icon(HOME))
                        .title(Text::new("Three lines"))
                        .subtitle(Text::new("A subtitle long enough to take the second line and the third one of the tile"))
                        .is_three_line(true)
                        .boxed(),
                    ListTile::new().title(Text::new("Dense")).dense(true).boxed(),
                ])
                .main_axis_size(MainAxisSize::Min),
            )
            .boxed(),
    ])
}

/// A field that holds `text` under `decoration`.
fn field(text: &str, decoration: InputDecoration) -> TextField {
    TextField::new(TextEditingController::with_text(text)).decoration(decoration)
}

fn text_fields() -> BoxedView {
    let labelled = |label: &str| InputDecoration {
        label_text: Some(label.to_owned()),
        filled: true,
        ..InputDecoration::default()
    };
    page(vec![
        field("", labelled("Empty")).boxed(),
        field(
            "Ada Lovelace",
            InputDecoration {
                helper_text: Some("As in your passport".to_owned()),
                ..labelled("Name")
            },
        )
        .boxed(),
        field(
            "",
            InputDecoration {
                hint_text: Some("name@example.com".to_owned()),
                ..labelled("Focused")
            },
        )
        .identifier("focused")
        .boxed(),
        field(
            "ada@",
            InputDecoration {
                error_text: Some("No such address".to_owned()),
                ..labelled("Mail")
            },
        )
        .boxed(),
        field("secret", labelled("Password"))
            .obscure_text(true)
            .boxed(),
        field("Not to be changed", labelled("Disabled"))
            .enabled(false)
            .boxed(),
        field(
            "Not filled",
            InputDecoration {
                filled: false,
                ..labelled("Plain")
            },
        )
        .boxed(),
    ])
}

fn progress() -> BoxedView {
    let at = [0.0, 0.05, 0.6, 1.0];
    page(vec![
        Column::new(
            at.map(|done| {
                LinearProgressIndicator::new()
                    .value(Some(done))
                    .label("Linear")
                    .boxed()
            })
            .to_vec(),
        )
        .spacing(12.0)
        .main_axis_size(MainAxisSize::Min)
        .boxed(),
        LinearProgressIndicator::new().label("Linear").boxed(),
        Column::new(
            at.map(|done| {
                LinearWavyProgressIndicator::new()
                    .value(Some(done))
                    .label("Wavy")
                    .boxed()
            })
            .to_vec(),
        )
        .spacing(12.0)
        .main_axis_size(MainAxisSize::Min)
        .boxed(),
        row(vec![
            CircularProgressIndicator::new()
                .value(Some(0.6))
                .label("Ring")
                .boxed(),
            CircularProgressIndicator::new().label("Ring").boxed(),
            CircularWavyProgressIndicator::new()
                .value(Some(0.6))
                .label("Wavy")
                .boxed(),
            CircularWavyProgressIndicator::new().label("Wavy").boxed(),
        ]),
    ])
}

fn navigation() -> BoxedView {
    Scaffold::new()
        .app_bar(
            AppBar::new()
                .leading(IconButton::new(icon(MENU)).on_pressed(|_ctx| {}))
                .title(Text::new("Navigation"))
                .actions(vec![
                    IconButton::new(icon(SEARCH)).on_pressed(|_ctx| {}).boxed(),
                ])
                .bottom(
                    TabBar::secondary(vec![
                        Tab::text("First"),
                        Tab::text("Second"),
                        Tab::text("Icon").icon(icon(FAVORITE)),
                    ])
                    .controller(TabController::new(3, 1)),
                ),
        )
        .body(Center::new().child(Text::new("Body")))
        .floating_action_button(
            FloatingActionButton::new()
                .child(icon(ADD))
                .on_pressed(|_ctx| {}),
        )
        .bottom_navigation_bar(
            NavigationBar::new(vec![
                NavigationDestination::new(icon(HOME), "Home"),
                NavigationDestination::new(icon(FAVORITE_BORDER), "Saved")
                    .selected_icon(icon(FAVORITE)),
                NavigationDestination::new(icon(PERSON), "Disabled").enabled(false),
            ])
            .selected_index(1)
            .on_destination_selected(|_ctx, _| {}),
        )
        .boxed()
}

fn data_table() -> BoxedView {
    let cells = |order: &'static str, customer: &'static str, total: &'static str| {
        DataRow::new(vec![
            DataCell::new(Text::new(order)),
            DataCell::new(Text::new(customer)),
            DataCell::new(Text::new(total)),
        ])
        .on_select_changed(|_ctx, _| {})
    };
    page(vec![
        DataTable::new(
            vec![
                DataColumn::new(Text::new("Order")),
                DataColumn::new(Text::new("Customer")),
                DataColumn::new(Text::new("Total")).numeric(true),
            ],
            vec![
                cells("No. 1001", "Ada Lovelace", "12.00"),
                cells("No. 1002", "Grace Hopper", "7.50").selected(true),
                cells("No. 1003", "Katherine Johnson", "118.00"),
            ],
        )
        .on_select_all(|_ctx, _| {})
        .boxed(),
    ])
}

/// A page with a drawer whose one button, "Open", opens `opened` over it.
fn page_that_opens(opened: Opened) -> BoxedView {
    Scaffold::new()
        .drawer(Drawer::new().child(Column::new(vec![
            ListTile::new().leading(icon(HOME)).title(Text::new("Home")).selected(true).boxed(),
            ListTile::new().leading(icon(PERSON)).title(Text::new("Profile")).boxed(),
        ])))
        .app_bar(AppBar::new().title(Text::new("Under it")))
        .body(Center::new().child(OpenButton { opened }))
        .boxed()
}

/// What [`OpenButton`] opens.
#[derive(Clone, Copy)]
enum Opened {
    Dialog,
    Drawer,
    SnackBar,
}

/// The button of [`page_that_opens`]: a view of its own, below the scaffold it asks.
#[derive(Clone, StatelessView)]
struct OpenButton {
    opened: Opened,
}

impl StatelessView for OpenButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("BUG: the sheet is a page of its application");
        let messenger = ScaffoldMessengerScope::of(ctx);
        let drawer = ScaffoldScope::of(ctx);
        let opened = self.opened;
        FilledButton::new(Text::new("Open")).on_pressed(move |_ctx| match opened {
            Opened::Dialog => drop(show_dialog::<(), _, _>(&page, |_ctx| delete_the_draft())),
            Opened::Drawer => drawer.open_drawer(),
            Opened::SnackBar => drop(
                messenger.show_snack_bar(
                    SnackBar::new(Text::new("The draft is deleted"))
                        .action(SnackBarAction::new("Undo", |_ctx| {})),
                ),
            ),
        })
    }
}

fn delete_the_draft() -> AlertDialog {
    let action = |label: &'static str| TextButton::new(Text::new(label)).on_pressed(|_ctx| {});
    AlertDialog::new()
        .title(Text::new("Delete the draft?"))
        .content(Text::new("It cannot be brought back."))
        .actions(vec![action("Keep").boxed(), action("Delete").boxed()])
}

/// Taps the button of [`page_that_opens`].
fn open(t: &mut Tester) {
    t.tap(&find::button("Open"));
}

#[test]
fn the_buttons() {
    hold("buttons", (380, 290), buttons, |t| {
        hover(t, &find::button("Hovered"));
        t.press_keys(&["Tab"; 6]);
    });
}

#[test]
fn the_icon_buttons() {
    hold("icon_buttons", (240, 150), icon_buttons, |t| {
        hover(t, &find::id("hovered"));
    });
}

#[test]
fn the_selection_controls() {
    hold("selection_controls", (320, 280), selection_controls, |t| {
        hover(t, &find::id("hovered"));
    });
}

#[test]
fn the_chips() {
    hold("chips", (320, 230), chips, |t| {
        hover(t, &find::button("Hovered"));
    });
}

#[test]
fn the_cards_and_lists() {
    hold("cards_and_lists", (400, 480), cards_and_lists, |t| {
        hover(t, &find::button("Ada Lovelace Hovered"));
    });
}

#[test]
fn the_text_fields() {
    hold("text_fields", (360, 560), text_fields, |t| {
        t.tap(&find::id("focused"));
    });
}

#[test]
fn the_progress_indicators() {
    hold("progress", (280, 260), progress, |_| {});
}

#[test]
fn the_navigation() {
    hold("navigation", (360, 480), navigation, |_| {});
}

#[test]
fn the_data_table() {
    hold("data_table", (460, 240), data_table, |_| {});
}

#[test]
fn an_open_dialog() {
    hold(
        "dialog",
        (360, 320),
        || page_that_opens(Opened::Dialog),
        open,
    );
}

#[test]
fn an_open_drawer() {
    hold(
        "drawer",
        (360, 320),
        || page_that_opens(Opened::Drawer),
        open,
    );
}

#[test]
fn a_shown_snack_bar() {
    hold(
        "snack_bar",
        (360, 320),
        || page_that_opens(Opened::SnackBar),
        open,
    );
}

/// A held frame draws an animation of the raster side where it is at that instant, not at rest: a
/// running indicator moves from one held frame to a later one.
///
/// Red-check:
/// ```diff
/// /crates/flui-testing/src/scenario/golden.rs
/// -        let at = host.shown_at().unwrap_or(TrackTime::REST);
/// +        let at = TrackTime::REST;
/// ```
#[test]
fn a_held_frame_shows_a_running_indicator_where_it_is() {
    let goldens = golden::goldens!();
    let Some(renderer) = goldens.renderer() else {
        eprintln!("skipping: no usable GPU");
        return;
    };
    let app = MaterialApp::new(Center::new().child(CircularProgressIndicator::new()));
    let mut t = Tester::mount_in(app, TestWindow::new(WindowSpec::new(80, 80)));
    let first = t.freeze_at(HELD_AT).screenshot(renderer);
    let again = t.freeze_at(Duration::ZERO).screenshot(renderer);
    assert!(first == again, "one instant, one picture");
    let later = t.freeze_at(Duration::from_millis(200)).screenshot(renderer);
    assert!(first != later, "the ring has turned");
}
