//! An act answers with the application's code that ran for it (ADR-0496): the handlers, the keys
//! taken, the signals written and the views built again, each with its place in this file, or
//! that nobody of the application took it.

use std::sync::Arc;
use std::time::Duration;

use flui_foundation::sync::CrossThreadMutex;
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_protocol::method::{self, Method, WindowMethod};
use flui_protocol::{
    act::ActOutcome, act::ActParams, input::InputPath, input::InputPolicy, input::PressKeysParams,
    input::ScrollUntilVisibleParams, input::TapParams, input::TypeTextParams, locator::Locator,
    locator::Target, session::ClientRole, snapshot::Snapshot, trail::Trail, trail::TrailEntry,
    trail::TrailKind, wire::ActionName,
};
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::Signal;
use flui_view::dev_agent::{AgentWindow, DevAgentHook, WindowLease};
use flui_view::prelude::*;
use flui_widgets::{
    ActivateIntent, Alternative, Column, EditableText, Focus, GestureAlternatives, GestureCommand,
    GestureDetector, ListView, MenuPresenter, MenuSpec, RawButton, SizedBox, SwipeAction,
    SwipeActions, SwipeAlternative, Text, TextEditingController,
};

/// Buttons, a label and a field whose handlers' lines the tests look up by the comments on them.
#[derive(Clone, StatefulView)]
struct Desk;

struct DeskState {
    count: Signal<u32>,
}

impl StatefulView for Desk {
    type State = DeskState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        DeskState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Desk> for DeskState {
    fn build(&self, _view: &Desk, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        let rows = ListView::builder(100, 20.0, move |index| {
            let row = RawButton::new(Text::new(format!("Item {index}"))).on_pressed(|_| {});
            Some(SizedBox::new(200.0, 20.0).child(row).into_view().boxed())
        })
        .semantics_label("Items");
        Column::new(vec![
            Text::new(format!("{} so far", count.get(ctx)))
                .into_view()
                .boxed(),
            RawButton::new(Text::new("Add"))
                .on_pressed(move |ctx| {
                    // line above: handler
                    count.update(ctx, |n| *n += 1)?; // write
                    count.set(ctx, count.peek(ctx, |n| *n)? + 1) // write again
                })
                .into_view()
                .boxed(),
            Text::new("Nothing").into_view().boxed(),
            GestureDetector::new()
                .on_double_tap(|_ctx| {}) // twice
                .child(SizedBox::new(100.0, 20.0).child(Text::new("Twice")))
                .into_view()
                .boxed(),
            Focus::new(RawButton::new(Text::new("Keys")).on_pressed(|_| {}))
                .on_focus_change(|_ctx, _focused| {}) // focused
                .on_key_event(|_ctx, _event| KeyEventResult::Handled) // key
                .into_view()
                .boxed(),
            SizedBox::new(200.0, 100.0).child(rows).into_view().boxed(),
        ])
    }
}

/// The line of this file that ends with the comment `tag`.
fn line_of(tag: &str) -> u32 {
    let comment = format!("// {tag}");
    let line = include_str!("agent_trail.rs")
        .lines()
        .position(|line| line.ends_with(&comment))
        .unwrap_or_else(|| panic!("a line tagged `{tag}`"));
    u32::try_from(line).expect("a short file") + 1
}

/// Keeps the window the host hands it, as a tool serving agents does.
struct Windows(Arc<CrossThreadMutex<Option<AgentWindow>>>);

impl DevAgentHook for Windows {
    fn attach(&mut self) -> bool {
        true
    }

    fn window_opened(&mut self, window: AgentWindow) {
        *self.0.lock() = Some(window);
    }
}

/// The desk shown to an agent that drives it.
struct DeskSession {
    host: HeadlessHost,
    window: AgentWindow,
    lease: WindowLease,
    _agent: HeadlessDevAgent,
}

impl DeskSession {
    fn new() -> Self {
        Self::of(&Desk)
    }

    fn of(root: &(impl View + Clone + 'static)) -> Self {
        let windows = Arc::new(CrossThreadMutex::new(None));
        let mut agent = HeadlessDevAgent::attach(Windows(Arc::clone(&windows)));
        let mut host = HeadlessHost::new(HeadlessWindow::new(200, 400).with_text_input())
            .with_dev_agent(&mut agent);
        host.attach(root).expect("mount");
        let _ = host.pump(Duration::from_millis(16));
        let window = windows.lock().take().expect("the agent has its window");
        let _ = host.pump(Duration::from_millis(16));
        let lease = host
            .lease(&window, ClientRole::Driver)
            .expect("an open window leases its input");
        Self {
            host,
            window,
            lease,
            _agent: agent,
        }
    }

    /// The trail the act `M` answers with.
    fn act<M>(&mut self, params: M::Params) -> Trail
    where
        M: Method<Output = ActOutcome> + WindowMethod,
    {
        let mut asked = self.lease.call::<M>(params).expect("the inbox has room");
        for _ in 0..60 {
            let _ = self.host.pump(Duration::from_millis(16));
            if let Some(answer) = asked.try_take() {
                let outcome = answer.expect("the act runs");
                return outcome.trail.expect("an act answers its trail");
            }
        }
        panic!("no answer within 60 frames");
    }

    fn tap(&mut self, name: &str) -> Trail {
        self.act::<method::ElementTap>(TapParams::new(named(name)))
    }
}

fn named(name: &str) -> Target {
    Target::Locator(Locator::named(name))
}

/// Each entry's kind and its line in this file, 0 for one that has none.
fn lines(trail: &Trail) -> Vec<(TrailKind, u32)> {
    let line = |entry: &TrailEntry| {
        entry.at.as_ref().map_or(0, |at| {
            assert!(at.file.ends_with("agent_trail.rs"), "{at:?}");
            at.line
        })
    };
    let entries = trail.entries.iter();
    entries.map(|entry| (entry.kind, line(entry))).collect()
}

/// What pressing "Add" runs, in order.
fn adding() -> [(TrailKind, u32); 3] {
    [
        (TrailKind::Handler, line_of("line above: handler") - 1),
        (TrailKind::Write, line_of("write")),
        (TrailKind::Write, line_of("write again")),
    ]
}

/// A press answers with the handler, what it wrote and the view that shows it, by input and by the
/// semantics action alike; a semantics action asked for no reading answers before the frame that
/// builds.
#[test]
fn a_press_answers_with_the_lines_that_ran_for_it() {
    let mut desk_session = DeskSession::new();
    for trail in [
        desk_session.tap("Add"),
        desk_session.act::<method::ElementPerformAction>(
            ActParams::new(named("Add"), ActionName::Invoke).snapshot(Snapshot::Delta),
        ),
    ] {
        let ran = lines(&trail);
        assert_eq!(ran[..3], adding(), "{trail:?}");
        let [.., build] = trail.entries.as_slice() else {
            panic!("the view that reads the count builds: {trail:?}");
        };
        assert_eq!((ran.len(), build.kind), (4, TrailKind::Build), "{trail:?}");
        let name = build.name.as_deref().expect("a view has a name");
        assert!(name.ends_with("::Desk"), "{name}");
        assert_eq!(trail.entries[1].readers, Some(1));
        let handler = trail.entries[0].name.as_deref().expect("a name");
        assert!(handler.contains("DeskState"), "{handler}");
        assert!(!trail.is_unhandled());
    }

    let asked = ActParams::new(named("Add"), ActionName::Invoke);
    let trail = desk_session.act::<method::ElementPerformAction>(asked);
    assert_eq!(lines(&trail), adding());
}

/// An act's trail begins at the act: nothing of the press before it is in the next one's.
#[test]
fn an_input_nobody_takes_says_so() {
    let mut desk_session = DeskSession::new();
    let pressed = desk_session.tap("Add");
    let last = pressed.entries.last().expect("a press runs code").id;

    let inert = desk_session.tap("Nothing");
    assert!(inert.is_unhandled(), "{inert:?}");
    assert_eq!(lines(&inert), []);
    assert_eq!(inert.since, Some(last));

    let window = desk_session.window.id();
    let key = desk_session
        .act::<method::ElementPressKeys>(PressKeysParams::new(window, vec!["Shift+F5".to_owned()]));
    assert_eq!(lines(&key), [(TrailKind::Key, 0)], "Shift says nothing");
    assert_eq!(key.entries[0].taken, Some(false));
    assert!(key.is_unhandled(), "{key:?}");
}

/// Keys pressed to an element: what focusing it ran is of the act too.
#[test]
fn a_key_somebody_takes_says_so() {
    let mut desk_session = DeskSession::new();
    let mut keys = PressKeysParams::new(desk_session.window.id(), vec!["F5".to_owned()]);
    keys.target = Some(named("Keys"));
    keys.options.via = Some(InputPolicy::prefer(InputPath::Semantic));
    let trail = desk_session.act::<method::ElementPressKeys>(keys);
    let key = trail
        .entries
        .iter()
        .find(|entry| entry.kind == TrailKind::Key);
    assert_eq!(key.and_then(|key| key.taken), Some(true), "{trail:?}");
    assert!(!trail.is_unhandled());
    let ran = lines(&trail);
    for tag in ["focused", "key"] {
        let entry = (TrailKind::Handler, line_of(tag));
        assert!(ran.contains(&entry), "{tag}: {trail:?}");
    }
}

/// Text typed into a field that had no focus: the act that types answers for the focus it moved and
/// for the field's own callback, in that order.
#[test]
fn typing_answers_with_what_the_focus_and_the_text_ran() {
    let field = EditableText::new(
        TextEditingController::new(),
        FocusNode::with_debug_label("typed"),
    )
    .semantic_label("Note")
    .on_changed(|_ctx, _text| {}); // changed
    let row = Focus::new(SizedBox::new(200.0, 30.0).child(field)).on_focus_change(|_ctx, _on| {}); // entered
    let mut desk_session = DeskSession::of(&row.into_view().boxed());
    let typed = TypeTextParams::new(named("Note"), "ab");
    let trail = desk_session.act::<method::ElementTypeText>(typed);
    let ran = lines(&trail);
    let at = |tag| {
        let entry = (TrailKind::Handler, line_of(tag));
        ran.iter().position(|ran| *ran == entry)
    };
    let (entered, changed) = (at("entered"), at("changed"));
    assert!(entered.is_some() && entered < changed, "{trail:?}");
}

/// One tap of a double tap runs nothing yet, so its answer says that a gesture waits and not that
/// nobody took it; two run the handler.
#[test]
fn a_gesture_that_still_waits_is_not_called_unhandled() {
    let mut desk_session = DeskSession::new();
    let once = desk_session.tap("Twice");
    assert_eq!(lines(&once), []);
    assert!(once.input_waits && !once.is_unhandled(), "{once:?}");

    for _ in 0..60 {
        let _ = desk_session.host.pump(Duration::from_millis(16));
    }
    let twice = desk_session.act::<method::ElementDoubleTap>(TapParams::new(named("Twice")));
    assert_eq!(lines(&twice), [(TrailKind::Handler, line_of("twice"))]);
    assert!(!twice.input_waits, "{twice:?}");
}

/// A search that shows its element at once, and one that scrolls to it, answer their trail too. Each step
/// of the second is a wheel gesture that has ended, so no input of it waits.
#[test]
fn a_scroll_answers_its_trail() {
    let mut desk_session = DeskSession::new();
    let last = desk_session
        .tap("Add")
        .entries
        .last()
        .expect("a press runs")
        .id;
    for name in ["Item 0", "Item 12"] {
        let search = ScrollUntilVisibleParams::new(named("Items"), Locator::named(name));
        let trail = desk_session.act::<method::ElementScrollUntilVisible>(search);
        assert_eq!(trail.since, Some(last), "{name}: {trail:?}");
        assert_eq!(lines(&trail), [], "{name}");
        assert!(trail.is_unhandled(), "{name}: {trail:?}");
    }
}

/// A context menu's presenter is a callback of the application's as any other, whichever way a widget
/// takes it: the act that opens the menu names it, though it writes nothing.
#[test]
fn a_context_menus_presenter_is_named() {
    let delete = || GestureCommand::new("Delete", ActivateIntent);
    let child = || SizedBox::new(100.0, 50.0).child(Text::new("Alice"));
    let menu = MenuSpec::new(delete(), |_ctx, _request| {}); // spec's
    let menu = GestureAlternatives::try_new(Alternative::ContextMenu(menu))
        .expect("one labelled command")
        .target("Alice")
        .child(child());
    let presenter = MenuPresenter::new(|_ctx, _request| {}); // one of its own
    let swiped = SwipeActions::try_new(
        child(),
        [],
        [SwipeAction::new(delete(), Text::new("Delete"))],
        SwipeAlternative::PresentedMenu(presenter),
    )
    .expect("one labelled action")
    .target("Alice");
    for (row, tag) in [
        (menu.into_view().boxed(), "spec's"),
        (swiped.into_view().boxed(), "one of its own"),
    ] {
        let mut desk_session = DeskSession::of(&row);
        let asked = ActParams::new(named("Alice"), ActionName::ShowContextMenu);
        let trail = desk_session.act::<method::ElementPerformAction>(asked);
        let presenter = (TrailKind::Handler, line_of(tag));
        assert_eq!(lines(&trail), [presenter], "{tag}: {trail:?}");
    }
}
