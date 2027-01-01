//! Copy, cut and paste in a mounted [`EditableText`], through the key path a
//! platform chord takes: `FocusManager::dispatch_key_event` → the field's key
//! handler leaves the chord unconsumed → `DefaultFocusTraversal`'s
//! `Shortcuts` (installed by the harness's `app_root`) resolves the intent
//! against the chain the field recorded on its node. The clipboard read back
//! is the one the harness installs, the headless platform's type.
//!
//! Every test here stays on the widget harness, because the scenario tester gives no read of the
//! platform clipboard or primary selection, no input-method host and no answer whether a key was
//! consumed; what is missing is listed under ADR-0400 in `docs/gaps.md`. Except
//! `the_harness_releases_the_button_it_pressed`, which tests the harness's own pointer stream and
//! goes away with the harness.

use flui_view::LifecycleContext;
use std::rc::Rc;

use flui_interaction::events::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_widgets::{EditableText, TextEditingController};

/// The platform's command modifier, as `DefaultFocusTraversal` binds it.
fn command() -> Modifiers {
    // A tree outside a runtime follows the platform-neutral conventions.
    Modifiers::CONTROL
}

fn chord(character: &str, modifiers: Modifiers) -> KeyEvent {
    KeyEventBuilder::new(Code::KeyC)
        .key(Key::character(character))
        .state(KeyState::Down(KeyPress::First))
        .modifiers(modifiers)
        .build()
}

fn mount_field(
    controller: &TextEditingController,
    configure: impl FnOnce(EditableText) -> EditableText,
) -> (crate::common::harness::Harness, Rc<FocusNode>) {
    mount_field_on(
        controller,
        configure,
        flui_platform::TargetPlatform::Unknown,
    )
}

/// [`mount_field`] on Linux, the platform with a primary selection.
fn mount_linux_field(
    controller: &TextEditingController,
    configure: impl FnOnce(EditableText) -> EditableText,
) -> (crate::common::harness::Harness, Rc<FocusNode>) {
    mount_field_on(controller, configure, flui_platform::TargetPlatform::Linux)
}

fn mount_field_on(
    controller: &TextEditingController,
    configure: impl FnOnce(EditableText) -> EditableText,
    platform: flui_platform::TargetPlatform,
) -> (crate::common::harness::Harness, Rc<FocusNode>) {
    let focus_node = FocusNode::with_debug_label("clipboard field");
    let harness = crate::common::harness::mount_on(
        configure(EditableText::new(
            controller.clone(),
            Rc::clone(&focus_node),
        )),
        platform,
    );
    let _ = focus_node.request_focus();
    assert!(focus_node.has_primary_focus(), "precondition: focused");
    (harness, focus_node)
}

/// Copy writes the selection and keeps it; paste inserts at the caret.
///
/// Fails without the change: the chord was left unconsumed by the field and
/// bound by nothing, so the clipboard stayed empty.
#[test]
pub(crate) fn copy_then_paste_round_trips_text_in_an_editable_text() {
    let controller = TextEditingController::with_text("abc");
    let (mut harness, _node) = mount_field(&controller, |field| field);
    controller.set_selection(0, 3);

    let consumed = harness
        .focus_manager()
        .dispatch_key_event(&chord("c", command()))
        .is_handled();
    assert!(consumed, "copy consumes the chord");
    assert_eq!(harness.clipboard().text().as_deref(), Some("abc"));
    assert_eq!(controller.selection(), 0..3, "copy keeps the selection");

    controller.set_caret_byte_offset(3);
    let _ = harness
        .focus_manager()
        .dispatch_key_event(&chord("v", command()))
        .is_handled();
    assert_eq!(
        controller.text(),
        "abc",
        "the read settles at the next owner turn, never inside the chord"
    );
    harness.tick();
    assert_eq!(controller.text(), "abcabc");
    assert_eq!(controller.caret_byte_offset(), 6);
}

/// A password field never hands its text to the clipboard, and the chord it
/// declines keeps bubbling.
#[test]
pub(crate) fn copy_and_cut_on_an_obscured_field_leave_the_clipboard_untouched_and_the_key_unconsumed()
 {
    let controller = TextEditingController::with_text("secret");
    let (harness, _node) = mount_field(&controller, |field| field.obscure_text(true));
    controller.set_selection(0, 6);

    for key in ["c", "x"] {
        let consumed = harness
            .focus_manager()
            .dispatch_key_event(&chord(key, command()))
            .is_handled();
        assert!(
            !consumed,
            "{key}: a disabled action leaves the key unconsumed"
        );
    }
    assert_eq!(harness.clipboard().text(), None);
    assert_eq!(controller.text(), "secret", "cut deleted nothing");
}

/// A cut deletes the selection once the clipboard answers that it took the
/// text, and a cut whose write the clipboard refuses (another application
/// held it) keeps the text.
///
/// Fails without the change: the cut deleted the selection inside the
/// chord, whether the clipboard took it or not.
#[test]
pub(crate) fn a_cut_deletes_only_what_the_clipboard_took() {
    let controller = TextEditingController::with_text("abc");
    let (mut harness, _node) = mount_field(&controller, |field| field);
    let cut = |harness: &crate::common::harness::Harness| {
        harness
            .focus_manager()
            .dispatch_key_event(&chord("x", command()))
            .is_handled()
    };

    harness
        .clipboard()
        .fail_writes_with(flui_platform::ClipboardError::Unavailable);
    controller.set_selection(0, 3);
    assert!(cut(&harness), "cut consumes the chord");
    harness.tick();
    assert_eq!(controller.text(), "abc", "a refused cut deletes nothing");
    assert_eq!(harness.clipboard().text(), None);

    harness.clipboard().stop_failing_writes();
    assert!(cut(&harness), "cut consumes the chord");
    assert_eq!(
        controller.text(),
        "abc",
        "the cut waits for the clipboard's answer, which settles at the next owner turn"
    );
    harness.tick();
    assert_eq!(controller.text(), "");
    assert_eq!(harness.clipboard().text().as_deref(), Some("abc"));
}

/// A cut whose text only the application can read back (the system
/// clipboard cannot take it now: a web page without the Clipboard API, a
/// Wayland write with no input serial) deletes the selection, and a paste in
/// the application puts it back: nothing is lost (ADR-0337 §1).
///
/// Fails without the change: the cut deleted only on `Ok`, so on such a
/// host Cut consumed the chord and did nothing.
#[test]
pub(crate) fn a_cut_the_application_alone_keeps_deletes_and_pastes_back() {
    let controller = TextEditingController::with_text("abc");
    let (mut harness, _node) = mount_field(&controller, |field| field);
    harness
        .clipboard()
        .fail_writes_with(flui_platform::ClipboardError::ApplicationOnly);
    controller.set_selection(0, 3);
    let consumed = harness
        .focus_manager()
        .dispatch_key_event(&chord("x", command()))
        .is_handled();
    assert!(consumed, "cut consumes the chord");
    harness.tick();
    assert_eq!(
        controller.text(),
        "",
        "the cut deletes what the application kept"
    );
    assert_eq!(harness.clipboard().text().as_deref(), Some("abc"));

    let _ = harness
        .focus_manager()
        .dispatch_key_event(&chord("v", command()))
        .is_handled();
    harness.tick();
    assert_eq!(controller.text(), "abc", "a paste puts it back");
}

/// A cut whose answer arrives after its field lost the focus, or was
/// disposed, deletes nothing: the answer applies under the rule a paste's
/// does. A field that took the focus back before the answer deletes.
///
/// Fails without the change: the answer checked only that the field was
/// enabled and drove the same controller, so both fields lost their text.
#[test]
pub(crate) fn a_cut_answered_after_its_field_left_deletes_nothing() {
    let cut = |harness: &crate::common::harness::Harness| {
        harness
            .focus_manager()
            .dispatch_key_event(&chord("x", command()))
            .is_handled()
    };

    let controller = TextEditingController::with_text("abc");
    let (mut harness, node) = mount_field(&controller, |field| field);
    let hold = harness.clipboard().hold_writes();
    controller.set_selection(0, 3);
    assert!(cut(&harness), "cut consumes the chord");
    node.unfocus();
    assert_eq!(hold.held(), 1);
    drop(hold);
    harness.tick();
    assert_eq!(
        controller.text(),
        "abc",
        "a field that lost the focus keeps its text"
    );

    let controller = TextEditingController::with_text("abc");
    let (mut harness, _node) = mount_field(&controller, |field| field);
    let hold = harness.clipboard().hold_writes();
    controller.set_selection(0, 3);
    assert!(cut(&harness), "cut consumes the chord");
    harness.swap_root(flui_widgets::SizedBox::new(1.0, 1.0));
    assert_eq!(hold.held(), 1);
    drop(hold);
    harness.tick();
    assert_eq!(controller.text(), "abc", "a disposed field keeps its text");

    // Focus lost and taken back before the answer: the field takes an edit
    // again, with the text and selection the cut wrote, so the cut deletes.
    let controller = TextEditingController::with_text("abc");
    let (mut harness, node) = mount_field(&controller, |field| field);
    let hold = harness.clipboard().hold_writes();
    controller.set_selection(0, 3);
    assert!(cut(&harness), "cut consumes the chord");
    node.unfocus();
    let _ = node.request_focus();
    assert_eq!(hold.held(), 1);
    drop(hold);
    harness.tick();
    assert_eq!(
        controller.text(),
        "",
        "a field focused again deletes what it cut"
    );
}

#[test]
pub(crate) fn select_all_replaces_the_complete_unicode_document_without_reporting_selection_as_an_edit()
 {
    crate::common::cases::run_cases(
        "select all",
        &[
            ("plain field", select_all_plain as fn()),
            ("obscured field", select_all_obscured),
        ],
    );
}

fn select_all_plain() {
    select_all_replacement(false);
}

fn select_all_obscured() {
    select_all_replacement(true);
}

fn select_all_replacement(obscured: bool) {
    use std::cell::Cell;
    let controller = TextEditingController::new();
    let changes = Rc::new(Cell::new(0));
    let counted = Rc::clone(&changes);
    let (harness, _node) = mount_field(&controller, move |field| {
        field
            .obscure_text(obscured)
            .on_changed(move |_ctx, _text| counted.set(counted.get() + 1))
    });
    let text = "A😀e\u{301}東京";
    for scalar in text.chars() {
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&chord(&scalar.to_string(), Modifiers::NONE))
                .is_handled()
        );
    }
    let edits = changes.get();
    let other_command = if command() == Modifiers::META {
        Modifiers::CONTROL
    } else {
        Modifiers::META
    };
    assert!(
        !harness
            .focus_manager()
            .dispatch_key_event(&chord("a", other_command))
            .is_handled()
    );
    assert!(
        !controller.has_selection(),
        "the other platform's command chord does not select text"
    );
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(&chord("A", command()))
            .is_handled(),
        "Caps Lock does not defeat select all"
    );
    assert_eq!(
        controller.selection(),
        0..text.len(),
        "the whole UTF-8 document is selected"
    );
    assert_eq!(controller.selected_text(), text);
    assert_eq!(controller.text(), text, "selecting never changes text");
    assert_eq!(changes.get(), edits, "selection does not call on_changed");
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(&chord("文", Modifiers::NONE))
            .is_handled()
    );
    assert_eq!(
        controller.text(),
        "文",
        "a real typed scalar replaces every selected grapheme"
    );
    assert_eq!(controller.caret_byte_offset(), "文".len());
    assert!(!controller.has_selection());
    assert_eq!(changes.get(), edits + 1, "replacement is one user edit");
    assert_eq!(
        harness.clipboard().text(),
        None,
        "selection requires no clipboard operation"
    );
}

#[test]
pub(crate) fn select_all_without_a_focused_text_field_leaves_the_key_unconsumed() {
    let controller = TextEditingController::with_text("retained");
    let (harness, node) = mount_field(&controller, |field| field);
    node.set_can_request_focus(false);
    assert!(!node.has_primary_focus());
    assert!(
        !harness
            .focus_manager()
            .dispatch_key_event(&chord("a", command()))
            .is_handled()
    );
    assert!(!controller.has_selection());
    assert_eq!(controller.text(), "retained");
}

#[test]
pub(crate) fn select_all_defers_to_an_active_composition_and_recovers_after_commit() {
    let controller = TextEditingController::new();
    let node = FocusNode::new();
    let harness = crate::common::harness::mount_with_ime(EditableText::new(
        controller.clone(),
        Rc::clone(&node),
    ));
    let _ = node.request_focus();
    harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
        text: "東京".to_owned(),
        cursor: Some(("東京".len(), "東京".len())),
    });
    let before = controller.selection();
    assert!(controller.is_composing());
    assert!(
        !harness
            .focus_manager()
            .dispatch_key_event(&chord("a", command()))
            .is_handled()
    );
    assert_eq!(controller.selection(), before, "IME retains its selection");
    assert_eq!(controller.text(), "東京");
    harness.dispatch_ime(&flui_platform::ImeEvent::Commit("東京".to_owned()));
    assert!(!controller.is_composing());
    assert!(
        harness
            .focus_manager()
            .dispatch_key_event(&chord("a", command()))
            .is_handled()
    );
    assert_eq!(
        controller.selection(),
        0.."東京".len(),
        "select all resumes after commit"
    );
}

#[test]
pub(crate) fn paste_rechecks_focus_after_committing_composition() {
    let controller = TextEditingController::new();
    let node = FocusNode::new();
    let retiring = node.clone();
    let mut harness = crate::common::harness::mount_with_ime(
        EditableText::new(controller.clone(), node.clone())
            .on_changed(move |_ctx, _text| retiring.unfocus()),
    );
    let _ = node.request_focus();
    harness.clipboard().set_text("paste");
    harness.dispatch_ime(&flui_platform::ImeEvent::Preedit {
        text: "composition".into(),
        cursor: None,
    });
    assert!(
        node.has_primary_focus(),
        "preedit does not report a committed edit"
    );
    let _ = harness
        .focus_manager()
        .dispatch_key_event(&chord("v", command()))
        .is_handled();
    // The read settles at the next owner turn; the field is unfocused by then.
    harness.tick();
    assert_eq!(
        controller.text(),
        "composition",
        "the composition committed, but an unfocused field cannot paste"
    );
}

/// A field's selection is offered as the primary selection and read only
/// when asked, so a growing selection keeps one claim that answers with what
/// is selected then; an empty selection lets go, and an obscured field never
/// offers its text.
///
/// Fails without the change: nothing claimed the primary selection.
#[test]
pub(crate) fn a_field_selection_is_offered_lazily_as_the_primary_selection() {
    let controller = TextEditingController::with_text("hello world");
    let (harness, _node) = mount_linux_field(&controller, |field| field);
    let primary = harness.primary_selection();
    assert!(!primary.is_claimed(), "a caret selects nothing");
    controller.set_selection(0, 5);
    assert!(primary.is_claimed());
    controller.set_selection(0, 11);
    assert_eq!(
        primary.text().as_deref(),
        Some("hello world"),
        "the claim reads the selection when asked"
    );

    primary.select("elsewhere");
    assert!(!primary.is_claimed(), "another application selected");
    controller.set_selection(6, 11);
    assert_eq!(
        primary.text().as_deref(),
        Some("world"),
        "a changed selection claims again"
    );

    controller.set_caret_byte_offset(3);
    assert!(!primary.is_claimed(), "an empty selection lets go");

    let secret = TextEditingController::with_text("secret");
    let (harness, _node) = mount_linux_field(&secret, |field| field.obscure_text(true));
    secret.set_selection(0, 6);
    assert!(
        !harness.primary_selection().is_claimed(),
        "an obscured field offers nothing"
    );
}

/// A middle press pastes the primary selection where it lands, once the
/// read settles, and starts no selection drag. Under a platform without a
/// primary selection the press pastes nothing, as on that platform.
///
/// Fails without the change: the press moved the caret and pasted nothing.
/// The Windows row fails against a headless host that provides a primary
/// selection on every platform: the press pastes it there too.
#[test]
pub(crate) fn a_middle_press_pastes_the_primary_selection_where_it_lands() {
    use flui_interaction::events::PointerButton;

    let controller = TextEditingController::with_text("abc");
    let mut harness = crate::common::harness::mount_with_ime_on(
        EditableText::new(
            controller.clone(),
            FocusNode::with_debug_label("windows field"),
        ),
        flui_platform::TargetPlatform::Windows,
    );
    harness.primary_selection().select("XY\n");
    harness.dispatch_pointer_down_with_button(1.0, 5.0, PointerButton::AUXILIARY);
    harness.tick();
    assert_eq!(
        controller.text(),
        "abc",
        "Windows has no primary selection to paste"
    );

    let controller = TextEditingController::with_text("abc");
    let focus_node = FocusNode::with_debug_label("middle-pressed field");
    let mut harness = crate::common::harness::mount_with_ime_on(
        EditableText::new(controller.clone(), Rc::clone(&focus_node)),
        flui_platform::TargetPlatform::Linux,
    );
    harness.primary_selection().select("XY\n");

    harness.dispatch_pointer_down_with_button(1.0, 5.0, PointerButton::AUXILIARY);
    assert!(
        focus_node.has_primary_focus(),
        "the press focuses the field"
    );
    assert_eq!(controller.text(), "abc", "the read settles at a later turn");
    harness.tick();
    assert_eq!(
        controller.text(),
        "XYabc",
        "pasted at the press, line break dropped"
    );
    assert_eq!(controller.caret_byte_offset(), 2);

    harness.dispatch_pointer_move(40.0, 5.0);
    assert!(!controller.has_selection(), "the press started no drag");
}

/// A field mounted over a controller that already holds a selection offers
/// it at once: no change will report it.
#[test]
pub(crate) fn a_selection_held_before_mounting_is_offered() {
    let controller = TextEditingController::with_text("hello world");
    controller.set_selection(0, 5);
    let (harness, _node) = mount_linux_field(&controller, |field| field);
    let primary = harness.primary_selection();
    assert!(primary.is_claimed(), "the existing selection is claimed");
    assert_eq!(primary.text().as_deref(), Some("hello"));
}

/// A controller listener that panics when the middle-press paste lands
/// cannot lose the paste: the caret move and the insertion are one edit.
#[test]
pub(crate) fn a_panicking_listener_keeps_the_middle_press_paste() {
    use flui_interaction::events::PointerButton;
    use std::cell::Cell;

    let controller = TextEditingController::with_text("abc");
    let focus_node = FocusNode::with_debug_label("middle-pressed field");
    let mut harness = crate::common::harness::mount_with_ime_on(
        EditableText::new(controller.clone(), Rc::clone(&focus_node)),
        flui_platform::TargetPlatform::Linux,
    );
    harness.primary_selection().select("XY");
    harness.dispatch_pointer_down_with_button(1.0, 5.0, PointerButton::AUXILIARY);

    let armed = Rc::new(Cell::new(true));
    let _listener = controller.listenable().listen(Rc::new({
        let armed = Rc::clone(&armed);
        move || {
            assert!(!armed.replace(false), "listener failed");
        }
    }));
    let _ = flui_foundation::panic::catch(|| harness.tick());
    assert!(!armed.get(), "the paste notified the listener");
    assert_eq!(controller.text(), "XYabc", "the paste landed whole");
}

/// Acquires the primary selection in `init_state` and hands the handle out.
#[derive(Clone)]
struct PrimaryAcquirer {
    handle: Rc<std::cell::RefCell<Option<flui_interaction::text_input::PrimarySelectionHandle>>>,
}

struct PrimaryAcquirerState {
    handle: Rc<std::cell::RefCell<Option<flui_interaction::text_input::PrimarySelectionHandle>>>,
}

impl flui_view::StatefulView for PrimaryAcquirer {
    type State = PrimaryAcquirerState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        PrimaryAcquirerState {
            handle: Rc::clone(&self.handle),
        }
    }
}

impl flui_view::View for PrimaryAcquirer {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl flui_view::ViewState<PrimaryAcquirer> for PrimaryAcquirerState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        use flui_view::LifecycleContextExt as _;
        self.handle.replace(
            ctx.capability::<flui_interaction::text_input::PrimarySelectionCapability>()
                .ok(),
        );
    }

    fn build(
        &self,
        _view: &PrimaryAcquirer,
        _ctx: &dyn flui_view::BuildContext,
    ) -> impl flui_view::IntoView {
        flui_widgets::SizedBox::new(10.0, 10.0)
    }
}

/// Collapses a field's selection as it drops: another selection's capture
/// that changes the field while the field's own claim replaces it.
struct CollapsesOnDrop(TextEditingController);

impl Drop for CollapsesOnDrop {
    fn drop(&mut self) {
        self.0.set_caret_byte_offset(0);
    }
}

/// The field's claim replaces a selection whose capture empties the field's
/// selection as it drops, inside the claim: that newer change stands, and
/// the field holds no claim for a selection it no longer has.
#[test]
pub(crate) fn a_selection_changed_while_the_field_claims_stands() {
    let controller = TextEditingController::with_text("hello world");
    let handle = Rc::new(std::cell::RefCell::new(None));
    let harness = crate::common::harness::mount_on(
        flui_widgets::Column::new((
            PrimaryAcquirer {
                handle: Rc::clone(&handle),
            },
            EditableText::new(
                controller.clone(),
                FocusNode::with_debug_label("re-entered field"),
            ),
        )),
        flui_platform::TargetPlatform::Linux,
    );
    let primary = harness.primary_selection();
    let other = handle
        .borrow()
        .clone()
        .expect("the headless host provides a primary selection")
        .claim({
            let capture = CollapsesOnDrop(controller.clone());
            move || {
                let _ = &capture;
                Some("elsewhere".to_owned())
            }
        });
    assert!(other.is_current());

    controller.set_selection(0, 5);
    assert!(
        !controller.has_selection(),
        "the replaced capture collapsed it"
    );
    assert!(
        !primary.is_claimed(),
        "the field let go with the newer, empty selection"
    );
    drop(other);
}

/// Reads the primary selection as it drops: a selection whose owner asks
/// the platform what replaced it.
struct ReadsOnDrop {
    primary: flui_testing::host::ScriptedPrimarySelection,
    read: Rc<std::cell::RefCell<Vec<Option<String>>>>,
}

impl Drop for ReadsOnDrop {
    fn drop(&mut self) {
        self.read.borrow_mut().push(self.primary.text());
    }
}

/// A rebuild that both unobscures a field and replaces its controller
/// claims for the replacement: what replaced the selection never reads the
/// old, obscured controller's text.
#[test]
pub(crate) fn an_unobscuring_rebuild_claims_for_the_new_controller() {
    let secret = TextEditingController::with_text("secret");
    secret.set_selection(0, 6);
    let shown = TextEditingController::with_text("shown");
    shown.set_selection(0, 5);
    let focus = FocusNode::with_debug_label("rebuilt field");
    let handle = Rc::new(std::cell::RefCell::new(None));
    let field = |controller: &TextEditingController, obscure: bool| {
        flui_widgets::Column::new((
            PrimaryAcquirer {
                handle: Rc::clone(&handle),
            },
            EditableText::new(controller.clone(), Rc::clone(&focus)).obscure_text(obscure),
        ))
    };
    let mut harness = crate::common::harness::mount_on(
        field(&secret, true),
        flui_platform::TargetPlatform::Linux,
    );
    let primary = harness.primary_selection();
    assert!(!primary.is_claimed(), "an obscured field offers nothing");
    let read = Rc::new(std::cell::RefCell::new(Vec::new()));
    let other = handle
        .borrow()
        .clone()
        .expect("the headless host provides a primary selection")
        .claim({
            let capture = ReadsOnDrop {
                primary: primary.clone(),
                read: Rc::clone(&read),
            };
            move || {
                let _ = &capture;
                Some("elsewhere".to_owned())
            }
        });

    harness.swap_root(field(&shown, false));
    assert_eq!(
        *read.borrow(),
        [Some("shown".to_owned())],
        "the replaced selection read the replacement's text"
    );
    assert_eq!(primary.text().as_deref(), Some("shown"));
    drop(other);
}

/// A secondary contact through the harness is one consistent stream: its
/// moves hold, and its release lets go of, the button the press pressed.
#[test]
pub(crate) fn the_harness_releases_the_button_it_pressed() {
    use flui_interaction::events::{PointerButton, PointerButtons, PointerEvent};

    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut harness = crate::common::harness::mount(
        flui_widgets::Listener::new()
            .behavior(flui_widgets::prelude::HitTestBehavior::Opaque)
            .on_pointer_move({
                let seen = Rc::clone(&seen);
                move |_, event| {
                    if let PointerEvent::Move(event) = event.global {
                        seen.borrow_mut().push(format!("move {:?}", event.buttons));
                    }
                }
            })
            .on_pointer_up({
                let seen = Rc::clone(&seen);
                move |_, event| {
                    if let PointerEvent::Up(event) = event.global {
                        seen.borrow_mut().push(format!("up {:?}", event.button()));
                    }
                }
            })
            .child(flui_widgets::SizedBox::expand()),
    );
    harness.tick();
    harness.dispatch_pointer_down_with_button(10.0, 10.0, PointerButton::SECONDARY);
    harness.dispatch_pointer_move(12.0, 10.0);
    harness.dispatch_pointer_up(12.0, 10.0);
    assert_eq!(
        *seen.borrow(),
        [
            format!("move {:?}", PointerButtons::only(PointerButton::SECONDARY)),
            format!("up {:?}", PointerButton::SECONDARY),
        ]
    );
}

/// A field follows the platform convention it is built under, never the
/// machine that runs it: on a window that names macOS it jumps by word with
/// Alt and copies with Cmd, on one that names Linux with Control. The nearest
/// convention wins, so a macOS wrapper on a Linux window jumps with Alt.
///
/// Fails without the change: the field and the app-root bindings read the
/// compile target, so on a Linux host the macOS rows jumped and copied with
/// Control.
#[test]
pub(crate) fn a_field_follows_the_platform_convention_it_is_built_under() {
    use flui_interaction::events::NamedKey;
    use flui_platform::TargetPlatform;
    use flui_view::environment::PlatformConvention;

    let arrow = |modifiers: Modifiers| {
        KeyEventBuilder::new(Code::ArrowRight)
            .key(Key::Named(NamedKey::ArrowRight))
            .state(KeyState::Down(KeyPress::First))
            .modifiers(modifiers)
            .build()
    };
    let mount = |window: TargetPlatform, wrapped: Option<TargetPlatform>| {
        let controller = TextEditingController::with_text("one two");
        let focus_node = FocusNode::with_debug_label("convention field");
        let field = EditableText::new(controller.clone(), Rc::clone(&focus_node));
        let harness = match wrapped {
            Some(platform) => {
                crate::common::harness::mount_on(PlatformConvention::new(platform, field), window)
            }
            None => crate::common::harness::mount_on(field, window),
        };
        let _ = focus_node.request_focus();
        assert!(focus_node.has_primary_focus(), "precondition: focused");
        (harness, controller)
    };
    // `word` is where a word jump from the start of "one two" lands: the end of the word on
    // Apple platforms, the start of the next elsewhere. A character step lands at 1.
    for (window, wrapped, jump, other, command, word) in [
        (
            TargetPlatform::MacOS,
            None,
            Modifiers::ALT,
            Modifiers::CONTROL,
            Modifiers::META,
            3,
        ),
        (
            TargetPlatform::Linux,
            None,
            Modifiers::CONTROL,
            Modifiers::META,
            Modifiers::CONTROL,
            4,
        ),
        (
            TargetPlatform::Linux,
            Some(TargetPlatform::MacOS),
            Modifiers::ALT,
            Modifiers::CONTROL,
            Modifiers::META,
            3,
        ),
    ] {
        let row = format!("window {window:?}, wrapped {wrapped:?}");
        let (harness, controller) = mount(window, wrapped);
        controller.set_caret_byte_offset(0);
        let _ = harness.focus_manager().dispatch_key_event(&arrow(jump));
        assert_eq!(
            controller.caret_byte_offset(),
            word,
            "{row}: the word-jump modifier moves past the word"
        );
        controller.set_caret_byte_offset(0);
        let _ = harness.focus_manager().dispatch_key_event(&arrow(other));
        assert_ne!(
            controller.caret_byte_offset(),
            word,
            "{row}: the other platform's modifier does not jump by word"
        );
        controller.set_selection(0, 3);
        assert!(
            harness
                .focus_manager()
                .dispatch_key_event(&chord("c", command))
                .is_handled(),
            "{row}: the convention's command chord copies"
        );
        assert_eq!(harness.clipboard().text().as_deref(), Some("one"), "{row}");
    }
}

/// Whether Ctrl/Cmd+Z goes unconsumed by the focused field of `harness`.
fn unconsumed_undo(harness: &crate::common::harness::Harness) -> bool {
    !harness
        .focus_manager()
        .dispatch_key_event(&chord("z", command()))
        .is_handled()
}

/// A key event for the named key `key`.
fn named_key(key: flui_interaction::events::NamedKey) -> KeyEvent {
    KeyEventBuilder::new(Code::Tab)
        .key(Key::Named(key))
        .state(KeyState::Down(KeyPress::First))
        .modifiers(Modifiers::NONE)
        .build()
}

/// A read-only field of many lines takes the focus and lets its text be selected and copied,
/// and takes no edit: a typed letter, Backspace and Delete are left to its ancestors, Enter
/// breaks no line, a cut, a paste and an undo do nothing, it draws no caret and it asks for
/// no input method. Made editable while it holds the
/// focus, it asks for one and types again; made read-only again, it lets the input method go.
///
/// Red-check: drop the read-only check from the key handler, and the letter is typed.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -Key::Character(_) | Key::Named(NamedKey::Enter) if rules.read_only.get() => {
/// +Key::Character(_) | Key::Named(NamedKey::Enter) if false => {
/// ```
#[test]
pub(crate) fn a_read_only_field_selects_and_copies_but_takes_no_edit() {
    use flui_interaction::events::NamedKey;

    let controller = TextEditingController::with_text("abc");
    let node = FocusNode::with_debug_label("read-only field");
    let field = |read_only| {
        EditableText::new(controller.clone(), Rc::clone(&node))
            .lines(flui_widgets::FieldLines::many(..))
            .read_only(read_only)
    };
    assert!(
        format!("{:?}", field(true)).contains("read_only: true"),
        "its debug form names the mode"
    );
    let mut harness = crate::common::harness::mount_with_ime(field(true));
    let _ = node.request_focus();
    harness.tick();
    assert!(
        node.has_primary_focus(),
        "a read-only field takes the focus"
    );
    assert!(
        harness.active_text_store().is_none(),
        "it asks for no input method"
    );
    let caret_drawn = |harness: &crate::common::harness::Harness| {
        crate::editable_text_platform_selection::drawn(harness).0
    };
    assert!(!caret_drawn(&harness), "it draws no caret");

    let keys = harness.focus_manager();
    let unconsumed = |event: KeyEvent| !keys.dispatch_key_event(&event).is_handled();
    assert!(unconsumed(chord("x", Modifiers::NONE)), "a letter");
    for key in [NamedKey::Backspace, NamedKey::Delete] {
        assert!(unconsumed(named_key(key)), "{key:?}");
    }
    // Enter breaks no line. The field's key handler leaves it, and the field's
    // own activation binding keeps it from an enclosing control, as it keeps a
    // space.
    assert!(!unconsumed(named_key(NamedKey::Enter)), "Enter is kept");
    assert_eq!(controller.text(), "abc", "nothing was typed or deleted");

    assert!(
        !unconsumed(named_key(NamedKey::ArrowLeft)),
        "an arrow moves the caret"
    );
    controller.set_selection(0, 3);
    assert!(!unconsumed(chord("c", command())), "copy");
    assert_eq!(harness.clipboard().text().as_deref(), Some("abc"));
    for key in ["x", "v", "z"] {
        assert!(
            unconsumed(chord(key, command())),
            "{key}: cut, paste and undo are off"
        );
    }
    harness.tick();
    assert_eq!(controller.text(), "abc", "nothing was cut or pasted");

    harness.swap_root(field(false));
    harness.tick();
    assert!(
        harness.active_text_store().is_some(),
        "made editable, it asks for one"
    );
    assert!(caret_drawn(&harness), "made editable, it draws its caret");
    let keys = harness.focus_manager();
    controller.set_caret_byte_offset(3);
    assert!(
        keys.dispatch_key_event(&chord("d", Modifiers::NONE))
            .is_handled()
    );
    assert_eq!(controller.text(), "abcd");

    harness.swap_root(field(true));
    harness.tick();
    assert!(
        harness.active_text_store().is_none(),
        "read-only again, it lets it go"
    );
    assert!(
        unconsumed_undo(&harness),
        "read-only, an undo of the typed letter is off"
    );
    assert_eq!(controller.text(), "abcd");

    // A field that does not hold the focus asks for no input method when it is made editable.
    node.unfocus();
    harness.tick();
    harness.swap_root(field(false));
    harness.tick();
    assert!(
        harness.active_text_store().is_none(),
        "made editable without the focus, it asks for none"
    );
}

/// A focused read-only field rebuilt editable and disabled at once never asks for an input
/// method: the session is reconciled once the field's other settings are the new view's.
///
/// Red-check: reconcile before `enabled` is applied, and the field asks for one and drops it.
/// ```diff
/// src/text/editable_text/view_state.rs
/// -calls.run(|| self.focus_node.set_can_request_focus(new_view.enabled));
/// @@
///  calls.run(|| transition(!new_view.read_only));
///  }
/// +calls.run(|| self.focus_node.set_can_request_focus(new_view.enabled));
/// ```
#[test]
pub(crate) fn a_field_made_editable_and_disabled_at_once_asks_for_no_input_method() {
    use flui_testing::text_store_host::StoreHostCall;

    let controller = TextEditingController::with_text("abc");
    let node = FocusNode::with_debug_label("field");
    let field = |read_only, enabled| {
        EditableText::new(controller.clone(), Rc::clone(&node))
            .read_only(read_only)
            .enabled(enabled)
    };
    let mut harness = crate::common::harness::mount_with_ime(field(true, true));
    let _ = node.request_focus();
    harness.tick();
    assert!(node.has_primary_focus(), "precondition: focused");
    harness.swap_root(field(false, false));
    harness.tick();
    assert!(
        !harness
            .store_host_calls()
            .iter()
            .any(|call| matches!(call, StoreHostCall::Focus)),
        "no input method was asked for: {:?}",
        harness.store_host_calls()
    );
    assert!(harness.active_text_store().is_none());
}

/// Shift+Delete cuts, Control+Insert copies and Shift+Insert pastes outside Apple, whose fields
/// have no such chords: Shift+Delete there deletes the next character. With nothing selected
/// Shift+Delete deletes nothing, nor does it in a field that hides its text, and neither goes on
/// to a shortcut around the field.
///
/// Red-check: let the key go on as Delete.
/// ```diff
/// src/text/editable_text.rs
/// -                if is_field_cut(event, platform.get()) && cut.admits_edit() {
/// +                if false {
/// ```
#[test]
pub(crate) fn insert_and_delete_reach_the_clipboard_outside_apple() {
    use flui_interaction::events::NamedKey;
    use flui_platform::TargetPlatform;
    let press = |harness: &mut crate::common::harness::Harness, key, modifiers| {
        let mut event = named_key(key);
        event.modifiers = modifiers;
        let handled = harness
            .focus_manager()
            .dispatch_key_event(&event)
            .is_handled();
        harness.tick();
        handled
    };
    for platform in [
        TargetPlatform::Linux,
        TargetPlatform::Windows,
        TargetPlatform::Android,
    ] {
        let controller = TextEditingController::with_text("abcd");
        let (mut harness, _node) = mount_field_on(&controller, |field| field, platform);
        controller.set_selection(0, 2);
        press(&mut harness, NamedKey::Insert, Modifiers::CONTROL);
        assert_eq!(harness.clipboard().text().as_deref(), Some("ab"));
        assert_eq!(
            controller.selection(),
            0..2,
            "{platform:?}: a copy keeps it"
        );
        controller.set_selection(1, 3);
        press(&mut harness, NamedKey::Delete, Modifiers::SHIFT);
        assert_eq!(controller.text(), "ad", "{platform:?}");
        assert_eq!(harness.clipboard().text().as_deref(), Some("bc"));
        assert!(
            press(&mut harness, NamedKey::Delete, Modifiers::SHIFT),
            "{platform:?}: kept by the field"
        );
        assert_eq!(controller.text(), "ad", "{platform:?}: nothing selected");
        press(&mut harness, NamedKey::Insert, Modifiers::SHIFT);
        assert_eq!(controller.text(), "abcd", "{platform:?}");

        let hidden = TextEditingController::with_text("abcd");
        let (mut harness, _node) =
            mount_field_on(&hidden, |field| field.obscure_text(true), platform);
        hidden.set_selection(0, 2);
        assert!(press(&mut harness, NamedKey::Delete, Modifiers::SHIFT));
        assert_eq!(hidden.text(), "abcd", "{platform:?}: hidden");
        assert_eq!(harness.clipboard().text(), None);
    }

    let controller = TextEditingController::with_text("abcd");
    let (mut harness, _node) = mount_field_on(&controller, |field| field, TargetPlatform::MacOS);
    controller.set_caret_byte_offset(1);
    assert!(press(&mut harness, NamedKey::Delete, Modifiers::SHIFT));
    assert_eq!(controller.text(), "acd");
    assert!(!press(&mut harness, NamedKey::Insert, Modifiers::SHIFT));
    assert_eq!(harness.clipboard().text(), None);
}

/// Outside macOS and iOS a field leaves Alt with an arrow to what is around it, with Shift too:
/// Alt+Left goes back a page.
///
/// Red-check: step by a character whatever else is held.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if by_word || !has_any_command_modifier(modifiers) =>
/// +if by_word || !modifiers.contains(Modifiers::CONTROL) =>
/// ```
#[test]
pub(crate) fn alt_and_an_arrow_are_left_to_the_route_outside_apple() {
    use flui_interaction::events::NamedKey;
    use flui_platform::TargetPlatform;

    let press = |harness: &mut crate::common::harness::Harness, key, modifiers| {
        let mut event = named_key(key);
        event.modifiers = modifiers;
        let handled = harness
            .focus_manager()
            .dispatch_key_event(&event)
            .is_handled();
        harness.tick();
        handled
    };
    for platform in [
        TargetPlatform::Linux,
        TargetPlatform::Windows,
        TargetPlatform::Android,
    ] {
        let controller = TextEditingController::with_text("one two");
        let (mut harness, _node) = mount_field_on(&controller, |field| field, platform);
        controller.set_caret_byte_offset(5);
        for key in [NamedKey::ArrowLeft, NamedKey::ArrowRight] {
            for modifiers in [Modifiers::ALT, Modifiers::ALT | Modifiers::SHIFT] {
                let handled = press(&mut harness, key, modifiers);
                assert!(!handled, "{key:?} with {modifiers:?} on {platform:?}");
                assert_eq!(controller.selection(), 5..5);
            }
        }
    }
}
