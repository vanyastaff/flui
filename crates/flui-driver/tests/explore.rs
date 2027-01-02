//! `Explore`: what a run nobody wrote finds in an app with one planted defect, and in the same app
//! without it.

use crate::hold::hold_for;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use flui_driver::explore::{
    Act, Exploration, Explore, FoundDefect, Gesture, Mix, Progress, Step, Violation,
};
use flui_driver::protocol::audit::AuditRule;
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::input::Direction;
use flui_driver::protocol::log::LogEntryKind;
use flui_driver::protocol::tree::Tree;
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, Error, Interrupt, Launch, Locator, Window};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, StatelessView, ViewState, WindowHandle};
use flui_widgets::prelude::{HitTestBehavior, SemanticsRole};
use flui_widgets::{
    AnimatedSize, Column, GestureDetector, Listener, MotionBuilder, Positioned, RawButton,
    RawTextField, Semantics, SingleChildScrollView, SizedBox, Stack, Text, TextEditingController,
};

/// No act at all.
const NOTHING: Mix = Mix {
    tap: 0,
    double_tap: 0,
    long_press: 0,
    swipe: 0,
    drag: 0,
    type_text: 0,
    press: 0,
    command: 0,
};

/// What is wrong with a [`Shop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Defect {
    Nothing,
    /// Emptying a basket of three panics: five steps from the start.
    EmptyingThree,
    /// The search cuts its text at the first byte.
    CutsText,
    /// The help is drawn and named as a button, and takes no pointer.
    HelpOutOfReach,
    /// The basket of three and the help, both.
    Two,
    /// The help has no name while the settings are the advanced ones, two steps from the start.
    HelpUnnamed,
    /// A button of the first page has no size once the settings are the advanced ones, which nothing in the tree of
    /// that page tells.
    Shrinks,
    /// It panics as its window closes.
    WillNotGo,
    /// The first page panics as it is built.
    AtOnce,
}

/// Three pages behind a first one: a basket, a search and the settings, and a button that quits.
#[derive(Clone, StatefulView)]
struct Shop {
    defect: Defect,
    /// How often it was asked to quit.
    quits: Arc<AtomicU32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    Basket,
    Search,
    Settings,
}

struct ShopState {
    page: Signal<Page>,
    will_not_go: bool,
    count: Signal<u32>,
    advanced: Signal<bool>,
    text: TextEditingController,
    window: Option<WindowHandle>,
}

impl StatefulView for Shop {
    type State = ShopState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShopState {
            page: ctx.signal(Page::Home),
            will_not_go: self.defect == Defect::WillNotGo,
            count: ctx.signal(0),
            advanced: ctx.signal(false),
            text: TextEditingController::new(),
            window: ctx.window(),
        }
    }
}

/// A button to `page`, named for it.
fn leads(page: Signal<Page>, name: &'static str, to: Page) -> RawButton {
    RawButton::new(Text::new(name))
        .identifier(name)
        .on_pressed(move |ctx| page.set(ctx, to))
}

impl ViewState<Shop> for ShopState {
    fn build(&self, view: &Shop, ctx: &dyn BuildContext) -> impl IntoView {
        let defect = view.defect;
        let (page, count, advanced) = (self.page, self.count, self.advanced);
        match page.get(ctx) {
            Page::Home => {
                assert!(defect != Defect::AtOnce, "the shop is closed");
                let window = self.window.clone();
                let quits = Arc::clone(&view.quits);
                Column::new((
                    leads(page, "basket", Page::Basket),
                    leads(page, "search", Page::Search),
                    leads(page, "settings", Page::Settings),
                    if defect == Defect::Shrinks {
                        let side = if advanced.get(ctx) { 0.0 } else { 40.0 };
                        RawButton::new(SizedBox::new(side, side))
                            .identifier("dot")
                            .on_pressed(|_| ())
                            .boxed()
                    } else {
                        SizedBox::shrink().boxed()
                    },
                    RawButton::new(Text::new("Quit"))
                        .identifier("quit")
                        .on_pressed(move |_| {
                            quits.fetch_add(1, Ordering::Relaxed);
                            if let Some(window) = &window {
                                let _ = window.request_close();
                            }
                        }),
                ))
                .boxed()
            }
            Page::Basket => {
                let held = count.get(ctx);
                Column::new((
                    Semantics::new()
                        .identifier("held")
                        .label(format!("{held} in the basket")),
                    RawButton::new(Text::new("More"))
                        .identifier("more")
                        .on_pressed(move |ctx| count.update(ctx, |held| *held += 1)),
                    RawButton::new(Text::new("Empty"))
                        .identifier("empty")
                        .on_pressed(move |ctx| {
                            assert!(
                                !matches!(defect, Defect::EmptyingThree | Defect::Two) || held != 3,
                                "three cannot leave at once"
                            );
                            count.set(ctx, 0)
                        }),
                    leads(page, "home", Page::Home),
                ))
                .boxed()
            }
            Page::Search => Column::new((
                RawTextField::new(self.text.clone())
                    .identifier("query")
                    .on_changed(move |_, text: &str| {
                        if defect == Defect::CutsText && !text.is_empty() {
                            let _ = text[..1].to_owned();
                        }
                    }),
                leads(page, "home", Page::Home),
            ))
            .boxed(),
            Page::Settings => {
                let on = advanced.get(ctx);
                let help = Semantics::new().identifier("help");
                let help = if on && defect == Defect::HelpUnnamed {
                    help.on_click(|_| ())
                } else {
                    help.label("Help")
                };
                let help = help.role(SemanticsRole::Button);
                let drawn = SizedBox::new(120.0, 40.0);
                let help = if matches!(defect, Defect::HelpOutOfReach | Defect::Two) {
                    help.child(drawn)
                } else {
                    // Takes the pointer, and is wired to nothing.
                    help.child(
                        Listener::new()
                            .behavior(HitTestBehavior::Opaque)
                            .child(drawn),
                    )
                };
                Column::new((
                    RawButton::new(Text::new(if on { "Plain" } else { "Advanced" }))
                        .identifier("advanced")
                        .on_pressed(move |ctx| advanced.update(ctx, |on| *on = !*on)),
                    help,
                    leads(page, "home", Page::Home),
                ))
                .boxed()
            }
        }
    }

    fn dispose(&mut self) {
        assert!(!self.will_not_go, "it would not go");
    }
}

/// The shop with nothing wrong, for the test written of a failure.
pub(crate) fn mended() -> impl View + Clone {
    broken(Defect::Nothing)
}

fn broken(defect: Defect) -> Shop {
    Shop {
        defect,
        quits: Arc::default(),
    }
}

fn shop<'a>(defect: Defect) -> Explore<'a> {
    Explore::new(move || Driver::launch(Launch::headless(move || broken(defect))))
}

fn found(exploration: &Exploration) -> &FoundDefect {
    let [found_defect] = exploration.found.as_slice() else {
        panic!("one failure: {exploration}");
    };
    assert!(found_defect.is_minimal, "{exploration}");
    assert_eq!(
        (found_defect.again.failed, found_defect.again.runs),
        (3, 3),
        "{exploration}"
    );
    found_defect
}

fn told(steps: &[Step]) -> Vec<String> {
    steps.iter().map(ToString::to_string).collect()
}

/// Whatever the seed, a failure that takes four presses in turn is found, and shortened until none of
/// the steps left can go: without any one of them the shop does not fail. It is told as the app logged
/// it.
#[test]
fn a_failure_is_shortened_to_the_steps_it_needs() {
    for seed in 0..6 {
        let explored = shop(Defect::EmptyingThree)
            .seed(seed)
            .steps(250)
            .run()
            .expect("the shop is explored");
        println!("{explored}");
        let found_defect = found(&explored);
        let Violation::Failed { entry, handler } = &found_defect.violation else {
            panic!("seed {seed}: {explored}");
        };
        let handler = handler.as_deref().unwrap_or_default();
        assert!(handler.contains("tests/explore.rs:"), "{found_defect:?}");
        assert_eq!(entry.kind, LogEntryKind::CallbackPanic, "{explored}");
        assert_eq!(entry.message.as_deref(), Some("three cannot leave at once"));
        let steps = told(&found_defect.steps);
        assert!((4..=8).contains(&steps.len()), "seed {seed}: {explored}");
        for at in 0..steps.len() {
            let mut fewer = found_defect.steps.clone();
            let gone = fewer.remove(at);
            let replayed = shop(Defect::EmptyingThree)
                .replay(&fewer)
                .expect("the shop runs");
            assert_eq!(
                replayed.violation, None,
                "seed {seed} without `{gone}`: {explored}"
            );
        }
    }
}

/// An app with nothing wrong is clean, though it quits under the exploration; every page of it is
/// seen, and the one control that is wired to nothing is told.
#[test]
fn a_shop_with_nothing_wrong_is_clean() {
    let explored = shop(Defect::Nothing).run().expect("the shop is explored");
    println!("{explored}");
    explored.assert_clean();
    assert_eq!((explored.steps, explored.screens), (300, 4), "{explored}");
    assert!(explored.launches > 1, "its quit button was pressed");
    assert_eq!(told(&explored.silent), ["tap element #help"], "{explored}");
    let handlers = explored
        .places
        .iter()
        .filter(|place| place.starts_with("handler ") && place.contains("tests/explore.rs"))
        .count();
    assert_eq!(
        handlers, 5,
        "every handler of the shop: {:#?}",
        explored.places
    );
}

/// The same app from the same seed is explored the same way, step for step.
#[test]
fn a_seed_decides_every_choice() {
    let explore = |seed| {
        shop(Defect::EmptyingThree)
            .seed(seed)
            .steps(120)
            .run()
            .expect("the shop is explored")
    };
    assert_eq!(explore(3), explore(3));
    assert_ne!(explore(3), explore(4));
}

/// A text that breaks the app is shortened to one character that does.
#[test]
fn a_text_is_shortened_to_what_breaks_it() {
    let explored = shop(Defect::CutsText).run().expect("the shop is explored");
    println!("{explored}");
    let [search, typed] = found(&explored).steps.as_slice() else {
        panic!("{explored}");
    };
    assert_eq!(search.to_string(), "tap element #search");
    let Act::On(_, Gesture::Type(text)) = &typed.act else {
        panic!("{explored}");
    };
    assert!(text.len() > 1 && text.chars().count() == 1, "{explored}");
}

/// A control that offers a press no pointer can give it is a failure, though nothing broke.
#[test]
fn a_button_no_pointer_reaches_is_found() {
    let explored = shop(Defect::HelpOutOfReach)
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let found_defect = found(&explored);
    let Violation::OutOfReach { element } = &found_defect.violation else {
        panic!("{explored}");
    };
    assert_eq!(element, "element #help");
    assert_eq!(
        found_defect
            .steps
            .last()
            .map(ToString::to_string)
            .as_deref(),
        Some("tap element #help")
    );
}

/// An app that is broken before anything is done to it needs no step.
#[test]
fn an_app_wrong_from_its_start_takes_no_step() {
    let explored = shop(Defect::AtOnce).run().expect("the shop is explored");
    println!("{explored}");
    let found_defect = found(&explored);
    assert_eq!(found_defect.steps, [] as [Step; 0], "{explored}");
    let Violation::Failed { entry, .. } = &found_defect.violation else {
        panic!("{explored}");
    };
    assert_eq!(entry.kind, LogEntryKind::ViewPanic, "{explored}");
}

/// A condition of the test's own is checked after every step, and what breaks it is shortened as any
/// failure is.
#[test]
fn a_condition_of_the_test_s_own_is_held() {
    let explored = shop(Defect::Nothing)
        .avoid(|node| node.identifier.as_deref() == Some("quit"))
        .holds("the basket holds one at most", |window| {
            let two = window.matches(Locator::named("2 in the basket"));
            if two.map_err(|error| error.to_string())?.is_empty() {
                Ok(())
            } else {
                Err("it holds two".to_owned())
            }
        })
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let found_defect = found(&explored);
    let Violation::Broken { name, message } = &found_defect.violation else {
        panic!("{explored}");
    };
    assert_eq!(name, "the basket holds one at most");
    assert_eq!(message, "it holds two");
}

/// Two defects are two failures, each shortened to its own steps, and coming upon one of them again
/// is not a third.
#[test]
fn the_search_goes_on_past_a_failure_it_has_told() {
    let explored = shop(Defect::Two)
        .failures(3)
        .steps(600)
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let mut of: Vec<String> = explored
        .found
        .iter()
        .map(|found_defect| found_defect.violation.to_string())
        .collect();
    of.sort();
    assert_eq!(
        of,
        [
            "a control no pointer reaches: element #help",
            "callback_panic: three cannot leave at once"
        ],
        "{explored}"
    );
    assert_eq!(explored.steps, 600, "{explored}");
}

/// What the exploration stays within is left like an app that quit: it starts again.
#[test]
fn the_steps_stay_within_what_the_test_says() {
    let has = |tree: &Tree, identifier: &str| {
        tree.nodes
            .iter()
            .any(|place| place.node().identifier.as_deref() == Some(identifier))
    };
    let explored = shop(Defect::HelpOutOfReach)
        .stay_within(move |tree| !has(tree, "help"))
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    explored.assert_clean();
    assert_eq!(explored.screens, 3, "all but the settings: {explored}");
}

/// The steps a failure needs are a Rust test: kept beside this file, compiled and run against the shop
/// without the defect, where it passes. One is of a failure the shop logged, one of its end, which the
/// mended shop comes to as well, and in good order.
#[test]
fn a_failure_is_written_as_a_test() {
    for (defect, test, file) in [
        (
            Defect::EmptyingThree,
            "three_leave_the_basket_at_once",
            "explore_generated.rs",
        ),
        (
            Defect::WillNotGo,
            "the_shop_closes",
            "explore_generated_end.rs",
        ),
    ] {
        let explored = shop(defect)
            .seed(0)
            .steps(600)
            .run()
            .expect("the shop is explored");
        println!("{explored}");
        let options = CodegenOptions::new(test, "Launch::headless(crate::explore::mended)");
        let written = found(&explored).to_test(&options).expect("a test");
        let kept = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(file);
        if std::env::var_os("FLUI_OVERWRITE").is_some() {
            std::fs::write(&kept, &written).expect("the kept test is written");
        }
        let held = std::fs::read_to_string(&kept).expect("the kept test");
        assert_eq!(
            written, held,
            "tests/{file} is what this exploration writes, compiled and run as a test of this crate; \
             run this test with FLUI_OVERWRITE=1 to restate it"
        );
    }
}

/// An app whose window breaks as it closes ended by a panic, though the step only closed it.
#[test]
fn an_app_that_breaks_as_it_goes_is_found() {
    let explored = shop(Defect::WillNotGo).run().expect("the shop is explored");
    let found_defect = found(&explored);
    let Violation::Ended { exit, message } = &found_defect.violation else {
        panic!("{explored}");
    };
    assert_eq!(*exit, Some(101), "{explored}");
    assert!(message.contains("it would not go"), "{explored}");
    assert_eq!(
        told(&found_defect.steps),
        ["tap element #quit"],
        "{explored}"
    );
}

/// The steps of a failure are data: written down and read back, they fail again.
#[test]
fn steps_read_back_fail_again() {
    let explored = shop(Defect::EmptyingThree)
        .steps(600)
        .run()
        .expect("the shop is explored");
    let found_defect = found(&explored);
    let kept = serde_json::to_string(&found_defect.steps).expect("the steps are JSON");
    let steps: Vec<Step> = serde_json::from_str(&kept).expect("and read back");
    assert_eq!(steps, found_defect.steps, "{kept}");
    let again = shop(Defect::EmptyingThree)
        .replay(&steps)
        .expect("they are taken again");
    assert_eq!(again.taken, steps);
    let mended = shop(Defect::Nothing)
        .replay(&steps)
        .expect("and in the shop without the defect");
    assert_eq!((mended.taken, mended.violation), (steps, None));
    assert!(again.violation.is_some());
}

/// Rooms behind two doors each, one of them six doors in and broken. A room is named for the doors
/// taken to it, and a door out leads to the first room.
#[derive(Clone, StatefulView)]
struct House;

/// The doors that lead to the broken room.
const BROKEN_ROOM: &str = "rllrlr";

struct HouseState {
    room: Signal<String>,
}

impl StatefulView for House {
    type State = HouseState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HouseState {
            room: ctx.signal(String::new()),
        }
    }
}

impl ViewState<House> for HouseState {
    fn build(&self, _view: &House, ctx: &dyn BuildContext) -> impl IntoView {
        let room = self.room;
        let here = room.get(ctx);
        assert_ne!(here, BROKEN_ROOM, "the floor gives way");
        let door = |to: String| {
            RawButton::new(Text::new("Door"))
                .identifier(format!("door {to}"))
                .on_pressed(move |ctx| {
                    let _ = room.set(ctx, to.clone());
                })
        };
        let doors = if here.len() < BROKEN_ROOM.len() {
            vec![
                door(format!("{here}l")).boxed(),
                door(format!("{here}r")).boxed(),
            ]
        } else {
            Vec::new()
        };
        Column::new((
            Column::new(doors),
            RawButton::new(Text::new("Out"))
                .identifier("out")
                .on_pressed(move |ctx| {
                    let _ = room.set(ctx, String::new());
                }),
        ))
    }
}

/// One room of 127 is reached by going where nothing was tried yet and back the way that led there.
#[test]
fn a_room_six_doors_in_is_reached() {
    for seed in 0..4 {
        let explored = Explore::new(|| Driver::launch(Launch::headless(|| House)))
            .seed(seed)
            .steps(900)
            .run()
            .expect("the house is explored");
        println!("{explored}");
        let steps = &found(&explored).steps;
        assert!(steps.len() <= BROKEN_ROOM.len(), "seed {seed}: {explored}");
        let last = steps.last().and_then(Step::element);
        assert_eq!(
            last.and_then(|door| door.identifier.clone()),
            Some(format!("door {BROKEN_ROOM}")),
            "seed {seed}: {explored}"
        );
    }
}

/// An app that offers nothing of what the mix does ends the search, where it could be started for ever.
#[test]
fn an_app_that_offers_nothing_ends_the_search() {
    let explored = shop(Defect::Nothing)
        .mix(NOTHING)
        .run()
        .expect("the shop is explored");
    assert_eq!((explored.steps, explored.launches), (0, 3), "{explored}");
    explored.assert_clean();
}

/// A condition on a run as a whole begins anew with every start of the app: a basket emptied in one run
/// is no basket that shrank in the next, and what breaks the condition is shortened as any failure is.
#[test]
fn a_condition_on_how_the_app_changes_begins_anew_with_it() {
    let explored = shop(Defect::Nothing)
        .steps(600)
        .mix(Mix {
            double_tap: 0,
            ..Mix::default()
        })
        .holds_throughout("the basket never shrinks", || {
            let mut before = 0;
            move |window: &mut Window<'_>| {
                let held = window.matches(Locator::identifier("held"));
                let held = held.map_err(|error| error.to_string())?;
                let Some(name) = held.first().and_then(|held| held.node.name.as_deref()) else {
                    return Ok(());
                };
                let count = name.split(' ').next().and_then(|count| count.parse().ok());
                let count: u32 = count.ok_or_else(|| format!("no count in {name:?}"))?;
                if std::mem::replace(&mut before, count) > count {
                    return Err(format!("{count} are left"));
                }
                Ok(())
            }
        })
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let found_defect = found(&explored);
    let steps = ["basket", "more", "empty"].map(|name| format!("tap element #{name}"));
    assert_eq!(told(&found_defect.steps), steps, "{explored}");
    // Nothing but the exploration knows the condition, so the test written of it does not pass.
    let options = CodegenOptions::new("the_basket", "Launch::headless(shop)");
    let written = found_defect.to_test(&options).expect("a test");
    let last = "\n    todo!(\"{}\", \"check what must hold here: the basket never shrinks: 0 are left\")\n}\n";
    assert!(written.ends_with(last), "{written}");
}

/// The shop, its quit button left alone where `avoid` says so and counted in `quits` either way.
fn guarded<'a>(quits: &Arc<AtomicU32>, avoid: bool) -> Explore<'a> {
    let quits = Arc::clone(quits);
    let explore = Explore::new(move || {
        let quits = Arc::clone(&quits);
        Driver::launch(Launch::headless(move || Shop {
            defect: Defect::Nothing,
            quits,
        }))
    });
    if avoid {
        explore.avoid(|node| node.identifier.as_deref() == Some("quit"))
    } else {
        explore
    }
}

/// What is to be left alone is reached by no pointer and by no key, though the keys alone reach it
/// where nothing is said; and not in the runs either that shorten a failure, where a list with a step
/// less puts the focus elsewhere than the search had it.
#[test]
fn what_is_avoided_is_not_pressed_by_a_key_either() {
    let quits = |avoid: bool, mix: Mix, shuts: bool| {
        let quits = Arc::<AtomicU32>::default();
        for seed in 0..2 {
            let mut explore = guarded(&quits, avoid).seed(seed).mix(mix);
            if shuts {
                explore = explore.holds("the settings stay shut", |window| {
                    let help = window.matches(Locator::identifier("help"));
                    let is_open = !help.map_err(|error| error.to_string())?.is_empty();
                    if is_open {
                        Err("they are open".to_owned())
                    } else {
                        Ok(())
                    }
                });
            }
            let explored = explore.run().expect("the shop is explored");
            assert_eq!(explored.is_clean(), !shuts, "{explored}");
        }
        quits.load(Ordering::Relaxed)
    };
    let keys = Mix {
        press: 1,
        ..NOTHING
    };
    assert!(quits(false, keys, false) > 0, "the keys alone reach it");
    assert_eq!(quits(true, keys, false), 0);
    assert_eq!(quits(true, keys, true), 0);
    assert_eq!(quits(true, Mix::default(), false), 0);
}

/// Steps taken again reach what is left alone no more than the search does: a list kept from before it was
/// left alone stops short of it, also where the step before is not to be waited for.
#[test]
fn steps_taken_again_leave_alone_what_is_avoided() {
    let to_quit = || {
        let mut steps = vec![Step::press("Tab"); 4];
        steps.push(Step::press("Enter"));
        steps
    };
    let hurried = to_quit().into_iter().map(Step::hurried).collect();
    for steps in [to_quit(), hurried] {
        for avoid in [false, true] {
            let quits = Arc::default();
            let replayed = guarded(&quits, avoid).replay(&steps);
            let taken = replayed.expect("the shop runs").taken;
            assert_eq!(taken.len(), if avoid { 4 } else { 5 }, "{taken:?}");
            assert_eq!(
                quits.load(Ordering::Relaxed),
                u32::from(!avoid),
                "{steps:?}"
            );
        }
    }
}

/// Every kind of act that reaches nothing of what is left alone is done all the same, but for a double tap,
/// whose second half may.
#[test]
fn every_other_act_is_done_beside_what_is_avoided() {
    let on = |name: &str, gesture: Gesture| Step::on(Locator::identifier(name), gesture);
    let steps = [
        on("search", Gesture::Tap),
        on("query", Gesture::Type("hello".to_owned())),
        on("home", Gesture::Tap),
        on("settings", Gesture::Tap),
        on("advanced", Gesture::LongPress),
        on("help", Gesture::Swipe(Direction::Up)),
        on(
            "help",
            Gesture::DragTo(Box::new(Locator::identifier("advanced"))),
        ),
        Step::press("Tab"),
        on("advanced", Gesture::DoubleTap),
    ];
    let quits = Arc::default();
    let replayed = guarded(&quits, true).replay(&steps);
    assert_eq!(replayed.expect("the shop runs").taken, steps[..8]);
    let explored = shop(Defect::CutsText).avoid(|_| false).run();
    let explored = explored.expect("the shop is explored");
    assert_eq!(told(&found(&explored).steps).len(), 2, "{explored}");
}

/// A button that signs in, and out once one is in.
#[derive(Clone, StatefulView)]
struct Account {
    signed_out: Arc<AtomicU32>,
}

struct AccountState {
    is_in: Signal<bool>,
}

impl StatefulView for Account {
    type State = AccountState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        AccountState {
            is_in: ctx.signal(false),
        }
    }
}

impl ViewState<Account> for AccountState {
    fn build(&self, view: &Account, ctx: &dyn BuildContext) -> impl IntoView {
        let is_in = self.is_in;
        let was_in = is_in.get(ctx);
        let signed_out = Arc::clone(&view.signed_out);
        RawButton::new(Text::new(if was_in { "Sign out" } else { "Sign in" }))
            .identifier("account")
            .on_pressed(move |ctx| {
                signed_out.fetch_add(u32::from(was_in), Ordering::Relaxed);
                is_in.set(ctx, !was_in)
            })
    }
}

/// What is left alone is told by what the app shows when the step comes: a button taken by its name is
/// pressed until it has that name, and a step that names it by its identifier is held to that too.
#[test]
fn a_button_is_left_alone_once_it_says_what_is_avoided() {
    let signed_out = Arc::<AtomicU32>::default();
    let account = || {
        let signed_out = Arc::clone(&signed_out);
        Explore::new(move || {
            let signed_out = Arc::clone(&signed_out);
            Driver::launch(Launch::headless(move || Account { signed_out }))
        })
    };
    let tap = || Step::on(Locator::identifier("account"), Gesture::Tap);
    let twice = [tap().hurried(), tap()];
    let replayed = account().replay(&twice).expect("the app runs");
    assert_eq!(replayed.taken, twice);
    assert_eq!(signed_out.swap(0, Ordering::Relaxed), 1);

    let account = || account().avoid(|node| node.name.as_deref() == Some("Sign out"));
    let replayed = account().replay(&twice).expect("the app runs");
    assert_eq!(replayed.taken, twice[..1]);
    let explored = account().run().expect("the app is explored");
    explored.assert_clean();
    let signed_in = explored
        .places
        .iter()
        .any(|place| place.starts_with("handler "));
    assert!(signed_in, "{explored}");
    assert_eq!(signed_out.load(Ordering::Relaxed), 0, "{explored}");
}

/// A card taller than what shows it, that opens when pressed; the middle of the part that shows is a
/// button to delete it.
#[derive(Clone, StatelessView)]
struct Card {
    opened: Arc<AtomicU32>,
    deleted: Arc<AtomicU32>,
}

impl StatelessView for Card {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let (opened, deleted) = (Arc::clone(&self.opened), Arc::clone(&self.deleted));
        let delete = RawButton::new(SizedBox::new(800.0, 20.0))
            .identifier("delete")
            .on_pressed(move |_| {
                deleted.fetch_add(1, Ordering::Relaxed);
            });
        let pressed = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |_| {
                opened.fetch_add(1, Ordering::Relaxed);
            })
            .child(
                SizedBox::new(800.0, 1200.0)
                    .child(Stack::new((Positioned::new(delete).left(0.0).top(190.0),))),
            );
        let card = Semantics::new()
            .container(true)
            .explicit_child_nodes(true)
            .identifier("card")
            .role(SemanticsRole::Button)
            .child(pressed);
        Column::new((SizedBox::new(800.0, 400.0).child(SingleChildScrollView::new().child(card)),))
    }
}

/// A press goes to the middle of what shows of its element, which may be a button within it that is to be
/// left alone: then the element is not pressed there, though its own middle is clear.
#[test]
fn a_press_does_not_land_on_what_is_avoided_within_its_element() {
    let (opened, deleted) = (Arc::<AtomicU32>::default(), Arc::<AtomicU32>::default());
    let card = || {
        let (opened, deleted) = (Arc::clone(&opened), Arc::clone(&deleted));
        Explore::new(move || {
            let (opened, deleted) = (Arc::clone(&opened), Arc::clone(&deleted));
            Driver::launch(Launch::headless(move || Card { opened, deleted }))
        })
    };
    let tap = [Step::on(Locator::identifier("card"), Gesture::Tap)];
    let replayed = card().replay(&tap).expect("the app runs");
    assert_eq!(replayed.taken, tap);
    assert_eq!(
        deleted.swap(0, Ordering::Relaxed),
        1,
        "the middle of what shows is the button"
    );

    let card = || card().avoid(|node| node.identifier.as_deref() == Some("delete"));
    let replayed = card().replay(&tap).expect("the app runs");
    assert_eq!(replayed.taken, [] as [Step; 0]);
    let explored = card().run().expect("the app is explored");
    println!("{explored}");
    assert_eq!(deleted.load(Ordering::Relaxed), 0, "{explored}");
    assert!(
        opened.load(Ordering::Relaxed) > 0,
        "scrolled on, the card is pressed: {explored}"
    );
}

/// The steps told of a failure are safe to take: one that would have reached what is left alone is not among
/// them, though no run was left to shorten them by.
#[test]
fn the_steps_told_reach_nothing_that_is_avoided() {
    let (opened, deleted) = (Arc::<AtomicU32>::default(), Arc::<AtomicU32>::default());
    let card = || {
        let (opened, deleted) = (Arc::clone(&opened), Arc::clone(&deleted));
        Explore::new(move || {
            let (opened, deleted) = (Arc::clone(&opened), Arc::clone(&deleted));
            Driver::launch(Launch::headless(move || Card { opened, deleted }))
        })
    };
    for seed in 0..8 {
        opened.store(0, Ordering::Relaxed);
        let explored = card()
            .seed(seed)
            .runs(0)
            .avoid(|node| node.identifier.as_deref() == Some("delete"))
            .holds("it stays shut", |_| match opened.load(Ordering::Relaxed) {
                0 => Ok(()),
                _ => Err("it is open".to_owned()),
            })
            .run()
            .expect("the app is explored");
        let [found_defect] = explored.found.as_slice() else {
            panic!("it is opened once: {explored}");
        };
        assert_eq!(found_defect.runs, 0, "{explored}");
        let _ = card().replay(&found_defect.steps).expect("the app runs");
        assert_eq!(deleted.load(Ordering::Relaxed), 0, "{explored}");
    }
}

/// A field that takes a press and refuses the focus it was pressed for.
#[derive(Clone, StatelessView)]
struct Refuses {
    pressed: Arc<AtomicU32>,
}

impl StatelessView for Refuses {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let pressed = Arc::clone(&self.pressed);
        let field = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |_| {
                pressed.fetch_add(1, Ordering::Relaxed);
            })
            .child(SizedBox::new(200.0, 40.0));
        let field = Semantics::new()
            .container(true)
            .identifier("field")
            .role(SemanticsRole::TextInput)
            .child(field);
        Column::new((field,))
    }
}

/// An act refused after it had begun is not begun again: a field is pressed once to type in it, also where the
/// step waits for its element frame by frame, since something is to be left alone.
#[test]
fn a_field_that_takes_no_focus_is_pressed_once() {
    let types = [Step::on(
        Locator::identifier("field"),
        Gesture::Type("hello".to_owned()),
    )];
    for avoid in [false, true] {
        let pressed = Arc::<AtomicU32>::default();
        let mut explore = Explore::new(|| {
            let pressed = Arc::clone(&pressed);
            Driver::launch(Launch::headless(move || Refuses { pressed }))
        });
        if avoid {
            explore = explore.avoid(|_| false);
        }
        let replayed = explore.replay(&types).expect("the app runs");
        assert_eq!((replayed.taken, replayed.violation), (Vec::new(), None));
        assert_eq!(pressed.load(Ordering::Relaxed), 1, "avoid: {avoid}");
    }
}

/// A button that is there once what another began has ended.
#[derive(Clone, StatefulView)]
struct Opens {
    signed_out: Arc<AtomicU32>,
}

struct OpensState {
    is_opening: Signal<bool>,
    is_open: Signal<bool>,
}

impl StatefulView for Opens {
    type State = OpensState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        OpensState {
            is_opening: ctx.signal(false),
            is_open: ctx.signal(false),
        }
    }
}

impl ViewState<Opens> for OpensState {
    fn build(&self, view: &Opens, ctx: &dyn BuildContext) -> impl IntoView {
        let (is_opening, is_open) = (self.is_opening, self.is_open);
        let height = if is_opening.get(ctx) { 80.0 } else { 40.0 };
        let mut shown = vec![
            AnimatedSize::new()
                .duration(Duration::from_millis(300))
                .on_end(move |ctx| is_open.set(ctx, true))
                .child(SizedBox::new(100.0, height))
                .boxed(),
            RawButton::new(Text::new("Open"))
                .identifier("open")
                .on_pressed(move |ctx| is_opening.set(ctx, true))
                .boxed(),
        ];
        if is_open.get(ctx) {
            let signed_out = Arc::clone(&view.signed_out);
            shown.push(
                RawButton::new(Text::new("Sign out"))
                    .identifier("account")
                    .on_pressed(move |_| {
                        signed_out.fetch_add(1, Ordering::Relaxed);
                    })
                    .boxed(),
            );
        }
        Column::new(shown)
    }
}

/// A step is not left to wait for its element where that may come up as what is left alone.
#[test]
fn a_step_does_not_wait_for_what_is_avoided_to_come() {
    let signed_out = Arc::<AtomicU32>::default();
    let steps = ["open", "account"].map(|name| Step::on(Locator::identifier(name), Gesture::Tap));
    // Half of what the button takes to come is over when the window has had its time, and the step has as
    // long again.
    let opens = || {
        let signed_out = Arc::clone(&signed_out);
        Explore::new(move || {
            let signed_out = Arc::clone(&signed_out);
            Driver::launch(Launch::headless(move || Opens { signed_out }))
        })
        .patience(Duration::from_millis(200))
    };
    let replayed = opens().replay(&steps).expect("the app runs");
    assert_eq!(replayed.taken, steps);
    assert_eq!(signed_out.swap(0, Ordering::Relaxed), 1);
    let mut opens = opens().avoid(|node| node.name.as_deref() == Some("Sign out"));
    let replayed = opens.replay(&steps).expect("the app runs");
    assert_eq!(replayed.taken, steps[..1]);
    assert_eq!(signed_out.load(Ordering::Relaxed), 0);
}

/// A button that may not be pressed again before what the first press began has ended.
#[derive(Clone, StatefulView)]
struct Sends;

struct SendsState {
    sending: Signal<bool>,
}

impl StatefulView for Sends {
    type State = SendsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SendsState {
            sending: ctx.signal(false),
        }
    }
}

impl ViewState<Sends> for SendsState {
    fn build(&self, _view: &Sends, ctx: &dyn BuildContext) -> impl IntoView {
        let sending = self.sending;
        let is_sending = sending.get(ctx);
        let height = if is_sending { 80.0 } else { 40.0 };
        Column::new((
            AnimatedSize::new()
                .duration(Duration::from_millis(300))
                .on_end(move |ctx| sending.set(ctx, false))
                .child(SizedBox::new(100.0, height)),
            RawButton::new(Text::new("Send"))
                .identifier("send")
                .on_pressed(move |ctx| {
                    assert!(!is_sending, "sent twice");
                    sending.set(ctx, true)
                }),
        ))
    }
}

/// A failure that needs a step taken before the one before it has ended is found, and keeps its haste.
#[test]
fn a_failure_of_haste_keeps_its_haste() {
    let mix = Mix {
        double_tap: 0,
        ..Mix::default()
    };
    let explored = Explore::new(|| Driver::launch(Launch::headless(|| Sends)))
        .mix(mix)
        .run()
        .expect("the app is explored");
    println!("{explored}");
    let found_defect = found(&explored);
    assert_eq!(
        told(&found_defect.steps),
        ["tap element #send, and at once", "tap element #send"],
        "{explored}"
    );
    let options = CodegenOptions::new("sent_twice", "Launch::headless(sends)");
    let written = found_defect.to_test(&options).expect("a test");
    let taps = "    driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier(\"send\")))?;\n".repeat(2);
    assert!(written.contains(&taps), "no wait between them: {written}");
}

/// What a hurried step's handler fails with is told of it, though the next step's would have run by the time
/// the window is looked at.
#[test]
fn a_failure_of_a_hurried_step_is_its_own() {
    let tap = |name: &str| Step::on(Locator::identifier(name), Gesture::Tap);
    let steps = |empty: Step| {
        let mut steps = ["basket", "more", "more", "more"].map(tap).to_vec();
        steps.extend([empty, tap("home")]);
        steps
    };
    let failed = |steps: &[Step]| {
        let replayed = shop(Defect::EmptyingThree).replay(steps);
        let violation = replayed.expect("the shop runs").violation;
        violation.expect("it fails")
    };
    let waited_for = failed(&steps(tap("empty")));
    let hurried = failed(&steps(tap("empty").hurried()));
    assert_eq!(hurried, waited_for);
}

/// Two buttons whose handlers fail with the same words, and a door that says one thing without its key
/// and another with it.
#[derive(Clone, StatefulView)]
struct Door {
    twins: bool,
}

struct DoorState {
    key: Signal<bool>,
}

impl StatefulView for Door {
    type State = DoorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        DoorState {
            key: ctx.signal(false),
        }
    }
}

impl ViewState<Door> for DoorState {
    fn build(&self, view: &Door, ctx: &dyn BuildContext) -> impl IntoView {
        let key = self.key;
        let has_key = key.get(ctx);
        if view.twins {
            return Column::new((
                RawButton::new(Text::new("One"))
                    .identifier("one")
                    .on_pressed(|_| -> () { panic!("nothing there") }),
                RawButton::new(Text::new("Other"))
                    .identifier("other")
                    .on_pressed(|_| -> () { panic!("nothing there") }),
            ))
            .boxed();
        }
        Column::new((
            RawButton::new(Text::new("Key"))
                .identifier("key")
                .on_pressed(move |ctx| key.set(ctx, true)),
            RawButton::new(Text::new("Open"))
                .identifier("open")
                .on_pressed(move |_| -> () {
                    assert!(has_key, "there is no key");
                    panic!("the door is stuck");
                }),
        ))
        .boxed()
    }
}

fn door<'a>(twins: bool) -> Explore<'a> {
    Explore::new(move || Driver::launch(Launch::headless(move || Door { twins })))
}

/// Two handlers that fail with the same words are two failures: each is told by its place.
#[test]
fn two_handlers_that_say_the_same_are_two_failures() {
    let explored = door(true).failures(2).run().expect("the app is explored");
    println!("{explored}");
    let mut of: Vec<String> = explored
        .found
        .iter()
        .flat_map(|found_defect| told(&found_defect.steps))
        .collect();
    of.sort();
    assert_eq!(of, ["tap element #one", "tap element #other"], "{explored}");
}

/// Another failure that shortening one comes upon is found too, and nothing more is explored for it.
#[test]
fn what_shortening_comes_upon_is_found() {
    let mut met = 0;
    for seed in 0..8 {
        let explored = door(false)
            .seed(seed)
            .failures(2)
            .run()
            .expect("the app is explored");
        let [first, second] = explored.found.as_slice() else {
            panic!("two failures: {explored}");
        };
        // With the key at hand the door is stuck, and the key is what shortening leaves out first.
        if told(&first.steps) == ["tap element #key", "tap element #open"] {
            met += 1;
            assert_eq!(told(&second.steps), ["tap element #open"], "{explored}");
            assert_eq!(explored.steps as usize, first.first, "{explored}");
        }
    }
    assert!(met > 0, "no seed took the key first");
}

/// An app that fails once and never again: what was done is told as it was, not as the fewest steps.
#[test]
fn a_failure_that_does_not_come_back_is_told_as_it_was() {
    let failed = Cell::new(false);
    let explored = shop(Defect::Nothing)
        .holds("the search opens", |window| {
            let query = window.matches(Locator::identifier("query"));
            let is_open = !query.map_err(|error| error.to_string())?.is_empty();
            if is_open && !failed.replace(true) {
                return Err("not this once".to_owned());
            }
            Ok(())
        })
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let [found_defect] = explored.found.as_slice() else {
        panic!("one failure: {explored}");
    };
    assert_eq!(
        (found_defect.again.failed, found_defect.again.runs),
        (0, 3),
        "{explored}"
    );
    assert!(
        !found_defect.is_minimal && found_defect.first > 1,
        "{explored}"
    );
    assert_eq!(found_defect.steps.len(), found_defect.first, "{explored}");
}

/// Where the app cannot be started any more, what was found is still answered, and why it ended beside
/// it; with nothing found that is the answer.
#[test]
fn what_was_found_is_kept_when_the_app_starts_no_more() {
    let run = |allowed: u32| {
        let mut launches = 0;
        Explore::new(move || {
            launches += 1;
            if launches > allowed {
                return Err(Error::from_wire(ErrorObject::new(
                    ErrorCode::NotFound,
                    "the app is not there",
                )));
            }
            Driver::launch(Launch::headless(|| broken(Defect::HelpOutOfReach)))
        })
        .failures(2)
        .run()
    };
    let nothing = run(0).expect_err("the app never started");
    assert!(matches!(nothing, Error::NotFound { .. }), "{nothing:?}");
    let explored = run(12).expect("what was found");
    println!("{explored}");
    assert_eq!(explored.found.len(), 1, "{explored}");
    let why = explored.cut_short.as_deref().unwrap_or_default();
    assert!(why.contains("the app is not there"), "{explored}");
}

/// A failure that shortening another came upon is answered too when the app can be run no more by then,
/// with the steps it was met by.
#[test]
fn what_shortening_came_upon_is_kept_when_the_app_starts_no_more() {
    let door = |seed, allowed: u32| {
        let mut launches = 0;
        Explore::new(move || {
            launches += 1;
            if launches > allowed {
                return Err(Error::from_wire(ErrorObject::new(
                    ErrorCode::NotFound,
                    "the app is not there",
                )));
            }
            Driver::launch(Launch::headless(|| Door { twins: false }))
        })
        .seed(seed)
        .failures(2)
        .run()
        .expect("what was found")
    };
    let whole = |seed| (seed, door(seed, u32::MAX));
    let (seed, explored) = (0..8)
        .map(whole)
        .find(|(_, explored)| told(&explored.found[0].steps).len() == 2)
        .expect("a seed that takes the key first");
    let first = &explored.found[0];
    // One start explores, and those of the first failure are all that is left.
    let cut = door(seed, 1 + first.runs + first.again.runs);
    let [kept, second] = cut.found.as_slice() else {
        panic!("two failures: {cut}");
    };
    assert_eq!(kept, first);
    assert!(second.violation.is_like(&explored.found[1].violation));
    assert_eq!((second.again.runs, second.is_minimal), (0, false), "{cut}");
    assert!(cut.cut_short.is_some(), "{cut}");
}

/// The runs a failure may take are spent on it and no more, and what is left says that it may not be the
/// fewest steps, and so is the time, whose end cuts off the run under way; the time given for the search ends
/// it as its steps do.
#[test]
fn an_exploration_keeps_to_what_it_is_given() {
    let explored = shop(Defect::EmptyingThree)
        .steps(1000)
        .runs(4)
        .run()
        .expect("the shop is explored");
    let [found_defect] = explored.found.as_slice() else {
        panic!("one failure: {explored}");
    };
    assert_eq!(
        (found_defect.runs, found_defect.is_minimal),
        (4, false),
        "{explored}"
    );
    let hasty = shop(Defect::EmptyingThree)
        .steps(1000)
        .shortening_for(Duration::ZERO)
        .run()
        .expect("the shop is explored");
    let [found_defect] = hasty.found.as_slice() else {
        panic!("one failure: {hasty}");
    };
    assert_eq!(
        (found_defect.runs, found_defect.is_minimal),
        (0, false),
        "{hasty}"
    );
    assert_eq!(found_defect.again.runs, 0, "{hasty}");
    // Time for a look or two, where the failure takes four steps.
    let cut_off = shop(Defect::EmptyingThree)
        .steps(1000)
        .shortening_for(Duration::from_millis(30))
        .holds("it takes its time", |_| {
            hold_for(Duration::from_millis(10));
            Ok(())
        })
        .run()
        .expect("the shop is explored");
    let [found_defect] = cut_off.found.as_slice() else {
        panic!("one failure: {cut_off}");
    };
    assert!(
        found_defect.runs <= 1 && !found_defect.is_minimal,
        "{cut_off}"
    );
    assert_eq!(
        found_defect.again.runs, 0,
        "a run cut off says nothing: {cut_off}"
    );
    let timed = shop(Defect::Nothing)
        .lasting(Duration::ZERO)
        .run()
        .expect("the shop is explored");
    assert_eq!((timed.steps, timed.launches), (0, 1), "{timed}");
}

/// Whoever waits for an exploration stops it: it takes no other step, and a failure being shortened then is
/// answered as short as it was by then.
#[test]
fn an_interrupted_exploration_answers_what_it_has() {
    let stops_at = |defect, is_enough: fn(&Progress) -> bool| {
        let interrupt = Interrupt::new();
        let word = interrupt.clone();
        let mut last = None;
        let explored = shop(defect)
            .steps(1000)
            .interruptible(&interrupt)
            .watch(|progress| {
                last = Some(*progress);
                if is_enough(progress) {
                    word.raise();
                }
            })
            .run()
            .expect("what it has");
        let why = explored.cut_short.as_deref().unwrap_or_default();
        assert!(why.contains("interrupted"), "{explored}");
        (explored, last.expect("the exploration was watched"))
    };
    let (searched, last) = stops_at(Defect::Nothing, |progress| progress.steps == 7);
    assert_eq!((searched.steps, last.steps), (7, 7), "{searched}");
    assert!(searched.is_clean(), "{searched}");

    let (shortened, last) = stops_at(Defect::EmptyingThree, |progress| {
        progress.shortening.is_some()
    });
    let [found_defect] = shortened.found.as_slice() else {
        panic!("one failure: {shortened}");
    };
    assert_eq!(
        (last.failures, found_defect.again.runs),
        (1, 0),
        "{shortened}"
    );
    assert!(!found_defect.is_minimal, "{shortened}");
    assert_eq!(
        last.shortening,
        Some(found_defect.steps.len()),
        "{shortened}"
    );
}

/// A call an interrupt withdrew answers as one of an app that hangs does, and a condition that asked it fails:
/// neither says anything of the app.
#[test]
fn what_an_interrupt_withdrew_is_no_failure() {
    let interrupt = Interrupt::new();
    let explored = shop(Defect::Nothing)
        .interruptible(&interrupt)
        .holds("the window can be read", |window| {
            interrupt.raise();
            window.read().map(drop).map_err(|error| error.to_string())
        })
        .run()
        .expect("what it has");
    assert!(explored.is_clean(), "{explored}");
    assert!(explored.cut_short.is_some(), "{explored}");
}

/// What fails for a person who has a keyboard alone is found by keys alone.
#[test]
fn a_keyboard_alone_finds_what_it_reaches() {
    let explored = shop(Defect::EmptyingThree)
        .mix(Mix::KEYBOARD)
        .steps(800)
        .run()
        .expect("the shop is explored");
    println!("{explored}");
    let steps = &found(&explored).steps;
    let is_key = |step: &Step| matches!(step.act, Act::Press(_));
    assert!(steps.iter().all(is_key), "{explored}");
}

/// A caller that measures is shown the app as each run opens it and after every step the run goes on
/// from, numbered as the search counts them, and may ask the app by any method: here a span of frames
/// that is closed only once the app was waited for. The runs that shorten the failure show it nothing,
/// or it would see far more steps than the search took.
#[test]
fn a_caller_sees_each_step_of_the_search_and_none_of_the_shortening() {
    use flui_driver::protocol::method::{PerfStart, PerfStop};
    use flui_driver::protocol::perf::PerfStartParams;
    use flui_driver::protocol::session::WindowParams;

    let opened = Cell::new(0_u32);
    let numbers = RefCell::new(Vec::new());
    let hurried = Cell::new(0_u32);
    let frames = Cell::new(0_u64);
    let explored = shop(Defect::EmptyingThree)
        .steps(250)
        .seed(1)
        .see_each_step(|sight, driver| {
            let window = sight.window;
            match &sight.after {
                None => opened.set(opened.get() + 1),
                Some(tried) => {
                    numbers.borrow_mut().push(tried.number);
                    if !tried.is_awaited {
                        assert!(
                            tried.step.is_some_and(|step| step.hurried),
                            "only a hurried step is not waited for: {tried:?}"
                        );
                        hurried.set(hurried.get() + 1);
                        return;
                    }
                    let cost = driver.call::<PerfStop>(WindowParams::new(window));
                    frames.set(frames.get() + cost.expect("the span is open").frames);
                }
            }
            driver
                .call::<PerfStart>(PerfStartParams::new(window))
                .expect("a span opens");
        })
        .run()
        .expect("the shop is explored");
    let found_defect = found(&explored);
    assert!(
        found_defect.runs > 1,
        "the failure was shortened: {explored}"
    );
    assert_eq!(opened.get(), explored.launches, "{explored}");
    let numbers = numbers.into_inner();
    assert!(
        numbers.windows(2).all(|pair| pair[0] < pair[1]),
        "each step once, in the order of the search: {numbers:?}"
    );
    assert!(
        numbers.last().is_some_and(|last| *last <= explored.steps),
        "{numbers:?}: {explored}"
    );
    // A run of the app hides one step at most, the one it ends with.
    let seen = u32::try_from(numbers.len()).expect("a count of steps");
    assert!(
        seen + explored.launches >= explored.steps,
        "{seen} of {} steps seen in {} runs",
        explored.steps,
        explored.launches
    );
    assert!(
        hurried.get() > 0,
        "the search hurries some steps: {numbers:?} of {}",
        explored.steps
    );
    assert!(frames.get() > 0, "the spans count frames");
}

/// Each screen is audited where the exploration is asked to, and a kind of defect is told once, with the
/// element and the way to it: a tap on `settings` and one on `advanced`. It is no failure.
#[test]
fn a_defect_of_a_screen_is_told_once_with_the_way_to_it() {
    let explored = |defect| {
        shop(defect)
            .steps(120)
            .audits([AuditRule::Unnamed])
            .run()
            .expect("the shop is explored")
    };
    let of_unnamed = explored(Defect::HelpUnnamed);
    // The field of the search has no name in any shop.
    let mut defects = of_unnamed.defects.clone();
    defects.sort_by_key(flui_driver::explore::Defect::named);
    let [defect, query] = defects.as_slice() else {
        panic!("a defect of each: {of_unnamed}");
    };
    assert_eq!(query.named().as_deref(), Some("element #query"));
    assert_eq!(defect.named().as_deref(), Some("element #help"));
    assert_eq!(defect.rule, AuditRule::Unnamed);
    assert_eq!(defect.elements, 1);
    assert_eq!(
        told(&defect.steps),
        ["tap element #settings", "tap element #advanced"]
    );
    assert!(of_unnamed.is_clean(), "{of_unnamed}");
    assert!(
        of_unnamed
            .to_string()
            .contains("defect: unnamed: element #help: ")
    );

    let clean = explored(Defect::Nothing);
    assert_eq!(clean.defects.len(), 1, "{clean}");
    assert!(clean.audits.answered > clean.launches, "{clean}");
    let unasked = shop(Defect::HelpUnnamed).steps(20).run().expect("explored");
    assert_eq!((unasked.audits.answered, unasked.defects.len()), (0, 0));
}

/// What a screen looks like is not all in its tree: the first page without its dot reads as the page the app opens
/// with. The way told is one that was walked, by way of the settings, and not the shorter one to a
/// screen that reads alike.
#[test]
fn the_way_to_a_defect_was_walked() {
    let explored = shop(Defect::Shrinks)
        .steps(120)
        .audits([AuditRule::Unreachable])
        .run()
        .expect("the shop is explored");
    let [defect] = explored.defects.as_slice() else {
        panic!("one defect: {explored}");
    };
    assert_eq!(defect.named().as_deref(), Some("element #dot"));
    let steps = told(&defect.steps);
    assert_eq!(
        steps,
        [
            "tap element #settings",
            "tap element #advanced",
            "tap element #home"
        ]
    );
}

/// The starts of the app that shorten the way to a defect are starts like any other. One in which the shop fails has
/// found a failure, and a way that did not lead to the defect again is told as that.
#[test]
fn what_the_shortening_of_a_way_comes_upon_is_told() {
    let explored = |later| {
        let is_over = Cell::new(false);
        let launch = || {
            let defect = if is_over.get() {
                later
            } else {
                Defect::Shrinks
            };
            Driver::launch(Launch::headless(move || broken(defect)))
        };
        Explore::new(launch)
            .steps(120)
            .audits([AuditRule::Unreachable])
            .watch(|progress| is_over.set(progress.ways.is_some()))
            .run()
            .expect("the shop is explored")
    };
    for (later, is_seen_again, failures) in [
        (Defect::Shrinks, true, 0),
        (Defect::Nothing, false, 0),
        (Defect::AtOnce, false, 1),
    ] {
        let explored = explored(later);
        let [defect] = explored.defects.as_slice() else {
            panic!("one defect: {explored}");
        };
        assert_eq!(defect.is_seen_again, is_seen_again, "{later:?}: {explored}");
        assert_eq!(explored.found.len(), failures, "{later:?}: {explored}");
        let is_told = explored.to_string().contains("not confirmed");
        assert_eq!(is_told, !is_seen_again, "{later:?}: {explored}");
    }
}
