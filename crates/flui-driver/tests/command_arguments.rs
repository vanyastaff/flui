//! A driver does an application's command with some fields of its intent set otherwise (ADR-0526), and what a
//! trace holds of it.

use std::convert::Infallible;
use std::fmt;
use std::str::FromStr;

use flui_driver::protocol::arguments::{ActionForm, ArgumentKind};
use flui_driver::protocol::error::ErrorCode;
use flui_driver::protocol::input_recording::REDACTED;
use flui_driver::trace::{self, CodegenOptions, Trace, TraceOptions};
use flui_driver::{ActParams, CommandCall, Driver, Error, Launch, Locator, method};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::{
    Actions, Alternative, CallbackAction, Column, ControlSpec, GestureAlternatives, GestureCommand,
    Intent, SizedBox, Text,
};

use serde_json::json;

use crate::trace::{record, trace_dir};
use crate::waits::{holds, is_named, shows};
use flui_testing::scenario::matcher::name;

/// A metal, whose reader has a fault.
#[derive(Clone)]
struct Metal(String);

impl fmt::Display for Metal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Metal {
    type Err = Infallible;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        assert!(text != "glass", "nobody thought of glass");
        Ok(Self(text.to_owned()))
    }
}

/// Opens a safe by its code, which the safe suggests, for some minutes.
#[derive(Clone, Intent)]
struct Open {
    #[argument]
    code: String,
    #[argument(least = 1, most = 90061)]
    minutes: u32,
    #[argument]
    quiet: bool,
    #[argument(parse, like = "brass")]
    key: Metal,
    /// Which of the shelves is open: a name that the protocol gives to something else.
    #[argument]
    cursor: u32,
}

/// A safe that says how it was opened.
#[derive(Clone, StatefulView)]
struct Safe;

struct SafeState {
    opened: Signal<String>,
}

impl StatefulView for Safe {
    type State = SafeState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SafeState {
            opened: ctx.signal("shut".to_owned()),
        }
    }
}

impl ViewState<Safe> for SafeState {
    fn build(&self, _view: &Safe, ctx: &dyn BuildContext) -> impl IntoView {
        let opened = self.opened;
        let filled = Open {
            code: "guest-code".to_owned(),
            minutes: 5,
            quiet: false,
            key: Metal("brass".to_owned()),
            cursor: 0,
        };
        let open = GestureCommand::new("Open the safe", filled);
        let control = SizedBox::new(24.0, 24.0).child(Text::new("+"));
        let row = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
            open, control,
        )))
        .expect("the label names the safe")
        .target("Safe")
        .child(SizedBox::new(300.0, 50.0).child(Text::new("Safe")));
        let state = self.opened.with(ctx, Clone::clone);
        Actions::new(Column::new((row, Text::new(state)))).action(CallbackAction::new(
            move |ctx, open: &Open| {
                let Open {
                    code,
                    minutes,
                    quiet,
                    ..
                } = open;
                opened.set(ctx, format!("{code} {minutes} {quiet}"))
            },
        ))
    }
}

fn safe() -> Driver {
    Driver::launch(Launch::headless(|| Safe).name("safe")).expect("the safe starts")
}

fn forms(driver: &mut Driver) -> Vec<ActionForm> {
    let tree = driver.main_window().expect("a window").read();
    let nodes = tree.expect("a tree").nodes;
    let forms = nodes.iter().flat_map(|place| place.node().forms.clone());
    forms.collect()
}

/// Open the safe with a code nobody else is told, once wrongly.
fn open(driver: &mut Driver) -> flui_driver::Result<()> {
    let mut window = driver.main_window()?;
    let call = CommandCall::new("Open the safe").with("code", "hunter2");
    let wrong = call.clone().with("minutes", 90_062).with("pin", 40_961);
    let refused = window
        .act::<method::ElementPerformAction>(ActParams::command(Locator::named("Safe"), wrong))
        .expect_err("it takes a day at most");
    assert_eq!(refused.code(), Some(ErrorCode::InvalidArgument));
    assert!(!refused.may_have_run(), "{refused}");
    let refused = refused.to_string();
    let says = "minutes takes 1..=90061, not 90062; there is no argument pin";
    assert!(refused.contains(says), "{refused}");
    window.act::<method::ElementPerformAction>(ActParams::command(
        Locator::named("Safe"),
        call.with("minutes", 47_116).with("quiet", true),
    ))?;
    let opened = "hunter2 47116 true";
    holds(driver, is_named(Locator::named(opened), opened))
}

/// An element says which arguments its command takes; the command is done with those of the call, and a call
/// that gives wrong ones is told of all of them at once, with nothing done.
#[test]
fn a_command_is_done_with_what_its_form_offers() {
    let mut driver = safe();
    let forms = forms(&mut driver);
    let [form] = forms.as_slice() else {
        panic!("{forms:?}");
    };
    assert_eq!(form.command.as_deref(), Some("Open the safe"));
    let names = form.arguments.iter().map(|argument| &*argument.name);
    assert_eq!(
        names.collect::<Vec<_>>(),
        ["code", "minutes", "quiet", "key", "cursor"]
    );
    assert!(matches!(form.arguments[2].kind, ArgumentKind::Flag));

    open(&mut driver).expect("the safe opens");
}

/// A value is read by the application's own code. Where that panics, the act fails as it does for a handler that
/// panics, nothing is done, and the next call is served.
#[test]
fn a_panic_in_the_reader_of_a_value_is_the_answer() {
    let mut driver = safe();
    let mut window = driver.main_window().expect("a window");
    let call = CommandCall::new("Open the safe").with("key", "glass");
    let failed = window
        .act::<method::ElementPerformAction>(ActParams::command(Locator::named("Safe"), call));
    assert!(matches!(failed, Err(Error::Platform { .. })), "{failed:?}");
    shows(&mut driver, Locator::named("shut"), name("shut"));
    open(&mut driver).expect("the next call opens it");
}

/// Record how the safe is opened.
fn recorded(root: &tempfile::TempDir, keep_text: bool) -> (Trace, String) {
    let dir = trace_dir(root, if keep_text { "kept" } else { "redacted" });
    let options = TraceOptions::new(&dir).keep_text(keep_text);
    let trace = record(&mut safe(), &dir, options, |driver| {
        driver.main_window()?.read()?;
        open(driver)
    });
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    (trace, rows)
}

/// A trace holds none of what was given: not in a call, a form, a kept tree or a refusal that quotes it, be
/// it a number or a text. So neither a replay nor a test can give it again, and both say so.
#[test]
fn a_trace_holds_no_value_of_an_argument() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let (trace, rows) = recorded(&root, false);
    // The trees kept beside the rows hold the form too, with what it is filled with.
    let trees = std::fs::read_dir(trace_dir(&root, "redacted").join("evidence")).expect("trees");
    let trees = trees.map(|tree| std::fs::read_to_string(tree.expect("a file").path()));
    let trees: String = trees.map(|tree| tree.expect("a tree")).collect();
    assert!(trees.contains("\"forms\""), "a form is in a kept tree");
    for value in ["hunter2", "47116", "90061", "90062", "40961", "guest-code"] {
        assert!(!trees.contains(value), "{value} is in a kept tree");
        // The locator of the test is the caller's own and stays: it quotes what the safe shows.
        let quoted = rows
            .lines()
            .filter(|row| !row.contains("hunter2 47116 true"));
        for row in quoted {
            assert!(!row.contains(value), "{value} is in {row}");
        }
    }
    let steps = trace.steps();
    let calls = steps
        .iter()
        .filter(|step| step.command.method == "element.perform_action");
    let given = calls.map(|step| &step.command.params["arguments"]);
    let given: Vec<_> = given.collect();
    let mark = REDACTED;
    assert_eq!(
        given,
        [
            &json!({ "code": mark, "minutes": mark, "pin": mark }),
            &json!({ "code": mark, "minutes": mark, "quiet": mark }),
        ],
        "the names are kept"
    );

    refuses_to_open_again(&trace);
}

/// An argument may have a name the protocol gives to something else. It is replaced as any other, so the call is
/// not taken for one without arguments.
#[test]
fn a_trace_keeps_that_an_argument_was_given() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "cursor");
    let trace = record(&mut safe(), &dir, TraceOptions::new(&dir), |driver| {
        let call = CommandCall::new("Open the safe").with("cursor", 3);
        let mut window = driver.main_window()?;
        window.act::<method::ElementPerformAction>(ActParams::command(
            Locator::named("Safe"),
            call,
        ))?;
        Ok(())
    });
    refuses_to_open_again(&trace);
    let steps = trace.steps();
    let given = steps
        .iter()
        .find_map(|step| step.command.params.get("arguments"));
    assert_eq!(given, Some(&json!({ "cursor": REDACTED })));
}

/// Neither a replay of `trace` nor the test made of it opens the safe, since what was given is not known.
fn refuses_to_open_again(trace: &Trace) {
    let report = trace::replay(trace, &mut safe()).expect("it is replayed");
    assert!(!report.matched());
    let refused = report.refused.expect("nothing says what to give");
    assert!(refused.reason.contains("redacted"), "{}", refused.reason);
    let test = trace::codegen(trace, &CodegenOptions::new("opened", "safe()")).expect("a test");
    assert!(!test.contains("t.command("), "{test}");
}

/// A trace that keeps the text gives the same arguments again, and the test made of it does too.
#[test]
fn a_trace_that_keeps_text_gives_the_arguments_again() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let (trace, _) = recorded(&root, true);
    let report = trace::replay(&trace, &mut safe()).expect("it is replayed");
    assert!(report.matched(), "{report:?}");

    let test = trace::codegen(&trace, &CodegenOptions::new("opened", "safe()")).expect("a test");
    let call = concat!(
        "t.command(&find::text(\"Safe\"), CommandCall::new(\"Open the safe\").with(\"code\", \"hunter2\")",
        ".with(\"minutes\", 47116).with(\"quiet\", true));"
    );
    let written: String = test.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(written.contains(call), "{test}");
    assert!(test.contains("CommandCall"), "{test}");
}
