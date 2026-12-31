//! What a Material control costs to mount, and a checkbox and a button to hover and press, counted
//! rather than timed.
//!
//! The control-cost scenarios of `crates/flui-widgets/tests/perf.rs`
//! (`perf_raw_button_over_text`), for the controls of this catalog, measured
//! the same way by `flui_testing::control_cost::control_over_text`: each one
//! mounts `MOUNT_ROWS` controls over a `Text` and records, per control, what
//! it adds to the `Text` it holds. ADR-0322 sets the threshold a control on
//! the catalogs' interactive node stays within: 2 elements and 1 render node
//! for its behaviours, beside the elements of its own decoration.
//!
//! The allocations and bytes are held by `perf/baseline/<scenario>.toml`,
//! which only falls: a scenario fails when it costs more than its file says.
//! `FLUI_PERF_OUT=<dir>` writes each record to `<dir>/<scenario>.toml`
//! before asserting, and a lower record is copied into the baseline by hand.
//!
//! The plateau tests at the end hold the heap level: a Material application navigated and
//! dropped again and again leaves no more bytes live each time
//! (`flui_testing::heap::assert_rounds_plateau`).
//!
//! A target of its own, not a module of `tests/main.rs`: it pins the
//! process-global font system and installs the kit's counting global
//! allocator.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{
    AlertDialog, AppBar, Checkbox, Chip, ElevatedButton, FilterChip, InkWell,
    LinearProgressIndicator, ListTile, MaterialApp, NavigationBar, NavigationDestination, Radio,
    Scaffold, Switch, Tab, TabBar, TabController, TextButton, Theme, ThemeData, show_dialog,
};
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::Alignment;
use flui_sdk::scheduler::{AsyncDriver, TaskToken};
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{Signal, WriterSource};
use flui_sdk::widgets::IconData;
use flui_sdk::widgets::{
    Align, Column, Icon, MergeSemantics, PageHandle, Routable, Router, Row, Semantics, SizedBox,
    Text,
};
use flui_testing::FrameReport;
use flui_testing::control_cost::{
    ControlCost, control_alone_under, control_over_text, control_over_text_under,
};
use flui_testing::heap::{CountingAllocator, assert_rounds_plateau};
use flui_testing::perf::{Baselines, Cost, Held};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Every scenario that holds a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "checkbox_alone",
    "checkbox_hovered_and_pressed",
    "chip_over_text",
    "elevated_button_hovered_and_pressed",
    "elevated_button_over_text",
    "filter_chip_over_text",
    "ink_well_over_text",
    "linear_progress_alone",
    "list_tile_over_text",
    "navigation_bar_alone",
    "radio_alone",
    "switch_alone",
    "tab_bar_alone",
];

fn baselines() -> Baselines {
    Baselines::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/baseline"),
        SCENARIOS,
    )
}

/// `cost` held to this catalog's baseline file as `scenario`; the hold is
/// kept to the end of the test, so a bless waits for its assertions.
fn held_to_baseline(scenario: &str, cost: ControlCost) -> (ControlCost, Held) {
    let held = baselines().hold(scenario, &cost.counts());
    (cost, held)
}

/// The baseline directory holds a file for each scenario and no other.
#[test]
fn every_baseline_file_is_a_scenario() {
    baselines().assert_files_are_scenarios();
}

/// What an `InkWell` adds to the `Text` it holds: its behaviours on the
/// interactive node, and its ink, an idle `CustomPaint`.
#[test]
fn perf_ink_well_over_text() {
    let (cost, _baseline) = held_to_baseline(
        "ink_well_over_text",
        control_over_text(|row| {
            InkWell::new()
                .child(Text::new(format!("Row {row}")))
                .on_tap(|_ctx| {})
                .boxed()
        }),
    );
    // The well's element, its node's element and the ink's; the node's
    // render object and the ink's.
    assert!(cost.elements <= 3, "a well adds {} elements", cost.elements);
    assert!(
        cost.render_nodes <= 2,
        "a well adds {} render nodes",
        cost.render_nodes
    );
}

/// What an `ElevatedButton` adds to the `Text` it holds under a theme: the
/// `ButtonStyleButton` composition (size constraints, `Material`, the well,
/// padding, the label's alignment, its icon theme and text style), its button semantics on the well's node.
#[test]
fn perf_elevated_button_over_text() {
    let (cost, _baseline) = held_to_baseline(
        "elevated_button_over_text",
        control_over_text_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            |row| {
                ElevatedButton::new(Text::new(format!("Row {row}")))
                    .on_pressed(|_ctx| {})
                    .boxed()
            },
        ),
    );
    // The well's three and the composition's own (the button, its core,
    // its constraints, its `Material`, padding, alignment, icon theme and text style); one
    // semantics node, the well's, and no `Semantics` element of its own.
    assert!(
        cost.elements <= 13,
        "a button adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 6,
        "a button adds {} render nodes",
        cost.render_nodes
    );
}

/// What a toggle costs in place of an empty box, under a theme: its own
/// element, the well's three and its painter, less the box; its checked
/// state rides on the well's node, with no `Semantics` element of its own.
fn toggle_cost(scenario: &str, control: fn(usize) -> BoxedView) -> ControlCost {
    let (cost, _baseline) = held_to_baseline(
        scenario,
        control_alone_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            control,
        ),
    );
    assert!(
        cost.elements <= 4,
        "{scenario}: a toggle adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 2,
        "{scenario}: a toggle adds {} render nodes",
        cost.render_nodes
    );
    cost
}

#[test]
fn perf_checkbox_alone() {
    toggle_cost("checkbox_alone", |row| {
        Checkbox::new(row % 2 == 0)
            .on_changed(|_ctx, _value| {})
            .boxed()
    });
}

/// The work and the cost of a mouse that comes over `control`, presses it and leaves until it is at
/// rest, after a first visit that sets up its ink and its listeners.
fn visited(control: BoxedView) -> (FrameReport, Cost) {
    let inside = LogicalPoint::new(24.0, 24.0);
    let outside = LogicalPoint::new(90.0, 90.0);
    let visit = |t: &mut Tester<_>| {
        let mouse = Pointer::mouse(outside)
            .move_to(inside, Duration::from_millis(16))
            .down()
            .hold(Duration::from_millis(48))
            .up()
            .hold(Duration::from_millis(160))
            .move_to(outside, Duration::from_millis(16));
        t.perform(&Gesture::new().pointer(mouse).build());
        t.pump_for(Duration::from_secs(2));
    };
    let mut t = Tester::mount_unobserved(
        Theme::new(
            ThemeData::light(),
            Align::new(Alignment::TOP_LEFT).child(control),
        ),
        TestWindow::new(WindowSpec::new(96, 96)),
    );
    visit(&mut t);
    let measured = t.measure(visit);
    let work = measured
        .report()
        .expect("the window has a host at both ends")
        .clone();
    t.finish();
    (work, measured.cost())
}

/// `scenario`'s visit of the mouse to `control`, held to its file: every colour is read at paint
/// (ADR-0423), so it builds what a visit builds of a bare well, which attaches its ink and lets it
/// go at rest, and lays nothing out.
fn visit_cost(scenario: &str, control: BoxedView) {
    let (work, cost) = visited(control);
    let _baseline = baselines().hold_measured(scenario, &work.counters(), &cost);
    let well = InkWell::new()
        .on_tap(|_ctx| {})
        .child(SizedBox::new(48.0, 48.0));
    let (of_a_well, _) = visited(well.boxed());
    assert!(of_a_well.build.builds_run > 0, "the mouse reaches the well");
    assert_eq!(
        work.build.builds_run, of_a_well.build.builds_run,
        "{scenario}: only the well builds"
    );
    assert_eq!(
        work.pipeline.layout_passes, 0,
        "{scenario}: nothing is laid out"
    );
}

#[test]
fn perf_checkbox_hovered_and_pressed() {
    let checkbox = Checkbox::new(false).on_changed(|_ctx, _value| {});
    visit_cost("checkbox_hovered_and_pressed", checkbox.boxed());
}

#[test]
fn perf_elevated_button_hovered_and_pressed() {
    let button = ElevatedButton::new(Text::new("Save")).on_pressed(|_ctx| {});
    visit_cost("elevated_button_hovered_and_pressed", button.boxed());
}

#[test]
fn perf_switch_alone() {
    toggle_cost("switch_alone", |row| {
        Switch::new(row % 2 == 0)
            .on_changed(|_ctx, _value| {})
            .boxed()
    });
}

#[test]
fn perf_radio_alone() {
    toggle_cost("radio_alone", |row| {
        Radio::new(row % 3, Some(0))
            .on_changed(|_ctx, _value| {})
            .boxed()
    });
}

/// What a determinate `LinearProgressIndicator` costs in place of an empty
/// box, under a theme: its state, its `Semantics` and its `CustomPaint`, and
/// no animation, since its controller, curves and bar tracks are made only
/// once it turns indeterminate. Its file holds the allocations and bytes.
#[test]
fn perf_linear_progress_alone() {
    let (cost, _baseline) = held_to_baseline(
        "linear_progress_alone",
        control_alone_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            |row| {
                LinearProgressIndicator::new()
                    .value(Some((row % 10) as f64 / 10.0))
                    .boxed()
            },
        ),
    );
    // The indicator's own element, its `Semantics` and its `CustomPaint`,
    // less the box's one.
    assert!(
        cost.elements <= 2,
        "an indicator adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 1,
        "an indicator adds {} render nodes",
        cost.render_nodes
    );
}

/// What a pressable `Chip` adds to the `Text` it labels, under a theme: its
/// composition (the chip, its border painter, `Material`, the well, padding,
/// constraints, opacity, and the label's row and its flexible slot), its description on the well's
/// node with no `Semantics` element of its own.
#[test]
fn perf_chip_over_text() {
    let (cost, _baseline) = held_to_baseline(
        "chip_over_text",
        control_over_text_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            |row| {
                Chip::new(Text::new(format!("Row {row}")))
                    .on_pressed(|_ctx| {})
                    .boxed()
            },
        ),
    );
    // Of the elements, the `Flexible` keeps a long label inside the chip and the
    // `DefaultTextLimits` keeps it on one line.
    assert!(
        cost.elements <= 16,
        "a chip adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 9,
        "a chip adds {} render nodes",
        cost.render_nodes
    );
}

/// What a `FilterChip` adds to the `Text` it labels, under a theme, its
/// selection on the well's node as the button's toggled state.
#[test]
fn perf_filter_chip_over_text() {
    let (cost, _baseline) = held_to_baseline(
        "filter_chip_over_text",
        control_over_text_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            |row| {
                FilterChip::new(Text::new(format!("Row {row}")))
                    .selected(row % 2 == 0)
                    .on_selected(|_ctx, _selected| {})
                    .boxed()
            },
        ),
    );
    // A chip's composition and the slot of its checkmark.
    assert!(
        cost.elements <= 17,
        "a filter chip adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 10,
        "a filter chip adds {} render nodes",
        cost.render_nodes
    );
}

/// What a `TabBar` of two text tabs costs in place of an empty box, under a
/// theme: the bar's composition and indicator, and per tab its well, whose
/// node carries the tab's role, selection and merged label, with no
/// `Semantics` or `MergeSemantics` element of the tab's own.
#[test]
fn perf_tab_bar_alone() {
    let (cost, _baseline) = held_to_baseline(
        "tab_bar_alone",
        control_alone_under(
            |column| Theme::new(ThemeData::light(), column).boxed(),
            |_row| {
                TabBar::secondary(vec![Tab::text("One"), Tab::text("Two")])
                    .controller(TabController::new(2, 0))
                    .boxed()
            },
        ),
    );
    // 45 elements and 28 render nodes while each tab had a `MergeSemantics`
    // and a `Semantics` of its own.
    assert!(
        cost.elements <= 41,
        "a tab bar adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 24,
        "a tab bar adds {} render nodes",
        cost.render_nodes
    );
}

/// What a `NavigationBar` of two destinations costs in place of an empty
/// box, under a theme and a `MediaQuery`: the bar's composition and per
/// destination its well, whose node carries the destination's role,
/// selection and merged label.
#[test]
fn perf_navigation_bar_alone() {
    let (cost, _baseline) = held_to_baseline(
        "navigation_bar_alone",
        control_alone_under(
            |column| {
                Theme::new(
                    ThemeData::light(),
                    MediaQuery::new(MediaQueryData::default(), column),
                )
                .boxed()
            },
            |_row| {
                NavigationBar::new(vec![
                    NavigationDestination::new(Icon::new(IconData::new(0xE88A)), "Home"),
                    NavigationDestination::new(Icon::new(IconData::new(0xE7FD)), "Profile"),
                ])
                .boxed()
            },
        ),
    );
    // 55 elements and 30 render nodes while each destination had a
    // `MergeSemantics` and a `Semantics` of its own.
    assert!(
        cost.elements <= 51,
        "a navigation bar adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 26,
        "a navigation bar adds {} render nodes",
        cost.render_nodes
    );
}

/// What a `ListTile` adds to the `Text` it titles, under a theme and a media
/// query: its constraints, surface, safe area, icon theme and row, and its
/// well, whose node carries the tile's description and switch, with no
/// `Semantics` element of the tile's own.
#[test]
fn perf_list_tile_over_text() {
    let (cost, _baseline) = held_to_baseline(
        "list_tile_over_text",
        control_over_text_under(
            |column| {
                Theme::new(
                    ThemeData::light(),
                    MediaQuery::new(MediaQueryData::default(), column),
                )
                .boxed()
            },
            |row| {
                ListTile::new()
                    .title(Text::new(format!("Row {row}")))
                    .on_tap(|_ctx| {})
                    .boxed()
            },
        ),
    );
    // 18 elements and 9 render nodes while the tile wrapped its content in a
    // `Semantics` of its own.
    assert!(
        cost.elements <= 17,
        "a list tile adds {} elements",
        cost.elements
    );
    assert!(
        cost.render_nodes <= 8,
        "a list tile adds {} render nodes",
        cost.render_nodes
    );
}

/// The routes of the application a plateau round drives.
#[derive(Routable, Clone, Debug, PartialEq)]
enum Mail {
    #[route("/")]
    Inbox,
    #[route("/message/:id", returns = bool)]
    Message { id: u32 },
}

/// The inbox opens a message and shows what the message page answered.
#[derive(Clone, StatefulView)]
struct Inbox;

struct InboxState {
    answer: Signal<String>,
    writer: WriterSource,
    driver: Option<AsyncDriver>,
    /// The task awaiting the open message's result; dropping it cancels it.
    waiting: Rc<RefCell<Option<TaskToken>>>,
}

impl StatefulView for Inbox {
    type State = InboxState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        InboxState {
            answer: ctx.signal("Open the message".to_owned()),
            writer: ctx.writer_source(),
            driver: ctx.async_driver(),
            waiting: Rc::default(),
        }
    }
}

impl ViewState<Inbox> for InboxState {
    fn build(&self, _view: &Inbox, ctx: &dyn BuildContext) -> impl IntoView {
        let router = Router::<Mail>::of(ctx).expect("the inbox is a page of the Router");
        let (answer, writer, driver) = (self.answer, self.writer.clone(), self.driver.clone());
        let waiting = Rc::clone(&self.waiting);
        let open = move |_ctx: &mut EventContext<'_>| {
            let (Ok(result), Some(driver)) = (
                router.push_for_result::<bool>(Mail::Message { id: 1 }),
                &driver,
            ) else {
                return;
            };
            let writer = writer.clone();
            let task = driver.spawn_local(Box::pin(async move {
                let text = match result.await {
                    Some(true) => "Archived",
                    _ => "Kept",
                };
                let _ = writer.write(|ctx| answer.set(ctx, text.to_owned()));
            }));
            *waiting.borrow_mut() = Some(task);
        };
        Scaffold::new()
            .app_bar(AppBar::new().title(Text::new("Inbox")))
            .body(Column::new((
                Text::new(answer.get(ctx)),
                TextButton::new(Text::new("Open message 1")).on_pressed(open),
                Semantics::new()
                    .label("Starred")
                    .child(Checkbox::new(false)),
                MergeSemantics::new()
                    .child(Row::new((Text::new("Notifications"), Switch::new(true)))),
            )))
    }
}

/// A message: archiving it asks first, in a dialog, then pops the page with `true`.
#[derive(Clone, StatelessView)]
struct Message {
    id: u32,
}

impl StatelessView for Message {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let page = PageHandle::of(ctx).expect("a message is a page of the Router");
        let ask = move |_ctx: &mut EventContext<'_>| {
            let message = page.clone();
            let _dialog = show_dialog::<(), _, _>(&page, move |ctx| {
                let dialog = PageHandle::of(ctx).expect("the dialog is a route");
                let archive = message.clone();
                AlertDialog::new()
                    .title(Text::new("Archive this message?"))
                    .actions(vec![
                        TextButton::new(Text::new("Archive it"))
                            .on_pressed(move |_ctx| {
                                let _ = dialog.pop();
                                let _ = archive.pop_with(true);
                            })
                            .boxed(),
                    ])
            });
        };
        Scaffold::new()
            .app_bar(AppBar::new().title(Text::new(format!("Message {}", self.id))))
            .body(ElevatedButton::new(Text::new("Archive")).on_pressed(ask))
    }
}

/// Why a round that ends with work in flight ends without the tester's checks: their settle
/// would run that work to its end before the unmount the round exists to reach.
const IN_FLIGHT: &str = "the round unmounts the application with its work in flight";

/// The mail application, mounted for one round.
fn mail() -> Tester {
    let router = Router::new(Mail::Inbox, |route: &Mail, _ctx| match route {
        Mail::Inbox => Inbox.boxed(),
        Mail::Message { id } => Message { id: *id }.boxed(),
    });
    Tester::mount(MaterialApp::router(router))
}

/// A page pushed for a result, a dialog over it, both popped, the awaiting task writing the
/// answer back: everything the round started has ended when the application is unmounted.
fn round_navigated_and_settled() {
    let mut tester = mail();
    tester.tap(&find::button("Open message 1"));
    tester.expect(&find::text("Message 1"), exists());
    tester.tap(&find::button("Archive"));
    tester.expect(&find::button("Archive it"), exists());
    tester.tap(&find::button("Archive it"));
    tester.expect(&find::text("Archived"), exists());
    tester.settle();
    tester.finish();
}

/// Unmounted in the middle of the push: the route's transition is running on the host's
/// frames, the ink of the press is spreading and the inbox's task has begun to await the
/// page's result. The page going out and the page coming in are both on screen only while
/// the transition runs, which is what the round waits for before it unmounts them.
fn round_dropped_with_a_page_coming_in() {
    let mut tester = mail();
    tester.tap(&find::button("Open message 1"));
    let mut frames = 0;
    while (
        tester.find_all(&find::text("Inbox").all()).len(),
        tester.find_all(&find::text("Message 1").all()).len(),
    ) != (1, 1)
    {
        assert!(
            frames < 30,
            "a push shows the page going out and the page coming in together while it runs"
        );
        tester.pump();
        frames += 1;
    }
    tester.finish_unchecked(IN_FLIGHT);
}

/// Unmounted with the page open and settled, its result still awaited: the inbox's state
/// cancels its task as it goes, and the navigator's teardown completes the result with
/// nothing.
fn round_dropped_with_a_result_awaited() {
    let mut tester = mail();
    tester.tap(&find::button("Open message 1"));
    tester.expect(&find::text("Message 1"), exists());
    tester.settle();
    tester.finish_unchecked(IN_FLIGHT);
}

/// Unmounted with the dialog open over the page: a popup route, its barrier and its own
/// unanswered result on top of the awaited one.
fn round_dropped_with_a_dialog_open() {
    let mut tester = mail();
    tester.tap(&find::button("Open message 1"));
    tester.expect(&find::text("Message 1"), exists());
    tester.tap(&find::button("Archive"));
    tester.expect(&find::button("Archive it"), exists());
    tester.finish_unchecked(IN_FLIGHT);
}

/// A Material application with a Router, navigated and dropped again and again. Routes,
/// overlays, transitions, ink and the async driver each hold `Rc`s to the others; a cycle
/// among them would leave a page behind every round
/// (`flui_testing::heap::assert_rounds_plateau`). Three of the rounds end with work in flight
/// ([`IN_FLIGHT`]): the tester unmounts the application with that work running, then closes
/// its window and retires its runtime, which is where an owner's teardown has to let go of
/// what it accepted; the push's transition is an `AnimationController` on the presentation's
/// vsync.
#[test]
fn a_material_app_navigated_and_dropped_again_and_again_holds_no_more_heap() {
    let rounds: [(&str, fn()); 4] = [
        ("navigated and settled", round_navigated_and_settled),
        (
            "dropped with a page coming in",
            round_dropped_with_a_page_coming_in,
        ),
        (
            "dropped with a result awaited",
            round_dropped_with_a_result_awaited,
        ),
        (
            "dropped with a dialog open",
            round_dropped_with_a_dialog_open,
        ),
    ];
    for (name, round) in rounds {
        eprintln!("round: {name}");
        assert_rounds_plateau(round);
    }
}
