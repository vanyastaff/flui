//! The caret of an `EditableText` in a page that scrolls: what brings it into view, and what
//! leaves the page where the user put it.

use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{EdgeInsets, Offset, Rect};
use flui_interaction::focus::FocusNode;
use flui_objects::RenderEditable;
use flui_platform::{InsetCurve, KeyboardPlacement};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::gesture::{Gesture, Wheel, tap_at};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::environment::MediaQuery;
use flui_view::prelude::*;
use flui_widgets::{
    Column, EditableText, FieldLines, Padding, ScrollController, ScrollView, Semantics,
    SingleChildScrollView, SizedBox, TextEditingController, WidgetsApp,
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
            caret.top() >= 19.9 && caret.bottom() <= bottom - 19.9,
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
/// -                    page.caret_changed();
/// ```
/// An edit does not ask.
/// ```diff
/// src/text/editable_text.rs
/// -                failure.contain(|| page.caret_changed());
/// ```
/// The page is held at the caret.
/// ```diff
/// src/text/editable_text/page_reveal.rs
/// -        let is_owed = self.is_owed.replace(false);
/// +        let is_owed = true;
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
/// -        if (is_owed || lost_room)
/// +        if (is_owed || false && lost_room)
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
    let _ = scene.t.platform().move_keyboard(
        KeyboardPlacement::Docked {
            inset: EdgeInsets::new(0.0, 0.0, 300.0, 0.0),
        },
        Duration::from_millis(100),
        InsetCurve::Linear,
    );
    scene.settle();
    scene.assert_shown(300.0, "above the keyboard");
    scene.t.finish();
}
