//! A field's value with placeholders in it (ADR-0452 §9, §10): what each writer of the field, a
//! key, a paste, an input method, assistive technology or the application, makes of a chip, and
//! how long what the chip stands for lives. The rule alone is tested beside the type.
//!
//! The tests write a value as text: a digit is the chip of that number, `*` a U+FFFC that is a
//! character.
//!
//! The mounted ones stay on the widget harness: they hold the field's text store, which its
//! recording input-method host keeps and the scenario tester does not give.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use flui_interaction::events::{Code, Key, KeyPress, KeyState, Modifiers};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_objects::RenderEditable;
use flui_painting::typography::{TextAffinity, TextPosition};
use flui_platform::TargetPlatform;
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Composition, Selection, TextChange, TextStore, TextStoreEdit, TextStoreObserver,
};
use flui_semantics::ActionOutcome;
use flui_testing::a11y::{Action, ActionData, ActionRequest, Role, TreeId};
use flui_view::{BoxedView, ViewExt as _};
use flui_widgets::{
    EditableText, EditingText, FieldLines, PlaceholderContent, PlaceholderHandle, PlaceholderId,
    SizedBox, TextEditingController,
};

use crate::common::harness::{Harness, mount_with_ime_on};

const MARK: char = '\u{FFFC}';

/// A content that knows its number, is counted while it lives and may run code when it goes.
struct Chip {
    number: u32,
    _alive: Rc<()>,
    on_drop: Option<Box<dyn Fn()>>,
}

impl Chip {
    fn new(number: u32) -> Self {
        Self::counted(number, &Rc::new(()))
    }

    fn counted(number: u32, alive: &Rc<()>) -> Self {
        Self {
            number,
            _alive: Rc::clone(alive),
            on_drop: None,
        }
    }

    fn dropping(number: u32, on_drop: impl Fn() + 'static) -> Self {
        Self {
            number,
            _alive: Rc::default(),
            on_drop: Some(Box::new(on_drop)),
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        if let Some(on_drop) = &self.on_drop {
            on_drop();
        }
    }
}

impl PlaceholderContent for Chip {
    fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
        SizedBox::new(8.0, 8.0).boxed()
    }
}

/// How many chips counted by `alive` are left.
fn alive_of(alive: &Rc<()>) -> usize {
    Rc::strong_count(alive) - 1
}

/// The characters `written` stands for.
fn marked(written: &str) -> String {
    let mark = |c: char| c == '*' || c.is_ascii_digit();
    written
        .chars()
        .map(|c| if mark(c) { MARK } else { c })
        .collect()
}

/// The value `written` stands for, its chips made by `chip`.
fn value_of(written: &str, chip: impl Fn(u32) -> Chip) -> EditingText {
    let mut value = EditingText::default();
    for c in written.chars() {
        let end = value.as_str().len();
        match c.to_digit(10) {
            Some(number) => {
                value
                    .insert_placeholder(end, chip(number))
                    .expect("the end of the text");
            }
            None => value
                .replace(end..end, &marked(&c.to_string()))
                .expect("the end of the text"),
        }
    }
    value
}

fn value(written: &str) -> EditingText {
    value_of(written, Chip::new)
}

fn controller(written: &str) -> TextEditingController {
    TextEditingController::with_value(value(written))
}

/// The controller's value as the tests write it.
fn written(controller: &TextEditingController) -> String {
    let value = controller.value();
    let shown = value
        .as_str()
        .char_indices()
        .map(|(at, c)| match (value.placeholder_at(at), c) {
            (Some(placeholder), MARK) => {
                let chip = placeholder.content::<Chip>().expect("a chip");
                char::from_digit(chip.number, 10).expect("one digit")
            }
            (Some(_), c) => panic!("a placeholder at {c:?}"),
            (None, MARK) => '*',
            (None, c) => c,
        });
    let shown: String = shown.collect();
    let chips = shown.chars().filter(char::is_ascii_digit).count();
    assert_eq!(
        chips,
        value.placeholders().len(),
        "each placeholder stands at a character"
    );
    shown
}

fn insert_chip(controller: &TextEditingController, number: u32) {
    controller
        .insert_placeholder(Chip::new(number))
        .expect("an id is left");
}

/// The byte where the character `index` of `written` starts.
fn byte(written: &str, index: usize) -> usize {
    marked(written)
        .char_indices()
        .map(|(at, _)| at)
        .nth(index)
        .unwrap_or_else(|| marked(written).len())
}

fn select(controller: &TextEditingController, characters: Range<usize>) {
    let shown = written(controller);
    controller.set_selection(byte(&shown, characters.start), byte(&shown, characters.end));
}

fn units(range: Range<usize>) -> Utf16Range {
    Utf16Range::try_new(Utf16Offset::new(range.start), Utf16Offset::new(range.end))
        .expect("ordered")
}

fn caret(at: usize) -> Selection {
    Selection::collapsed(Utf16Offset::new(at))
}

/// Where the caret of the field is painted.
fn painted_caret(field: &Field) -> TextPosition {
    let owner = field.harness.pipeline_owner();
    owner.with(|owner| {
        let mut nodes = owner
            .render_tree()
            .iter()
            .filter_map(|(_, node)| node.as_box());
        nodes
            .find_map(|node| node.render_object().downcast_ref::<RenderEditable>())
            .expect("one field is mounted")
            .caret_position()
    })
}

fn composing(range: Range<usize>) -> Composition {
    Composition {
        range: units(range),
        hides_caret: false,
    }
}

fn raised(run: impl FnOnce()) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .map_err(flui_foundation::panic::discard_payload)
        .is_err()
}

/// A focused field, on Linux, whose clipboard, primary selection and input method the test reads.
struct Field {
    harness: Harness,
    controller: TextEditingController,
    /// What `on_changed` heard.
    changed: Rc<RefCell<Vec<String>>>,
    /// What the platform heard of changes it did not make.
    platform: Rc<RefCell<Vec<TextChange>>>,
}

struct Heard(Rc<RefCell<Vec<TextChange>>>);

impl TextStoreObserver for Heard {
    fn text_changed(&self, change: TextChange) {
        self.0.borrow_mut().push(change);
    }
    fn selection_changed(&self) {}
    fn layout_changed(&self) {}
    fn status_changed(&self) {}
}

impl Field {
    fn of(controller: TextEditingController) -> Self {
        Self::configured(controller, |field| field)
    }

    fn configured(
        controller: TextEditingController,
        configure: impl FnOnce(EditableText) -> EditableText,
    ) -> Self {
        let node = FocusNode::with_debug_label("field with chips");
        let changed = Rc::new(RefCell::new(Vec::new()));
        let heard = Rc::clone(&changed);
        let mut harness = mount_with_ime_on(
            configure(EditableText::new(controller.clone(), Rc::clone(&node)))
                .on_changed(move |_ctx, text| heard.borrow_mut().push(text.to_owned())),
            TargetPlatform::Linux,
        );
        let _ = node.request_focus();
        harness.enable_semantics();
        harness.tick();
        let field = Self {
            harness,
            controller,
            changed,
            platform: Rc::default(),
        };
        let observer = Heard(Rc::clone(&field.platform));
        field.store().set_observer(Some(Rc::new(observer)));
        field
    }

    fn new(written: &str) -> Self {
        Self::of(controller(written))
    }

    fn store(&self) -> Rc<dyn TextStore> {
        self.harness
            .active_text_store()
            .expect("the focused field is the active client")
    }

    /// One lock of an input method.
    fn edit(&self, body: impl FnOnce(&mut dyn TextStoreEdit) + 'static) {
        self.store()
            .edit_now(body)
            .expect("a free store edits at once");
    }

    /// The text the platform reads.
    fn platform_text(&self) -> String {
        self.store()
            .read_now(|session| {
                let whole = Utf16Range::try_new(Utf16Offset::new(0), session.document_len());
                session.text(whole.expect("ordered")).expect("in range")
            })
            .expect("a free store reads at once")
    }

    /// A command chord, and what it brings by the next turn of the owner.
    fn chord(&mut self, character: &str) -> bool {
        let handled = self.press(character);
        self.harness.tick();
        handled
    }

    fn press(&self, character: &str) -> bool {
        let event = KeyEventBuilder::new(Code::KeyC)
            .key(Key::character(character))
            .state(KeyState::Down(KeyPress::First))
            .modifiers(Modifiers::CONTROL)
            .build();
        self.harness
            .focus_manager()
            .dispatch_key_event(&event)
            .is_handled()
    }

    /// Assistive technology sets the field's value.
    fn set_by_assistive_technology(&mut self, text: &str) {
        let tree = self.harness.a11y_tree().expect("published semantics");
        let node = tree.find(Role::TextInput).expect("the field").id();
        let done = self.harness.invoke_semantics_action(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: node,
            data: Some(ActionData::Value(text.into())),
        });
        assert_eq!(done.expect("it is published"), ActionOutcome::Performed);
        self.harness.tick();
    }

    /// An input method, or the journal's replay, writes the whole document.
    fn set_by_a_session(&mut self, text: &str) {
        let text = text.to_owned();
        self.edit(move |session| {
            let whole = Utf16Range::try_new(Utf16Offset::new(0), session.document_len());
            let _: TextChange = session
                .replace(whole.expect("ordered"), &text)
                .expect("in range");
        });
        self.harness.tick();
    }
}

/// The writers of a whole value.
type Writer = (&'static str, fn(&mut Field, &str));

const WHOLE_WRITERS: [Writer; 3] = [
    ("set_text", |field, text| field.controller.set_text(text)),
    ("a session", Field::set_by_a_session),
    ("assistive technology", Field::set_by_assistive_technology),
];

/// Writes `text` over the whole of `before` with each writer, and checks what is left.
fn assert_whole_writes(rows: &[(&str, &str, &str)]) {
    for (name, write) in WHOLE_WRITERS {
        for (before, text, after) in rows {
            let mut field = Field::new(before);
            let ids = |field: &Field| -> Vec<(u32, PlaceholderId)> {
                let value = field.controller.value();
                let chips = value.placeholders().map(|placeholder| {
                    let chip = placeholder.content::<Chip>().expect("a chip");
                    (chip.number, placeholder.id())
                });
                chips.collect()
            };
            let had = ids(&field);
            write(&mut field, &marked(text));
            let row = format!("{name} writes {text:?} over {before:?}");
            assert_eq!(written(&field.controller), *after, "{row}");
            assert!(
                ids(&field).iter().all(|chip| had.contains(chip)),
                "{row}: under the id it had"
            );
            field.harness.tick();
            assert_eq!(field.platform_text(), marked(text), "{row}");
        }
    }
}

// ============================================================================
// What a placeholder stands for
// ============================================================================

#[test]
fn a_placeholders_content_is_read_back_from_the_value() {
    struct Label(String);
    impl PlaceholderContent for Label {
        fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
            SizedBox::new(8.0, 8.0).boxed()
        }
    }

    let controller = TextEditingController::with_text("ab");
    controller.set_caret_byte_offset(1);
    let chip = controller
        .insert_placeholder(Chip::new(7))
        .expect("an id is left");
    let label = controller
        .insert_placeholder(Label("ada".into()))
        .expect("an id is left");
    assert_eq!(controller.text(), marked("a**b"));
    assert_eq!(controller.caret_byte_offset(), byte("a**b", 3));

    let value = controller.value();
    let chip = value.placeholder(chip).expect("in the value");
    let label = value.placeholder(label).expect("in the value");
    assert_eq!((chip.offset(), label.offset()), (1, 1 + MARK.len_utf8()));
    assert_eq!(chip.content::<Chip>().map(|chip| chip.number), Some(7));
    assert!(chip.content::<Label>().is_none(), "another type");
    let name = label.content::<Label>().map(|label| label.0.as_str());
    assert_eq!(name, Some("ada"));
    assert!(label.content::<Chip>().is_none(), "another type");
}

#[test]
fn a_listener_reads_an_inserted_placeholders_content_inside_the_edit() {
    let controller = TextEditingController::with_text("ab");
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (sink, read) = (Rc::clone(&heard), controller.clone());
    let _listener = controller
        .listenable()
        .listen(Rc::new(move || sink.borrow_mut().push(written(&read))));
    controller
        .insert_placeholder(Chip::new(4))
        .expect("an id is left");
    assert_eq!(*heard.borrow(), ["ab4"], "one edit, and the chip is in it");
}

/// A content lives while the value holds its chip or a step of the history can bring the chip
/// back, by an undo or by a redo, and goes with the last of them.
#[test]
fn a_content_is_dropped_when_nothing_can_show_its_chip() {
    // Taken out by a step that a new edit makes unreachable.
    let alive = Rc::new(());
    let controller = TextEditingController::with_text("a");
    controller
        .insert_placeholder(Chip::counted(0, &alive))
        .expect("an id is left");
    assert_eq!(alive_of(&alive), 1, "in the value");
    assert!(controller.undo());
    assert_eq!(written(&controller), "a");
    assert_eq!(alive_of(&alive), 1, "a redo can bring it back");
    controller.insert_str("b");
    assert_eq!(alive_of(&alive), 0, "nothing can be redone");

    // Taken out by the oldest step, which leaves as the one after the thousandth comes.
    let alive = Rc::new(());
    let chips = |number| Chip::counted(number, &alive);
    let controller = TextEditingController::with_value(value_of("0", chips));
    controller.backspace();
    assert_eq!(written(&controller), "");
    for step in 1..1000 {
        controller.insert_str("two");
        assert_eq!(alive_of(&alive), 1, "an undo can bring it back: {step}");
    }
    controller.insert_str("two");
    assert_eq!(alive_of(&alive), 0, "its step is gone");

    // In the value and in the history, both of which another text ends.
    let alive = Rc::new(());
    let chips = |number| Chip::counted(number, &alive);
    let controller = TextEditingController::with_value(value_of("01", chips));
    controller.backspace();
    assert_eq!(alive_of(&alive), 2);
    controller.set_text("plain");
    assert_eq!(alive_of(&alive), 0);
}

/// A mounted field keeps no content the value and the history let go, also while nothing is told to
/// an input method: before the field was ever focused, after it lost the focus, where it is
/// read-only, and where it was handed another controller.
#[test]
fn a_mounted_field_keeps_no_content_its_value_let_go() {
    type Lose = fn(&mut Harness, &TextEditingController, &Rc<FocusNode>);
    let set_text: Lose = |_, controller, _| controller.set_text("plain");
    let blurred: Lose = |harness, controller, node| {
        let _ = node.request_focus();
        harness.tick();
        controller.insert_str("x");
        harness.tick();
        node.unfocus();
        harness.tick();
        controller.set_text("plain");
    };
    let another: Lose = |harness, controller, node| {
        let _ = node.request_focus();
        harness.tick();
        controller.insert_str("x");
        harness.tick();
        node.unfocus();
        harness.tick();
        harness.swap_root(EditableText::new(
            TextEditingController::new(),
            Rc::clone(node),
        ));
    };
    for (name, read_only, lose) in [
        ("never focused", false, set_text),
        ("no longer focused", false, blurred),
        ("read-only", true, blurred),
        ("another controller", false, another),
    ] {
        let alive = Rc::new(());
        let chips = |number| Chip::counted(number, &alive);
        let controller = TextEditingController::with_value(value_of("a01", chips));
        let node = FocusNode::with_debug_label("field with counted chips");
        let field = EditableText::new(controller.clone(), Rc::clone(&node)).read_only(read_only);
        let mut harness = mount_with_ime_on(field, TargetPlatform::Linux);
        harness.tick();
        assert_eq!(alive_of(&alive), 2, "{name}");
        lose(&mut harness, &controller, &node);
        drop(controller);
        harness.tick();
        assert_eq!(alive_of(&alive), 0, "{name}");
    }
}

/// The contents' own code runs with the controller free and the new value in it, wherever the
/// last holder lets go, and a panic in it leaves the value whole and the field at work.
#[test]
fn a_placeholders_content_runs_with_the_controller_released() {
    /// Lets a chip go that adds a mark to the controller as it does, and answers the value then.
    fn let_go(
        prepare: impl FnOnce(&TextEditingController, Chip),
        write: impl FnOnce(TextEditingController),
    ) -> String {
        let controller = TextEditingController::with_text("a");
        let own = controller.clone();
        let chip = Chip::dropping(0, move || own.insert_str("!"));
        prepare(&controller, chip);
        write(controller.clone());
        written(&controller)
    }
    let inserted = |controller: &TextEditingController, chip: Chip| {
        controller.insert_placeholder(chip).expect("an id is left");
    };
    let undone = |controller: &TextEditingController, chip: Chip| {
        controller.insert_placeholder(chip).expect("an id is left");
        assert!(controller.undo());
    };

    assert_eq!(
        let_go(inserted, |controller| controller
            .set_value(EditingText::from("new"))),
        "new!",
        "another value"
    );
    assert_eq!(
        let_go(undone, |controller| controller.insert_str("b")),
        "ab!",
        "a step that leaves the history"
    );
    assert_eq!(
        let_go(undone, |controller| {
            Field::of(controller).edit(|session| {
                session.insert_at_selection("b").expect("in range");
            });
        }),
        "ab!",
        "a session's write"
    );

    // A failure in the drop comes out of the write, which is done.
    let armed = Rc::new(Cell::new(true));
    let failing = |armed: &Rc<Cell<bool>>| {
        let armed = Rc::clone(armed);
        Chip::dropping(0, move || {
            assert!(!armed.replace(false), "the content's drop failed");
        })
    };
    let controller = TextEditingController::with_text("a");
    inserted(&controller, failing(&armed));
    let heard = Rc::new(Cell::new(0));
    let count = Rc::clone(&heard);
    let listener = controller
        .listenable()
        .listen(Rc::new(move || count.set(count.get() + 1)));
    assert!(raised(|| controller.set_text("new")));
    assert_eq!((written(&controller).as_str(), heard.get()), ("new", 1));
    controller.insert_str("!");
    assert_eq!((written(&controller).as_str(), heard.get()), ("new!", 2));
    drop(listener);

    armed.set(true);
    let controller = TextEditingController::with_text("a");
    undone(&controller, failing(&armed));
    let mut field = Field::of(controller);
    field.edit(|session| {
        session.insert_at_selection("b").expect("in range");
    });
    assert_eq!(written(&field.controller), "ab");
    assert_eq!(*field.changed.borrow(), ["ab"], "the owner still heard it");
    assert!(
        raised(|| field.harness.tick()),
        "a store keeps an owner's failure for the owner's turn"
    );
    field.edit(|session| {
        session.insert_at_selection("c").expect("in range");
    });
    assert_eq!(written(&field.controller), "abc", "the next edit");
}

/// A lock whose field lets a chip go while it is held may be the last to hold the content, whether
/// it reads, writes nothing or has its write refused. The content goes once the lock is released:
/// it can take the next one, and its panic does not come out of the lock that was granted.
#[test]
fn a_content_a_lock_was_last_to_hold_goes_when_the_lock_is_released() {
    #[derive(Clone, Copy, Debug)]
    enum Lock {
        Reads,
        WritesNothing,
        IsRefused,
    }
    for lock in [Lock::Reads, Lock::WritesNothing, Lock::IsRefused] {
        let controller = TextEditingController::with_text("a");
        let store: Rc<RefCell<Option<Rc<dyn TextStore>>>> = Rc::default();
        let (asked, taken) = (Rc::clone(&store), Rc::new(Cell::new(None)));
        let answer = Rc::clone(&taken);
        let chip = Chip::dropping(0, move || {
            let store = asked.borrow().clone().expect("the field is mounted");
            answer.set(Some(store.read_now(|_| ()).is_ok()));
            assert!(std::thread::panicking(), "the content's drop failed");
        });
        controller.insert_placeholder(chip).expect("an id is left");
        let mut field = Field::of(controller.clone());
        *store.borrow_mut() = Some(field.store());
        let held = Rc::clone(&taken);
        let let_go = move || {
            controller.set_text("plain");
            assert_eq!(held.get(), None, "{lock:?}: the lock holds the content");
        };
        match lock {
            Lock::Reads => field
                .store()
                .read_now(move |_| let_go())
                .expect("a free store reads at once"),
            Lock::WritesNothing => field.edit(move |_| let_go()),
            Lock::IsRefused => field.edit(move |session| {
                session.insert_at_selection("b").expect("in range");
                let_go();
            }),
        }
        assert_eq!(taken.get(), Some(true), "{lock:?}");
        assert_eq!(written(&field.controller), "plain", "{lock:?}");
        assert!(raised(|| field.harness.tick()), "{lock:?}: kept for later");
        *store.borrow_mut() = None;
        field.edit(|session| {
            session.insert_at_selection("!").expect("in range");
        });
        assert_eq!(written(&field.controller), "plain!", "{lock:?}: the next");
    }
}

/// The store holds no content while it tells an input method of an edit: a chip that goes as the
/// platform hears goes then, where its failure is the failure of what let it go, and not after.
#[test]
fn a_content_let_go_as_the_platform_hears_goes_at_once() {
    struct Clears {
        own: TextEditingController,
        dropped: Rc<Cell<bool>>,
        gone: Rc<Cell<Option<bool>>>,
    }
    impl TextStoreObserver for Clears {
        fn text_changed(&self, _change: TextChange) {
            if self.gone.get().is_none() {
                self.own.set_text("");
                self.gone.set(Some(self.dropped.get()));
            }
        }
        fn selection_changed(&self) {}
        fn layout_changed(&self) {}
        fn status_changed(&self) {}
    }
    let mut field = Field::new("a");
    let own = field.controller.clone();
    let (dropped, gone) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(None)));
    let drops = Rc::clone(&dropped);
    own.insert_placeholder(Chip::dropping(0, move || drops.set(true)))
        .expect("an id is left");
    field.store().set_observer(Some(Rc::new(Clears {
        own: own.clone(),
        dropped,
        gone: Rc::clone(&gone),
    })));
    own.insert_str("b");
    field.harness.tick();
    assert_eq!(gone.get(), Some(true));
    assert_eq!(written(&own), "");
}

// ============================================================================
// What a write makes of a chip
// ============================================================================

#[test]
fn pasting_an_object_replacement_character_adds_no_placeholder() {
    let paste: fn(&mut Field, String) = |field, text| {
        field.harness.clipboard().set_text(text);
        assert!(field.chord("v"));
    };
    let set_text: fn(&mut Field, String) = |field, text| {
        let whole = field.controller.text() + &text;
        field.controller.set_text(whole);
    };
    let commit: fn(&mut Field, String) = |field, text| {
        field.edit(move |session| {
            session.insert_at_selection(&text).expect("in range");
        });
    };
    for (name, write) in [
        ("a paste", paste),
        ("set_text", set_text),
        ("a commit", commit),
    ] {
        for (before, after) in [("a", "ax*y"), ("0a", "0ax*y"), ("a0", "a0x*y")] {
            let mut field = Field::new(before);
            write(&mut field, marked("x*y"));
            field.harness.tick();
            assert_eq!(written(&field.controller), after, "{name} into {before:?}");
            assert_eq!(field.platform_text(), marked(after), "{name}");
        }
    }
}

#[test]
fn a_write_that_hands_a_chips_character_back_keeps_the_chip() {
    assert_whole_writes(&[
        ("a0b", "a*b", "a0b"),
        ("a0b", "x*yz", "x0yz"),
        ("to 0 and 1", "to * and ", "to 0 and "),
        ("0*1", "x*y*z*", "x0y*z1"),
    ]);

    // One range replace, and a composition over a selection that holds the chip.
    let field = Field::new("a0b");
    field.edit(|session| {
        session
            .replace(units(1..3), &marked("x*"))
            .expect("in range");
    });
    assert_eq!(written(&field.controller), "ax0");

    let field = Field::new("a0b");
    select(&field.controller, 0..3);
    field.edit(|session| {
        session
            .set_composition(Some(composing(0..3)))
            .expect("in range");
    });
    assert_eq!(written(&field.controller), "a0b", "started");
    field.edit(|session| {
        session
            .replace(units(0..3), &marked("x*yy"))
            .expect("in range");
        session
            .set_composition(Some(composing(0..4)))
            .expect("in range");
    });
    assert_eq!(written(&field.controller), "x0yy", "updated");
    field.edit(|session| {
        session
            .replace(units(0..4), &marked("z*w"))
            .expect("in range");
        session.set_composition(None).expect("no composition");
    });
    assert_eq!(written(&field.controller), "z0w", "ended");
    assert!(field.controller.undo());
    assert_eq!(written(&field.controller), "a0b", "one step of the history");
}

#[test]
fn a_whole_value_write_removes_only_the_chips_it_leaves_out() {
    assert_whole_writes(&[
        ("a0b1c2", "a*bc*", "a0bc2"),
        ("a0b1c2", "ab*c*", "ab1c2"),
        ("a0b1c2", "a*b*c", "a0b1c"),
        ("a0b1c2", "a*x*c*", "a0x1c2"),
        ("a0b1c2", "abc", "abc"),
        // One of two side by side: the text does not say which.
        ("a01b", "a*b", "a*b"),
    ]);
}

#[test]
fn a_write_that_changes_its_count_of_object_characters_removes_its_chips() {
    assert_whole_writes(&[
        ("a0b1", "x*y", "x*y"),
        ("0a", "x*y*z", "x*y*z"),
        ("0", "x", "x"),
    ]);

    // Over a selection, by a key, a paste and an input method; what is around it stays.
    let mut field = Field::new("0a1b2");
    select(&field.controller, 1..4);
    field.controller.insert_str("x");
    assert_eq!(written(&field.controller), "0x2");
    assert!(field.controller.undo());
    select(&field.controller, 1..4);
    field.harness.clipboard().set_text(marked("**"));
    assert!(field.chord("v"));
    assert_eq!(written(&field.controller), "0**2");
    assert!(field.controller.undo());
    field.harness.tick();
    field.edit(|session| {
        session.replace(units(1..4), "").expect("in range");
    });
    assert_eq!(written(&field.controller), "02");
}

/// A chip in another's place is a change of the value and none of its text.
#[test]
fn an_id_only_change_reaches_on_changed_and_not_the_platform() {
    let mut field = Field::new("a0b");
    select(&field.controller, 1..2);
    field
        .controller
        .insert_placeholder(Chip::new(1))
        .expect("an id is left");
    field.harness.tick();
    assert_eq!(written(&field.controller), "a1b");
    assert!(
        field.changed.borrow().is_empty(),
        "the application's own edit"
    );

    assert!(field.chord("z"));
    assert_eq!(written(&field.controller), "a0b");
    assert_eq!(*field.changed.borrow(), [marked("a*b")], "the user's edit");
    assert!(field.platform.borrow().is_empty(), "no character moved");

    // What is reported next is told from the value the platform holds.
    field.controller.set_caret_byte_offset(byte("a0b", 3));
    field.controller.insert_str("x");
    field.harness.tick();
    let [change] = field.platform.borrow()[..] else {
        panic!("one change: {:?}", field.platform.borrow());
    };
    assert_eq!(
        (
            change.start.get(),
            change.old_end.get(),
            change.new_end.get()
        ),
        (3, 3, 4)
    );
}

#[test]
fn composing_beside_a_chip_keeps_the_chip() {
    for (before, at, shown, after) in [
        ("a0b", 2, ["a0xb", "a0xyb", "a0zb"], "a0b"),
        ("a0b", 1, ["ax0b", "axy0b", "az0b"], "a0b"),
        ("01", 1, ["0x1", "0xy1", "0z1"], "01"),
    ] {
        let field = Field::new(before);
        select(&field.controller, at..at);
        let mut end = at;
        for (text, shown) in ["x", "xy", "z"].into_iter().zip(shown) {
            let old = units(at..end);
            end = at + text.len();
            let ends = text == "z";
            field.edit(move |session| {
                session.replace(old, text).expect("in range");
                let composition = (!ends).then(|| composing(at..end));
                session.set_composition(composition).expect("in range");
            });
            assert_eq!(written(&field.controller), shown);
        }
        assert!(field.controller.undo());
        assert_eq!(written(&field.controller), after);
    }
}

/// An undo puts back the chip that was there, under its id and with what it stands for, and a redo
/// takes it out again.
#[test]
fn undoing_a_deleted_chip_restores_its_id() {
    let backspace: fn(&mut Field) = |field| field.controller.backspace();
    let cut: fn(&mut Field) = |field| assert!(field.chord("x"));
    let typed: fn(&mut Field) = |field| field.controller.insert_str("x");
    let removed: fn(&mut Field) = |field| {
        let value = field.controller.value();
        let id = value.placeholders().nth(1);
        let id = id.expect("the second chip").id();
        assert!(field.controller.remove_placeholder(id));
        assert!(!field.controller.remove_placeholder(id), "it is gone");
    };
    for (name, selected, delete, left) in [
        ("backspace", 3..3, backspace, "a02"),
        ("a cut", 1..4, cut, "a"),
        ("a letter typed over it", 2..3, typed, "a0x2"),
        ("removed by its id", 4..4, removed, "a02"),
    ] {
        let mut field = Field::new("a012");
        select(&field.controller, selected);
        let before = field.controller.value();
        delete(&mut field);
        assert_eq!(written(&field.controller), left, "{name}");
        for _ in 0..2 {
            assert!(field.controller.undo());
            assert_eq!(field.controller.value(), before, "{name}: the same ids");
            assert_eq!(written(&field.controller), "a012", "{name}: and contents");
            assert!(field.controller.redo());
            assert_eq!(written(&field.controller), left, "{name}");
        }
    }
}

/// What a keyboard types or erases a character at a time goes on with the step before it, a letter
/// it composed included. A word it puts in place of a word is a step of its own though one letter
/// tells the two apart, and so is a text assistive technology sets.
#[test]
fn a_platforms_replacement_is_a_step_of_its_own() {
    /// One lock that puts `text` in place of the UTF-16 units `range`.
    fn put(field: &Field, range: Range<usize>, text: &'static str) {
        field.edit(move |session| {
            session.replace(units(range), text).expect("in range");
        });
    }
    /// The letters of "cal", each in a lock of its own.
    fn type_cal(field: &Field) {
        for (at, letter) in ["c", "a", "l"].into_iter().enumerate() {
            put(field, at..at, letter);
        }
    }
    type Case = (
        &'static str,
        &'static str,
        fn(&mut Field),
        &'static [&'static str],
    );
    let cases: &[Case] = &[
        ("letters", "", |field| type_cal(field), &["cal", ""]),
        (
            "erased",
            "abc",
            |field| {
                put(field, 2..3, "");
                put(field, 1..2, "");
            },
            &["a", "abc"],
        ),
        (
            "a letter composed",
            "",
            |field| {
                put(field, 0..0, "a");
                field.edit(|session| {
                    session.replace(units(1..1), "\u{B4}").expect("in range");
                    let composed = Some(composing(1..2));
                    session.set_composition(composed).expect("in range");
                });
                field.edit(|session| {
                    session.replace(units(1..2), "\u{E9}").expect("in range");
                    session.set_composition(None).expect("no composition");
                });
            },
            &["a\u{E9}", ""],
        ),
        (
            "a letter put in by a correction",
            "",
            |field| {
                type_cal(field);
                put(field, 0..3, "call");
            },
            &["call", "cal", ""],
        ),
        (
            "a letter taken out by one, then one erased",
            "helllo",
            |field| {
                put(field, 0..6, "hello");
                put(field, 4..5, "");
            },
            &["hell", "hello", "helllo"],
        ),
        (
            "a correction in two writes of one lock",
            "",
            |field| {
                type_cal(field);
                field.edit(|session| {
                    session.replace(units(0..3), "").expect("in range");
                    session.replace(units(0..0), "call").expect("in range");
                });
            },
            &["call", "cal", ""],
        ),
        (
            "a word composed again",
            "",
            |field| {
                type_cal(field);
                field.edit(|session| {
                    let word = Some(composing(0..3));
                    session.set_composition(word).expect("in range");
                });
                field.edit(|session| {
                    session.replace(units(0..3), "call").expect("in range");
                    session.set_composition(None).expect("no composition");
                });
            },
            &["call", "cal", ""],
        ),
        (
            "a correction that ends a composition beside it",
            "",
            |field| {
                put(field, 0..0, "c");
                put(field, 1..1, "a");
                field.edit(|session| {
                    session.replace(units(2..2), "x").expect("in range");
                    let composed = Some(composing(2..3));
                    session.set_composition(composed).expect("in range");
                });
                field.edit(|session| {
                    session.replace(units(2..3), "").expect("in range");
                    session.replace(units(0..2), "").expect("in range");
                    session.replace(units(0..0), "cal").expect("in range");
                    session.set_composition(None).expect("no composition");
                });
            },
            &["cal", "ca", ""],
        ),
        (
            "a syllable written while the next is composed, which is erased",
            "",
            |field| {
                put(field, 0..0, "a");
                field.edit(|session| {
                    session
                        .replace(units(1..1), "\u{AC00}\u{3134}")
                        .expect("in range");
                    let composed = Some(composing(2..3));
                    session.set_composition(composed).expect("in range");
                });
                field.edit(|session| {
                    session.replace(units(2..3), "").expect("in range");
                    session.set_composition(None).expect("no composition");
                });
            },
            &["a\u{AC00}", ""],
        ),
        (
            "a letter with a line break the field does not take",
            "",
            |field| {
                put(field, 0..0, "c");
                put(field, 1..1, "a\n");
            },
            &["ca", ""],
        ),
        (
            "the same before an equal letter",
            "lot",
            |field| {
                put(field, 0..0, "a");
                put(field, 1..1, "l\n");
            },
            &["allot", "lot"],
        ),
        (
            "set by assistive technology",
            "",
            |field| {
                type_cal(field);
                field.set_by_assistive_technology("call");
            },
            &["call", "cal", ""],
        ),
    ];
    for (name, text, edit, steps) in cases {
        let mut field = Field::new(text);
        edit(&mut field);
        let mut undone = vec![field.controller.text()];
        while field.controller.undo() {
            undone.push(field.controller.text());
        }
        assert_eq!(undone, *steps, "{name}");
    }
}

/// Chips deleted one after another are steps of their own: each undo brings one back.
#[test]
fn a_deleted_chip_is_a_step_of_its_own() {
    let controller = controller("a01b");
    for _ in 0..4 {
        controller.backspace();
    }
    assert_eq!(written(&controller), "");
    let mut undone = Vec::new();
    while controller.undo() {
        undone.push(written(&controller));
    }
    assert_eq!(undone, ["a", "a0", "a01", "a01b"]);
}

#[test]
fn a_set_text_begins_a_new_history_and_its_chips_do_not_return() {
    let set_text: fn(&TextEditingController) = |controller| controller.set_text("plain");
    let set_value: fn(&TextEditingController) =
        |controller| controller.set_value(EditingText::from("plain"));
    for write in [set_text, set_value] {
        let controller = controller("a0b1");
        controller.backspace();
        let kept = controller.value();
        write(&controller);
        assert_eq!(written(&controller), "plain");
        assert!(!controller.can_undo() && !controller.can_redo());
        assert!(!controller.undo());
        assert_eq!(written(&controller), "plain");

        controller.set_value(kept.clone());
        assert_eq!(controller.value(), kept, "a value kept is set again whole");
        assert_eq!(written(&controller), "a0b");
        assert!(!controller.can_undo());
    }
}

#[test]
fn an_edit_through_any_controller_method_keeps_text_and_placeholders_in_step() {
    type Edit = fn(&TextEditingController);
    let edits: [(&str, Range<usize>, Edit, &str); 18] = [
        ("insert", 2..2, |c| c.insert_str("x"), "a0xb1c"),
        ("insert over", 0..3, |c| c.insert_str("x"), "x1c"),
        ("insert nothing over", 1..2, |c| c.insert_str(""), "ab1c"),
        ("backspace a chip", 2..2, |c| c.backspace(), "ab1c"),
        ("backspace a letter", 3..3, |c| c.backspace(), "a01c"),
        ("backspace over", 1..4, |c| c.backspace(), "ac"),
        ("delete a chip", 1..1, |c| c.delete_forward(), "ab1c"),
        ("delete a letter", 0..0, |c| c.delete_forward(), "0b1c"),
        (
            "delete a chip as a word",
            2..2,
            |c| c.delete_word_backward(),
            "ab1c",
        ),
        (
            "delete a chip as the next word",
            3..3,
            |c| c.delete_word_forward(),
            "a0bc",
        ),
        ("set the text", 0..0, |c| c.set_text(marked("a*b")), "a0b"),
        ("clear", 0..0, |c| c.clear(), ""),
        ("set a value", 0..0, |c| c.set_value(value("2z")), "2z"),
        ("insert a chip", 1..1, |c| insert_chip(c, 5), "a50b1c"),
        ("insert a chip over", 1..4, |c| insert_chip(c, 5), "a5c"),
        (
            "undo",
            1..4,
            |c| {
                c.insert_str("x");
                assert!(c.undo());
            },
            "a0b1c",
        ),
        (
            "redo",
            1..4,
            |c| {
                c.insert_str("x");
                assert!(c.undo() && c.redo());
            },
            "axc",
        ),
        (
            "undo an inserted chip",
            0..0,
            |c| {
                insert_chip(c, 5);
                assert!(c.undo());
            },
            "a0b1c",
        ),
    ];
    for (name, selected, edit, after) in edits {
        let controller = controller("a0b1c");
        select(&controller, selected);
        edit(&controller);
        assert_eq!(written(&controller), after, "{name}");
    }

    let field = Field::new("a0b1c");
    field.edit(|session| {
        session.replace(units(1..3), "xy").expect("in range");
    });
    assert_eq!(written(&field.controller), "axy1c", "a session");
}

/// The caret and the selection stay on the characters they were at when a chip is removed by its
/// id, wherever it stood.
#[test]
fn removing_a_chip_by_its_id_leaves_the_selection_where_it_stood() {
    for (anchor, extent, left) in [(0, 0, 0..0), (1, 1, 1..1), (2, 2, 1..1), (4, 1, 1..3)] {
        let controller = controller("a0bc");
        controller.set_selection(byte("a0bc", anchor), byte("a0bc", extent));
        let id = controller.value().placeholders().next().expect("one").id();
        assert!(controller.remove_placeholder(id));
        assert_eq!(written(&controller), "abc");
        assert_eq!(controller.selection(), left, "{anchor}..{extent}");
        assert!(
            controller.caret_byte_offset() == left.start,
            "the caret end stays the caret end"
        );
    }
}

#[test]
fn a_session_that_ends_after_an_inserted_placeholder_is_dropped() {
    let field = Field::new("a0b");
    let own = field.controller.clone();
    field.edit(move |session| {
        session.replace(units(1..2), "x").expect("in range");
        own.set_caret_byte_offset(0);
        own.insert_placeholder(Chip::new(1)).expect("an id is left");
    });
    assert_eq!(
        written(&field.controller),
        "1a0b",
        "the application's edit stands, with the chip the session would have removed"
    );
}

/// The writes of a lock are read together where they touch, and apart where they do not; two
/// locks are two edits.
#[test]
fn the_writes_of_one_lock_that_touch_are_one_replace() {
    /// The bytes a write names, in UTF-16 units, and what it puts there.
    type Write = (Range<usize>, &'static str);
    let done: &[Write] = &[
        // As a Wayland `done` applies: the preedit goes, what is around the cursor goes, the
        // commit comes and then the next preedit.
        (3..4, ""),
        (1..3, ""),
        (1..1, "*c"),
        (3..3, "q"),
    ];
    let twice: &[Write] = &[(0..3, ""), (0..0, "x*y")];
    let rows: &[(&str, &[Write], &str, &str)] = &[
        ("a0bp", done, "a0cq", "a*cq"),
        ("a0b", twice, "x0y", "x*y"),
        ("a0bcd", &[(1..2, ""), (3..3, "x")], "abcxd", "abcxd"),
        ("a0b1c", &[(3..4, ""), (0..1, "x")], "x0bc", "x0bc"),
        ("a012b", &[(2..3, "")], "a02b", "a02b"),
    ];
    for (before, writes, one_lock, a_lock_each) in rows {
        let write = |session: &mut dyn TextStoreEdit, (range, text): &Write| {
            session
                .replace(units(range.clone()), &marked(text))
                .expect("in range");
        };
        let field = Field::new(before);
        let all = writes.to_vec();
        field.edit(move |session| {
            for one in &all {
                write(session, one);
            }
        });
        assert_eq!(
            written(&field.controller),
            *one_lock,
            "{before:?}, one lock"
        );

        let field = Field::new(before);
        for one in *writes {
            field.edit(move |session| write(session, one));
        }
        assert_eq!(
            written(&field.controller),
            *a_lock_each,
            "{before:?}, a lock each"
        );
    }
}

/// An input method that writes nothing where nothing stood, as an empty marked text or an empty
/// commit does, changes nothing: the chips stay, and nobody hears of a change.
#[test]
fn a_lock_that_writes_nothing_leaves_the_chips() {
    let empty = |at: usize| (at..at, "");
    let rows: &[&[(Range<usize>, &str)]] = &[
        &[empty(1)],
        &[empty(0), empty(2), empty(3)],
        // A letter that goes again under the same lock.
        &[(2..2, "x"), (2..3, "")],
    ];
    for writes in rows {
        let mut field = Field::new("a0b");
        let before = field.controller.value();
        let all = writes.to_vec();
        field.edit(move |session| {
            for (range, text) in all {
                session.replace(units(range), text).expect("in range");
            }
        });
        field.harness.tick();
        assert_eq!(field.controller.value(), before, "{writes:?}");
        assert!(field.changed.borrow().is_empty(), "{writes:?}");
        assert!(!field.controller.can_undo(), "{writes:?}");
    }

    // Beside a write that does change the text.
    let field = Field::new("a0b1");
    field.edit(|session| {
        session.replace(units(1..1), "").expect("in range");
        session.replace(units(3..3), "x").expect("in range");
        session.replace(units(0..0), "").expect("in range");
    });
    assert_eq!(written(&field.controller), "a0bx1");
}

// ============================================================================
// Assistive technology
// ============================================================================

#[test]
fn a_value_set_by_assistive_technology_removes_only_the_chips_it_leaves_out() {
    for (text, after) in [
        ("to * and *", "to 0 and 1"),
        ("to * *", "to 0 1"),
        ("to  and *", "to  and 1"),
        ("to them", "to them"),
    ] {
        let mut field = Field::new("to 0 and 1");
        field.set_by_assistive_technology(&marked(text));
        assert_eq!(written(&field.controller), after, "{text:?}");
    }
}

#[test]
fn a_value_set_by_assistive_technology_is_one_step_of_the_history() {
    let mut field = Field::new("a0");
    field.controller.insert_str("bb");
    let before = field.controller.value();
    field.set_by_assistive_technology("abb!");
    assert_eq!(written(&field.controller), "abb!");
    assert_eq!(*field.changed.borrow(), ["abb!"]);
    field.set_by_assistive_technology("abb!");
    assert_eq!(
        field.changed.borrow().len(),
        1,
        "the same text is no change"
    );

    assert!(field.controller.undo(), "one step");
    assert_eq!(field.controller.value(), before, "the chip under its id");
    assert!(field.controller.undo(), "the step made before the set");
    assert_eq!(written(&field.controller), "a0");
    assert!(!field.controller.can_undo());
}

/// A set in the middle of a composition ends it first, as a paste does: what was composed is a step
/// of its own, which one undo of the set brings back.
#[test]
fn a_value_set_by_assistive_technology_ends_a_composition_first() {
    let mut field = Field::new("a0");
    field.edit(|session| {
        session.replace(units(2..2), "xy").expect("in range");
        session
            .set_composition(Some(composing(2..4)))
            .expect("in range");
    });
    assert!(field.controller.is_composing());
    field.set_by_assistive_technology(&marked("b*xy"));
    assert_eq!(written(&field.controller), "b0xy");
    assert!(!field.controller.is_composing());
    assert_eq!(
        *field.changed.borrow(),
        [marked("a*xy"), marked("b*xy")],
        "the composed text, then the set"
    );

    assert!(field.controller.undo());
    assert_eq!(written(&field.controller), "a0xy", "what was composed");
    assert!(field.controller.undo());
    assert_eq!(written(&field.controller), "a0");
    assert!(!field.controller.can_undo());
}

// ============================================================================
// The clipboard and the primary selection
// ============================================================================

#[test]
fn copying_across_a_chip_leaves_it_out() {
    let mut field = Field::new("a0b*1c");
    select(&field.controller, 0..6);
    assert_eq!(field.controller.selected_text(), marked("ab*c"));
    assert!(field.chord("c"));
    assert_eq!(field.harness.clipboard().text(), Some(marked("ab*c")));
    let primary = field.harness.primary_selection();
    assert!(primary.is_claimed());
    assert_eq!(primary.text(), Some(marked("ab*c")));
    assert_eq!(written(&field.controller), "a0b*1c");
}

#[test]
fn a_cut_removes_the_chips_of_its_selection() {
    let mut field = Field::new("a0b1c");
    select(&field.controller, 1..4);
    assert!(field.chord("x"));
    assert_eq!(field.harness.clipboard().text().as_deref(), Some("b"));
    assert_eq!(written(&field.controller), "ac");

    // Chips alone have no text for the clipboard to take, so nothing is awaited or written, and
    // a copy of them is no copy.
    let field = Field::new("a01c");
    field.harness.clipboard().set_text("other");
    select(&field.controller, 1..3);
    assert!(!field.press("c"), "nothing to copy");
    assert!(field.press("x"), "the cut is performed");
    assert_eq!(written(&field.controller), "ac", "at once");
    assert_eq!(*field.changed.borrow(), ["ac"]);
    assert_eq!(field.harness.clipboard().text().as_deref(), Some("other"));

    // Another chip in the place of the one that was cut, before the clipboard answers.
    let mut field = Field::new("a0c");
    let hold = field.harness.clipboard().hold_writes();
    select(&field.controller, 0..3);
    assert!(field.press("x"));
    assert_eq!(hold.held(), 1);
    field.controller.set_value(value("a1c"));
    select(&field.controller, 0..3);
    drop(hold);
    field.harness.tick();
    assert_eq!(written(&field.controller), "a1c", "it cut another value");
}

#[test]
fn a_selection_of_chips_alone_claims_no_primary_selection() {
    let field = Field::new("a01c");
    let primary = field.harness.primary_selection();
    primary.select("other");
    select(&field.controller, 1..3);
    assert!(!primary.is_claimed());
    assert_eq!(primary.text().as_deref(), Some("other"));
    select(&field.controller, 1..4);
    assert!(primary.is_claimed(), "with text it is");
    assert_eq!(primary.text().as_deref(), Some("c"));
}

// ============================================================================
// A mounted field
// ============================================================================

/// A chip in a mounted field is one character to all that count: a screen reader's value, a caret
/// step, an input method's write and a deletion, in a field of each kind. What the field shows for
/// it is in `field_chips`.
#[test]
fn a_chip_in_a_mounted_field_counts_as_one_character() {
    type Configure = fn(EditableText) -> EditableText;
    let fields: [(Role, Configure, String); 3] = [
        (Role::TextInput, |field| field, marked("a*b")),
        (
            Role::PasswordInput,
            |field| field.obscure_text(true),
            "\u{2022}".repeat(3),
        ),
        (
            Role::MultilineTextInput,
            |field| field.lines(FieldLines::many(..)),
            marked("a*b"),
        ),
    ];
    for (role, configure, shown) in fields {
        let mut field = Field::configured(controller("a0b"), configure);
        let tree = field.harness.a11y_tree().expect("published semantics");
        let node = tree.find(role).expect("the field");
        assert_eq!(node.value(), Some(shown.as_str()), "{role:?}");

        field.controller.set_caret_byte_offset(1);
        field.controller.move_caret_right();
        assert_eq!(field.controller.caret_byte_offset(), byte("a0b", 2));
        field.harness.tick();
        field.edit(|session| {
            session.insert_at_selection("x").expect("in range");
        });
        field.harness.tick();
        assert_eq!(written(&field.controller), "a0xb", "{role:?}");
        field.controller.backspace();
        field.controller.backspace();
        field.harness.tick();
        assert_eq!(written(&field.controller), "ab", "{role:?}");
    }
}

/// A field of one line drops the break an input method writes beside a chip, alone or among other
/// text, and keeps the chip; one of many lines keeps both. Two writes under one lock leave the chip
/// between them and the one after them.
#[test]
fn a_break_an_input_method_writes_beside_a_chip_leaves_the_chip() {
    type Write = (Range<usize>, &'static str);
    let rows: [(&str, &[Write], &str, &str); 8] = [
        ("a0b", &[(1..1, "\n")], "a0b", "a\n0b"),
        ("a0b", &[(2..2, "\n")], "a0b", "a0\nb"),
        ("a0b", &[(1..2, "\n*\r\n")], "a0b", "a\n0\nb"),
        ("a0b", &[(1..2, "x\n*y")], "ax0yb", "ax\n0yb"),
        ("01", &[(0..2, "*\n*")], "01", "0\n1"),
        ("0", &[(0..1, "\n")], "", "\n"),
        (
            "a0b1",
            &[(1..1, "\r\n"), (5..5, "\n\r")],
            "a0b1",
            "a\n0b\n\n1",
        ),
        ("a0b1", &[(2..3, "\r\nc"), (0..1, "\r")], "0c1", "\n0\nc1"),
    ];
    for (before, writes, one, many) in rows {
        for (lines, after) in [(FieldLines::ONE, one), (FieldLines::many(..), many)] {
            let mut field = Field::configured(controller(before), |field| field.lines(lines));
            let ids = |field: &Field| -> Vec<PlaceholderId> {
                let value = field.controller.value();
                value.placeholders().map(|chip| chip.id()).collect()
            };
            let had = ids(&field);
            let writes: Vec<_> = writes
                .iter()
                .map(|(range, text)| (units(range.clone()), marked(text)))
                .collect();
            field.edit(move |session| {
                for (range, text) in &writes {
                    session.replace(*range, text).expect("in range");
                }
            });
            field.harness.tick();
            let row = format!("{before:?} in {lines:?}");
            assert_eq!(written(&field.controller), after, "{row}");
            assert!(ids(&field).iter().all(|id| had.contains(id)), "{row}");
            assert_eq!(field.platform_text(), marked(after), "{row}");
        }
    }
}

/// A session leaves the caret beside the text it wrote there, and at the text after a deletion. One
/// that writes elsewhere, or only ends a composition, leaves it on the side it stood on.
///
/// Red-check: leave the caret at the text after what was written.
/// ```diff
/// src/text/text_store.rs
/// -Beside::Written => edited(true),
/// +Beside::Written => edited(false),
/// ```
/// Red-check: put the caret of a deletion beside the text before it.
/// ```diff
/// src/text/text_store.rs
/// -Beside::Changed => edited(false),
/// +Beside::Changed => edited(true),
/// ```
/// Red-check: turn the caret when a word is corrected at another place.
/// ```diff
/// src/text/text_store.rs
/// -Beside::Kept(place) if wrote && held.is_caret_at(place) => held.affinity,
/// +Beside::Kept(place) if false && held.is_caret_at(place) => held.affinity,
/// ```
/// Red-check: turn the caret when only the composition ends.
/// ```diff
/// src/text/text_store.rs
/// -if !wrote && held.selects_as(selection) {
/// +if false {
/// ```
/// Red-check: take a refused line break for written text.
/// ```diff
/// src/text/text_store.rs
/// -replaced.record(&range, kept.len());
/// +
/// ```
#[test]
fn a_session_leaves_the_caret_beside_what_it_wrote() {
    type Lock = fn(&mut dyn TextStoreEdit);
    fn compose(session: &mut dyn TextStoreEdit) {
        session.replace(units(2..2), "xy").expect("in range");
        session
            .set_composition(Some(composing(2..4)))
            .expect("in range");
        session.set_selection(caret(4)).expect("in range");
    }
    let rows: [(&str, &[Lock], usize, TextAffinity); 8] = [
        (
            "written",
            &[|session| {
                session.insert_at_selection("x").expect("in range");
            }],
            3,
            TextAffinity::Upstream,
        ),
        (
            "composed, then committed",
            &[
                compose,
                |session| {
                    session.set_selection(caret(2)).expect("in range");
                },
                |session| {
                    session.replace(units(2..4), "xy").expect("in range");
                    session.set_selection(caret(4)).expect("in range");
                    session.set_composition(None).expect("in range");
                },
            ],
            4,
            TextAffinity::Upstream,
        ),
        (
            "composed, then left as it is",
            &[compose, |session| {
                session.set_composition(None).expect("in range");
            }],
            4,
            TextAffinity::Upstream,
        ),
        (
            "deleted on",
            &[|session| {
                session.replace(units(2..3), "").expect("in range");
                session.set_selection(caret(2)).expect("in range");
            }],
            2,
            TextAffinity::Downstream,
        ),
        (
            "written elsewhere",
            &[|session| {
                session.replace(units(4..4), "x").expect("in range");
                session.set_selection(caret(2)).expect("in range");
            }],
            2,
            TextAffinity::Downstream,
        ),
        (
            "corrected before the caret",
            &[
                |session| {
                    session.insert_at_selection("x").expect("in range");
                },
                |session| {
                    session.replace(units(0..1), "yz").expect("in range");
                    session.set_selection(caret(4)).expect("in range");
                },
            ],
            4,
            TextAffinity::Upstream,
        ),
        (
            "breaks refused",
            &[|session| {
                session.replace(units(0..0), "\n\n").expect("in range");
                session.replace(units(7..7), "x").expect("in range");
                session.set_selection(caret(4)).expect("in range");
            }],
            2,
            TextAffinity::Downstream,
        ),
        (
            "moved",
            &[|session| session.set_selection(caret(3)).expect("in range")],
            3,
            TextAffinity::Downstream,
        ),
    ];
    for (what, locks, offset, affinity) in rows {
        let mut field = Field::new("abcde");
        field.controller.set_caret_byte_offset(2);
        field.harness.tick();
        for lock in locks {
            field.edit(*lock);
            field.harness.tick();
        }
        assert_eq!(
            painted_caret(&field),
            TextPosition::new(offset, affinity),
            "{what}"
        );
    }
}

/// A placeholder put in the field has the caret beside it, as text has, and one taken out elsewhere
/// leaves the caret on its side.
///
/// Red-check: leave the caret at the text after the placeholder.
/// ```diff
/// src/text/controller.rs
/// -guard.selection.affinity = TextAffinity::Upstream;
/// +guard.selection.affinity = TextAffinity::Downstream;
/// ```
/// Red-check: turn the caret when a placeholder goes elsewhere.
/// ```diff
/// src/text/controller.rs
/// -let affinity = if caret == at || caret == at + MARK_LEN {
/// +let affinity = if true {
/// ```
#[test]
fn a_placeholder_leaves_the_caret_beside_it() {
    let mut field = Field::new("ab");
    field.controller.set_caret_byte_offset(1);
    field
        .controller
        .insert_placeholder(Chip::new(1))
        .expect("an id is left");
    field.harness.tick();
    let after = TextPosition::upstream(1 + MARK.len_utf8());
    assert_eq!(painted_caret(&field), after);

    let mut field = Field::new("1abc");
    let end = marked("1ab").len();
    field.controller.set_caret_byte_offset(end);
    field.controller.insert_str("x");
    let chip = field
        .controller
        .value()
        .placeholders()
        .map(|chip| chip.id())
        .next();
    let chip = chip.expect("the value holds the chip");
    assert!(field.controller.remove_placeholder(chip));
    field.harness.tick();
    assert_eq!(painted_caret(&field), TextPosition::upstream(3));
}

/// The platform finds the caret where the field paints it, not at the other end of a run that
/// turns there.
///
/// Red-check: answer the caret's place at the text after it.
/// ```diff
/// src/text/text_store.rs
/// -if rendered.is_empty() && painted.offset == rendered.start {
/// +if false {
/// ```
#[test]
fn a_platform_finds_the_caret_where_it_is_painted() {
    let mut field = Field::new("\u{5D0}\u{5D1}");
    field.controller.set_caret_byte_offset(0);
    field.controller.insert_str("abc");
    field.harness.tick();
    let left = |at: usize| {
        let store = field.store();
        let rect = store.read_now(move |session| session.rect_for_range(units(at..at)));
        rect.expect("a free store reads at once")
            .expect("the field is laid out")
            .bounds
            .left()
    };
    // The caret is at the left of the Hebrew, whose first letter is at its right.
    let (after_abc, inside_hebrew) = (left(3), left(4));
    assert!(after_abc < inside_hebrew, "{after_abc}, {inside_hebrew}");
}
