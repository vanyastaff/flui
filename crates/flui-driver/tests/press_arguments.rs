//! A driver presses a button with some fields of its intent set otherwise (ADR-0526), and an exploration finds
//! what an application makes of the ends of what its operations take.

use std::path::Path;

use flui_driver::explore::{Act, Gesture, Mix, Sample, Step, Violation};
use flui_driver::protocol::arguments::ArgumentValue;
use flui_driver::protocol::error::ErrorCode;
use flui_driver::protocol::tree::{Node, TextLimit, element_line};
use flui_driver::protocol::wire::ActionName;
use flui_driver::trace::{self, CodegenOptions, TraceOptions};
use flui_driver::{ActParams, ArgumentValues, Driver, Explore, Launch, Locator, TapParams, method};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::arguments::{ArgumentForm, WrongArguments};
use flui_widgets::{
    Actions, Alternative, CallbackAction, Column, ControlSpec, GestureAlternatives, GestureCommand,
    Intent, RawButton, SizedBox, Text,
};

use crate::trace::{record, trace_dir};
use crate::waits::shows;
use flui_testing::scenario::matcher::name;

/// Prints tickets.
#[derive(Clone, Intent)]
struct Print {
    left: u32,
    #[argument(least = 1, most = self.left)]
    count: u32,
    #[argument(most = 20)]
    note: String,
    #[argument]
    folded: bool,
}

/// What nobody tried of this printer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Untried {
    /// All the tickets it has left.
    All,
    /// A note in other letters.
    Letters,
    /// Several folded ones.
    SeveralFolded,
}

/// A printer of tickets, whose button and whose row print the same.
#[derive(Clone, StatefulView)]
pub(crate) struct Printer(Option<Untried>);

pub(crate) struct PrinterState {
    printed: Signal<String>,
}

impl StatefulView for Printer {
    type State = PrinterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PrinterState {
            printed: ctx.signal("nothing".to_owned()),
        }
    }
}

impl ViewState<Printer> for PrinterState {
    fn build(&self, view: &Printer, ctx: &dyn BuildContext) -> impl IntoView {
        let (printed, untried) = (self.printed, view.0);
        let filled = Print {
            left: 12,
            count: 1,
            note: "row 4".to_owned(),
            folded: false,
        };
        let button = RawButton::new(Text::new("Print"))
            .identifier("print")
            .performs(filled.clone());
        let control = ControlSpec::new(
            GestureCommand::new("Print Tickets", filled),
            SizedBox::new(24.0, 24.0).child(Text::new("+")),
        );
        let row = GestureAlternatives::try_new(Alternative::VisibleControl(control))
            .expect("the label names the tickets")
            .target("Tickets")
            .child(SizedBox::new(300.0, 50.0).child(Text::new("Tickets")));
        let shown = self.printed.with(ctx, Clone::clone);
        Actions::new(Column::new((button, row, Text::new(shown)))).action(CallbackAction::new(
            move |ctx, print: &Print| {
                let Print {
                    left,
                    count,
                    note,
                    folded,
                } = print;
                match untried {
                    Some(Untried::All) => assert!(count < left, "the roll ends"),
                    Some(Untried::Letters) => assert!(note.is_ascii(), "no such letters"),
                    Some(Untried::SeveralFolded) => assert!(!folded || *count == 1, "it jams"),
                    None => {}
                }
                printed.set(ctx, format!("{count} {note:?} {folded}"))
            },
        ))
    }
}

/// A printer that prints whatever it is asked.
pub(crate) fn mended() -> Printer {
    Printer(None)
}

fn printer() -> Driver {
    Driver::launch(Launch::headless(mended).name("printer")).expect("the printer starts")
}

fn has_printed(driver: &mut Driver, text: &str) {
    shows(driver, Locator::named(text), name(text));
}

/// A button says what its press takes, a press gives some of it and leaves the rest as it is filled, and a
/// press by hand gives nothing.
#[test]
fn a_button_is_pressed_with_arguments() {
    let mut driver = printer();
    let mut window = driver.main_window().expect("a window");
    let tree = window.read().expect("a tree");
    let mut nodes = tree.nodes.iter().map(flui_protocol::tree::Place::node);
    let button = nodes.find(|node| node.identifier.as_deref() == Some("print"));
    let line = element_line(button.expect("the button"), None, TextLimit::WHOLE);
    let takes =
        "invoke(count: 1..=12 = 1, note: text(..=20) = \"row 4\", folded: true|false = false)";
    assert!(line.contains(takes), "{line}");

    let print = || Locator::identifier("print");
    window
        .act::<method::ElementTap>(TapParams::new(print()))
        .expect("it is pressed");
    has_printed(&mut driver, "1 \"row 4\" false");
    let mut window = driver.main_window().expect("a window");
    let given = ArgumentValues::new().with("count", 12);
    let press = |given| ActParams::new(print(), ActionName::Invoke).arguments(given);
    window
        .act::<method::ElementPerformAction>(press(given.with("folded", true)))
        .expect("it prints them all");
    has_printed(&mut driver, "12 \"row 4\" true");

    let mut window = driver.main_window().expect("a window");
    let given = ArgumentValues::new().with("count", 13).with("size", 3);
    let refused = window.act::<method::ElementPerformAction>(press(given));
    let refused = refused.expect_err("there are twelve, of one size");
    assert_eq!(refused.code(), Some(ErrorCode::InvalidArgument));
    let says = "count takes 1..=12, not 13; there is no argument size";
    assert!(refused.to_string().contains(says), "{refused}");
    has_printed(&mut driver, "12 \"row 4\" true");
}

/// A trace of such a press is replayed, and the test made of it presses the button in the same way.
#[test]
fn a_press_with_arguments_is_done_again() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "printed");
    let options = TraceOptions::new(&dir).keep_text(true);
    let trace = record(&mut printer(), &dir, options, |driver| {
        let given = ArgumentValues::new().with("count", 3).with("note", "seat");
        let mut window = driver.main_window()?;
        let press = ActParams::new(Locator::identifier("print"), ActionName::Invoke);
        window.act::<method::ElementPerformAction>(press.arguments(given))?;
        Ok(())
    });
    let report = trace::replay(&trace, &mut printer()).expect("it is replayed");
    assert!(report.matched(), "{report:?}");
    let options = CodegenOptions::new("printed", "printer()");
    let test = trace::codegen(&trace, &options).expect("a test");
    let press = concat!(
        "t.semantics_action_with(&find::id(\"print\"), ActionName::Invoke, ArgumentValues::new()",
        ".with(\"count\", 3).with(\"note\", \"seat\"));"
    );
    assert!(test.contains(press), "{test}");
}

/// What an exploration of a printer with this fault does by presses with arguments and commands alone.
fn explore<'a>(untried: Untried) -> Explore<'a> {
    let launch = move || Launch::headless(move || Printer(Some(untried)));
    Explore::new(move || Driver::launch(launch()))
        .steps(120)
        .mix(Mix {
            press: 0,
            command: 1,
            ..Mix::KEYBOARD
        })
}

/// An exploration comes to the ends of what an operation takes, to letters nobody thought of and to two
/// arguments at once, and tells of those alone that the failure needs.
#[test]
fn an_exploration_finds_the_argument_that_fails() {
    type Fails = fn(&ArgumentValues) -> bool;
    let folds = |given: &ArgumentValues| {
        given.get("folded") == Some(&true.into()) && given.get("count") != Some(&1.into())
    };
    let is_not_ascii = |given: &ArgumentValues| matches!(given.get("note"), Some(ArgumentValue::Text(note)) if !note.is_ascii());
    let faults: [(Untried, &[&str], Fails); 3] = [
        (Untried::All, &["count"], |given| {
            given.get("count") == Some(&12.into())
        }),
        (Untried::Letters, &["note"], is_not_ascii),
        (Untried::SeveralFolded, &["count", "folded"], folds),
    ];
    for (untried, needed, fails) in faults {
        let explored = explore(untried).run().expect("the printer is explored");
        let [found] = explored.found.as_slice() else {
            panic!("{untried:?}: {explored}");
        };
        let [step] = found.steps.as_slice() else {
            panic!("{untried:?}: {explored}");
        };
        let Act::On(_, Gesture::Action { given, .. } | Gesture::Command { given, .. }) = &step.act
        else {
            panic!("{untried:?}: {explored}");
        };
        assert!(given.keys().eq(needed), "{untried:?}: {explored}");
        let values = &found.given[&0];
        assert!(
            values
                .iter()
                .map(|(name, _)| name)
                .eq(needed.iter().copied()),
            "{explored}"
        );
        assert!(fails(values), "{untried:?}: {explored}");
        assert!(explored.to_string().contains(needed[0]), "{explored}");
    }
}

/// What is left alone is pressed with no arguments either.
#[test]
fn an_avoided_button_is_not_pressed_with_arguments() {
    let avoided =
        |node: &Node| node.identifier.as_deref() == Some("print") || !node.commands.is_empty();
    let explored = explore(Untried::All).avoid(avoided).run();
    let explored = explored.expect("the printer is explored");
    assert!(explored.is_clean(), "{explored}");
}

/// A step keeps the place of a value and not the value: done again, it gives what the argument takes now, and
/// nothing for one that is gone.
#[test]
fn a_step_gives_what_an_argument_takes_when_it_is_taken() {
    let given = [("count", Sample::Most), ("colour", Sample::Most)];
    let given = given.map(|(name, sample)| (name.to_owned(), sample)).into();
    let action = ActionName::Invoke;
    let step = Step::on(
        Locator::identifier("print"),
        Gesture::Action { action, given },
    );
    let replayed = explore(Untried::All)
        .replay(&[step])
        .expect("it is replayed");
    let Some(Violation::Failed { entry, .. }) = &replayed.violation else {
        panic!("{replayed:?}");
    };
    let said = entry.message.as_deref().unwrap_or_default();
    assert!(said.contains("the roll ends"), "{replayed:?}");
}

/// Lets a room from a day on until another one, which is not before it.
#[derive(Clone, Intent)]
struct Let {
    #[argument(least = 1, most = 31)]
    from: u32,
    #[argument(least = self.from, most = 31)]
    until: u32,
    /// For so many people, of whom none fits.
    #[argument(least = 1, most = 0)]
    guests: Option<u32>,
}

/// Values that an operation refuses together are a step that could not be taken, and the exploration goes on past
/// it.
#[test]
fn values_refused_together_end_no_exploration() {
    #[derive(Clone, StatelessView)]
    struct Hotel;
    impl StatelessView for Hotel {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let room = Let {
                from: 3,
                until: 7,
                guests: None,
            };
            let button = RawButton::new(Text::new("Let")).performs(room);
            Actions::new(button).action(CallbackAction::new(|_, room: &Let| {
                assert!((room.from, room.until) != (1, 31), "the whole month");
            }))
        }
    }

    let explored = Explore::new(|| Driver::launch(Launch::headless(|| Hotel)))
        .steps(200)
        .mix(Mix {
            press: 0,
            command: 1,
            ..Mix::KEYBOARD
        })
        .run()
        .expect("no refusal ends it");
    let [found] = explored.found.as_slice() else {
        panic!("{explored}");
    };
    let month = ArgumentValues::new().with("from", 1).with("until", 31);
    assert_eq!(found.given[&0], month, "{explored}");
    assert!(explored.refused.is_empty(), "it took some: {explored}");
}

/// Says that it takes what a [`Let`] does, and takes nothing.
#[derive(Clone)]
struct Claims;

impl Intent for Claims {
    fn arguments(&self) -> Result<Vec<ArgumentForm>, WrongArguments> {
        let room = Let {
            from: 3,
            until: 7,
            guests: None,
        };
        room.arguments()
    }
}

/// An operation that takes none of the values it says it takes is no failure, and is named once.
#[test]
fn an_operation_that_refuses_all_it_is_given_is_named() {
    #[derive(Clone, StatelessView)]
    struct Desk;
    impl StatelessView for Desk {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let button = RawButton::new(Text::new("Let")).performs(Claims);
            Actions::new(button).action(CallbackAction::new(|_, _: &Claims| {}))
        }
    }

    let explored = Explore::new(|| Driver::launch(Launch::headless(|| Desk)))
        .steps(40)
        .mix(Mix {
            command: 1,
            ..Mix::KEYBOARD
        })
        .run()
        .expect("no refusal ends it");
    assert!(explored.is_clean(), "{explored}");
    assert_eq!(explored.refused.len(), 1, "{explored}");
    let told = explored.to_string();
    let (_, refused) = told
        .split_once("refused with all the values given:")
        .unwrap_or_else(|| panic!("{told}"));
    assert!(refused.contains("Let"), "{told}");
}

/// The failure is a test that gives the values, not the samples: kept beside this file, compiled and run
/// against the printer without the fault.
#[test]
fn a_failure_of_an_argument_is_written_as_a_test() {
    let of_a_command = |node: &Node| !node.commands.is_empty();
    let explored = explore(Untried::All).avoid(of_a_command).run();
    let explored = explored.expect("the printer is explored");
    let [found] = explored.found.as_slice() else {
        panic!("{explored}");
    };
    let start = "Launch::headless(crate::press_arguments::mended)";
    let options = CodegenOptions::new("the_roll_ends", start);
    let written = found.to_test(&options).expect("a test");
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/press_arguments_generated.rs");
    if std::env::var_os("FLUI_OVERWRITE").is_some() {
        std::fs::write(&kept, &written).expect("the kept test is written");
    }
    let held = std::fs::read_to_string(&kept).expect("the kept test");
    assert_eq!(
        written, held,
        "run this test with FLUI_OVERWRITE=1 to restate the kept one"
    );
}
