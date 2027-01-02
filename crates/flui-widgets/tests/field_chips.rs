//! The chips a mounted field shows for the placeholders of its value (ADR-0452 §5, §6 and §11):
//! which child stands where, how one leaves by its own button, what outlives an edit beside it,
//! and how it is read. What an edit makes of a chip in the value is in `editing_value`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_interaction::focus::FocusNode;

use flui_objects::RenderEditable;
use flui_painting::styling::Color;
use flui_painting::typography::TextPosition;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::tree::Node;
use flui_protocol::wire::{ActionName, Role};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::tree::{children_of, nodes_below_window};
use flui_testing::scenario::{AuditRule, HeldPointer, Tester, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, LifecycleContext, ViewExt};
use flui_widgets::{
    ColoredBox, Column, DragSlot, EditableText, EditingText, FieldLines, Focus, GestureDetector,
    MergeSemantics, PlaceholderContent, PlaceholderHandle, Row, ScrollController, ScrollView,
    Semantics, SingleChildScrollView, SizedBox, Text, TextEditingController, WidgetsApp,
};

use crate::selection_area_input::{Scene, shifted};

/// The name of each field.
const FIELD: &str = "Recipients";

/// What the chips of a test share with it.
#[derive(Default)]
struct ChipLog {
    /// How many children have been given a state.
    states: Cell<u32>,
    /// How often a content was asked for its child.
    builds: Cell<u32>,
    handles: RefCell<Vec<PlaceholderHandle>>,
    /// Run at the next build of a content, once.
    in_build: RefCell<Option<Box<dyn FnOnce()>>>,
}

/// A person a message is sent to: a name, and a button that takes the person out.
struct Person {
    name: &'static str,
    chip_log: Rc<ChipLog>,
    _alive: Rc<()>,
}

impl PlaceholderContent for Person {
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView {
        self.chip_log.builds.set(self.chip_log.builds.get() + 1);
        self.chip_log.handles.borrow_mut().push(placeholder.clone());
        let in_build = self.chip_log.in_build.borrow_mut().take();
        if let Some(run) = in_build {
            run();
        }
        let remove = Semantics::new()
            .container(true)
            .role(flui_semantics::SemanticsRole::Button)
            .label(format!("Remove {}", self.name))
            // Backspace beside the chip takes it out of the field.
            .keyboard_shortcut("Backspace");
        Row::new((
            Tag {
                name: self.name,
                chip_log: Rc::clone(&self.chip_log),
            },
            GestureDetector::new()
                .on_tap(move |_ctx| {
                    placeholder.remove();
                })
                .child(
                    remove.child(SizedBox::new(16.0, 16.0).child(ColoredBox::new(Color::BLACK))),
                ),
        ))
        .main_axis_size(flui_objects::MainAxisSize::Min)
        .boxed()
    }
}

/// Shows a name with the number of the state it was given: another number is another state.
#[derive(Clone, StatefulView)]
struct Tag {
    name: &'static str,
    chip_log: Rc<ChipLog>,
}

struct TagState(u32);

impl StatefulView for Tag {
    type State = TagState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> TagState {
        let number = self.chip_log.states.get() + 1;
        self.chip_log.states.set(number);
        TagState(number)
    }
}

impl ViewState<Tag> for TagState {
    fn build(&self, view: &Tag, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("{} {}", view.name, self.0))
    }
}

/// A controller, and what its chips share with the test.
struct Party {
    controller: TextEditingController,
    chip_log: Rc<ChipLog>,
    alive: Rc<()>,
}

impl Party {
    /// `written` with a person in each `{name}`.
    fn of(written: &'static str) -> Self {
        let party = Self {
            controller: TextEditingController::new(),
            chip_log: Rc::default(),
            alive: Rc::default(),
        };
        let mut value = EditingText::default();
        for piece in written.split_inclusive('}') {
            let (text, name) = piece.split_once('{').unwrap_or((piece, ""));
            let end = value.as_str().len();
            value.replace(end..end, text).expect("the end of the text");
            if let Some(name) = name.strip_suffix('}') {
                let end = value.as_str().len();
                value
                    .insert_placeholder(end, party.person(name))
                    .expect("the end of the text");
            }
        }
        party.controller.set_value(value);
        party
    }

    fn person(&self, name: &'static str) -> Person {
        Person {
            name,
            chip_log: Rc::clone(&self.chip_log),
            _alive: Rc::clone(&self.alive),
        }
    }

    fn field(&self) -> EditableText {
        EditableText::new(
            self.controller.clone(),
            FocusNode::with_debug_label("a field with people"),
        )
        .semantic_label(FIELD)
    }

    /// The value's text with a `*` for each placeholder.
    fn written(&self) -> String {
        self.controller.text().replace('\u{FFFC}', "*")
    }
}

fn mounted(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::loose(Size::new(600.0, 300.0)).child(view))
}

/// The names of the children, in the order they are read.
fn tags(t: &mut Tester) -> Vec<String> {
    let tree = t.snapshot();
    let names = nodes_below_window(&tree)
        .into_iter()
        .filter_map(|node| node.name.clone());
    names
        .filter(|name| name != FIELD && !name.starts_with("Remove"))
        .collect()
}

/// The box of the caret of the only field at each byte offset of `at`, in the window.
fn carets<const N: usize>(t: &mut Tester, at: [usize; N]) -> [Rect; N] {
    let stops = |field: &RenderEditable| -> Vec<(usize, Rect)> {
        let text = field.plain_text();
        let bytes = text.char_indices().map(|(at, _)| at).chain([text.len()]);
        let caret = |at| field.caret_rect_at(TextPosition::downstream(at));
        bytes
            .map(|at| (at, caret(at).expect("the field is laid out")))
            .collect()
    };
    let read = t.frame().read_all::<RenderEditable, _>(stops);
    let (geometry, stops) = &read[0];
    let field = geometry.rect().expect("the field is laid out");
    at.map(|at| {
        let stop = stops.iter().find(|(byte, _)| *byte == at);
        let (_, caret) = stop.expect("a caret stands there");
        caret.translate_offset(Offset::new(field.left(), field.top()))
    })
}

fn middle(rect: flui_protocol::geometry::LogicalRect) -> LogicalPoint {
    LogicalPoint::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

/// One child for each placeholder, at its place among the words, built by its content; a U+FFFC
/// that is a character has none, and one inserted later joins them.
#[test]
fn a_field_builds_one_inline_child_per_placeholder_in_its_value() {
    for lines in [FieldLines::ONE, FieldLines::many(..)] {
        let party = Party::of("to {Ada}, \u{FFFC}{Grace}.");
        let mut t = mounted(party.field().lines(lines));
        assert_eq!(tags(&mut t).len(), 2, "two people");
        assert_eq!(party.chip_log.states.get(), 2, "{lines:?}");
        let value = party.controller.value();
        for (placeholder, name) in value.placeholders().zip(["Ada 1", "Grace 2"]) {
            let at = placeholder.offset();
            let [before, after] = carets(&mut t, [at, at + 3]);
            let child = t.rect(&find::text(name));
            let button = t.rect(&find::button(format!("Remove {}", &name[..name.len() - 2])));
            assert!(
                (child.x - before.left()).abs() < 0.5,
                "{lines:?} {name}: {child:?} after {before:?}"
            );
            assert!(
                (button.x + button.width - after.left()).abs() < 0.5,
                "{lines:?} {name}: {button:?} before {after:?}"
            );
            assert!(child.y >= before.top() - 0.5 && child.y < before.bottom());
        }

        party.controller.set_caret_byte_offset(0);
        party
            .controller
            .insert_placeholder(party.person("Edsger"))
            .expect("an id is left");
        t.pump();
        let shown = tags(&mut t);
        assert_eq!(shown, ["Edsger 3", "Ada 1", "Grace 2"], "{lines:?}");
        t.finish();
    }
}

/// A chip's own button takes it out through the handle it was given, as one step of the history;
/// a tap and a screen reader's press do the same. The handle then has nothing to remove, and
/// neither has one whose controller is gone.
#[test]
fn a_chip_removes_itself_through_its_handle() {
    let tapped: fn(&mut Tester) = |t| t.tap(&find::button("Remove Ada"));
    let pressed: fn(&mut Tester) =
        |t| t.semantics_action(&find::button("Remove Ada"), ActionName::Invoke);
    for remove in [tapped, pressed] {
        let party = Party::of("to {Ada}, {Grace}");
        let mut t = mounted(party.field());
        let value = party.controller.value();
        remove(&mut t);
        t.pump();
        assert_eq!(party.written(), "to , *");
        t.expect(&find::text("Ada 1"), gone());
        t.expect(&find::text("Grace 2"), exists());
        let handle = party.chip_log.handles.borrow()[0].clone();
        assert!(!handle.remove(), "the value does not hold it");

        assert!(party.controller.undo());
        assert_eq!(party.controller.value(), value, "under its id");
        t.pump();
        assert_eq!(tags(&mut t), ["Ada 3", "Grace 2"], "a child again");
        assert!(party.controller.redo());
        t.pump();
        assert_eq!(party.written(), "to , *");
        assert!(party.controller.undo());
        assert!(handle.remove(), "it is the same placeholder");
        t.finish();
    }

    let party = Party::of("{Ada}");
    mounted(party.field()).finish();
    let handle = party.chip_log.handles.borrow()[0].clone();
    drop(party);
    assert!(!handle.remove(), "the controller is gone");
}

/// A contact: a name, a button that opens it and can hold the focus, and one that takes it out,
/// there only while the field takes edits.
struct Contact {
    name: &'static str,
    chip_log: Rc<ChipLog>,
    opened: Rc<Cell<u32>>,
    node: Rc<FocusNode>,
}

impl PlaceholderContent for Contact {
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView {
        self.chip_log.handles.borrow_mut().push(placeholder.clone());
        let opened = Rc::clone(&self.opened);
        let open = GestureDetector::new()
            .on_tap(move |_ctx| opened.set(opened.get() + 1))
            .child(button(format!("Open {}", self.name)));
        Row::new((
            Tag {
                name: self.name,
                chip_log: Rc::clone(&self.chip_log),
            },
            Focus::new(open).focus_node(Rc::clone(&self.node)),
            RemoveButton {
                name: self.name,
                placeholder,
            },
        ))
        .main_axis_size(flui_objects::MainAxisSize::Min)
        .boxed()
    }
}

/// A view that compares its handle, so that it is built again only for one that is not equal.
#[derive(Clone, PartialEq, StatelessView)]
struct RemoveButton {
    name: &'static str,
    placeholder: PlaceholderHandle,
}

impl StatelessView for RemoveButton {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        if !self.placeholder.takes_edits() {
            return SizedBox::new(0.0, 0.0).boxed();
        }
        let placeholder = self.placeholder.clone();
        GestureDetector::new()
            .on_tap(move |_ctx| {
                placeholder.remove();
            })
            .child(button(format!("Remove {}", self.name)))
            .boxed()
    }
}

fn button(label: String) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(flui_semantics::SemanticsRole::Button)
        .label(label)
        .child(SizedBox::new(16.0, 16.0).child(ColoredBox::new(Color::BLACK)))
        .boxed()
}

/// `written` with one contact after it.
fn with_a_contact(written: &'static str) -> (Party, Rc<Cell<u32>>, Rc<FocusNode>) {
    let party = Party::of(written);
    let (opened, node) = (Rc::default(), FocusNode::with_debug_label("a contact"));
    let contact = Contact {
        name: "Ada",
        chip_log: Rc::clone(&party.chip_log),
        opened: Rc::clone(&opened),
        node: Rc::clone(&node),
    };
    party
        .controller
        .insert_placeholder(contact)
        .expect("an id is left");
    (party, opened, node)
}

/// Clicks `at` `times` over, as fast as a hand does.
fn clicks(t: &mut Tester, device: &HeldPointer, at: LogicalPoint, times: u32) {
    for _ in 0..times {
        device.press(t, at);
        device.release(t);
        t.pump_for(Duration::from_millis(60));
    }
}

/// A chip of a disabled field takes no pointer, no focus and no action of assistive technology; a
/// chip of a read-only one does, and leaves out the button that would take it out. Neither is taken
/// out through a handle made earlier, and none by one of a field that is gone. The chip keeps its
/// state through all of it, and `on_changed` hears of no removal by a handle.
#[test]
fn a_chip_does_in_a_field_what_the_field_lets_it_do() {
    let (party, opened, node) = with_a_contact("to ");
    let changes = Rc::new(Cell::new(0));
    let own = FocusNode::with_debug_label("a field with a contact");
    let field = |enabled: bool, read_only: bool| {
        let changes = Rc::clone(&changes);
        let field = EditableText::new(party.controller.clone(), Rc::clone(&own))
            .semantic_label(FIELD)
            .on_changed(move |_ctx, _text| changes.set(changes.get() + 1))
            .enabled(enabled)
            .read_only(read_only);
        Constrain::loose(Size::new(600.0, 300.0)).child(field)
    };
    let mut t = Tester::mount(field(true, false));
    let (open, remove) = (find::button("Open Ada"), find::button("Remove Ada"));
    let first = party.chip_log.handles.borrow()[0].clone();
    assert!(first.takes_edits());
    t.expect(&remove, exists());
    let _ = node.request_focus();
    t.pump();
    assert!(node.has_primary_focus());

    t.replace_root(field(false, false));
    t.pump();
    assert!(!node.has_primary_focus(), "the chip held the focus");
    let _ = node.request_focus();
    t.pump();
    assert!(!node.has_primary_focus(), "the chip took the focus");
    t.expect(&remove, gone());
    let at = middle(t.rect(&open));
    clicks(&mut t, &HeldPointer::mouse(), at, 1);
    t.pump_for(Duration::from_secs(1));
    assert_eq!(opened.get(), 0, "the chip took a pointer");
    let actions = t.read(&open).actions;
    assert!(actions.is_empty(), "{actions:?}");
    assert!(!first.takes_edits() && !first.remove(), "disabled");

    t.replace_root(field(true, true));
    t.pump();
    t.expect(&remove, gone());
    t.tap(&open);
    t.semantics_action(&open, ActionName::Invoke);
    assert_eq!(opened.get(), 2);
    let _ = node.request_focus();
    t.pump();
    assert!(node.has_primary_focus());
    assert!(!first.takes_edits() && !first.remove(), "read-only");
    assert_eq!(party.written(), "to *");

    t.replace_root(field(true, false));
    t.pump();
    assert_eq!(tags(&mut t)[0], "Ada 1", "one state");
    assert!(first.takes_edits());
    t.tap(&remove);
    t.pump();
    assert_eq!(party.written(), "to ");
    assert_eq!(changes.get(), 0, "an edit of the application's");

    assert!(party.controller.undo());
    t.expect_finding(
        AuditRule::NoKeyboard,
        "the chip's button has no focus of its own",
    );
    t.finish();
    assert!(!first.takes_edits() && !first.remove(), "no field");
    assert_eq!(party.written(), "to *");
}

/// The button of a contact that takes the focus from the keyboard while the field scrolled it away
/// is brought into the field's box, whether the field scrolls by its lines or along its one line.
/// The page around the field stays where it shows that box, and comes to it where it does not.
#[test]
fn a_chip_the_focus_comes_to_scrolls_into_the_field() {
    let one = "and the others who write to us from time to time about this";
    let many = "and\nthe\nothers\nwho\nwrite\nto\nus\nfrom\ntime\nto\ntime";
    for (lines, words) in [(FieldLines::ONE, one), (FieldLines::many(3..=3), many)] {
        for (page_at, page_moves) in [(40.0, false), (220.0, true)] {
            let (party, _, node) = with_a_contact("");
            party.controller.insert_str(words);
            let page = ScrollController::with_initial_scroll_offset(page_at);
            let own = FocusNode::with_debug_label("a field with a contact");
            let field = |width: f64| {
                let field = EditableText::new(party.controller.clone(), Rc::clone(&own))
                    .semantic_label(FIELD)
                    .lines(lines);
                let column = Column::new((
                    SizedBox::new(200.0, 100.0),
                    SizedBox::new(200.0, 100.0)
                        .child(Constrain::loose(Size::new(width, 100.0)).child(field)),
                    SizedBox::new(200.0, 900.0),
                ));
                WidgetsApp::new(
                    SingleChildScrollView::new()
                        .controller(page.clone())
                        .child(column),
                )
            };
            let mut t = Tester::mount(field(160.0));
            let _ = own.request_focus();
            t.pump();
            t.settle();
            page.jump_to(page_at).expect("no build is running");
            t.pump();
            let at = format!("{lines:?} from {page_at}");
            let (chip, field_at) = (node.rect(), own.rect());
            assert!(
                !shows(field_at, chip),
                "{at}: {field_at:?} shows {chip:?} already"
            );

            t.press_keys(&["Shift+Tab"]);
            t.settle();
            assert!(node.has_primary_focus(), "{at}");
            let (chip, field_at) = (node.rect(), own.rect());
            assert!(shows(field_at, chip), "{at}: {field_at:?} hides {chip:?}");
            let window = Rect::from_ltwh(0.0, 0.0, 800.0, 600.0);
            assert!(shows(window, chip), "{at}: the page hides {chip:?}");
            assert_eq!(
                page.pixels() != page_at,
                page_moves,
                "{at}: {}",
                page.pixels()
            );

            // Laid out anew, the field stays at the chip, and goes to its caret with the focus.
            t.replace_root(field(150.0));
            t.pump();
            assert!(shows(own.rect(), node.rect()), "{at}: laid out anew");
            let _ = own.request_focus();
            t.settle();
            assert!(
                !shows(own.rect(), node.rect()),
                "{at}: the caret is far from the chip"
            );
            t.finish();
        }
    }
}

/// Whether all of `inner` lies in `outer`, to a rounding.
fn shows(outer: Rect<f64>, inner: Rect<f64>) -> bool {
    outer.inflate(0.1, 0.1).contains_rect(&inner)
}

/// What a write takes out of the value goes with it: the mounted field holds its content no longer.
#[test]
fn a_field_holds_no_content_its_value_let_go() {
    let party = Party::of("to {Ada}");
    let mut t = mounted(party.field());
    assert_eq!(Rc::strong_count(&party.alive), 2, "the value's");
    party.controller.set_text("");
    assert_eq!(Rc::strong_count(&party.alive), 1);
    t.pump();
    t.finish();
}

/// A press on a chip's button is the button's: its tap runs when the press ends, a quick second one
/// runs too, at one button or at the next chip's that came under the pointer, and a held one selects
/// nothing.
#[test]
fn quick_presses_on_chips_buttons_are_all_the_buttons() {
    for device in [HeldPointer::mouse, HeldPointer::touch] {
        for lines in [FieldLines::ONE, FieldLines::many(..)] {
            let party = Party::of("to {Ada}{Eve}");
            let mut t = mounted(party.field().lines(lines));
            let at = middle(t.rect(&find::button("Remove Ada")));
            let finger = device();
            clicks(&mut t, &finger, at, 1);
            assert_eq!(party.written(), "to *", "{lines:?}: when the press ended");
            t.pump();
            let at = middle(t.rect(&find::button("Remove Eve")));
            clicks(&mut t, &finger, at, 1);
            assert_eq!(party.written(), "to ", "{lines:?}: the next chip's");
            t.finish();

            let (party, opened, _) = with_a_contact("to ");
            let mut t = mounted(party.field().lines(lines));
            let at = middle(t.rect(&find::button("Open Ada")));
            clicks(&mut t, &device(), at, 2);
            assert_eq!(opened.get(), 2, "{lines:?}");
            assert!(party.controller.selection().is_empty(), "{lines:?}");
            let finger = device();
            finger.press(&mut t, at);
            t.pump_for(Duration::from_secs(1));
            finger.release(&mut t);
            t.pump();
            assert!(party.controller.selection().is_empty(), "{lines:?}: held");
            t.expect_finding(
                AuditRule::NoKeyboard,
                "the chip's button has no focus of its own",
            );
            t.finish();
        }
    }
}

/// A press on a chip's button selects nothing while it can still be the button's tap, however near
/// the middle of the chip it moves; one that leaves a tap's reach selects from where it began.
#[test]
fn a_press_that_moves_on_a_chips_button_selects_only_past_a_taps_reach() {
    struct Wide(Rc<Cell<u32>>);
    impl PlaceholderContent for Wide {
        fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
            let opened = Rc::clone(&self.0);
            GestureDetector::new()
                .on_tap(move |_ctx| opened.set(opened.get() + 1))
                .child(SizedBox::new(60.0, 16.0).child(ColoredBox::new(Color::BLACK)))
                .boxed()
        }
    }

    for (device, reach) in [
        (HeldPointer::mouse as fn() -> HeldPointer, 0.8),
        (HeldPointer::touch, 6.0),
    ] {
        let (party, opened) = (Party::of("to "), Rc::new(Cell::new(0)));
        party
            .controller
            .insert_placeholder(Wide(Rc::clone(&opened)))
            .expect("an id is left");
        let mut t = mounted(party.field());
        let [before, after] = carets(&mut t, [3, 6]);
        let y = before.center().y;
        let middle = f64::midpoint(before.left(), after.left());
        let finger = device();
        finger.press(&mut t, LogicalPoint::new(middle - reach / 2.0, y));
        finger.move_to(&mut t, LogicalPoint::new(middle + reach / 2.0, y));
        assert!(party.controller.selection().is_empty(), "within {reach}");
        finger.release(&mut t);
        t.pump_for(Duration::from_secs(1));
        assert_eq!(opened.get(), 1, "a move of {reach} is a tap");
        assert!(party.controller.selection().is_empty(), "within {reach}");

        finger.press(&mut t, LogicalPoint::new(middle - 1.0, y));
        finger.move_to(&mut t, LogicalPoint::new(after.right() + 20.0, y));
        assert_eq!(party.controller.selection(), 3..6, "a drag");
        finger.release(&mut t);
        t.pump_for(Duration::from_secs(1));
        assert_eq!(opened.get(), 1, "a drag is no tap");
        t.finish();
    }
}

/// A widget in the text that follows a pan keeps a drag that begins on it, a slow one too.
///
/// Red-check: claim a mouse as soon as it leaves a click's reach.
/// ```diff
/// src/text/editable_text/drag_claim.rs
/// -contact.settings.exceeds_pan_slop_for(contact.kind, moved)
/// +contact.settings.exceeds_hit_slop(contact.kind, moved)
/// ```
#[test]
fn a_chip_that_pans_keeps_a_slow_drag() {
    struct Panned(Rc<Cell<u32>>);
    impl PlaceholderContent for Panned {
        fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
            let moves = Rc::clone(&self.0);
            GestureDetector::new()
                .drag(DragSlot::pan().on_update(move |_ctx, _details| moves.set(moves.get() + 1)))
                .child(SizedBox::new(60.0, 16.0).child(ColoredBox::new(Color::BLACK)))
                .boxed()
        }
    }

    let (party, moves) = (Party::of("to "), Rc::new(Cell::new(0)));
    party
        .controller
        .insert_placeholder(Panned(Rc::clone(&moves)))
        .expect("an id is left");
    let mut t = mounted(party.field());
    let [before, _] = carets(&mut t, [3, 6]);
    let from = LogicalPoint::new(before.left() + 20.0, before.center().y);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, from);
    for step in 1..=20 {
        mouse.move_to(&mut t, LogicalPoint::new(from.x + f64::from(step), from.y));
    }
    mouse.release(&mut t);
    assert!(moves.get() > 10, "the chip pans: {}", moves.get());
    t.finish();
}

/// A field that hands the focus to a chip in its box stays at the chip when it is laid out narrower,
/// though its caret was in view beside the chip.
#[test]
fn a_narrower_field_stays_at_the_chip_that_holds_the_focus() {
    for lines in [FieldLines::ONE, FieldLines::many(1..=1)] {
        let (party, _, node) = with_a_contact("");
        party.controller.insert_str(" others");
        let own = FocusNode::with_debug_label("a field with a contact");
        let field = |width: f64| {
            let field = EditableText::new(party.controller.clone(), Rc::clone(&own))
                .semantic_label(FIELD)
                .lines(lines);
            Constrain::loose(Size::new(width, 100.0)).child(field)
        };
        let mut t = Tester::mount(field(300.0));
        let _ = own.request_focus();
        t.settle();
        let _ = node.request_focus();
        t.settle();
        assert!(node.has_primary_focus(), "{lines:?}");
        assert!(shows(own.rect(), node.rect()), "{lines:?}");
        t.replace_root(field(node.rect().right() + 4.0));
        t.settle();
        assert!(
            shows(own.rect(), node.rect()),
            "{lines:?}: {:?} hides {:?}",
            own.rect(),
            node.rect()
        );
        t.expect_finding(
            AuditRule::ContentOverflow,
            "the field is made narrower than its chip",
        );
        t.expect_finding(
            AuditRule::NoKeyboard,
            "the chip's button has no focus of its own",
        );
        t.finish();
    }
}

/// A chip that takes no tap of its own is a word of the field's text: a press puts the caret on the
/// side of the chip it is nearer to, and a double tap selects the chip.
#[test]
fn a_press_on_a_label_of_a_chip_is_the_fields() {
    struct Label(Rc<ChipLog>);
    impl PlaceholderContent for Label {
        fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
            let chip_log = Rc::clone(&self.0);
            Tag {
                name: "Ada",
                chip_log,
            }
            .boxed()
        }
    }

    let party = Party::of("to ");
    let label = Label(Rc::clone(&party.chip_log));
    party
        .controller
        .insert_placeholder(label)
        .expect("an id is left");
    party.controller.set_caret_byte_offset(0);
    let mut t = mounted(party.field());
    let [before, after] = carets(&mut t, [3, 6]);
    let y = before.center().y;
    let mouse = HeldPointer::mouse();
    for (x, caret) in [(before.left() + 2.0, 3), (after.left() - 2.0, 6)] {
        clicks(&mut t, &mouse, LogicalPoint::new(x, y), 1);
        assert_eq!(party.controller.caret_byte_offset(), caret, "at {x}");
        t.pump_for(Duration::from_secs(1));
    }
    let tag = middle(t.rect(&find::text("Ada 1")));
    clicks(&mut t, &mouse, tag, 2);
    assert_eq!(party.controller.selection(), 3..6);
    t.finish();
}

/// A handle the chip's button holds does not keep the field's value alive, or the chip in it
/// would keep itself.
#[test]
fn a_chip_with_a_remove_button_does_not_keep_its_controller() {
    let Party {
        controller,
        chip_log,
        alive,
    } = Party::of("to {Ada}");
    let node = FocusNode::with_debug_label("a field with a person");
    let mut t = mounted(EditableText::new(controller.clone(), node).semantic_label(FIELD));
    t.expect(&find::text("Ada 1"), exists());
    drop(controller);
    assert_eq!(Rc::strong_count(&alive), 2, "the field shows it");
    t.finish();
    assert!(
        !chip_log.handles.borrow().is_empty(),
        "a handle is still held"
    );
    assert_eq!(Rc::strong_count(&alive), 1, "nothing can show it");
}

/// A value set into a second field shows its chips there as well, and each leaves the field it
/// stands in.
#[test]
fn a_chip_set_into_another_field_removes_itself_from_that_field() {
    let first = Party::of("to {Ada}");
    let second = Party::of("");
    second.controller.set_value(first.controller.value());
    let mut t = mounted(Column::new((first.field(), second.field())));
    let buttons = find::button("Remove Ada").all();
    assert_eq!(t.find_all(&buttons).len(), 2);
    t.tap(&buttons.nth(1));
    t.pump();
    assert_eq!(
        (first.written(), second.written()),
        ("to *".into(), "to ".into())
    );
    t.finish();
}

/// A chip keeps its state when the one before it goes, when one comes before it, and when an
/// undo in the same frame puts it back.
#[test]
fn deleting_the_first_of_two_chips_keeps_the_seconds_state() {
    let party = Party::of("{Ada}{Grace}");
    let mut t = mounted(party.field());
    assert_eq!(tags(&mut t), ["Ada 1", "Grace 2"]);
    party.controller.set_caret_byte_offset(3);
    party.controller.backspace();
    t.pump();
    assert_eq!(tags(&mut t), ["Grace 2"]);
    party.controller.set_caret_byte_offset(3);
    party.controller.backspace();
    assert!(party.controller.undo());
    assert!(party.controller.undo());
    t.pump();
    assert_eq!(tags(&mut t), ["Ada 3", "Grace 2"]);
    t.finish();
}

/// A chip is a node of its own under the field's, with its name in neither the field's name nor
/// its value, where one character stands for it.
#[test]
fn a_chip_in_a_field_is_a_node_under_the_fields_node() {
    for lines in [FieldLines::ONE, FieldLines::many(..)] {
        let party = Party::of("to {Ada}, {Grace}");
        let mut t = mounted(party.field().lines(lines));
        let field = t.read(&find::role(Role::TextInput));
        assert_eq!(field.name.as_deref(), Some(FIELD));
        assert_eq!(field.value.as_deref(), Some("to \u{FFFC}, \u{FFFC}"));
        let tree = t.snapshot();
        let children = children_of(&tree, field.id).expect("the field is in the tree");
        let chip = |node: &Node| -> Vec<Option<String>> {
            let children = children_of(&tree, node.id).expect("it is in the tree");
            let below = children.into_iter().map(|node| node.name.clone());
            [node.name.clone()].into_iter().chain(below).collect()
        };
        let people: Vec<_> = children.into_iter().map(chip).collect();
        assert_eq!(
            people,
            [["Ada 1", "Remove Ada"], ["Grace 2", "Remove Grace"]]
                .map(|names| names.map(|name| Some(name.to_owned())).to_vec()),
            "{lines:?}"
        );
        t.finish();
    }
}

/// Where an ancestor merges a label and the field into one node, a chip stays a node of its own: its
/// name joins neither, and what the merged node does is not the chip's removal.
#[test]
fn a_chip_is_a_node_of_its_own_in_a_merged_field() {
    let party = Party::of("to {Ada}");
    let labelled = Column::new((Text::new("Send to"), party.field()));
    let mut t = mounted(MergeSemantics::new().child(labelled));
    let field = t.read(&find::role(Role::TextInput));
    let name = field.name.clone().unwrap_or_default();
    assert!(name.contains("Send to") && name.contains(FIELD), "{name:?}");
    assert!(!name.contains("Ada"), "{name:?}");
    assert!(
        !field.actions.contains(&ActionName::Invoke),
        "{:?}",
        field.actions
    );
    let tree = t.snapshot();
    let chips = children_of(&tree, field.id).expect("the field is in the tree");
    let names: Vec<_> = chips.iter().map(|chip| chip.name.as_deref()).collect();
    assert_eq!(names, [Some("Ada 1")]);

    t.semantics_action(&find::button("Remove Ada"), ActionName::Invoke);
    assert_eq!(party.written(), "to ");
    t.finish();
}

/// The mask of an obscured field covers a chip as one character, and its content is not asked for
/// a child: what a chip shows would say what the mask hides.
#[test]
fn an_obscured_field_masks_a_placeholder_and_builds_no_child() {
    let party = Party::of("a{Ada}b");
    let mut t = mounted(party.field().obscure_text(true));
    let mut frame = t.frame();
    let shown =
        frame.read_all::<RenderEditable, _>(|field: &RenderEditable| field.plain_text().to_owned());
    assert_eq!(shown[0].1, "\u{2022}\u{2022}\u{2022}");
    assert!(tags(&mut t).is_empty(), "nobody is named");
    assert_eq!(party.chip_log.builds.get(), 0);

    // Shown plain and masked again, over the same value.
    t.replace_root(Constrain::loose(Size::new(600.0, 300.0)).child(party.field()));
    t.pump();
    assert_eq!(tags(&mut t), ["Ada 1"]);
    t.replace_root(
        Constrain::loose(Size::new(600.0, 300.0)).child(party.field().obscure_text(true)),
    );
    t.pump();
    assert!(tags(&mut t).is_empty(), "nobody is named");
    t.finish();
}

/// A `Text` in a field's chip is no text of the area around the field: a selection over the field
/// copies the texts beside it alone, and a pointer over the chip finds nothing of it to select,
/// as over the field's own words.
#[test]
fn a_text_in_a_fields_chip_joins_no_selection_area() {
    let party = Party::of("to {Ada}");
    let content = Column::new((
        Text::new("Above"),
        SizedBox::new(300.0, 40.0).child(party.field()),
        Text::new("Below"),
    ));
    let mut scene = Scene::over(content.boxed());
    let (above, chip, below) = (
        scene.index_of("Above"),
        scene.index_of("Ada"),
        scene.index_of("Below"),
    );
    let (from, to) = (scene.at(above, 0.0), scene.at(below, 1.0));
    scene.drag(shifted(from, -2.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("Above\nBelow"));
    assert_eq!(scene.painted(chip), None);

    let on_chip = scene.at(chip, 0.5);
    scene.clicks(on_chip, 2);
    let selected = scene.selected().unwrap_or_default();
    assert!(!selected.contains("Ada"), "{selected:?}");
    assert_eq!(scene.painted(chip), None);
    scene.t.finish();
}

/// A chip removed under a drag that selects across it, under a composition beside it and while
/// its own button is held leaves the field at work.
#[test]
fn a_chip_removed_while_the_field_is_in_use_leaves_the_field_at_work() {
    let party = Party::of("to {Ada} and");
    let remove = |party: &Party| {
        let value = party.controller.value();
        let id = value.placeholders().next();
        assert!(party.controller.remove_placeholder(id.expect("one").id()));
    };
    let mut t = mounted(party.field());

    // A drag from the end across the chip, which goes on once the chip is gone.
    let end = party.controller.text().len();
    let [first, last] = carets(&mut t, [0, end]);
    let at = |caret: Rect| LogicalPoint::new(caret.left(), caret.center().y);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut t, at(last));
    mouse.move_to(&mut t, at(first));
    assert_eq!(party.controller.selection(), 0..end);
    remove(&party);
    t.pump();
    assert_eq!(party.written(), "to  and");
    mouse.move_to(&mut t, LogicalPoint::new(at(first).x + 1.0, at(first).y));
    mouse.release(&mut t);
    assert_eq!(
        party.controller.selection(),
        0..party.controller.text().len()
    );

    // The button of a chip that goes while it is held.
    assert!(party.controller.undo());
    t.pump();
    let button = middle(t.rect(&find::button("Remove Ada")));
    let finger = HeldPointer::touch();
    finger.press(&mut t, button);
    remove(&party);
    t.pump();
    finger.release(&mut t);
    t.pump();
    assert_eq!(party.written(), "to  and");

    // A composition beside the chip.
    assert!(party.controller.undo());
    t.pump();
    party.controller.set_caret_byte_offset("to *".len() + 2);
    t.compose("n", None);
    assert_eq!(party.written(), "to *n and");
    remove(&party);
    t.pump();
    t.commit_composition("ñ");
    t.pump();
    assert_eq!(
        party.written(),
        "to nñ and",
        "an edit commits what was composed"
    );
    t.finish();
}

/// A content's `build` runs with the controller free: an edit it makes is the application's, and
/// the field is built again from it.
#[test]
fn a_content_that_edits_the_controller_as_it_builds_shows_the_edit() {
    let party = Party::of("to {Ada}");
    let own = party.controller.clone();
    let grace = party.person("Grace");
    *party.chip_log.in_build.borrow_mut() = Some(Box::new(move || {
        own.insert_placeholder(grace).expect("an id is left");
    }));
    let mut t = mounted(party.field());
    t.pump();
    assert_eq!(party.written(), "to **");
    let field = t.read(&find::role(Role::TextInput));
    assert_eq!(field.value.as_deref(), Some("to \u{FFFC}\u{FFFC}"));
    let shown = tags(&mut t);
    assert!(
        shown[0].starts_with("Ada") && shown[1].starts_with("Grace"),
        "{shown:?}"
    );
    t.finish();
}

/// A content whose `build` panics fails a build of the field and nothing else: the value is as it
/// was, and the field shows it again with the next build that goes through.
#[test]
fn a_content_whose_build_panics_leaves_the_value_and_the_next_build() {
    let party = Party::of("to {Ada}");
    let mut t = mounted(party.field());
    *party.chip_log.in_build.borrow_mut() = Some(Box::new(|| panic!("the content's build failed")));
    party.controller.insert_str("x");
    let pumped = flui_foundation::panic::catch(|| t.pump());
    drop(pumped);
    assert!(party.chip_log.in_build.borrow().is_none(), "it ran");
    assert_eq!(party.written(), "to *x");
    party.controller.insert_str("y");
    t.pump();
    let field = t.read(&find::role(Role::TextInput));
    assert_eq!(field.value.as_deref(), Some("to \u{FFFC}xy"));
    assert_eq!(tags(&mut t).len(), 1);
    t.finish_unchecked("the failed build is the test's own");
}
