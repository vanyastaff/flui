//! The misspelled words of a text field (ADR-0566): which fields ask the system's checker, what
//! they ask it, and which words they mark while the user writes.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Rect;
use flui_foundation::{IdMint, PressId};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_objects::RenderEditable;
use flui_platform::capability::{CapabilityProvider, ProviderContext};
use flui_platform::input::keyboard::{Code, Key, KeyPress, KeyState, Modifiers, NamedKey};
use flui_platform::popup::{PopupArea, WorkAreas};
use flui_platform::testing::WordListChecker;
use flui_platform::text::spelling::{Spelling, SpellingCapability};
use flui_platform::text::store::{Autofill, Correction, TextInputOptions};
use flui_platform::{PlatformInput, Unsupported, UnsupportedReason};
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec};
use flui_widgets::{Column, EditableText, FieldLines, SizedBox, TextEditingController, WidgetsApp};

const WIDTH: f64 = 300.0;

/// One [`Spelling`] for the application, as a host has.
#[derive(Clone, Default)]
struct Provider {
    checker: Option<WordListChecker>,
    spelling: Rc<OnceCell<Spelling>>,
}

impl CapabilityProvider<SpellingCapability> for Provider {
    fn provide(&self, ctx: &ProviderContext<'_>) -> Result<Spelling, Unsupported> {
        let Some(checker) = &self.checker else {
            return Err(Unsupported::new(UnsupportedReason::Unavailable));
        };
        let spelling = self
            .spelling
            .get_or_init(|| Spelling::new(checker.clone(), ctx.completions().clone()));
        Ok(spelling.clone())
    }
}

type Configure = fn(EditableText) -> EditableText;

/// A page with one field.
#[derive(Clone)]
struct Page {
    controller: TextEditingController,
    focus: Rc<FocusNode>,
    configure: Configure,
    /// What `on_changed` told.
    changed: Rc<RefCell<Vec<String>>>,
}

impl Page {
    fn view(&self) -> WidgetsApp {
        let field = EditableText::new(self.controller.clone(), Rc::clone(&self.focus))
            .lines(FieldLines::many(..))
            .on_changed({
                let changed = Rc::clone(&self.changed);
                move |_ctx, text| changed.borrow_mut().push(text.to_owned())
            });
        let field = SizedBox::width(WIDTH).child((self.configure)(field));
        WidgetsApp::new(Column::new((field,)))
    }
}

struct Scene {
    t: Tester,
    page: Page,
    checker: WordListChecker,
    provider: Provider,
}

impl Scene {
    fn new(text: &str, configure: Configure) -> Self {
        let checker = WordListChecker::knowing(["one", "two", "river", "four"]);
        Self::with(text, configure, Some(checker))
    }

    fn with(text: &str, configure: Configure, checker: Option<WordListChecker>) -> Self {
        Self::mount(text, configure, checker, false)
    }

    /// `on_popups`: in a window whose menus are surfaces of their own.
    fn mount(
        text: &str,
        configure: Configure,
        checker: Option<WordListChecker>,
        on_popups: bool,
    ) -> Self {
        let page = Page {
            controller: TextEditingController::with_text(text),
            focus: FocusNode::with_debug_label("field"),
            configure,
            changed: Rc::default(),
        };
        let provider = Provider {
            checker: checker.clone(),
            spelling: Rc::default(),
        };
        let screen = Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0);
        let screen = WorkAreas::try_new([screen]).expect("an area");
        let mut window = TestWindow::new(WindowSpec::new(400, 300))
            .capability::<SpellingCapability>(provider.clone());
        if on_popups {
            window = window.popups(PopupArea::Screen(screen));
        }
        let t = Tester::mount_in(page.view(), window);
        Self {
            t,
            page,
            checker: checker.unwrap_or_default(),
            provider,
        }
    }

    fn focused(mut self) -> Self {
        let _ = self.page.focus.request_focus();
        self.t.pump();
        self
    }

    fn typed(&mut self, text: &str) {
        for character in text.chars() {
            let mut bytes = [0; 4];
            self.page
                .controller
                .insert_str(character.encode_utf8(&mut bytes));
            self.t.pump();
        }
    }

    fn show(&mut self, page: Page) {
        self.page = page;
        self.t.replace_root(self.page.view());
        self.t.pump();
    }

    /// Opens the field's menu by its key, with the caret at `at`.
    fn ask_for_menu(&mut self, at: usize) {
        self.page.controller.set_caret_byte_offset(at);
        self.t.press_keys(&["Shift+F10"]);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.t.pump_for(Duration::from_millis(10));
        }
    }

    /// The items of the open menu; none while none is open.
    fn menu(&mut self) -> Vec<String> {
        nodes_below_window(&self.t.snapshot())
            .into_iter()
            .filter(|node| node.role == Role::MenuItem)
            .filter_map(|node| node.name.clone())
            .collect()
    }

    fn choose(&mut self, item: &str) {
        self.t.tap(&Find::from_locator(
            Locator::role(Role::MenuItem).name(item),
        ));
        self.settle();
    }

    /// The marked words, in their order.
    fn marked(&mut self) -> Vec<String> {
        self.t.pump();
        let (_, words) = self
            .t
            .frame()
            .read_all::<RenderEditable, _>(|editable| {
                let text = editable.plain_text();
                let words = editable.misspelled().iter();
                words
                    .map(|word| text[word.clone()].to_owned())
                    .collect::<Vec<_>>()
            })
            .pop()
            .expect("the page has one field");
        words
    }
}

/// A word is marked once it is written: not while the caret stands at its end, but at the space
/// after it, or as the caret or the focus leaves.
#[test]
pub(crate) fn a_word_is_marked_once_it_is_written() {
    let mut scene = Scene::new("", |field| field).focused();
    scene.typed("one twox");
    assert_eq!(scene.marked(), [""; 0], "it may become another word yet");
    scene.typed(" ");
    assert_eq!(scene.marked(), ["twox"]);

    scene.typed("rive");
    assert_eq!(scene.marked(), ["twox"]);
    scene.page.controller.set_caret_byte_offset(0);
    assert_eq!(scene.marked(), ["twox", "rive"]);
    // A caret back at the end of a word writes it no more until an edit does.
    scene
        .page
        .controller
        .set_caret_byte_offset("one twox rive".len());
    assert_eq!(scene.marked(), ["twox", "rive"]);
    scene.typed("r");
    assert_eq!(scene.marked(), ["twox"]);

    scene.typed(" fou");
    assert_eq!(scene.marked(), ["twox"]);
    scene.page.focus.unfocus();
    assert_eq!(scene.marked(), ["twox", "fou"]);
}

/// An edit asks about its own line alone, and the marks of the others go with their words.
#[test]
pub(crate) fn an_edit_asks_about_its_line_alone() {
    let mut scene = Scene::new("one twox\nrive\nfour", |field| field).focused();
    assert_eq!(scene.marked(), ["twox", "rive"]);
    let before = scene.checker.checked().len();
    scene.page.controller.set_caret_byte_offset(0);
    scene.typed("a");
    scene.page.controller.set_caret_byte_offset(0);
    assert_eq!(scene.marked(), ["aone", "twox", "rive"]);
    assert_eq!(scene.checker.checked()[before..], ["aone twox\n"]);
}

/// While an answer is on its way the field asks nothing more, and a mark found in a text that
/// changed since stands where its word is now, or nowhere.
#[test]
pub(crate) fn an_answer_finds_its_words_in_the_text_as_it_is_now() {
    let mut scene = Scene::new("one\nrive", |field| field).focused();
    assert_eq!(scene.marked(), ["rive"]);
    scene.checker.hold();
    let asked = scene.checker.checked().len();
    scene.page.controller.set_caret_byte_offset(0);
    scene.typed("twox ");
    assert_eq!(scene.marked(), ["rive"]);
    assert!(scene.checker.release(), "the first letter asked");
    assert_eq!(scene.marked(), ["rive"], "about a text that is no more");
    assert!(scene.checker.release(), "and then the text as it became");
    assert!(!scene.checker.release(), "five edits asked twice");
    assert_eq!(scene.marked(), ["twox", "rive"]);
    assert_eq!(scene.checker.checked()[asked..].len(), 2);
}

/// A field of names, codes or secrets, and one the user does not write in, shows the checker
/// nothing. One that becomes a field of words is checked then, and one that ceases loses its
/// marks.
#[test]
pub(crate) fn only_a_field_the_user_writes_words_in_is_checked() {
    let quiet: [(&str, Configure); 4] = [
        ("a password that is shown", |field| {
            field.text_input(TextInputOptions::default().autofill(Autofill::CurrentPassword))
        }),
        ("read only", |field| field.read_only(true)),
        ("disabled", |field| field.enabled(false)),
        ("a code", |field| {
            field.text_input(TextInputOptions::default().correction(Correction::Off))
        }),
    ];
    for (name, configure) in quiet {
        let mut scene = Scene::new("twox", configure);
        assert_eq!(scene.marked(), [""; 0], "{name}");
        assert_eq!(scene.checker.checked(), [""; 0], "{name}");
        let page = |configure| Page {
            configure,
            ..scene.page.clone()
        };
        let (words, silent) = (page(|field| field), page(configure));
        scene.show(words);
        assert_eq!(scene.marked(), ["twox"], "{name}");
        scene.show(silent);
        assert_eq!(scene.marked(), [""; 0], "{name}");
    }

    let mut scene = Scene::with("twox", |field| field, None);
    assert_eq!(scene.marked(), [""; 0], "a host without a checker");
}

/// A field that is edited again asks at once, whatever it still waited for as it was closed.
#[test]
pub(crate) fn a_field_edited_again_waits_for_no_old_answer() {
    let mut scene = Scene::new("one", |field| field);
    scene.checker.hold();
    let edited = Page {
        controller: TextEditingController::with_text("twox"),
        ..scene.page.clone()
    };
    let closed = Page {
        configure: |field| field.read_only(true),
        ..edited.clone()
    };
    scene.show(edited.clone());
    scene.show(closed);
    scene.show(edited);
    assert!(scene.checker.release());
    scene.settle();
    assert_eq!(scene.marked(), [""; 0], "that was asked before it closed");
    assert!(scene.checker.release(), "it did not ask again");
    scene.settle();
    assert_eq!(scene.marked(), ["twox"]);
}

/// A text that is hidden is shown to no checker: not the one a field gets in the same update that
/// hides it, and not one that a button shows for a moment.
#[test]
pub(crate) fn a_text_that_was_hidden_is_never_checked() {
    const HIDDEN: Configure = |field| field.lines(FieldLines::ONE).obscure_text(true);
    const SHOWN: Configure = |field| field.lines(FieldLines::ONE);
    let mut scene = Scene::new("one", SHOWN);
    let page = |scene: &Scene, configure| Page {
        controller: TextEditingController::with_text("twox"),
        configure,
        ..scene.page.clone()
    };
    let secret = page(&scene, HIDDEN);
    scene.show(secret);
    assert_eq!(scene.marked(), [""; 0]);
    let shown = page(&scene, SHOWN);
    scene.show(shown);
    assert_eq!(scene.marked(), [""; 0]);
    assert_eq!(scene.checker.checked(), ["one"]);

    let mut scene = Scene::new("twox", HIDDEN);
    let shown = page(&scene, SHOWN);
    scene.show(shown);
    assert_eq!(scene.marked(), [""; 0]);
    assert_eq!(scene.checker.checked(), [""; 0]);
}

/// A checker that never answers is waited for a while, and asked again by the next edit. Its
/// late answer is about nothing.
#[test]
pub(crate) fn a_checker_that_never_answers_is_asked_again() {
    let mut scene = Scene::new("", |field| field).focused();
    scene.checker.hold();
    scene.typed("twox ");
    scene.t.pump_for(Duration::from_secs(5));
    scene.typed("rive ");
    assert_eq!(scene.checker.checked(), ["t"], "one question at a time");
    scene.t.pump_for(Duration::from_secs(6));
    scene.settle();
    assert_eq!(scene.checker.checked(), ["t", "twox rive "]);
    assert!(scene.checker.release());
    assert_eq!(scene.marked(), [""; 0], "an answer to the first");
    assert!(scene.checker.release());
    assert_eq!(scene.marked(), ["twox", "rive"]);
}

/// Another controller is another text, whose last word nobody writes at the moment.
#[test]
pub(crate) fn another_controller_is_checked_as_it_comes() {
    let mut scene = Scene::new("twox", |field| field).focused();
    assert_eq!(scene.marked(), ["twox"]);
    let controller = TextEditingController::with_text("one rive");
    controller.set_caret_byte_offset("one rive".len());
    let page = Page {
        controller,
        ..scene.page.clone()
    };
    scene.show(page);
    assert_eq!(scene.marked(), ["rive"]);
}

/// A word the user teaches the system, or says to ignore, loses its mark wherever it stands, and
/// the others keep theirs.
#[test]
pub(crate) fn a_word_that_is_learned_is_marked_no_more() {
    let mut scene = Scene::new("twox rive\ntwox fou", |field| field);
    assert_eq!(scene.marked(), ["twox", "rive", "twox", "fou"]);
    let spelling = scene.provider.spelling.get().expect("acquired").clone();
    spelling.learn("twox");
    assert_eq!(scene.marked(), ["rive", "fou"]);
    spelling.ignore("fou");
    assert_eq!(scene.marked(), ["rive"]);
}

/// Two spellings of "twox", with the checker of every scene.
fn suggesting() -> WordListChecker {
    WordListChecker::knowing(["one", "two", "too", "three"]).suggesting("twox", ["two", "too"])
}

const EDITING: [&str; 2] = ["Paste", "Select all"];

/// The menu of a misspelled word begins with its other spellings, and the one chosen is written
/// over it as one edit, which undo takes back. The menu of another word is as ever.
#[test]
pub(crate) fn a_spelling_chosen_in_the_menu_replaces_the_word() {
    let mut scene = Scene::with("one twox", |field| field, Some(suggesting())).focused();
    scene.ask_for_menu(1);
    assert_eq!(scene.menu(), EDITING);
    scene.t.press_keys(&["Escape"]);
    scene.settle();

    scene.ask_for_menu("one tw".len());
    let items = ["two", "too", "Add to dictionary", "Ignore"];
    assert_eq!(scene.menu(), [&items[..], &EDITING].concat());
    scene.choose("two");
    assert_eq!(scene.page.controller.text(), "one two");
    assert_eq!(*scene.page.changed.borrow(), ["one two"]);
    assert_eq!(scene.marked(), [""; 0]);
    assert!(scene.page.controller.undo());
    assert_eq!(scene.page.controller.text(), "one twox");
}

/// "Add to dictionary" teaches the system the word, and is there only where the system learns.
/// "Ignore" says it to the application alone.
#[test]
pub(crate) fn the_menu_teaches_or_ignores_the_word() {
    let mut scene = Scene::new("twox rive", |field| field).focused();
    scene.ask_for_menu(0);
    scene.choose("Add to dictionary");
    assert_eq!(scene.checker.learned(), ["twox"]);
    assert_eq!(scene.marked(), ["rive"]);
    scene.ask_for_menu("twox rive".len());
    scene.choose("Ignore");
    assert_eq!(scene.checker.learned(), ["twox"]);
    assert_eq!(scene.marked(), [""; 0]);
    assert_eq!(*scene.page.changed.borrow(), [""; 0]);

    let mut scene = Scene::with(
        "one twox",
        |field| field,
        Some(suggesting().learning_nothing()),
    )
    .focused();
    scene.ask_for_menu(5);
    assert_eq!(
        scene.menu(),
        [&["two", "too", "Ignore"][..], &EDITING].concat()
    );
}

/// The menu waits for the spellings a moment and no longer, opens once, and not at all where the
/// caret went on meanwhile.
#[test]
pub(crate) fn a_menu_waits_for_the_spellings_a_moment() {
    let scene = || {
        let scene = Scene::with("one twox", |field| field, Some(suggesting())).focused();
        scene.checker.hold();
        scene
    };
    let bare = [&["Add to dictionary", "Ignore"][..], &EDITING].concat();

    let mut late = scene();
    late.ask_for_menu(5);
    late.t.pump_for(Duration::from_millis(50));
    assert_eq!(late.menu(), [""; 0], "the spellings may still come");
    late.t.pump_for(Duration::from_millis(100));
    late.settle();
    assert_eq!(late.menu(), bare);
    assert!(late.checker.release());
    late.settle();
    assert_eq!(late.menu(), bare, "a menu that is open stays as it is");

    let mut moved = scene();
    moved.ask_for_menu(5);
    moved.page.controller.set_caret_byte_offset(0);
    assert!(moved.checker.release());
    moved.t.pump_for(Duration::from_millis(200));
    moved.settle();
    assert_eq!(moved.menu(), [""; 0]);

    // The user went on: to another field, or by a key that closes what opens.
    let leaves: [fn(&mut Scene); 3] = [
        |scene| scene.page.focus.unfocus(),
        |scene| scene.t.press_keys(&["Escape"]),
        |scene| {
            scene
                .t
                .replace_root(WidgetsApp::new(SizedBox::width(WIDTH)));
        },
    ];
    for (at, leave) in leaves.into_iter().enumerate() {
        let mut left = scene();
        left.ask_for_menu(5);
        leave(&mut left);
        assert!(left.checker.release());
        left.t.pump_for(Duration::from_millis(200));
        left.settle();
        assert_eq!(left.menu(), [""; 0], "way {at}");
    }

    let mut twice = scene();
    twice.ask_for_menu(5);
    twice.ask_for_menu(1);
    assert_eq!(twice.menu(), EDITING);
    assert!(twice.checker.release());
    twice.t.pump_for(Duration::from_millis(200));
    twice.settle();
    assert_eq!(twice.menu(), EDITING, "the first menu was given up");

    let mut other = Scene::with("twox rive", |field| field, Some(suggesting())).focused();
    other.checker.hold();
    other.ask_for_menu(1);
    other.ask_for_menu("twox ri".len());
    assert!(other.checker.release());
    other.settle();
    assert_eq!(
        other.menu(),
        [""; 0],
        "those are the spellings of the first"
    );
    assert!(other.checker.release());
    other.settle();
    assert_eq!(other.menu(), bare);
}

/// A window system lets a menu take the pointer for the press that opened it, so one that waited
/// names that press still.
#[test]
pub(crate) fn a_menu_that_waited_opens_for_the_press_that_asked_for_it() {
    let mut scene = Scene::mount("one twox", |field| field, Some(suggesting()), true).focused();
    scene.checker.hold();
    scene.page.controller.set_caret_byte_offset(5);
    let press = IdMint::<PressId>::new().next().expect("fresh mint");
    let key = KeyEventBuilder::new(Code::F10)
        .key(Key::Named(NamedKey::F10))
        .modifiers(Modifiers::SHIFT);
    for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
        let event = key.clone().state(state).build().with_press(press);
        scene.t.platform().deliver(PlatformInput::Keyboard(event));
    }
    scene.settle();
    assert_eq!(scene.t.platform().popups(), []);
    assert!(scene.checker.release());
    scene.settle();
    let popups = scene.t.platform().popups();
    assert_eq!(popups.len(), 1, "{popups:?}");
    assert_eq!(popups[0].opened_by, Some(press));
}
