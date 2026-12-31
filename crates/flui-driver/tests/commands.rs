//! An application's commands: what an assistive technology is offered on an element beside its actions, read
//! and done by a driver.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use flui_driver::explore::{Act, Gesture, Mix, Step};
use flui_driver::protocol::act::EffectKind;
use flui_driver::protocol::error::ErrorCode;
use flui_driver::protocol::input::InputPath;
use flui_driver::protocol::semantics::SemanticsRole;
use flui_driver::protocol::tree::Node;
use flui_driver::trace::{self, CodegenOptions, TraceOptions};
use flui_driver::{
    ActParams, Driver, Error, Explore, InputPolicy, Launch, Locator, Role, TapParams, method,
};
use flui_view::prelude::*;
use flui_view::{EventContext, Signal, StatefulView, ViewState};
use flui_widgets::{
    ActionOutcome, Actions, Alternative, CallbackAction, Column, ControlSpec, DismissDirection,
    Dismissible, GestureAlternatives, GestureCommand, Intent, Semantics, SizedBox, Text,
};

use serde_json::json;

use crate::trace::{record, trace_dir};

/// Archives the named message.
#[derive(Clone, Copy, Debug)]
struct Archive(&'static str);
impl Intent for Archive {}

/// One row for each message, which a swipe archives.
#[derive(Clone, StatefulView)]
struct Inbox {
    /// Whether the last message cannot be archived.
    is_wrong: bool,
}

struct InboxState {
    messages: Signal<Vec<&'static str>>,
}

impl StatefulView for Inbox {
    type State = InboxState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        InboxState {
            messages: ctx.signal(vec!["Alice", "Bob"]),
        }
    }
}

impl ViewState<Inbox> for InboxState {
    fn build(&self, view: &Inbox, ctx: &dyn BuildContext) -> impl IntoView {
        let (messages, is_wrong) = (self.messages, view.is_wrong);
        let rows: Vec<BoxedView> = messages.with(ctx, |messages| {
            messages.iter().map(|name| row(name).boxed()).collect()
        });
        Actions::new(Column::new(rows)).action(CallbackAction::new(
            move |ctx, archive: &Archive| {
                messages.update(ctx, |messages| {
                    assert!(!is_wrong || messages.len() > 1, "the last one stays");
                    messages.retain(|name| *name != archive.0);
                })
            },
        ))
    }
}

fn row(name: &'static str) -> Dismissible {
    let archive = GestureCommand::new(format!("Archive {name}"), Archive(name));
    let control = ControlSpec::new(archive, SizedBox::new(16.0, 16.0).child(Text::new("x")));
    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(control))
        .expect("the label names the message")
        .target(name);
    Dismissible::new(
        alternatives,
        SizedBox::new(300.0, 50.0).child(Text::new(name)),
    )
    .direction(DismissDirection::Horizontal)
}

fn inbox() -> Launch {
    Launch::headless(|| Inbox { is_wrong: false })
}

/// The row of `name`: the text in it is what it is called by.
fn row_of(name: &str) -> Locator {
    Locator::named(name)
}

fn commands(driver: &mut Driver) -> Vec<String> {
    let tree = driver.main_window().expect("a window").read();
    let nodes = tree.expect("a tree").nodes;
    let offered = nodes.iter().map(|place| place.node().commands.clone());
    offered.flatten().collect()
}

/// A row says which command it offers and does it when asked, through the binding its swipe goes through. One
/// it does not offer is refused, and nothing is done.
#[test]
fn a_row_is_archived_by_the_command_it_offers() {
    let mut driver = Driver::launch(inbox()).expect("the inbox starts");
    assert_eq!(commands(&mut driver), ["Archive Alice", "Archive Bob"]);

    let mut window = driver.main_window().expect("a window");
    let refused = window
        .act::<method::ElementPerformAction>(ActParams::command(row_of("Bob"), "Archive Alice"))
        .expect_err("Bob is not Alice");
    assert_eq!(refused.code(), Some(ErrorCode::ActionUnsupported));
    assert!(!refused.may_have_run(), "{refused}");

    let done = window
        .act::<method::ElementPerformAction>(ActParams::command(row_of("Alice"), "Archive Alice"));
    assert_eq!(done.expect("it is archived").via, InputPath::Semantic);
    window
        .settle(Duration::from_secs(1))
        .expect("the row leaves");
    assert_eq!(commands(&mut driver), ["Archive Bob"]);
}

/// An application that offers a command and does nothing when asked says so in the answer, which an agent would
/// otherwise read as done, and the driver's own act fails. The element is found by the bare text of its name.
#[test]
fn a_command_that_did_nothing_is_declined() {
    #[derive(Clone, StatelessView)]
    struct Idle;
    impl StatelessView for Idle {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let row = Semantics::new().label("Alice");
            row.custom_action("Archive Alice", |_| ActionOutcome::NotPerformed)
                .child(SizedBox::new(80.0, 48.0))
        }
    }

    let mut driver = Driver::launch(Launch::headless(|| Idle)).expect("the app starts");
    let call = json!({
        "target": { "locator": { "name": "Alice" } }, "action": "command", "command": "Archive Alice",
    });
    let answer = driver.call_value("element.perform_action", call);
    let answer = answer.expect("the call is a right one");
    assert_eq!(answer["effect"]["kind"], "declined", "{answer}");

    let mut window = driver.main_window().expect("a window");
    let refused = window
        .act::<method::ElementPerformAction>(ActParams::command(row_of("Alice"), "Archive Alice"))
        .expect_err("it did not do it");
    assert!(matches!(refused, Error::Declined { .. }), "{refused:?}");
    assert!(!refused.may_have_run(), "{refused}");
    assert_eq!(
        refused.effect().map(|effect| effect.kind),
        Some(EffectKind::Declined)
    );
}

/// Only the application does a command, so a session held to a pointer's input is refused one, however it
/// is asked, and nothing is done.
#[test]
fn a_session_held_to_a_pointer_does_no_command() {
    let mut driver = Driver::launch(inbox())
        .expect("the inbox starts")
        .with_input_policy(InputPolicy::require(InputPath::Synthetic));
    let archive = || ActParams::command(row_of("Alice"), "Archive Alice");
    let mut window = driver.main_window().expect("a window");
    let by_window = window.act::<method::ElementPerformAction>(archive());
    let by_call = driver.call::<method::ElementPerformAction>(archive());
    for refused in [by_window, by_call] {
        let refused = refused.expect_err("no pointer does it");
        assert_eq!(refused.code(), Some(ErrorCode::NotSupported), "{refused}");
    }
    assert_eq!(commands(&mut driver).len(), 2);
}

/// The session's timeout is how long an act that names none waits, one the app itself holds included.
#[test]
fn an_act_the_app_holds_waits_as_long_as_the_session_says() {
    let mut driver = Driver::launch(inbox()).expect("the inbox starts");
    driver.set_timeout(Duration::from_millis(50));
    let began = Instant::now();
    let mut window = driver.main_window().expect("a window");
    let nobody = || row_of("Nobody");
    let command = ActParams::command(nobody(), "Archive Nobody");
    let command = window.act::<method::ElementPerformAction>(command);
    let tap = window.act::<method::ElementTap>(TapParams::new(nobody()));
    for missed in [command, tap] {
        let missed = missed.expect_err("nobody is there");
        assert_eq!(missed.code(), Some(ErrorCode::NotFound), "{missed}");
    }
    let took = began.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
}

/// Two commands of one label cannot be told apart, so neither is asked for: an exploration goes on past them,
/// and whoever asks is told why.
#[test]
fn two_commands_of_one_label_are_passed_over() {
    #[derive(Clone, StatelessView)]
    struct Doubled(Arc<AtomicU32>);
    impl StatelessView for Doubled {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            let does = |by: u32| {
                let done = Arc::clone(&self.0);
                move |_: &mut EventContext<'_>| {
                    done.fetch_add(by, Ordering::Relaxed);
                }
            };
            // Each `Semantics` has a handler of its own for its labels, and the two are one element.
            let inner = Semantics::new().custom_action("Mute", does(1));
            let inner = inner.child(SizedBox::new(200.0, 40.0));
            let outer = Semantics::new().container(true).label("Alice");
            let outer = outer.custom_action("Mute", does(1));
            outer.custom_action("Pin", does(100)).child(inner)
        }
    }

    let done = Arc::<AtomicU32>::default();
    let launch = || {
        let done = Arc::clone(&done);
        Driver::launch(Launch::headless(move || Doubled(Arc::clone(&done))))
    };
    let mut driver = launch().expect("it starts");
    assert_eq!(commands(&mut driver), ["Mute", "Pin", "Mute"]);
    let mut window = driver.main_window().expect("a window");
    let refused =
        window.act::<method::ElementPerformAction>(ActParams::command(row_of("Alice"), "Mute"));
    let refused = refused.expect_err("which one is not said");
    assert_eq!(refused.code(), Some(ErrorCode::Ambiguous), "{refused}");

    let explored = Explore::new(launch).steps(10).run();
    assert!(explored.expect("it is explored").is_clean());
    let done = done.load(Ordering::Relaxed);
    assert!(done > 0 && done % 100 == 0, "{done}");
}

/// What an exploration does by commands alone, in an inbox whose last message cannot be archived.
fn explore<'a>() -> Explore<'a> {
    let commands = Mix {
        command: 1,
        ..Mix::KEYBOARD
    };
    Explore::new(|| Driver::launch(Launch::headless(|| Inbox { is_wrong: true })))
        .steps(40)
        .mix(Mix {
            press: 0,
            ..commands
        })
}

/// An exploration does the commands it finds, says which it did and writes them into the test that shows the
/// failure.
#[test]
fn an_exploration_does_commands() {
    let explored = explore().run().expect("the inbox is explored");
    let [found] = explored.found.as_slice() else {
        panic!("{explored}");
    };
    assert_eq!(found.steps.len(), 2, "{explored}");
    let does = |step: &Step| matches!(&step.act, Act::On(_, Gesture::Command { .. }));
    assert!(found.steps.iter().all(does), "{explored}");
    let test = found.to_test(&CodegenOptions::new("the_last_one", "inbox()"));
    let test = test.expect("a test");
    assert!(test.contains(", \"Archive Bob\")"), "{test}");
}

fn is_named(node: &Node, role: Role, name: &str) -> bool {
    node.role == role && node.name.as_deref() == Some(name)
}

/// What is left alone is reached by no command: neither that of a row that holds it, nor one named as the
/// button is that would do the same.
#[test]
fn a_command_of_what_is_avoided_is_not_done() {
    type Takes = fn(&Node) -> bool;

    let by_the_row = explore().avoid(|node| node.name.as_deref() == Some("Bob"));
    let by_its_button = explore().avoid(|node| is_named(node, Role::Button, "Archive Bob"));
    for explore in [by_the_row, by_its_button] {
        let explored = explore.run().expect("the inbox is explored");
        assert!(explored.is_clean(), "{explored}");
    }

    let signed_out = Arc::<AtomicU32>::default();
    let avoids: [(Takes, bool); 5] = [
        (|_| false, false),
        (|node| is_named(node, Role::Button, "Sign out"), true),
        (|node| is_named(node, Role::MenuItem, "Sign out"), true),
        // It stands within what offers the command.
        (|node| node.identifier.as_deref() == Some("balance"), true),
        (|node| node.identifier.as_deref() == Some("help"), false),
    ];
    for (at, (avoid, is_left_alone)) in avoids.into_iter().enumerate() {
        signed_out.store(0, Ordering::Relaxed);
        let launch = || {
            let counted = Arc::clone(&signed_out);
            Driver::launch(Launch::headless(move || Account(Arc::clone(&counted))))
        };
        let explored = Explore::new(launch).steps(20).avoid(avoid).run();
        let explored = explored.expect("the account is explored");
        assert!(explored.is_clean(), "{at}: {explored}");
        let done = signed_out.load(Ordering::Relaxed);
        assert_eq!(done == 0, is_left_alone, "{at}: done {done} times");
    }
}

/// An account that is signed out by its command alone, as by an entry of a menu that is closed, and a group
/// beside it.
#[derive(Clone, StatelessView)]
struct Account(Arc<AtomicU32>);

impl StatelessView for Account {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let times = Arc::clone(&self.0);
        let part = |identifier: &str| {
            Semantics::new()
                .container(true)
                .role(SemanticsRole::Group)
                .identifier(identifier)
                .child(SizedBox::new(200.0, 40.0))
        };
        let account = Semantics::new()
            .container(true)
            .custom_action("Sign out", move |_ctx| {
                times.fetch_add(1, Ordering::Relaxed);
            })
            .child(part("balance"));
        Column::new(vec![account.boxed(), part("help").boxed()])
    }
}

/// A trace holds the command a row was asked for, and the test written from it does it again.
#[test]
fn codegen_writes_a_command() {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = trace_dir(&root, "archive");
    let mut driver = Driver::launch(inbox()).expect("the inbox starts");
    let trace = record(&mut driver, &dir, TraceOptions::new(&dir), |driver| {
        let mut window = driver.main_window()?;
        window.act::<method::ElementPerformAction>(ActParams::command(
            row_of("Alice"),
            "Archive Alice",
        ))?;
        Ok(())
    });
    let test = trace::codegen(&trace, &CodegenOptions::new("archives", "inbox()"));
    let test = test.expect("a test");
    let done = "t.command(&find::text(\"Alice\"), \"Archive Alice\");";
    assert!(test.contains(done), "{test}");
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the rows");
    assert!(
        !rows.contains("Archive Bob"),
        "what a row offers is the app's text"
    );
}
