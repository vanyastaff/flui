//! `EditableText` of many lines (ADR-0485): what Enter, a paste and a screen
//! reader write into it, how it grows and scrolls, which keys move its caret
//! by line and by page on each platform, and what a finger, a mouse and a
//! wheel do over it.
//!
//! The rows run on the scenario tester, except the two that read what the
//! input method is told: those hold the field's own text store, which the
//! widget laid's recording host keeps.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::common::named_field;
use flui_foundation::geometry::{Point, Rect};
use flui_interaction::events::{Key, KeyState, NamedKey};
use flui_interaction::focus::{FocusNode, KeyEventResult};
use flui_interaction::gesture::GestureSettings;
use flui_objects::{RenderEditable, RenderFollowerLayer};
use flui_painting::typography::{TextPosition, TextStyle};
use flui_platform::TargetPlatform;
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{EnterAction, PointMode, TextInputOptions, TextStoreRead};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel, tap_at};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find, matcher};
use flui_view::{BoxedView, BuildContext, ViewExt};
use flui_widgets::{
    CaretHandle, Column, EditableText, FieldLines, Focus, HandleInfo, Listener, RawTextField,
    RawTextFormField, ScrollController, ScrollView, SelectionHandles, Semantics,
    SingleChildScrollView, SizedBox, TextEditingController, WidgetsApp,
};

const WIDTH: f64 = 200.0;
const SQUARE: f64 = 22.0;

fn style() -> TextStyle {
    TextStyle::default().with_font_size(16.0)
}

/// `count` lines, "line 0" and on.
fn numbered(count: usize) -> String {
    (0..count)
        .map(|line| format!("line {line}"))
        .collect::<Vec<String>>()
        .join("\n")
}

/// Where "line `line`" of [`numbered`] text of at most ten lines starts.
const fn start_of(line: usize) -> usize {
    line * "line 0\n".len()
}

/// Handles drawn as squares, whose top centre is at the foot of the caret.
#[derive(Clone)]
struct Squares;

impl SelectionHandles for Squares {
    fn build(&self, _info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        SizedBox::new(SQUARE, SQUARE).boxed()
    }
}

/// A field in an app with an overlay, over a box that takes the focus too.
pub(crate) struct Scene {
    pub(crate) t: Tester,
    pub(crate) controller: TextEditingController,
    pub(crate) focus: Rc<FocusNode>,
    pub(crate) changed: Rc<Cell<usize>>,
    submitted: Rc<RefCell<Vec<String>>>,
}

impl Scene {
    pub(crate) fn new(text: &str, lines: FieldLines) -> Self {
        Self::with(text, None, |field| field.lines(lines), ViewExt::boxed)
    }

    pub(crate) fn on(platform: TargetPlatform, text: &str, lines: FieldLines) -> Self {
        Self::with(
            text,
            Some(platform),
            |field| field.lines(lines),
            ViewExt::boxed,
        )
    }

    /// `configure` finishes the field and `around` puts it in the page.
    pub(crate) fn with(
        text: &str,
        platform: Option<TargetPlatform>,
        configure: impl FnOnce(EditableText) -> EditableText,
        around: impl FnOnce(Semantics) -> BoxedView,
    ) -> Self {
        let controller = TextEditingController::with_text(text);
        let focus = FocusNode::with_debug_label("field");
        let changed = Rc::new(Cell::new(0));
        let submitted = Rc::new(RefCell::new(Vec::new()));
        let field = EditableText::new(controller.clone(), Rc::clone(&focus))
            .text_style(style())
            .handles(Squares)
            .no_menu()
            .on_changed({
                let changed = Rc::clone(&changed);
                move |_ctx, _text| changed.set(changed.get() + 1)
            })
            .on_submitted({
                let submitted = Rc::clone(&submitted);
                move |_ctx, text| submitted.borrow_mut().push(text.to_owned())
            });
        let field = Semantics::new().label("Field").child(configure(field));
        let page = Column::new((
            SizedBox::width(WIDTH).child(around(field)),
            Focus::new(SizedBox::new(10.0, 10.0)),
        ));
        let mut spec = WindowSpec::new(400, 400);
        if let Some(platform) = platform {
            spec = spec.platform(platform);
        }
        Self {
            t: Tester::mount_in(WidgetsApp::new(page), TestWindow::new(spec)),
            controller,
            focus,
            changed,
            submitted,
        }
    }

    pub(crate) fn focused(mut self) -> Self {
        let _ = self.focus.request_focus();
        self.t.pump();
        self
    }

    pub(crate) fn caret_at(mut self, offset: usize) -> Self {
        self.controller.set_caret_byte_offset(offset);
        self.t.pump();
        self
    }

    /// The field's box, in the window.
    fn field(&mut self) -> Rect<f64> {
        self.t
            .frame()
            .only::<RenderEditable>()
            .expect("the page forms one field")
            .rect()
            .expect("the field is laid out and placed")
    }

    /// What `read` answers of the field.
    pub(crate) fn read<T>(&mut self, read: fn(&RenderEditable) -> T) -> T {
        let (_, value) = self
            .t
            .frame()
            .read_all::<RenderEditable, T>(read)
            .pop()
            .expect("the page forms one field");
        value
    }

    /// Where the caret is painted, in the field.
    fn caret(&mut self) -> Rect<f64> {
        self.read(RenderEditable::caret_local_rect)
    }

    /// The middle of the caret before each byte of the text, in the window.
    pub(crate) fn before(&mut self, offset: usize) -> LogicalPoint {
        let field = self.field();
        let carets = self.read(|editable| {
            (0..=editable.plain_text().len())
                .map(|offset| editable.caret_rect_at(TextPosition::downstream(offset)))
                .collect::<Vec<Option<Rect<f64>>>>()
        });
        let caret = carets[offset].expect("the field is laid out");
        LogicalPoint::new(
            field.left() + caret.left(),
            field.top() + f64::midpoint(caret.top(), caret.bottom()),
        )
    }

    /// How far the field has scrolled its text.
    fn scrolled(&mut self) -> f64 {
        -self
            .read(|editable| editable.caret_rect_at(TextPosition::downstream(0)))
            .expect("the field is laid out")
            .top()
    }

    fn assert_caret_shown(&mut self, why: &str) {
        let (field, caret) = (self.field(), self.caret());
        assert!(
            caret.top() >= -0.5 && caret.bottom() <= field.height() + 0.5,
            "{why}: the caret at {caret:?} is outside a field {} tall",
            field.height()
        );
    }

    pub(crate) fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    /// A finger flings the field up its text and leaves it scrolling: where
    /// the finger landed.
    fn fling(&mut self) -> LogicalPoint {
        let field = self.field();
        let at = LogicalPoint::new(field.left() + 20.0, field.bottom() - 4.0);
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(at)
                        .down()
                        .move_to(below(at, -60.0), Duration::from_millis(48))
                        .up(),
                )
                .build(),
        );
        let flung = self.scrolled();
        self.t.pump_for(Duration::from_millis(32));
        assert!(self.scrolled() > flung, "the field flings on");
        at
    }

    fn touch_drag(&mut self, from: LogicalPoint, to: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(from)
                        .down()
                        .move_to(to, Duration::from_millis(192))
                        .hold(Duration::from_millis(200))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }
}

fn below(at: LogicalPoint, dy: f64) -> LogicalPoint {
    LogicalPoint::new(at.x, at.y + dy)
}

/// The height of one line of the field's text.
fn line_height() -> f64 {
    let mut scene = Scene::new("x", FieldLines::ONE);
    let height = scene.field().height();
    scene.t.finish();
    height
}

/// Enter goes into the text of a field of many lines as a line break the
/// owner hears as an edit, and the field grows with its text from its least
/// to its most lines, then scrolls to keep the caret in view.
#[test]
pub(crate) fn enter_breaks_the_line_and_the_field_grows_to_its_most_lines() {
    let line = line_height();
    let mut scene = Scene::new("", FieldLines::many(2..=4)).focused();
    let heights = |scene: &mut Scene| (scene.field().height() / line).round();
    assert_eq!(heights(&mut scene), 2.0, "an empty field shows its least");

    scene.t.press_keys(&["a", "Enter", "b", "Enter", "c"]);
    assert_eq!(scene.controller.text(), "a\nb\nc");
    assert_eq!(scene.changed.get(), 5, "each break is an edit heard");
    assert!(scene.submitted.borrow().is_empty(), "nothing is submitted");
    assert_eq!(heights(&mut scene), 3.0, "the field grows with its text");

    for _ in 0..6 {
        scene.t.press_keys(&["Enter"]);
    }
    assert_eq!(heights(&mut scene), 4.0, "it stops at its most lines");
    scene.assert_caret_shown("after a break past the last line shown");
    scene.t.press_keys(&["Control+Home"]);
    scene.assert_caret_shown("back at the start");
    assert!(scene.scrolled().abs() < 0.5);
    scene.t.finish();
}

/// A word key in an obscured field takes the whole text for one word, on each
/// platform: a stop between two words would show where they part. The same
/// keys go by the words of a field that shows its text.
#[test]
pub(crate) fn word_keys_show_no_word_of_an_obscured_field() {
    let text = "correct horse battery";
    let end = text.len();
    for (platform, word) in [
        (TargetPlatform::Linux, "Control"),
        (TargetPlatform::Windows, "Control"),
        (TargetPlatform::MacOS, "Alt"),
    ] {
        for (caret, key, left, selection) in [
            (end, "Backspace", "", 0..0),
            (10, "Backspace", &text[10..], 0..0),
            (0, "Delete", "", 0..0),
            (10, "Delete", &text[..10], 10..10),
            (10, "ArrowLeft", text, 0..0),
            (10, "ArrowRight", text, end..end),
            (10, "Shift+ArrowLeft", text, 0..10),
            (10, "Shift+ArrowRight", text, 10..end),
        ] {
            let mut scene = Scene::with(
                text,
                Some(platform),
                |field| field.obscure_text(true),
                ViewExt::boxed,
            )
            .focused()
            .caret_at(caret);
            scene.t.press_keys(&[format!("{word}+{key}").as_str()]);
            assert_eq!(
                (
                    scene.controller.text().as_str(),
                    scene.controller.selection()
                ),
                (left, selection),
                "{word}+{key} at {caret} on {platform:?}"
            );
            scene.t.finish();
        }

        let mut scene = Scene::on(platform, text, FieldLines::ONE)
            .focused()
            .caret_at(end);
        scene.t.press_keys(&[format!("{word}+Backspace").as_str()]);
        assert_eq!(scene.controller.text(), "correct horse ", "{platform:?}");
        scene.t.finish();
    }

    // A selection the arrow does not extend: it goes on past it.
    for (platform, key, caret) in [
        (TargetPlatform::Linux, "Control+ArrowLeft", 0),
        (TargetPlatform::Linux, "Control+ArrowRight", end),
        (TargetPlatform::MacOS, "Alt+ArrowLeft", 0),
        (TargetPlatform::MacOS, "Alt+ArrowRight", end),
    ] {
        let mut scene = Scene::with(
            text,
            Some(platform),
            |field| field.obscure_text(true),
            ViewExt::boxed,
        )
        .focused();
        scene.controller.set_selection(3, 10);
        scene.t.pump();
        scene.t.press_keys(&[key]);
        assert_eq!(
            scene.controller.selection(),
            caret..caret,
            "{key} on {platform:?}"
        );
        scene.t.finish();
    }
}

/// A double click on an empty line leaves the line above alone: a letter typed
/// then goes on the empty line.
#[test]
pub(crate) fn a_double_click_on_an_empty_line_selects_no_line_break() {
    let mut scene = Scene::new("a\n\nb", FieldLines::many(..)).focused();
    let at = scene.before(2);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut scene.t, at);
    mouse.release(&mut scene.t);
    scene.t.pump_for(Duration::from_millis(40));
    mouse.press(&mut scene.t, at);
    mouse.release(&mut scene.t);
    assert_eq!(scene.controller.selection(), 2..2);
    scene.t.press_keys(&["x"]);
    assert_eq!(scene.controller.text(), "a\nx\nb");
    scene.t.finish();
}

/// A field whose Enter key has a meaning of its own submits with it and
/// breaks the line with Shift; a field of one line takes no break either way.
#[test]
pub(crate) fn an_enter_key_with_an_action_submits_and_shift_enter_breaks() {
    let sends = TextInputOptions::TEXT.enter_action(EnterAction::SendMessage);
    let mut scene = Scene::with(
        "hi",
        None,
        |field| field.lines(FieldLines::many(..)).text_input(sends),
        ViewExt::boxed,
    )
    .focused();
    scene.t.press_keys(&["Shift+Enter", "!", "Enter"]);
    assert_eq!(scene.controller.text(), "hi\n!");
    assert_eq!(*scene.submitted.borrow(), ["hi\n!"]);
    scene.t.finish();

    let mut scene = Scene::new("hi", FieldLines::ONE).focused();
    scene.t.press_keys(&["Shift+Enter", "Enter"]);
    assert_eq!(scene.controller.text(), "hi", "one line takes no break");
    assert_eq!(*scene.submitted.borrow(), ["hi"]);
    scene.t.finish();
}

/// Down and Up keep the column they started in through a shorter line, and
/// an edit or a move along the line starts a new one. Past the last line an
/// Apple and an Android field goes to the end of the text and any other
/// stays.
#[test]
pub(crate) fn up_and_down_keep_their_column_and_end_by_platform() {
    let text = "abcdef\nab\nabcdef";
    let (second, third) = (7, 10);
    let mut scene = Scene::on(TargetPlatform::Linux, text, FieldLines::many(..))
        .focused()
        .caret_at(5);
    let caret = |scene: &Scene| scene.controller.caret_byte_offset();
    scene.t.press_keys(&["ArrowDown"]);
    assert_eq!(caret(&scene), second + 2, "the short line's end");
    scene.t.press_keys(&["ArrowDown"]);
    assert_eq!(caret(&scene), third + 5, "back out at the column");
    scene.t.press_keys(&["ArrowUp", "ArrowLeft", "ArrowUp"]);
    assert_eq!(caret(&scene), 1, "a move along the line starts a column");
    scene.t.press_keys(&["Shift+ArrowDown"]);
    assert_eq!(scene.controller.selection(), 1..second + 1);
    scene.t.finish();

    for (platform, start, end) in [
        (TargetPlatform::Linux, 3, third + 3),
        (TargetPlatform::Windows, 3, third + 3),
        (TargetPlatform::Android, 0, text.len()),
        (TargetPlatform::MacOS, 0, text.len()),
        (TargetPlatform::iOS, 0, text.len()),
    ] {
        let mut scene = Scene::on(platform, text, FieldLines::many(..))
            .focused()
            .caret_at(3);
        scene.t.press_keys(&["ArrowUp"]);
        assert_eq!(caret(&scene), start, "Up on the first line, {platform:?}");
        scene.controller.set_caret_byte_offset(third + 3);
        scene.t.press_keys(&["ArrowDown"]);
        assert_eq!(caret(&scene), end, "Down on the last line, {platform:?}");
        assert!(
            scene.focus.has_primary_focus(),
            "the key moves no focus out of the field, {platform:?}"
        );
        scene.t.finish();
    }
}

/// Up and Down take a selection away: an Apple field steps from the end of
/// it that lies that way, any other from its caret.
#[test]
pub(crate) fn up_and_down_step_out_of_a_selection_by_platform() {
    let (first, last) = (start_of(2) + 1, start_of(5) + 1);
    for (platform, up, down) in [(TargetPlatform::Linux, 4, 3), (TargetPlatform::MacOS, 1, 6)] {
        let mut scene = Scene::on(platform, &numbered(8), FieldLines::many(..)).focused();
        for (anchor, caret, key, line) in [
            (first, last, "ArrowUp", up),
            (last, first, "ArrowDown", down),
        ] {
            scene.controller.set_selection(anchor, caret);
            scene.t.pump();
            scene.t.press_keys(&[key]);
            let at = start_of(line) + 1;
            assert_eq!(scene.controller.selection(), at..at, "{key}, {platform:?}");
        }
        scene.t.finish();
    }
}

/// End and Home go to the ends of the line the caret is painted on, a soft
/// wrap included: End stays on the wrapped line, where typing goes in, and
/// Control goes on to the ends of the text. A field on macOS does it with
/// Command.
#[test]
pub(crate) fn end_and_home_go_to_the_ends_of_a_wrapped_line() {
    let words = "wrapping words fill the first line and go on to others";
    for (platform, end, home, text_end) in [
        (TargetPlatform::Linux, "End", "Home", "Control+End"),
        (
            TargetPlatform::MacOS,
            "Meta+ArrowRight",
            "Meta+ArrowLeft",
            "Meta+ArrowDown",
        ),
    ] {
        let mut scene = Scene::on(platform, words, FieldLines::many(..))
            .focused()
            .caret_at(2);
        let top = scene.caret().top();
        scene.t.press_keys(&[end]);
        let wrap = scene.controller.caret_byte_offset();
        assert!(
            wrap > 2 && wrap < words.len(),
            "the line ends at a wrap, {platform:?}: {wrap}"
        );
        let caret = scene.caret();
        assert_eq!(caret.top(), top, "End stays on its line, {platform:?}");
        assert!(caret.left() > WIDTH / 3.0, "at its far end, {platform:?}");
        scene.t.press_keys(&[end]);
        assert_eq!(
            scene.controller.caret_byte_offset(),
            wrap,
            "a second End stays, {platform:?}"
        );
        scene.t.press_keys(&[home]);
        assert_eq!(scene.controller.caret_byte_offset(), 0, "{platform:?}");
        scene.t.press_keys(&[text_end]);
        assert_eq!(
            scene.controller.caret_byte_offset(),
            words.len(),
            "{platform:?}"
        );
        scene.t.finish();
    }
}

/// With Shift the keys that go to an end select to it. An Apple field keeps
/// what was selected on the other side, any other turns around its anchor.
#[test]
pub(crate) fn shift_selects_to_the_ends_by_platform() {
    let text = "abcdef\nghijkl\nmnopqr";
    let (second, at, third) = (7, 10, 14);
    for (platform, keys, expected) in [
        (
            TargetPlatform::Linux,
            ["Shift+End", "Shift+Home", "Control+Shift+End"],
            [at..third - 1, second..at, at..text.len()],
        ),
        (
            TargetPlatform::MacOS,
            [
                "Meta+Shift+ArrowRight",
                "Meta+Shift+ArrowLeft",
                "Meta+Shift+ArrowDown",
            ],
            [at..third - 1, second..third - 1, second..text.len()],
        ),
    ] {
        let mut scene = Scene::on(platform, text, FieldLines::many(..))
            .focused()
            .caret_at(at);
        for (key, selected) in keys.into_iter().zip(expected) {
            scene.t.press_keys(&[key]);
            assert_eq!(scene.controller.selection(), selected, "{key}");
        }
        scene.t.finish();
    }
}

/// Page Down moves the caret by what the field shows, and an Apple field
/// scrolls instead and leaves the caret, which the next character brings
/// back into view. Shift selects by a page on both.
#[test]
pub(crate) fn page_keys_move_the_caret_or_scroll_by_platform() {
    let line = line_height();
    let shown = FieldLines::many(4..=4);
    let mut scene = Scene::on(TargetPlatform::Windows, &numbered(10), shown)
        .focused()
        .caret_at(0);
    scene.t.press_keys(&["PageDown"]);
    assert_eq!(scene.controller.caret_byte_offset(), start_of(3));
    scene.assert_caret_shown("after a page");
    scene.t.press_keys(&["PageDown", "PageDown", "PageDown"]);
    assert_eq!(scene.controller.caret_byte_offset(), start_of(9));
    scene.assert_caret_shown("on the last line");
    scene.t.press_keys(&["Shift+PageUp"]);
    assert_eq!(scene.controller.selection(), start_of(6)..start_of(9));
    scene.t.finish();

    let mut scene = Scene::on(TargetPlatform::MacOS, &numbered(10), shown)
        .focused()
        .caret_at(0);
    scene.t.press_keys(&["PageDown"]);
    scene.settle();
    assert_eq!(scene.controller.caret_byte_offset(), 0, "the caret stays");
    let scrolled = scene.scrolled();
    assert!(
        scrolled > 2.0 * line && scrolled < 4.0 * line,
        "a page, less some of it kept in view: {scrolled}"
    );
    scene.t.press_keys(&["End"]);
    scene.settle();
    assert!(
        (scene.scrolled() - 6.0 * line).abs() < 1.0,
        "the text's end"
    );
    scene.t.press_keys(&["PageUp"]);
    scene.settle();
    let back = 6.0 * line - scene.scrolled();
    assert!(
        back > 2.0 * line && back < 4.0 * line,
        "a page back: {back}"
    );
    scene.t.press_keys(&["Home"]);
    scene.settle();
    assert!(scene.scrolled().abs() < 0.5, "the text's start");
    scene.t.press_keys(&["x"]);
    assert!(scene.scrolled().abs() < 0.5, "typing shows the caret");
    scene.t.press_keys(&["Shift+PageDown"]);
    assert_eq!(scene.controller.selection().start, 1);
    assert!(scene.controller.selection().end > start_of(3));
    scene.t.finish();
}

/// A paste keeps its line breaks, each as one line feed, and a field of one
/// line drops them.
#[test]
pub(crate) fn a_paste_keeps_its_breaks_in_a_field_of_many_lines() {
    for (lines, expected) in [
        (FieldLines::many(..), "one\ntwo\nthree"),
        (FieldLines::ONE, "onetwothree"),
    ] {
        let mut scene = Scene::new("", lines).focused();
        scene.t.platform().clipboard().set_text("one\r\ntwo\rthree");
        scene.t.press_keys(&["Control+v"]);
        scene.settle();
        assert_eq!(scene.controller.text(), expected);
        scene.t.finish();
    }
}

/// A screen reader finds a field of many lines by its role, reads its text
/// with the breaks, and writes breaks into it; a field that becomes one of
/// many lines changes its role.
#[test]
pub(crate) fn a_screen_reader_reads_and_writes_a_field_of_many_lines() {
    let mut scene = Scene::new("one\ntwo", FieldLines::many(..));
    let field = find::role(Role::TextInput);
    scene.t.expect(
        &field,
        matcher::all([matcher::name("Field"), matcher::value("one\ntwo")]),
    );
    assert_eq!(scene.t.read(&field).native_role, "MultilineTextInput");
    scene.t.set_value(&field, "a\r\nb");
    assert_eq!(scene.controller.text(), "a\nb");
    scene.t.finish();

    // An obscured field shows one line, whatever it asks for.
    let mut scene = Scene::with(
        "secret",
        None,
        |field| field.lines(FieldLines::many(3..)).obscure_text(true),
        ViewExt::boxed,
    )
    .focused();
    assert!((scene.field().height() - line_height()).abs() < 0.5);
    scene.t.press_keys(&["Enter"]);
    assert_eq!(scene.controller.text(), "secret");
    assert_eq!(*scene.submitted.borrow(), ["secret"]);
    scene.t.finish();
}

/// A finger dragged over a field of many lines scrolls it and places no
/// caret; one that lifts where it went down places the caret in the line
/// under it and shows its handle.
#[test]
pub(crate) fn a_finger_scrolls_the_field_and_a_tap_places_the_caret() {
    let line = line_height();
    let mut scene = Scene::with(
        &numbered(10),
        None,
        |field| {
            field
                .lines(FieldLines::many(4..=4))
                .caret_handle(CaretHandle::on_tap())
        },
        ViewExt::boxed,
    )
    .focused()
    .caret_at(0);
    let from = scene.before(start_of(3) + 2);
    scene.touch_drag(from, below(from, -(2.0 * line)));
    let scrolled = scene.scrolled();
    assert!(
        scrolled > 0.5 * line && scrolled < 2.0 * line,
        "the text follows the finger: {scrolled}"
    );
    assert_eq!(
        scene.controller.selection(),
        0..0,
        "the drag selects nothing"
    );
    let handles = |scene: &mut Scene| {
        scene
            .t
            .frame()
            .render_all::<Mounted<RenderFollowerLayer>>()
            .len()
    };
    assert_eq!(handles(&mut scene), 0, "nor does it show a handle");
    let at = scene.before(start_of(4) + 2);
    let scrolled = scene.scrolled();
    scene.t.perform(&tap_at(at));
    scene.settle();
    assert_eq!(scene.controller.caret_byte_offset(), start_of(4) + 2);
    assert!(
        (scene.scrolled() - scrolled).abs() < 0.5,
        "a tap on a line in view scrolls nothing"
    );
    assert_eq!(handles(&mut scene), 1, "the caret's handle");

    let finger = HeldPointer::touch();
    let from = below(at, line);
    finger.press(&mut scene.t, from);
    finger.move_to(&mut scene.t, below(from, -(2.0 * line)));
    finger.move_to(&mut scene.t, from);
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(
        scene.controller.caret_byte_offset(),
        start_of(4) + 2,
        "a finger that comes back from a drag places no caret"
    );
    scene.t.finish();
}

/// A composition that begins while a finger rests on a field of many lines
/// is committed by the tap the finger ends in, and the caret goes to the
/// character under it in the text as committed.
#[test]
pub(crate) fn a_tap_commits_a_composition_begun_under_the_finger() {
    let mut scene = Scene::new(&numbered(3), FieldLines::many(..))
        .focused()
        .caret_at(start_of(1));
    let finger = HeldPointer::touch();
    let at = scene.before(start_of(2) + 2);
    finger.press(&mut scene.t, at);
    scene.t.compose("xy", None);
    assert!(scene.controller.is_composing(), "the finger still rests");
    // A finger is never still: this far is a tap yet.
    finger.move_to(&mut scene.t, below(at, 3.0));
    finger.release(&mut scene.t);
    scene.settle();
    assert!(!scene.controller.is_composing());
    assert_eq!(scene.controller.text(), "line 0\nxyline 1\nline 2");
    assert_eq!(
        scene.controller.caret_byte_offset(),
        start_of(2) + "xy".len() + 2
    );
    scene.t.finish();
}

/// A finger that catches a field still scrolling stops it and places no
/// caret where it landed.
#[test]
pub(crate) fn a_finger_that_stops_a_fling_places_no_caret() {
    let mut scene = Scene::new(&numbered(200), FieldLines::many(4..=4))
        .focused()
        .caret_at(0);
    let at = scene.fling();

    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at);
    let caught = scene.scrolled();
    scene.t.pump_for(Duration::from_millis(64));
    assert!(
        (scene.scrolled() - caught).abs() < 0.5,
        "the press stops it"
    );
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.controller.caret_byte_offset(), 0, "no caret placed");
    scene.t.finish();
}

/// A key typed while a fling still scrolls the field ends the fling, which
/// would carry the caret out of view again.
#[test]
pub(crate) fn a_key_typed_during_a_fling_keeps_its_caret_in_view() {
    let mut scene = Scene::new(&numbered(200), FieldLines::many(4..=4))
        .focused()
        .caret_at(0);
    scene.fling();

    scene.t.press_keys(&["x"]);
    scene.assert_caret_shown("the key's frame");
    scene.t.pump_for(Duration::from_millis(200));
    scene.assert_caret_shown("the frames after it");
    scene.t.finish();
}

/// A mouse dragged down a field selects across its lines and scrolls
/// nothing; a wheel over it scrolls it, and the caret stays.
#[test]
pub(crate) fn a_mouse_selects_across_lines_and_a_wheel_scrolls() {
    let line = line_height();
    let mut scene = Scene::new(&numbered(10), FieldLines::many(4..=4))
        .focused()
        .caret_at(0);
    let (from, to) = (scene.before(2), scene.before(start_of(2) + 4));
    let mouse = HeldPointer::mouse();
    mouse.press(&mut scene.t, from);
    mouse.move_to(&mut scene.t, to);
    mouse.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.controller.selection(), 2..start_of(2) + 4);
    assert!(scene.scrolled().abs() < 0.5, "a selection scrolls nothing");

    let wheel = Gesture::new()
        .wheel(Wheel::at(from).precise().scroll(0.0, 2.0 * line))
        .build();
    let scrolled = scene.t.measure(|t| {
        t.perform(&wheel);
        t.pump();
    });
    let work = scrolled.report().expect("the window is open");
    assert_eq!(
        (work.pipeline.nodes_laid_out, work.build.builds_run),
        (0, 0),
        "a scroll only paints"
    );
    scene.settle();
    assert!(
        (scene.scrolled() - 2.0 * line).abs() < 1.0,
        "the wheel scrolls the field: {}",
        scene.scrolled()
    );
    assert_eq!(scene.controller.selection(), 2..start_of(2) + 4);
    scene.t.finish();
}

/// A selection dragged past the last line a field shows keeps its moving end
/// in view.
#[test]
pub(crate) fn a_selection_dragged_past_the_field_scrolls_it() {
    let line = line_height();
    let mut scene = Scene::new(&numbered(10), FieldLines::many(4..=4))
        .focused()
        .caret_at(0);
    let from = scene.before(2);
    let mouse = HeldPointer::mouse();
    mouse.press(&mut scene.t, from);
    for step in 1..=6 {
        mouse.move_to(&mut scene.t, below(from, f64::from(step) * line));
    }
    let selection = scene.controller.selection();
    assert_eq!(selection.start, 2);
    assert!(selection.end > start_of(5), "{selection:?}");
    scene.assert_caret_shown("under the drag");
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// Focus from the keyboard or the program shows the caret; focus from a
/// press in the field leaves the text where the finger found it.
#[test]
pub(crate) fn only_a_focus_from_outside_the_field_scrolls_to_the_caret() {
    let line = line_height();
    // The box around a field, a `RawTextField`'s, focuses it on the press.
    let scrolled_away = |focused_by_its_box: bool| {
        let node: Rc<OnceCell<Rc<FocusNode>>> = Rc::default();
        let pressed = Rc::clone(&node);
        let mut scene = Scene::with(
            &numbered(10),
            None,
            |field| field.lines(FieldLines::many(4..=4)),
            |field| {
                Listener::new()
                    .on_pointer_down(move |_ctx, _dispatch| {
                        if let Some(node) = pressed.get() {
                            let _ = node.request_focus();
                        }
                    })
                    .child(field)
                    .boxed()
            },
        )
        .caret_at(0);
        if focused_by_its_box {
            node.set(Rc::clone(&scene.focus)).expect("set once");
        }
        let at = scene.before(2);
        let wheel = Gesture::new()
            .wheel(Wheel::at(at).precise().scroll(0.0, 4.0 * line))
            .build();
        scene.t.perform(&wheel);
        scene.settle();
        assert!(scene.scrolled() > 3.0 * line);
        scene
    };
    let mut scene = scrolled_away(false);
    let _ = scene.focus.request_focus();
    scene.settle();
    assert!(scene.scrolled().abs() < 0.5, "focus shows the caret");
    scene.t.finish();

    for focused_by_its_box in [false, true] {
        let mut scene = scrolled_away(focused_by_its_box);
        let before = scene.scrolled();
        let at = scene.before(start_of(5) + 1);
        let finger = HeldPointer::touch();
        finger.press(&mut scene.t, at);
        scene.settle();
        assert_eq!(scene.focus.has_primary_focus(), focused_by_its_box);
        assert!(
            (scene.scrolled() - before).abs() < 0.5,
            "a press moves no text from under the finger"
        );
        finger.release(&mut scene.t);
        scene.settle();
        assert_eq!(scene.controller.caret_byte_offset(), start_of(5) + 1);
        assert!((scene.scrolled() - before).abs() < 0.5);
        scene.t.finish();
    }

    // The press that focused it leaves the caret out of view only until it
    // moves.
    let mut scene = scrolled_away(true);
    let at = scene.before(start_of(5) + 1);
    scene.touch_drag(at, below(at, -(1.5 * line)));
    assert!(scene.focus.has_primary_focus() && scene.scrolled() > 3.0 * line);
    scene.t.press_keys(&["x"]);
    assert_eq!(scene.controller.caret_byte_offset(), 1);
    assert!(scene.scrolled().abs() < 0.5, "typing shows the caret");
    scene.t.finish();
}

/// A field of many lines in a list scrolls its own text first and hands the
/// list the wheel once it has no more to scroll.
#[test]
pub(crate) fn a_field_at_its_end_leaves_the_scroll_to_the_list_around_it() {
    let line = line_height();
    let list = ScrollController::new();
    let mut scene = Scene::with(
        &numbered(5),
        None,
        |field| field.lines(FieldLines::many(4..=4)),
        |field| {
            let rows = Column::new((field, SizedBox::height(600.0)));
            SizedBox::height(200.0)
                .child(
                    SingleChildScrollView::new()
                        .controller(list.clone())
                        .child(rows),
                )
                .boxed()
        },
    )
    .focused()
    .caret_at(0);
    let at = scene.before(2);
    let wheel = |by: f64| {
        Gesture::new()
            .wheel(Wheel::at(at).precise().scroll(0.0, by))
            .build()
    };
    scene.t.perform(&wheel(2.0 * line));
    scene.settle();
    assert!((scene.scrolled() - line).abs() < 1.0, "the field first");
    assert_eq!(list.pixels(), 0.0, "the list stays");
    // The packets of one turn of a wheel stay with the field they began in.
    scene
        .t
        .pump_for(GestureSettings::default().contactless_latch_idle());
    scene.t.perform(&wheel(line));
    assert!(
        (list.pixels() - line).abs() < 0.5,
        "the list takes what the field at its end leaves: {}",
        list.pixels()
    );
    scene.t.finish();
}

/// A key pressed after an edit no frame has shown yet reads the new text:
/// Home and End go to the ends of its line, Down to the end of the short one below.
#[test]
pub(crate) fn a_key_pressed_before_an_edit_is_shown_reads_the_new_text() {
    for (key, at) in [("Home", 3), ("End", 6), ("ArrowDown", 8)] {
        let mut scene = Scene::on(TargetPlatform::Linux, "one line", FieldLines::many(..))
            .focused()
            .caret_at(0);
        scene.controller.set_text("ab\ncde\nf");
        scene.controller.set_caret_byte_offset(4);
        scene.t.press_keys(&[key]);
        assert_eq!(scene.controller.caret_byte_offset(), at, "{key}");
        scene.t.finish();
    }
}

/// At a wrap the caret is shown before what it was moved to: End leaves it
/// at the end of the first line, and a selection taken back to the wrap or
/// a deletion after it puts it at the start of the second.
#[test]
pub(crate) fn a_caret_that_leaves_the_end_of_a_wrapped_line_goes_to_the_next() {
    let words = "wrapping words fill internationalisation characteristically";
    let second = "wrapping words fill ".len();
    for (keys, text) in [
        (
            vec!["Shift+ArrowRight", "Shift+ArrowLeft"],
            words.to_owned(),
        ),
        (vec!["Delete"], words.replacen("inter", "nter", 1)),
        (
            vec!["Control+Delete"],
            words.replacen("internationalisation ", "", 1),
        ),
    ] {
        let mut scene = Scene::on(TargetPlatform::Linux, words, FieldLines::many(..))
            .focused()
            .caret_at(0);
        let first = scene.caret().top();
        scene.t.press_keys(&["End"]);
        assert_eq!(scene.controller.caret_byte_offset(), second);
        assert_eq!(scene.caret().top(), first, "End stays on its line");
        scene.t.press_keys(&keys);
        assert_eq!(scene.controller.text(), text, "{keys:?}");
        assert_eq!(scene.controller.selection(), second..second, "{keys:?}");
        let caret = scene.caret();
        assert!(
            caret.top() > first && caret.left() < 1.0,
            "{keys:?} leaves the caret at the start of the second line: {caret:?}"
        );
        scene.t.finish();
    }
}

/// A key that would scroll an Apple field past its end goes on to what is
/// around the field, and one that scrolls it does not.
#[test]
pub(crate) fn a_field_at_its_end_leaves_the_page_key_to_what_is_around_it() {
    let unused = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&unused);
    let mut scene = Scene::with(
        &numbered(6),
        Some(TargetPlatform::MacOS),
        |field| field.lines(FieldLines::many(4..=4)),
        move |field| {
            Focus::new(field)
                .on_key_event(move |_ctx, event| {
                    if matches!(event.state, KeyState::Down(_)) {
                        heard.borrow_mut().push(event.key.clone());
                    }
                    KeyEventResult::Ignored
                })
                .boxed()
        },
    )
    .focused()
    .caret_at(0);
    scene.t.press_keys(&["PageDown"]);
    scene.settle();
    assert!(scene.scrolled() > line_height(), "the field scrolls");
    assert!(unused.borrow().is_empty(), "with the key");
    scene.t.press_keys(&["PageDown"]);
    assert_eq!(
        *unused.borrow(),
        [Key::Named(NamedKey::PageDown)],
        "a field at its end leaves it"
    );
    scene.t.finish();
}

/// A submit callback that clears the field makes an edit of the program's,
/// not of the user's, whichever Enter submitted.
#[test]
pub(crate) fn clearing_a_field_as_it_submits_is_no_edit_of_the_users() {
    let sends = TextInputOptions::TEXT.enter_action(EnterAction::SendMessage);
    for (lines, input) in [
        (FieldLines::ONE, TextInputOptions::TEXT),
        (FieldLines::many(..), sends),
    ] {
        let owner: Rc<OnceCell<TextEditingController>> = Rc::default();
        let clears = Rc::clone(&owner);
        let mut scene = Scene::with(
            "hi",
            None,
            |field| {
                field
                    .lines(lines)
                    .text_input(input)
                    .on_submitted(move |_ctx, _text| {
                        clears.get().expect("set below").set_text("");
                    })
            },
            ViewExt::boxed,
        )
        .focused();
        owner.set(scene.controller.clone()).expect("set once");
        scene.t.press_keys(&["Enter"]);
        assert_eq!(scene.controller.text(), "", "{lines:?}");
        assert_eq!(scene.changed.get(), 0, "{lines:?}");
        scene.t.finish();
    }
}

/// The handle of an end scrolled out of the field is not there to drag, and
/// the selection stays; scrolled back, it drags the end again.
#[test]
pub(crate) fn a_handle_leaves_with_the_end_scrolled_out_of_the_field() {
    let line = line_height();
    let mut scene = Scene::with(
        &numbered(10),
        None,
        |field| field.lines(FieldLines::many(4..=4)),
        |field| Column::new((SizedBox::height(100.0), field)).boxed(),
    )
    .focused()
    .caret_at(0);
    let at = scene.before(2);
    scene.t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(at)
                    .down()
                    .hold(Duration::from_millis(800))
                    .up(),
            )
            .build(),
    );
    scene.settle();
    assert_eq!(scene.controller.selection(), 0..4, "the word under it");

    // The middle of the handle under the selection's end.
    let handle = |scene: &mut Scene| below(scene.before(4), f64::midpoint(line, SQUARE));
    let wheel = |scene: &mut Scene, by: f64| {
        let over = LogicalPoint::new(150.0, 110.0);
        scene.t.perform(
            &Gesture::new()
                .wheel(Wheel::at(over).precise().scroll(0.0, by))
                .build(),
        );
        scene.settle();
    };
    wheel(&mut scene, 3.0 * line);
    let gone = handle(&mut scene);
    assert!(gone.y < 100.0 - SQUARE / 2.0, "above the field: {gone:?}");
    let right = |at: LogicalPoint| LogicalPoint::new(at.x + 25.0, at.y);
    scene.touch_drag(gone, right(gone));
    assert_eq!(scene.controller.selection(), 0..4, "nothing to drag");

    wheel(&mut scene, -(3.0 * line));
    let back = handle(&mut scene);
    scene.touch_drag(back, right(back));
    let dragged = scene.controller.selection();
    assert!(dragged.start == 0 && dragged.end > 4, "{dragged:?}");
    scene.t.finish();
}

/// The plain and the form text field hand their lines to the field inside.
#[test]
pub(crate) fn the_plain_and_the_form_field_take_lines() {
    let line = line_height();
    let controller = TextEditingController::with_text("a");
    let plain = RawTextField::new(controller).lines(FieldLines::many(3..));
    let form = RawTextFormField::with_initial_value("b").lines(FieldLines::many(3..));
    for (name, view) in [("plain", plain.boxed()), ("form", form.boxed())] {
        let mut t = Tester::mount(Column::new((Semantics::new().label("Field").child(view),)));
        t.tap(&find::role(Role::TextInput));
        t.press_keys(&["End", "Enter", "c"]);
        let (field, text) = t
            .frame()
            .read_all::<RenderEditable, String>(|editable| editable.plain_text().to_owned())
            .pop()
            .expect("one field");
        assert!(text.ends_with("\nc"), "{name}: {text:?}");
        let height = field.size.expect("the field is laid out").height;
        assert!(height > 2.5 * line.min(height), "{name}: {height}");
        t.finish();
    }
}

/// Runs `ask` in a read session of the laid's focused field.
fn ask<T: 'static>(t: &mut Tester, ask: impl FnOnce(&dyn TextStoreRead) -> T + 'static) -> T {
    let store = t
        .platform()
        .text_services()
        .focused_store()
        .expect("the field has the input");
    store.read_now(ask).expect("a free store reads at once")
}

/// The input method is told how many lines the field takes, and told again
/// when that changes while it has the input.
#[test]
pub(crate) fn the_input_method_hears_whether_the_field_takes_many_lines() {
    let controller = TextEditingController::with_text("a");
    let focus = FocusNode::with_debug_label("status field");
    let field =
        |lines| named_field(EditableText::new(controller.clone(), Rc::clone(&focus)).lines(lines));
    let mut t = crate::common::served(field(FieldLines::many(..)));
    let _ = focus.request_focus();
    t.pump();
    let single = |t: &mut Tester| {
        t.platform()
            .text_services()
            .focused_store()
            .expect("the field has the input")
            .status()
            .single_line
    };
    assert!(!single(&mut t));
    t.replace_root(field(FieldLines::ONE));
    assert!(single(&mut t));
    t.finish();
}

/// The input method finds a character of a later line on that line, by its
/// rect and by a point in it, once the field has scrolled too, and a line
/// scrolled out of the field is reported clipped.
#[test]
pub(crate) fn the_input_method_finds_a_character_on_its_line() {
    let controller = TextEditingController::with_text(numbered(10));
    let focus = FocusNode::with_debug_label("geometry field");
    let mut t = crate::common::served(
        Column::new((SizedBox::width(WIDTH).child(named_field(
            EditableText::new(controller.clone(), Rc::clone(&focus))
                .text_style(style())
                .lines(FieldLines::many(4..=4)),
        )),))
        .boxed(),
    );
    let _ = focus.request_focus();
    let digit = |line: usize| {
        let start = start_of(line) + "line ".len();
        Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(start + 1))
            .expect("a forward range")
    };
    for (caret, shown, hidden) in [(0, 2, 8), (start_of(9), 8, 2)] {
        controller.set_caret_byte_offset(caret);
        t.pump();
        let (rect, line_above, found, out) = ask(&mut t, move |session| {
            let rect = session
                .rect_for_range(digit(shown))
                .expect("a line in view");
            let center = rect.bounds.center();
            (
                rect,
                session.rect_for_range(digit(shown - 1)).expect("laid out"),
                session.index_at_point(center, PointMode::EXACT),
                session.rect_for_range(digit(hidden)),
            )
        });
        assert!(!rect.clipped);
        assert!(
            rect.bounds.origin.y >= line_above.bounds.origin.y + rect.bounds.size.height - 1.0,
            "line {shown} is under the one above it: {rect:?}, {line_above:?}"
        );
        assert_eq!(found, Ok(digit(shown).start()));
        assert!(
            out.is_err() || out.is_ok_and(|out| out.clipped),
            "line {hidden} is out of the field"
        );
    }
    t.finish();
}

/// The input method finds the caret of an empty line between two others by
/// a point on it.
#[test]
pub(crate) fn the_input_method_finds_an_empty_line() {
    let controller = TextEditingController::with_text("ab\n\ncd");
    let focus = FocusNode::with_debug_label("empty line field");
    let mut t = crate::common::served(
        Column::new((SizedBox::width(WIDTH).child(named_field(
            EditableText::new(controller, Rc::clone(&focus))
                .text_style(style())
                .lines(FieldLines::many(..)),
        )),))
        .boxed(),
    );
    let _ = focus.request_focus();
    t.pump();
    let (between, found) = ask(&mut t, |session| {
        let of = |start: usize| {
            let range = Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(start + 1))
                .expect("a forward range");
            session.rect_for_range(range).expect("laid out").bounds
        };
        let (above, under) = (of(0), of(4));
        let between = Point::new(
            above.center().x,
            f64::midpoint(above.center().y, under.center().y),
        );
        (between, session.index_at_point(between, PointMode::NEAREST))
    });
    assert_eq!(found, Ok(Utf16Offset::new(3)), "at {between:?}");
    t.finish();
}

/// Outside Apple, Control with an arrow goes on from the caret whatever is selected: a word to
/// the side, or a paragraph up or down, to the start of the one it reaches.
///
/// Red-check: go to the paragraph's end, as on Apple platforms.
/// ```diff
/// src/text/editable_text/line_keys.rs
/// -                    next_paragraph_start(controller, forward)
/// +                    next_paragraph_end(controller, forward, extend)
/// ```
#[test]
pub(crate) fn control_and_an_arrow_go_by_word_and_by_paragraph() {
    let text = "one two\nthree\n\nfour";
    for platform in [
        TargetPlatform::Linux,
        TargetPlatform::Windows,
        TargetPlatform::Android,
    ] {
        let mut scene = Scene::on(platform, text, FieldLines::many(..)).focused();
        for (key, (anchor, caret), selected) in [
            ("Control+ArrowLeft", (0, 5), 4..4),
            ("Control+ArrowLeft", (5, 1), 0..0),
            ("Control+ArrowRight", (0, 5), 8..8),
            ("Control+ArrowRight", (5, 1), 4..4),
            ("Control+ArrowDown", (5, 5), 8..8),
            ("Control+ArrowDown", (8, 8), 14..14),
            ("Control+ArrowDown", (14, 14), 15..15),
            ("Control+ArrowDown", (15, 15), 19..19),
            ("Control+ArrowDown", (19, 19), 19..19),
            ("Control+ArrowDown", (2, 9), 14..14),
            ("Control+ArrowUp", (17, 17), 15..15),
            ("Control+ArrowUp", (15, 15), 14..14),
            ("Control+ArrowUp", (14, 14), 8..8),
            ("Control+ArrowUp", (0, 0), 0..0),
            ("Control+Shift+ArrowDown", (5, 5), 5..8),
            ("Control+Shift+ArrowDown", (10, 5), 8..10),
            ("Control+Shift+ArrowUp", (10, 10), 8..10),
            ("Control+Shift+ArrowUp", (5, 10), 5..8),
        ] {
            scene.controller.set_selection(anchor, caret);
            scene.t.pump();
            scene.t.press_keys(&[key]);
            assert_eq!(
                scene.controller.selection(),
                selected,
                "{key} from {anchor}..{caret} on {platform:?}"
            );
        }
        scene.t.finish();
    }
}
