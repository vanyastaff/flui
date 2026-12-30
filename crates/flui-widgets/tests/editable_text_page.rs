//! The caret of an `EditableText` in a page that scrolls: what brings it into view, and what
//! leaves the page where the user put it.

use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Axis, EdgeInsets, Offset, Rect};
use flui_interaction::focus::FocusNode;
use flui_objects::RenderEditable;
use flui_platform::{InsetCurve, KeyboardPlacement};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerButton;
use flui_testing::scenario::gesture::{Gesture, Pointer, Wheel, tap_at};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::environment::MediaQuery;
use flui_view::prelude::*;
use flui_widgets::{
    CollapsingHeader, Column, DefaultSelectionControls, EditableText, FieldLines, Focus,
    HeaderExtents, Padding, PlainSelectionMenu, RawTextField, Row, ScrollController, ScrollView,
    Semantics, SingleChildScrollView, SizedBox, TextEditingController, WidgetsApp,
};

/// A page 400 px wide and as high as the window less the keyboard: 1000 px, the field, 1000 px.
#[derive(Clone, StatelessView)]
struct Page {
    text: TextEditingController,
    focus: Rc<FocusNode>,
    scroll: ScrollController,
    lines: FieldLines,
    read_only: bool,
}

impl StatelessView for Page {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let covered = MediaQuery::view_insets_of(ctx).unwrap_or(EdgeInsets::ZERO);
        let field = EditableText::new(self.text.clone(), Rc::clone(&self.focus))
            .lines(self.lines)
            .read_only(self.read_only);
        Padding::new(covered).child(
            SingleChildScrollView::new()
                .controller(self.scroll.clone())
                .child(Column::new((
                    SizedBox::new(400.0, 1000.0),
                    SizedBox::width(400.0).child(Semantics::new().label("City").child(field)),
                    SizedBox::new(400.0, 1000.0),
                ))),
        )
    }
}

struct Scene {
    t: Tester,
    page: Page,
}

impl Scene {
    fn new(text: &str, lines: FieldLines, read_only: bool) -> Self {
        let page = Page {
            text: TextEditingController::with_text(text),
            focus: FocusNode::with_debug_label("field"),
            scroll: ScrollController::new(),
            lines,
            read_only,
        };
        let window = TestWindow::new(WindowSpec::new(400, 600));
        Self {
            t: Tester::mount_in(WidgetsApp::new(page.clone()), window),
            page,
        }
    }

    fn settle(&mut self) {
        for _ in 0..30 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn focus(&mut self) {
        let _ = self.page.focus.request_focus();
        self.settle();
    }

    fn wheel(&mut self, by: f64) {
        let turned = Wheel::at(LogicalPoint::new(200.0, 100.0)).scroll(0.0, by);
        self.t.perform(&Gesture::new().wheel(turned).build());
        self.settle();
    }

    /// The keyboard comes up over the lower 300 px of the window.
    fn raise_keyboard(&mut self) {
        let _ = self.t.platform().move_keyboard(
            KeyboardPlacement::Docked {
                inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
            },
            Duration::from_millis(100),
            InsetCurve::Linear,
        );
        self.settle();
    }

    /// The caret, in the window.
    fn caret(&mut self) -> Rect<f64> {
        let field = self.t.frame().only::<RenderEditable>().expect("one field");
        let field = field.rect().expect("the field is laid out");
        let caret = self.t.frame().read_all(RenderEditable::caret_local_rect);
        caret[0]
            .1
            .translate_offset(Offset::new(field.left(), field.top()))
    }

    fn assert_shown(&mut self, bottom: f64, why: &str) {
        let caret = self.caret();
        assert!(
            caret.top() >= 19.0 && caret.bottom() <= bottom - 19.0,
            "{why}: {caret:?} in {bottom}"
        );
    }
}

/// A field below the page's fold comes into view as code gives it the focus, a field that takes no
/// edit too. The page the user scrolls away stays there until the text or the caret changes.
///
/// Red-check: nothing asks for it.
/// ```diff
/// src/text/editable_text/view_state.rs
/// -                    page.took_the_focus();
/// ```
/// An edit does not ask.
/// ```diff
/// src/text/editable_text.rs
/// -                failure.contain(|| page.caret_changed());
/// ```
/// The page is held at the caret.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        if had.width - room.width > ROUNDING || had.height - room.height > ROUNDING {
/// +        if true {
/// ```
#[test]
fn a_focused_field_comes_into_view() {
    for read_only in [false, true] {
        let mut scene = Scene::new("Oslo", FieldLines::ONE, read_only);
        assert!(scene.caret().top() > 600.0, "below the fold");
        scene.focus();
        scene.assert_shown(600.0, "focused");

        scene.wheel(-1000.0);
        assert!(scene.caret().top() > 600.0, "the user scrolled away");
        scene.t.press_keys(&["ArrowLeft"]);
        scene.settle();
        scene.assert_shown(600.0, "the caret moved");
        scene.t.finish();
    }
}

/// The caret of a field taller than the window is brought into view, not the field.
#[test]
fn the_caret_of_a_field_taller_than_the_page_comes_into_view() {
    let text = vec!["line"; 80].join("\n");
    let mut scene = Scene::new(&text, FieldLines::many(1..), false);
    scene.page.text.set_caret_byte_offset(0);
    scene.focus();
    scene.assert_shown(600.0, "the first line");
    scene.page.text.set_caret_byte_offset(text.len());
    scene.settle();
    scene.assert_shown(600.0, "the last line");
    let before = scene.page.scroll.pixels();
    scene.t.press_keys(&["Enter", "Enter"]);
    scene.settle();
    assert!(scene.page.scroll.pixels() > before, "the page follows");
    scene.assert_shown(600.0, "a line more");
    scene.t.finish();
}

/// The keyboard that comes up over the field a finger pressed leaves its caret above it.
///
/// Red-check: the press alone brings nothing into view.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -            self.show_caret();
/// ```
#[test]
fn the_keyboard_that_comes_up_leaves_the_caret_in_view() {
    let mut scene = Scene::new("Oslo", FieldLines::ONE, false);
    scene.wheel(500.0);
    let at = scene.caret();
    assert!(at.top() > 400.0 && at.bottom() < 600.0, "{at:?}");
    scene
        .t
        .perform(&tap_at(LogicalPoint::new(at.left() + 5.0, at.top() + 5.0)));
    scene.settle();
    assert_eq!(scene.caret().top(), at.top(), "a press moves no page");
    scene.raise_keyboard();
    scene.assert_shown(300.0, "above the keyboard");
    scene.t.finish();
}

/// A page stays where it is under a finger pressed on a field in it, though the field is
/// cut by the edge of the page. The keyboard that comes up meanwhile is answered when it lifts.
///
/// Red-check: a press that rested is no press.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        self.contact.get().is_some() || self.answers_a_press.get() || self.handles.are_held()
/// +        self.contact.get().is_some() || self.answers_a_press.get()
/// ```
/// What the keyboard took under the finger is forgotten.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        self.room.set(self.field.room_around());
/// ```
#[test]
fn a_page_waits_for_the_finger_to_lift() {
    let mut scene = Scene::new("Oslo", FieldLines::ONE, false);
    scene.wheel(500.0);
    let at = scene.caret();
    scene.wheel(at.top() - 590.0);
    let at = scene.caret();
    assert!(at.top() < 595.0 && at.bottom() > 600.0, "cut: {at:?}");
    let on_field = LogicalPoint::new(at.left() + 5.0, at.top() + 3.0);
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, on_field);
    scene.settle();
    assert_eq!(scene.caret().top(), at.top(), "under the finger");
    scene.raise_keyboard();
    assert_eq!(scene.caret().top(), at.top(), "the keyboard waits too");
    finger.release(&mut scene.t);
    scene.settle();
    scene.assert_shown(300.0, "the finger lifted");
    scene.t.finish();
}

/// Another controller shows another caret.
///
/// Red-check: nobody says so.
/// ```diff
/// src/text/editable_text/view_state.rs
/// -            calls.run(|| self.page_reveal.caret_changed());
/// ```
#[test]
fn the_caret_of_a_replaced_controller_comes_into_view() {
    let text = vec!["line"; 80].join("\n");
    let mut scene = Scene::new(&text, FieldLines::many(1..), false);
    scene.page.text.set_caret_byte_offset(0);
    scene.focus();
    scene.assert_shown(600.0, "the first line");
    scene.page.text = TextEditingController::with_text(&text);
    scene.page.text.set_caret_byte_offset(text.len());
    let page = WidgetsApp::new(scene.page.clone());
    scene.t.replace_root(page);
    scene.settle();
    scene.assert_shown(600.0, "the last line of the other");
    scene.t.finish();
}

/// A caret at the side of a pager's page leaves the page in its place: the clearance is above and
/// below the line.
///
/// Red-check: it is on every side.
/// ```diff
/// src/scroll/scrollable.rs
/// -                    Axis::Horizontal => 0.0,
/// +                    Axis::Horizontal => clearance,
/// ```
#[test]
fn a_caret_at_the_side_of_a_page_does_not_turn_it() {
    let focus = FocusNode::with_debug_label("field");
    let text = TextEditingController::with_text("Oslo");
    text.set_caret_byte_offset(0);
    let pages = ScrollController::new();
    let field = EditableText::new(text, Rc::clone(&focus));
    let mut t = Tester::mount_in(
        WidgetsApp::new(
            SingleChildScrollView::new()
                .controller(pages.clone())
                .scroll_direction(Axis::Horizontal)
                .child(Row::new((
                    SizedBox::new(400.0, 600.0),
                    SizedBox::width(400.0).child(Semantics::new().label("City").child(field)),
                    SizedBox::new(400.0, 600.0),
                ))),
        ),
        TestWindow::new(WindowSpec::new(400, 600)),
    );
    pages.jump_to(400.0).expect("no build is running");
    t.pump();
    let _ = focus.request_focus();
    for _ in 0..30 {
        t.pump_for(Duration::from_millis(16));
    }
    assert_eq!(pages.pixels(), 400.0);
    t.finish();
}

/// A header that a scroll collapses takes no room: neither the field in it nor the one under it
/// moves the page against the user.
///
/// Red-check: the header's room is what it shows.
/// ```diff
/// src/scroll/collapsing_header.rs
/// -        let own = Size::new(0.0, self.model.config.get().extents.expanded);
/// +        let own = self.header.rect().size();
/// ```
/// What the header takes back from the body is lost.
/// ```diff
/// src/scroll/collapsing_header.rs
/// -        room_under(Size::new(0.0, self.0.model.extent()), above.as_ref())
/// +        room_under(Size::ZERO, above.as_ref())
/// ```
#[test]
fn a_collapsing_header_moves_no_page_against_the_user() {
    let header = FocusNode::with_debug_label("in the header");
    let deep = FocusNode::with_debug_label("under the edge of the collapsed header");
    let body = FocusNode::with_debug_label("in the body");
    let list = ScrollController::new();
    let box_of_body = FocusNode::with_debug_label("the body");
    let field = |label: &str, focus: &Rc<FocusNode>| {
        let field = EditableText::new(TextEditingController::with_text("Oslo"), Rc::clone(focus));
        SizedBox::width(400.0).child(Semantics::new().label(label).child(field))
    };
    let extents = HeaderExtents::try_new(56.0, 200.0).expect("56 is less than 200");
    let app = CollapsingHeader::new(
        extents,
        Column::new((
            SizedBox::new(400.0, 8.0),
            field("Search", &header),
            SizedBox::new(400.0, 50.0),
            field("Street", &deep),
        )),
        Focus::new(
            SingleChildScrollView::new()
                .controller(list.clone())
                .child(Column::new((
                    SizedBox::new(400.0, 1000.0),
                    field("City", &body),
                    SizedBox::new(400.0, 1000.0),
                ))),
        )
        .focus_node(Rc::clone(&box_of_body))
        .can_request_focus(false),
    );
    let mut t = Tester::mount_in(
        WidgetsApp::new(app),
        TestWindow::new(WindowSpec::new(400, 600)),
    );
    // Longer than the 1500 ms a turn of the wheel stays with what it moved.
    let settle = |t: &mut Tester| {
        for _ in 0..100 {
            t.pump_for(Duration::from_millis(16));
        }
    };
    let wheel = |t: &mut Tester, by: f64| {
        let turned = Wheel::at(LogicalPoint::new(200.0, 400.0)).scroll(0.0, by);
        t.perform(&Gesture::new().wheel(turned).build());
        settle(t);
    };

    let _ = deep.request_focus();
    settle(&mut t);
    wheel(&mut t, 300.0);
    assert_eq!(box_of_body.rect().top(), 56.0, "the user hid the field");

    let _ = header.request_focus();
    settle(&mut t);
    assert_eq!(box_of_body.rect().top(), 56.0, "this one shows in it");
    t.press_keys(&["ArrowLeft"]);
    settle(&mut t);
    assert_eq!(box_of_body.rect().top(), 56.0, "its field shows whole");

    let _ = body.request_focus();
    settle(&mut t);
    assert!(list.pixels() > 400.0, "the field in the body shows");
    wheel(&mut t, -2000.0);
    wheel(&mut t, -2000.0);
    assert_eq!(list.pixels(), 0.0, "the user is at the top");
    assert_eq!(box_of_body.rect().top(), 200.0, "with the whole header");
    t.finish();
}

/// What the user scrolled out of a field of a few lines is not looked for on the page.
///
/// Red-check: the page goes to where the caret would be.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -            // The user scrolled the text of the field away from it.
/// -            return None;
/// ```
#[test]
fn a_page_does_not_follow_a_caret_the_field_does_not_show() {
    let text = vec!["line"; 80].join("\n");
    let mut scene = Scene::new(&text, FieldLines::many(5..=5), false);
    scene.page.text.set_caret_byte_offset(0);
    scene.focus();
    scene.wheel(300.0);
    let field = scene.page.focus.rect();
    assert!(field.top() > 200.0 && field.bottom() < 500.0, "{field:?}");
    let over = LogicalPoint::new(200.0, field.center().y);
    // Longer than a turn of the wheel stays with the page it moved.
    scene.t.pump_for(Duration::from_secs(2));
    let turned = Wheel::at(over).scroll(0.0, 900.0);
    scene.t.perform(&Gesture::new().wheel(turned).build());
    scene.settle();
    assert!(scene.caret().bottom() < 0.0, "the caret went with the text");
    let before = scene.page.scroll.pixels();
    scene.raise_keyboard();
    assert_eq!(scene.page.scroll.pixels(), before);
    scene.t.finish();
}

/// `field` in a page, cut by the bottom edge of the window where its text ends.
fn cut_by_the_edge(field: impl IntoView, focus: &Rc<FocusNode>) -> (Tester, ScrollController) {
    let scroll = ScrollController::new();
    let page = SingleChildScrollView::new()
        .controller(scroll.clone())
        .child(Column::new((
            SizedBox::new(400.0, 1000.0),
            SizedBox::width(400.0).child(Semantics::new().label("City").child(field)),
            SizedBox::new(400.0, 1000.0),
        )));
    let mut t = Tester::mount_in(
        WidgetsApp::new(DefaultSelectionControls::new(page).menu(PlainSelectionMenu)),
        TestWindow::new(WindowSpec::new(400, 600)),
    );
    let cut = focus.rect().top() - 590.0;
    scroll.jump_to(cut).expect("no build is running");
    t.pump();
    (t, scroll)
}

/// A press beside the text of a field gives it the focus and leaves the page where it is.
///
/// Red-check: the field that takes the focus comes into view.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        if cause != Some(FocusCause::Press) {
/// +        if cause.is_some() {
/// ```
#[test]
fn a_press_beside_the_text_moves_no_page() {
    let focus = FocusNode::with_debug_label("field");
    let text = TextEditingController::with_text("Oslo");
    let field = RawTextField::new(text).focus_node(Rc::clone(&focus));
    let (mut t, scroll) = cut_by_the_edge(field, &focus);
    let before = scroll.pixels();
    t.perform(&tap_at(LogicalPoint::new(200.0, 585.0)));
    for _ in 0..30 {
        t.pump_for(Duration::from_millis(16));
    }
    assert!(focus.has_primary_focus(), "the padding is the field's");
    assert_eq!(scroll.pixels(), before);
    t.finish();
}

/// A secondary click moves the caret under the pointer, where its menu opens, and no page.
///
/// Red-check: the caret comes into view.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        self.answers_a_press.set(true);
/// ```
#[test]
fn a_secondary_click_moves_no_page() {
    let focus = FocusNode::with_debug_label("field");
    let text = TextEditingController::with_text("Oslo, the capital of Norway");
    let field = EditableText::new(text.clone(), Rc::clone(&focus));
    let (mut t, scroll) = cut_by_the_edge(field, &focus);
    let before = scroll.pixels();
    // The field has the focus already, so the click is not what brings it.
    let _ = focus.request_focus();
    for _ in 0..30 {
        t.pump_for(Duration::from_millis(16));
    }
    assert!(scroll.pixels() > before);
    scroll.jump_to(before).expect("no build is running");
    t.pump();
    let click = Pointer::mouse(LogicalPoint::new(5.0, 595.0))
        .press(PointerButton::Secondary)
        .release(PointerButton::Secondary);
    t.perform(&Gesture::new().pointer(click).build());
    for _ in 0..30 {
        t.pump_for(Duration::from_millis(16));
    }
    assert!(
        text.selection().start < 5,
        "the caret is where the click was"
    );
    assert_eq!(scroll.pixels(), before);
    t.finish();
}
