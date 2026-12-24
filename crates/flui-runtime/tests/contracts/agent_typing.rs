//! The acts that type (ADR-0400 §2): `element.type_text` and `element.press_keys` send their input
//! once the keyboard focus is on their target, and answer with what the field then holds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::Listenable as _;
use flui_interaction::events::{Code, Key, NamedKey};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_interaction::testing::input::KeyEventBuilder;
use flui_painting::styling::Color;
use flui_platform::PlatformInput;
use flui_protocol::act::{
    ActOutcome, ActParams, ActionabilityCheck, ActionabilityParams, EffectKind,
};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{
    GestureOptions, InputKind, InputPath, InputPolicy, JournalParams, PressKeysParams, TypeMode,
    TypeTextParams,
};
use flui_protocol::locator::{LocateParams, Locator, Target};
use flui_protocol::method;
use flui_protocol::session::ClientRole;
use flui_protocol::snapshot::Snapshot;
use flui_protocol::wire::ActionName;
use flui_scheduler::PostFrameHandle;
use flui_testing::host::{HeadlessDevAgent, HeadlessHost, HeadlessWindow};
use flui_view::Signal;
use flui_view::dev_agent::{AgentWindow, WindowLease};
use flui_view::prelude::*;
use flui_widgets::{
    ActionOutcome, ColoredBox, Column, EditableText, Focus, Positioned, RawButton, Semantics,
    SizedBox, Stack, Text, TextEditingController,
};

use crate::agent_gesture_composition::{answered, ask, shown};

/// Two fields, "First" and "Last", a password field "Secret", a button "Go" that counts its
/// presses, and a text "Heading".
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct Form {
    first: TextEditingController,
    last: TextEditingController,
    secret: TextEditingController,
    pressed: Rc<Cell<u32>>,
    first_focus: Rc<FocusNode>,
    last_focus: Rc<FocusNode>,
    secret_focus: Rc<FocusNode>,
    /// Callbacks after a frame, once the form is mounted.
    frames: Rc<RefCell<Option<PostFrameHandle>>>,
}

impl Form {
    /// The form, "First" holding `first`.
    fn holding(first: &str) -> Self {
        Self {
            first: TextEditingController::with_text(first),
            last: TextEditingController::new(),
            secret: TextEditingController::new(),
            pressed: Rc::default(),
            first_focus: FocusNode::with_debug_label("first"),
            last_focus: FocusNode::with_debug_label("last"),
            secret_focus: FocusNode::with_debug_label("secret"),
            frames: Rc::default(),
        }
    }
}

impl StatelessView for Form {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let row = |field: EditableText| SizedBox::new(200.0, 30.0).child(field).into_view().boxed();
        let pressed = Rc::clone(&self.pressed);
        Column::new(vec![
            row(
                EditableText::new(self.first.clone(), Rc::clone(&self.first_focus))
                    .semantic_label("First"),
            ),
            row(
                EditableText::new(self.last.clone(), Rc::clone(&self.last_focus))
                    .semantic_label("Last"),
            ),
            row(
                EditableText::new(self.secret.clone(), Rc::clone(&self.secret_focus))
                    .semantic_label("Secret")
                    .obscure_text(true),
            ),
            RawButton::new(Text::new("Go"))
                .on_pressed(move |_| pressed.set(pressed.get() + 1))
                .into_view()
                .boxed(),
            Text::new("Heading").into_view().boxed(),
            AfterFrames(Rc::clone(&self.frames)).into_view().boxed(),
        ])
    }
}

/// Shows nothing, and keeps the handle its tree's callbacks after a frame go through.
#[derive(Clone, StatefulView)]
struct AfterFrames(Rc<RefCell<Option<PostFrameHandle>>>);

struct AfterFramesState;

impl StatefulView for AfterFrames {
    type State = AfterFramesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.0.borrow_mut() = ctx.post_frame_handle();
        AfterFramesState
    }
}

impl ViewState<AfterFrames> for AfterFramesState {
    fn build(&self, _: &AfterFrames, _: &dyn BuildContext) -> impl IntoView {
        SizedBox::shrink()
    }
}

/// Run `then` after every frame.
fn after_every_frame(frames: PostFrameHandle, then: Rc<dyn Fn()>) {
    let again = frames.clone();
    let _ = frames.schedule(move |_| {
        then();
        after_every_frame(again, then);
    });
}

/// A form shown, the driver's lease on its input, and the form's own handles.
struct Rig {
    host: HeadlessHost,
    _agent: HeadlessDevAgent,
    window: AgentWindow,
    lease: WindowLease,
    form: Form,
}

impl Rig {
    fn holding(first: &str) -> Self {
        let form = Form::holding(first);
        let (host, agent, window, lease) =
            shown(HeadlessWindow::new(240, 240).with_text_input(), &form);
        Self {
            host,
            _agent: agent,
            window,
            lease,
            form,
        }
    }

    /// The answer to `element.type_text` of `text` into the field `name`, as `mode` says.
    fn types(&mut self, name: &str, text: &str, mode: TypeMode) -> Result<ActOutcome, ErrorObject> {
        self.type_text(TypeTextParams::new(named(name), text).mode(mode))
    }

    fn type_text(&mut self, params: TypeTextParams) -> Result<ActOutcome, ErrorObject> {
        let mut typed = ask::<method::ElementTypeText>(&self.lease, params);
        answered(&mut self.host, &mut typed, 60).0
    }

    /// The answer to `element.press_keys` of `keys` on `name`, with `options`.
    fn presses(
        &mut self,
        name: &str,
        keys: &[&str],
        options: GestureOptions,
    ) -> Result<ActOutcome, ErrorObject> {
        let keys = keys.iter().map(|key| (*key).to_owned()).collect();
        let mut params = PressKeysParams::new(self.window.id(), keys);
        params.target = Some(named(name));
        params.options = options;
        let mut pressed = ask::<method::ElementPressKeys>(&self.lease, params);
        answered(&mut self.host, &mut pressed, 500).0
    }

    /// The kinds of the journal's entries `outcome` names.
    fn made(&mut self, outcome: &ActOutcome) -> Vec<InputKind> {
        let span = outcome.observed.expect("its input was journaled");
        let mut read = self
            .host
            .lease(&self.window, ClientRole::Observer)
            .expect("an observer's lease")
            .call::<method::InputJournal>(JournalParams::new(self.window.id()))
            .expect("the inbox has room");
        let journal = answered(&mut self.host, &mut read, 2)
            .0
            .expect("the journal is read");
        journal
            .entries
            .iter()
            .filter(|entry| (span.from..=span.to).contains(&entry.seq))
            .map(|entry| entry.kind)
            .collect()
    }
}

fn named(name: &str) -> Target {
    Target::Locator(Locator::named(name))
}

/// The text takes the place of all the field holds, wherever the caret stands, so the call made
/// twice leaves the field as the call made once does; an empty text clears the field; and each
/// answer names what the field holds then.
#[test]
fn text_replaces_what_the_field_holds_and_a_repeat_changes_nothing() {
    let mut rig = Rig::holding("Ada");
    for text in ["Grace", "Grace", "", "日本"] {
        let outcome = rig
            .types("First", text, TypeMode::Replace)
            .unwrap_or_else(|refused| panic!("{text:?} is typed: {refused:?}"));
        assert_eq!(rig.form.first.text(), text);
        assert_eq!(outcome.effect.kind, EffectKind::Ran, "{outcome:?}");
        assert_eq!(
            outcome.value.as_deref().unwrap_or_default(),
            text,
            "{outcome:?}"
        );
    }
    assert_eq!(rig.form.last.text(), "", "the other field is untouched");
}

/// `insert` commits at the caret, over what is selected: a field that has the focus keeps it, and
/// so the caret an earlier call placed, where a tap would have moved it.
#[test]
fn inserted_text_goes_in_at_the_caret_an_earlier_call_placed() {
    let mut rig = Rig::holding("Ada");
    rig.presses("First", &["Home"], GestureOptions::default())
        .expect("the caret moves to the start");
    let outcome = rig
        .types("First", "Dr ", TypeMode::Insert)
        .expect("the text is typed");
    assert_eq!(rig.form.first.text(), "Dr Ada");
    assert_eq!(outcome.value.as_deref(), Some("Dr Ada"), "{outcome:?}");
    assert_eq!(
        rig.made(&outcome),
        [InputKind::Text],
        "no tap moved the caret"
    );
}

/// What a password field holds stays unsaid.
#[test]
fn an_answer_names_no_value_of_a_password_field() {
    let mut rig = Rig::holding("");
    let outcome = rig
        .types("Secret", "hunter2", TypeMode::Replace)
        .expect("the password is typed");
    assert_eq!(rig.form.secret.text(), "hunter2");
    assert_ne!(outcome.value.as_deref(), Some("hunter2"), "{outcome:?}");
}

/// Keys reach a button through its own focus action, whatever path the call names, so a chord is
/// all that presses it; a target that takes no focus is refused, with nothing tapped or sent.
#[test]
fn keys_give_a_button_the_focus_without_pressing_it() {
    for via in [None, Some(InputPolicy::require(InputPath::Synthetic))] {
        let mut rig = Rig::holding("");
        let mut options = GestureOptions::default();
        options.via = via;
        options.timeout_ms = Some(300);
        let outcome = rig
            .presses("Go", &["Enter"], options)
            .expect("the key is pressed");
        assert_eq!(
            rig.form.pressed.get(),
            1,
            "{via:?}: Enter pressed Go, and nothing else did"
        );
        assert_eq!(rig.made(&outcome), [InputKind::KeyDown, InputKind::KeyUp]);

        let refused = rig
            .presses("Heading", &["Enter"], options)
            .expect_err("a text takes no focus");
        assert_eq!(
            refused.failed,
            Some(ActionabilityCheck::Focused),
            "{refused:?}"
        );
        assert_eq!(refused.effect, None, "nothing went out: {refused:?}");
        assert_eq!(rig.form.pressed.get(), 1, "{via:?}: Go kept the focus");
    }
}

/// Text aimed at what takes none is refused, naming the check that never held, and lands nowhere:
/// a tap on a button or a plain text gives neither the focus, and a button that takes the focus
/// takes no text.
#[test]
fn text_aimed_at_no_field_is_refused_and_typed_nowhere() {
    let mut rig = Rig::holding("");
    rig.types("Last", "kept", TypeMode::Replace)
        .expect("the text is typed");
    for (name, path, failed) in [
        ("Heading", InputPath::Synthetic, ActionabilityCheck::Focused),
        ("Go", InputPath::Synthetic, ActionabilityCheck::Focused),
        ("Go", InputPath::Semantic, ActionabilityCheck::Editable),
    ] {
        let case = format!("{name} by {path:?}");
        let mut params = TypeTextParams::new(named(name), "lost");
        params.options.via = Some(InputPolicy::prefer(path));
        params.options.timeout_ms = Some(300);
        let refused = rig.type_text(params).expect_err("no field is there");
        assert_eq!(
            refused.code,
            ErrorCode::NotActionable,
            "{case}: {refused:?}"
        );
        assert_eq!(refused.failed, Some(failed), "{case}: {refused:?}");
        assert_eq!(
            refused.effect.as_ref().map(|effect| effect.kind),
            Some(EffectKind::Incidental),
            "{case}: the focus was asked for: {refused:?}"
        );
        assert_eq!(rig.form.last.text(), "kept", "{case}");
        assert_eq!(rig.form.first.text(), "", "{case}");
    }
}

/// The delta an act asked for spans its focus too, and the field's value comes beside it.
#[test]
fn the_reading_an_act_that_types_asked_for_starts_before_its_focus() {
    let mut rig = Rig::holding("");
    let mut params = TypeTextParams::new(named("First"), "Ada");
    params.options.snapshot = Snapshot::Delta;
    let outcome = rig.type_text(params).expect("the text is typed");
    assert_eq!(outcome.value.as_deref(), Some("Ada"), "{outcome:?}");
    let delta = format!("{:?}", outcome.snapshot.expect("the delta it asked for"));
    assert!(delta.contains("focused"), "the focus moved in it: {delta}");
}

/// In a window that draws no frame, no reading of a semantics action ever comes: the action is
/// answered once a frame's time has passed, naming the reading as failed, where it waited for the
/// caller's own timeout.
#[test]
fn an_action_in_a_window_that_draws_nothing_is_answered_without_its_reading() {
    let mut rig = Rig::holding("");
    rig.host.set_window_visible(false);
    let _ = rig.host.pump(Duration::from_millis(16));
    let hidden = rig.host.clock().elapsed();
    let mut params = ActParams::new(named("Go"), ActionName::Invoke);
    params.snapshot = Snapshot::Delta;
    let mut pressed = ask::<method::ElementPerformAction>(&rig.lease, params);
    let Some(answer) = rig.host.run_until_answered(
        &mut pressed,
        Duration::from_millis(16),
        Duration::from_secs(5),
    ) else {
        panic!("answered while the window draws nothing");
    };
    let outcome = answer.expect("the action ran");
    assert_eq!(rig.form.pressed.get(), 1);
    assert_eq!(outcome.effect.kind, EffectKind::Ran, "{outcome:?}");
    assert!(outcome.readback_failed, "{outcome:?}");
    let took = rig.host.clock().elapsed().saturating_sub(hidden);
    assert!(took < Duration::from_millis(100), "answered in {took:?}");
}

/// Acts asked for together each type into their own target, whichever is asked for first: one
/// moves the focus at a time, and its input goes out before the next one moves it on.
#[test]
fn acts_asked_for_together_each_type_into_their_own_target() {
    for semantic in [false, true] {
        for keys_first in [false, true] {
            let case = format!("semantic: {semantic}, keys first: {keys_first}");
            let mut rig = Rig::holding("Ada");
            let mut options = GestureOptions::default();
            options.via = semantic.then(|| InputPolicy::prefer(InputPath::Semantic));
            let text = |name: &str, text: &str| {
                let mut params = TypeTextParams::new(named(name), text);
                params.options = options;
                params
            };
            let mut keys = PressKeysParams::new(rig.window.id(), vec!["Enter".to_owned()]);
            keys.target = Some(named("Go"));
            let keys = |rig: &Rig| ask::<method::ElementPressKeys>(&rig.lease, keys.clone());
            let mut asked = Vec::new();
            if keys_first {
                asked.push(keys(&rig));
            }
            for (name, typed) in [("First", "Grace"), ("Last", "Hopper"), ("Secret", "cobol")] {
                asked.push(ask::<method::ElementTypeText>(
                    &rig.lease,
                    text(name, typed),
                ));
            }
            if !keys_first {
                asked.push(keys(&rig));
            }
            for act in &mut asked {
                let outcome = match act.try_take() {
                    Some(answer) => answer,
                    None => answered(&mut rig.host, act, 200).0,
                };
                outcome.unwrap_or_else(|refused| panic!("{case}: {refused:?}"));
            }
            assert_eq!(rig.form.first.text(), "Grace", "{case}");
            assert_eq!(rig.form.last.text(), "Hopper", "{case}");
            assert_eq!(rig.form.secret.text(), "cobol", "{case}");
            assert_eq!(rig.form.pressed.get(), 1, "{case}");
        }
    }
}

/// An act finds the focus on its target and types there though the keys asked for ahead of it move
/// the focus on first: it gives the target the focus again, and does not hold out for its return.
#[test]
fn keys_asked_for_first_do_not_take_the_focus_a_later_act_found() {
    for (target, keys) in [(None, vec!["Tab"]), (Some("First"), vec!["End", "Tab"])] {
        let mut rig = Rig::holding("Ada");
        rig.types("First", "Grace", TypeMode::Replace)
            .expect("the text is typed");
        let keys = keys.into_iter().map(str::to_owned).collect();
        let mut keys = PressKeysParams::new(rig.window.id(), keys);
        keys.target = target.map(named);
        let mut pressed = ask::<method::ElementPressKeys>(&rig.lease, keys);
        let params = TypeTextParams::new(named("First"), "Ada").mode(TypeMode::Insert);
        let mut typed = ask::<method::ElementTypeText>(&rig.lease, params);
        answered(&mut rig.host, &mut typed, 60)
            .0
            .unwrap_or_else(|refused| panic!("after keys on {target:?}: {refused:?}"));
        pressed
            .try_take()
            .expect("the keys were answered")
            .expect("Tab is pressed");
        let texts = [&rig.form.first, &rig.form.last].map(TextEditingController::text);
        assert!(texts[0].contains("Ada"), "keys on {target:?}: {texts:?}");
        assert_eq!(texts[1], "", "keys on {target:?}");
    }
}

/// An act that finds the focus on its target at its last attempt is given the frame it types in,
/// as one that has to move the focus is.
#[test]
fn an_act_with_no_time_types_into_the_field_that_has_the_focus() {
    let mut rig = Rig::holding("Ada");
    for text in ["Grace", "Hopper"] {
        let mut params = TypeTextParams::new(named("First"), text);
        params.options.timeout_ms = Some(0);
        params.options.force = true;
        rig.type_text(params)
            .unwrap_or_else(|refused| panic!("{text}: {refused:?}"));
        assert_eq!(rig.form.first.text(), text);
    }
}

/// The focus an app moves on by itself takes no text with it: moved after the frame that showed it
/// on the field, or by a listener of the field as all it holds is selected, the act types nowhere
/// and says that the focus was not on its target.
#[test]
fn text_never_follows_a_focus_the_app_moves_on() {
    /// Moves the focus from "First" to "Last", once.
    fn passes_on(form: &Form) -> impl Fn() + 'static {
        let (from, to) = (Rc::clone(&form.first_focus), Rc::clone(&form.last_focus));
        move || {
            if from.has_primary_focus() {
                let _ = to.request_focus();
            }
        }
    }
    for after_the_frame in [true, false] {
        let case = format!("after the frame: {after_the_frame}");
        let mut rig = Rig::holding("Ada");
        rig.types("Last", "kept", TypeMode::Replace)
            .expect("the text is typed");
        rig.presses("Go", &["Enter"], GestureOptions::default())
            .expect("the focus leaves the fields");
        let pass_on = passes_on(&rig.form);
        let _listening = if after_the_frame {
            let frames = rig
                .form
                .frames
                .borrow()
                .clone()
                .expect("the form is mounted");
            after_every_frame(frames, Rc::new(pass_on));
            None
        } else {
            let first = rig.form.first.clone();
            Some(rig.form.first.listen(Rc::new(move || {
                if first.selection() == (0..first.text().len()) {
                    pass_on();
                }
            })))
        };
        let mut params = TypeTextParams::new(named("First"), "lost");
        params.options.timeout_ms = Some(300);
        let refused = rig.type_text(params).expect_err("the focus went on");
        assert_eq!(
            refused.failed,
            Some(ActionabilityCheck::Focused),
            "{case}: {refused:?}"
        );
        assert_eq!(
            refused.effect.as_ref().map(|effect| effect.kind),
            Some(EffectKind::Incidental),
            "{case}: {refused:?}"
        );
        assert_eq!(rig.form.first.text(), "Ada", "{case}");
        assert_eq!(rig.form.last.text(), "kept", "{case}");
    }
}

/// `force` skips what a pointer needs, never whose text it is: aimed at a button, a forced text is
/// refused and leaves the field that has the focus alone.
#[test]
fn a_forced_text_is_not_typed_into_another_field() {
    let mut rig = Rig::holding("Ada");
    rig.types("Last", "kept", TypeMode::Replace)
        .expect("the text is typed");
    let mut params = TypeTextParams::new(named("Heading"), "lost");
    params.options.force = true;
    params.options.timeout_ms = Some(300);
    let refused = rig.type_text(params).expect_err("no field is there");
    assert_eq!(refused.code, ErrorCode::NotActionable, "{refused:?}");
    assert_eq!(rig.form.last.text(), "kept");
    assert_eq!(rig.form.first.text(), "Ada");
}

/// A point names no element: the text goes to the field its tap gave the focus, or the one that had
/// it and is under the point, and the answer names what it holds; a point on nothing that takes
/// the focus types nowhere, whatever field has it.
#[test]
fn text_at_a_point_goes_to_the_field_there_or_nowhere() {
    let mut rig = Rig::holding("Ada");
    let window = rig.window.id();
    let into = |y: f64, text: &str| {
        let at = LogicalPoint::new(20.0, y);
        let mut params = TypeTextParams::new(Target::Point { window, at }, text);
        params.options.timeout_ms = Some(300);
        params
    };
    // The fields are 30 high, one under the other, and the heading is under the button.
    for (y, text) in [(45.0, "Hopper"), (45.0, "Lovelace"), (15.0, "Grace")] {
        let outcome = rig.type_text(into(y, text)).expect("a field is there");
        assert_eq!(outcome.value.as_deref(), Some(text), "{outcome:?}");
    }
    assert_eq!(rig.form.first.text(), "Grace");
    assert_eq!(rig.form.last.text(), "Lovelace");
    let refused = rig
        .type_text(into(235.0, "lost"))
        .expect_err("nothing is there");
    assert_eq!(
        refused.failed,
        Some(ActionabilityCheck::Focused),
        "{refused:?}"
    );
    assert_eq!(rig.form.first.text(), "Grace", "the field with the focus");
}

/// A point is where a pointer reaches: under a button that covers half of the field that has the
/// focus, the tap presses the button, and the text goes nowhere.
#[test]
fn text_at_a_point_something_covers_is_not_typed_under_it() {
    #[derive(Clone, StatelessView)]
    struct HalfCovered(TextEditingController, Rc<FocusNode>, Rc<Cell<u32>>);

    impl StatelessView for HalfCovered {
        fn build(&self, _: &dyn BuildContext) -> impl IntoView {
            let pressed = Rc::clone(&self.2);
            Stack::new((
                SizedBox::new(200.0, 30.0).child(
                    EditableText::new(self.0.clone(), Rc::clone(&self.1)).semantic_label("Name"),
                ),
                Positioned::new(
                    SizedBox::new(100.0, 30.0).child(
                        RawButton::new(Text::new("Clear"))
                            .on_pressed(move |_| pressed.set(pressed.get() + 1)),
                    ),
                )
                .left(100.0)
                .top(0.0),
            ))
        }
    }

    let form = HalfCovered(
        TextEditingController::with_text("Ada"),
        FocusNode::with_debug_label("name"),
        Rc::default(),
    );
    let (mut host, _agent, window, lease) =
        shown(HeadlessWindow::new(240, 240).with_text_input(), &form);
    let mut types_at = |x: f64, text: &str| {
        let at = LogicalPoint::new(x, 15.0);
        let window = window.id();
        let mut params = TypeTextParams::new(Target::Point { window, at }, text);
        params.options.timeout_ms = Some(300);
        let mut typed = ask::<method::ElementTypeText>(&lease, params);
        answered(&mut host, &mut typed, 60).0
    };
    types_at(20.0, "Grace").expect("the field shows there");
    assert_eq!(form.0.text(), "Grace");
    let refused = types_at(150.0, "lost").expect_err("the button is there");
    assert_eq!(form.2.get(), 1, "the tap pressed the button");
    assert_eq!(
        refused.failed,
        Some(ActionabilityCheck::Focused),
        "{refused:?}"
    );
    assert!(form.1.has_primary_focus(), "the field kept the focus");
    assert_eq!(form.0.text(), "Grace");
}

/// A point has the focus its own tap gave it, not one a key moved: a Tab that plays before the tap
/// or after it takes no text with it.
#[test]
fn text_at_a_point_follows_no_focus_a_key_moved() {
    for before in [true, false] {
        let mut rig = Rig::holding("Ada");
        rig.types("First", "Grace", TypeMode::Replace)
            .expect("the text is typed");
        let window = rig.window.id();
        let tab = || {
            let keys = PressKeysParams::new(window, vec!["Tab".to_owned()]);
            ask::<method::ElementPressKeys>(&rig.lease, keys)
        };
        // Before the tap: on the heading, which takes no focus. After it: on "Last".
        let at = LogicalPoint::new(20.0, if before { 235.0 } else { 45.0 });
        let mut params = TypeTextParams::new(Target::Point { window, at }, "lost");
        params.options.timeout_ms = Some(300);
        let first = before.then(tab);
        let mut typed = ask::<method::ElementTypeText>(&rig.lease, params);
        let mut pressed = first.unwrap_or_else(tab);
        let refused = answered(&mut rig.host, &mut typed, 60)
            .0
            .expect_err("the focus is not the tap's");
        assert_eq!(
            refused.failed,
            Some(ActionabilityCheck::Focused),
            "Tab before the tap: {before}: {refused:?}"
        );
        pressed
            .try_take()
            .expect("the keys were answered")
            .expect("Tab is pressed");
        let texts =
            [&rig.form.first, &rig.form.last, &rig.form.secret].map(TextEditingController::text);
        assert_eq!(texts, ["Grace", "", ""], "Tab before the tap: {before}");
    }
}

/// Nor one that something else moved while the tap was playing: a key the platform delivers between
/// its press and its release, or a semantics action.
#[test]
fn text_at_a_point_follows_no_focus_moved_beside_its_tap() {
    for by_key in [true, false] {
        let mut rig = Rig::holding("Ada");
        rig.types("First", "Grace", TypeMode::Replace)
            .expect("the text is typed");
        // On the heading, which takes no focus.
        let at = LogicalPoint::new(20.0, 235.0);
        let window = rig.window.id();
        let mut params = TypeTextParams::new(Target::Point { window, at }, "lost");
        params.options.timeout_ms = Some(300);
        let mut typed = ask::<method::ElementTypeText>(&rig.lease, params);
        let mut focused = (!by_key).then(|| {
            let focus = ActParams::new(named("Last"), ActionName::Focus);
            ask::<method::ElementPerformAction>(&rig.lease, focus)
        });
        let _ = rig.host.pump(Duration::from_millis(16));
        if by_key {
            rig.host.dispatch(PlatformInput::Keyboard(
                KeyEventBuilder::new(Code::Tab)
                    .key(Key::Named(NamedKey::Tab))
                    .build(),
            ));
        }
        let refused = answered(&mut rig.host, &mut typed, 60)
            .0
            .expect_err("the focus is not the tap's");
        assert_eq!(
            refused.failed,
            Some(ActionabilityCheck::Focused),
            "by a key: {by_key}: {refused:?}"
        );
        if let Some(focused) = &mut focused {
            focused
                .try_take()
                .expect("the action was answered")
                .expect("the field takes the focus");
        }
        assert!(
            rig.form.last_focus.has_primary_focus(),
            "by a key: {by_key}"
        );
        let texts = [&rig.form.first, &rig.form.last].map(TextEditingController::text);
        assert_eq!(texts, ["Grace", ""], "by a key: {by_key}");
    }
}

/// An act whose target never takes the focus keeps it from the acts asked for beside it until its
/// own timeout, and one that runs out of time meanwhile says so.
#[test]
fn an_act_kept_from_the_focus_by_another_says_so() {
    let mut rig = Rig::holding("Ada");
    let act = |name: &str, timeout: u64| {
        let mut params = TypeTextParams::new(named(name), "lost");
        params.options.timeout_ms = Some(timeout);
        ask::<method::ElementTypeText>(&rig.lease, params)
    };
    let (mut holding, mut kept) = (act("Heading", 500), act("Last", 200));
    let refused = answered(&mut rig.host, &mut kept, 60)
        .0
        .expect_err("another act has the focus");
    assert_eq!(refused.code, ErrorCode::Timeout, "{refused:?}");
    assert!(
        refused.message.contains("another act"),
        "it names the reason: {refused:?}"
    );
    let refused = answered(&mut rig.host, &mut holding, 60)
        .0
        .expect_err("a heading takes no focus");
    assert_eq!(refused.code, ErrorCode::NotActionable, "{refused:?}");
    rig.types("Last", "Hopper", TypeMode::Replace)
        .expect("the focus is free again");
}

/// A key goes down in one frame and up in a later one, as `input.inject` plays it, also where the
/// act starts its input at the boundary it found the focus at.
#[test]
fn a_key_an_act_presses_is_down_for_a_frame() {
    let mut rig = Rig::holding("");
    let outcome = rig
        .presses("Go", &["Enter"], GestureOptions::default())
        .expect("the key is pressed");
    let span = outcome.observed.expect("its input was journaled");
    let mut read = rig
        .host
        .lease(&rig.window, ClientRole::Observer)
        .expect("an observer's lease")
        .call::<method::InputJournal>(JournalParams::new(rig.window.id()))
        .expect("the inbox has room");
    let journal = answered(&mut rig.host, &mut read, 2)
        .0
        .expect("the journal is read");
    let at = |kind: InputKind| {
        journal
            .entries
            .iter()
            .find(|entry| entry.kind == kind && (span.from..=span.to).contains(&entry.seq))
            .unwrap_or_else(|| panic!("{kind:?} is journaled: {journal:?}"))
            .time_us
    };
    let held = at(InputKind::KeyUp).saturating_sub(at(InputKind::KeyDown));
    assert!(held >= 16_000, "down for {held} µs");
}

/// A frame that moves the focus and draws the move itself, as one that removes the focused field
/// does, leaves nothing to draw: the next act types at once and does not wait for a frame no one
/// asks for.
#[test]
fn an_act_types_after_a_frame_moved_the_focus_and_drew_it() {
    /// Two fields, and a button that takes the second away.
    #[derive(Clone, StatefulView)]
    struct Shrinking(TextEditingController);

    struct ShrinkingState {
        whole: Signal<bool>,
        focus: [Rc<FocusNode>; 2],
        second: TextEditingController,
    }

    impl StatefulView for Shrinking {
        type State = ShrinkingState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            ShrinkingState {
                whole: ctx.signal(true),
                focus: ["stays", "goes"].map(FocusNode::with_debug_label),
                second: TextEditingController::new(),
            }
        }
    }

    impl ViewState<Shrinking> for ShrinkingState {
        fn build(&self, view: &Shrinking, ctx: &dyn BuildContext) -> impl IntoView {
            let [stays, goes] = &self.focus;
            let row = |field: EditableText| SizedBox::new(200.0, 30.0).child(field);
            let whole = self.whole;
            let remove = RawButton::new(Text::new("Remove")).on_pressed(move |ctx| {
                whole.set(ctx, false).expect("the view is mounted");
            });
            let mut rows = vec![
                remove.into_view().boxed(),
                row(EditableText::new(view.0.clone(), Rc::clone(stays)).semantic_label("Stays"))
                    .into_view()
                    .boxed(),
            ];
            if self.whole.get(ctx) {
                rows.push(
                    row(EditableText::new(self.second.clone(), Rc::clone(goes))
                        .semantic_label("Goes"))
                    .into_view()
                    .boxed(),
                );
            }
            Column::new(rows)
        }
    }

    let view = Shrinking(TextEditingController::new());
    let (mut host, _agent, _window, lease) =
        shown(HeadlessWindow::new(240, 240).with_text_input(), &view);
    let types = |host: &mut HeadlessHost, name: &str, text: &str| {
        let mut params = TypeTextParams::new(named(name), text);
        params.options.timeout_ms = Some(300);
        let mut typed = ask::<method::ElementTypeText>(&lease, params);
        answered(host, &mut typed, 60).0
    };
    types(&mut host, "Goes", "gone").expect("the second field takes text");
    let mut removed = ask::<method::ElementPerformAction>(
        &lease,
        ActParams::new(named("Remove"), ActionName::Invoke),
    );
    answered(&mut host, &mut removed, 4)
        .0
        .expect("the button is pressed, and takes no focus");
    for _ in 0..3 {
        let _ = host.pump(Duration::from_millis(16));
    }
    let mut stands = lease
        .call::<method::ElementLocate>(LocateParams::new(Locator::named("Stays")))
        .expect("the inbox has room");
    let stays = answered(&mut host, &mut stands, 2)
        .0
        .expect("the tree is read")
        .matches
        .first()
        .expect("the first field stays")
        .element;
    let mut read = lease
        .call::<method::ElementActionability>(ActionabilityParams::new(stays))
        .expect("the inbox has room");
    let facts = answered(&mut host, &mut read, 2).0.expect("the facts");
    assert!(
        facts.focus.is_some(),
        "the tree shows where the focus went: {facts:?}"
    );
    types(&mut host, "Stays", "Ada").expect("the first field takes text");
    assert_eq!(view.0.text(), "Ada");
}

/// An element that refuses the focus when it is asked is asked again until the act's time is over, and the act
/// answers that the focus never reached it, with nothing sent; one that takes it later gets the keys.
#[test]
fn an_element_that_refuses_the_focus_is_asked_until_it_takes_it() {
    #[derive(Clone, StatelessView)]
    #[view(always_rebuild)]
    struct Reluctant {
        focus: Rc<FocusNode>,
        /// How many times it is asked before it takes the focus.
        refuses: u32,
        asked: Rc<Cell<u32>>,
        keys: Rc<Cell<u32>>,
    }

    impl StatelessView for Reluctant {
        fn build(&self, _: &dyn BuildContext) -> impl IntoView {
            let (focus, refuses) = (Rc::clone(&self.focus), self.refuses);
            let (asked, keys) = (Rc::clone(&self.asked), Rc::clone(&self.keys));
            Semantics::new()
                .label("Reluctant")
                .on_focus(move |_| {
                    asked.set(asked.get() + 1);
                    if asked.get() <= refuses {
                        return ActionOutcome::NotPerformed;
                    }
                    let _outcome = focus.request_focus();
                    ActionOutcome::Performed
                })
                .child(
                    Focus::new(SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::RED)))
                        .focus_node(Rc::clone(&self.focus))
                        .on_key_event(move |_, _| {
                            keys.set(keys.get() + 1);
                            KeyEventResult::Handled
                        }),
                )
        }
    }

    for (refuses, takes) in [(3, true), (u32::MAX, false)] {
        let view = Reluctant {
            focus: FocusNode::with_debug_label("reluctant"),
            refuses,
            asked: Rc::default(),
            keys: Rc::default(),
        };
        let (mut host, _agent, window, lease) = shown(HeadlessWindow::new(240, 240), &view);
        let mut params = PressKeysParams::new(window.id(), vec!["Enter".to_owned()]);
        params.target = Some(named("Reluctant"));
        params.options.timeout_ms = Some(300);
        let mut pressed = ask::<method::ElementPressKeys>(&lease, params);
        let answer = answered(&mut host, &mut pressed, 500).0;
        assert!(
            view.asked.get() > 3,
            "asked {} times: {answer:?}",
            view.asked.get()
        );
        if takes {
            answer.expect("it takes the focus");
            assert_eq!(view.keys.get(), 2, "Enter went down and up");
        } else {
            let refused = answer.expect_err("it never takes the focus");
            assert_eq!(refused.failed, Some(ActionabilityCheck::Focused));
            assert_eq!(refused.effect, None, "nothing was done: {refused:?}");
            assert_eq!(view.keys.get(), 0);
        }
    }
}
