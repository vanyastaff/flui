//! `EditableText` by touch: a tap shows a handle under the caret as the
//! field's `CaretHandle` says, a long press selects a word and shows a handle
//! under each end, dragging a handle moves its end, and a key, a mouse press,
//! the focus leaving or the caret handle's timeout takes them away. The
//! handles live in the app's overlay and follow their ends through layer
//! links, so every touch below lands where a handle is painted.
//!
//! The tests run on the scenario tester, except six that stay on the widget
//! harness (`HarnessScene`), each for a read the tester does not give:
//!
//! - the three that make a controller listener panic during the input
//!   (`a_panic_on_the_last_drag_move_still_ends_the_drag`,
//!   `a_panic_on_a_long_press_release_still_ends_the_press`,
//!   `a_panic_on_the_long_press_selection_still_claims_the_contact`) deliver
//!   a pointer event at a sample time of their own and take the panic the
//!   input path may raise, which `Tester::perform` neither sends nor takes;
//! - the three that read a magnifier (`a_handle_drag_shows_the_magnifier_over_the_dragged_end`,
//!   `a_handle_drag_s_magnifier_follows_the_finger_and_each_step_clicks`,
//!   `a_long_press_moves_the_caret_or_extends_the_word_under_the_magnifier`)
//!   read the rectangle each backdrop-filter layer enlarges (`Frame::layers`
//!   names the layer kinds only, `crates/flui-testing/src/frame/layers.rs:12`),
//!   the haptic actuator's feedback and the field's text selection in
//!   the accessibility tree (`Tester::snapshot` has no text-selection read).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_interaction::focus::FocusNode;
use flui_objects::{RenderEditable, RenderFollowerLayer, RenderParagraph};
use flui_painting::typography::TextStyle;
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerPosition,
    PointerPress, PointerRelease, PointerSample, PointerSource,
};
use flui_platform::{EventTime, TargetPlatform};
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_testing::replay::{PointerScript, TouchScript};
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::{BoxedView, BuildContext, ViewExt};
use flui_widgets::{
    CaretHandle, Column, DefaultSelectionControls, EditableText, Focus, HandleInfo, HandleSide,
    SelectionHandles, Semantics, SizedBox, Text, TextEditingController, WidgetsApp,
};

use crate::common::{LaidOut, lay_out, tight};
use flui_testing::scenario::HeldPointer;

const WORDS: &str = "alpha beta gamma";

/// Handles that note each one they build, as a square.
#[derive(Clone, Default)]
struct Marked(Rc<RefCell<Vec<HandleInfo>>>);

impl Marked {
    fn sides(&self) -> Vec<HandleSide> {
        self.0.borrow().iter().map(|info| info.side).collect()
    }

    fn line_height(&self) -> f64 {
        self.0
            .borrow()
            .last()
            .map(|info| info.line_height)
            .expect("a handle was built")
    }
}

impl SelectionHandles for Marked {
    fn build(&self, info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        self.0.borrow_mut().push(*info);
        SizedBox::new(Scene::HANDLE, Scene::HANDLE).boxed()
    }
}

fn style() -> TextStyle {
    TextStyle::default().with_font_size(16.0)
}
/// The app a scene mounts: a field over [`WORDS`] in an app with an overlay,
/// whose handles are [`Marked`], beside a focusable box. The field is heard
/// as "Field", as an application's is.
fn page(
    controller: &TextEditingController,
    field_focus: &Rc<FocusNode>,
    elsewhere: &Rc<FocusNode>,
    marked: &Marked,
    controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
    configure: impl FnOnce(EditableText) -> EditableText,
) -> WidgetsApp {
    let field = EditableText::new(controller.clone(), Rc::clone(field_focus))
        .text_style(style())
        .handles(marked.clone())
        // The rows count the handles' followers; the toolbar would add one.
        .no_menu();
    let page = Column::new((
        SizedBox::new(400.0, 40.0).child(Semantics::new().label("Field").child(configure(field))),
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(elsewhere)),
    ))
    .boxed();
    let page = match controls {
        Some(controls) => controls(DefaultSelectionControls::new(page)).boxed(),
        None => page,
    };
    WidgetsApp::new(page)
}

/// The window every scene mounts in.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 300))
}

/// The scenario tester's scene.
struct Scene {
    t: Tester,
    controller: TextEditingController,
    field_focus: Rc<FocusNode>,
    elsewhere: Rc<FocusNode>,
    marked: Marked,
}

impl Scene {
    /// The side of the square handles.
    const HANDLE: f64 = 22.0;

    /// A field over [`WORDS`] in an app with an overlay, whose tap shows
    /// `caret` and whose handles are [`Marked`], beside a focusable box.
    fn over(caret: CaretHandle) -> Self {
        Self::with(|field| field.caret_handle(caret))
    }

    fn with(configure: impl FnOnce(EditableText) -> EditableText) -> Self {
        let controller = TextEditingController::with_text(WORDS);
        let field_focus = FocusNode::with_debug_label("field");
        let elsewhere = FocusNode::with_debug_label("elsewhere");
        let marked = Marked::default();
        let app = page(
            &controller,
            &field_focus,
            &elsewhere,
            &marked,
            None,
            configure,
        );
        Self {
            t: Tester::mount_in(app, window()),
            controller,
            field_focus,
            elsewhere,
            marked,
        }
    }

    /// Builds the app again around the same controller, focus nodes and
    /// handles, so the field updates in place.
    fn rebuild(&mut self, configure: impl FnOnce(EditableText) -> EditableText) {
        let app = page(
            &self.controller,
            &self.field_focus,
            &self.elsewhere,
            &self.marked,
            None,
            configure,
        );
        self.t.replace_root(app);
    }

    /// The field's text line, in the window.
    fn editable(&mut self) -> Rect<f64> {
        self.t
            .frame()
            .only::<RenderEditable>()
            .expect("the page forms one field")
            .rect()
            .expect("the field is laid out and placed")
    }

    /// The point `width` along the field's text, at the line's middle.
    fn along(&mut self, width: f64) -> LogicalPoint {
        let line = self.editable();
        LogicalPoint::new(line.left() + width, line.top() + line.height() / 2.0)
    }

    /// The middle of the handle under the end `width` along the line: its
    /// top centre is at the bottom of the caret there.
    fn handle_at(&mut self, width: f64) -> LogicalPoint {
        let line = self.editable();
        LogicalPoint::new(
            line.left() + width,
            line.top() + self.marked.line_height() + Self::HANDLE / 2.0,
        )
    }

    /// The handles in the overlay.
    fn handles(&mut self) -> usize {
        self.t
            .frame()
            .render_all::<Mounted<RenderFollowerLayer>>()
            .len()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    fn tap(&mut self, at: LogicalPoint) {
        self.t.perform(&tap_at(at));
        self.settle();
    }

    fn long_press(&mut self, at: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(at)
                        .down()
                        .hold(Duration::from_millis(800))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }

    fn touch_drag(&mut self, from: LogicalPoint, to: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(from)
                        .down()
                        .move_to(to, Duration::from_millis(192))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }

    /// A primary mouse click at `at`.
    fn click(&mut self, at: LogicalPoint) {
        HeldPointer::mouse().press(&mut self.t, at);
        HeldPointer::mouse().release(&mut self.t);
        self.settle();
    }

    fn selection(&self) -> std::ops::Range<usize> {
        self.controller.selection()
    }
}

/// `at` moved by `dx` along the line.
fn shifted(at: LogicalPoint, dx: f64) -> LogicalPoint {
    LogicalPoint::new(at.x + dx, at.y)
}

/// The width of `words` in the field's style.
fn width_of(words: &str) -> f64 {
    let mut t = Tester::mount_in(
        WidgetsApp::new(Column::new((Text::new(words).style(style()),))),
        window(),
    );
    let width = t
        .frame()
        .only::<RenderParagraph>()
        .expect("the page forms one paragraph")
        .size
        .expect("the paragraph is laid out")
        .width;
    t.finish();
    width
}

/// The widget harness's scene, for the tests that stay on it.
struct HarnessScene {
    laid: LaidOut,
    controller: TextEditingController,
    field_focus: Rc<FocusNode>,
    elsewhere: Rc<FocusNode>,
    marked: Marked,
    /// The selection controls over the field, if any.
    controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
}

impl HarnessScene {
    /// A field over [`WORDS`] in an app with an overlay, whose tap shows
    /// `caret` and whose handles are [`Marked`], beside a focusable box.
    fn over(caret: CaretHandle) -> Self {
        Self::build(None, |field| field.caret_handle(caret))
    }

    /// A scene under `controls` when some.
    fn build(
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        configure: impl FnOnce(EditableText) -> EditableText,
    ) -> Self {
        let controller = TextEditingController::with_text(WORDS);
        let field_focus = FocusNode::with_debug_label("field");
        let elsewhere = FocusNode::with_debug_label("elsewhere");
        let marked = Marked::default();
        let mut scene = Self {
            laid: lay_out(SizedBox::shrink(), tight(400.0, 300.0)),
            controller,
            field_focus,
            elsewhere,
            marked,
            controls,
        };
        scene.rebuild(configure);
        scene
    }

    /// Builds the app again around the same controller, focus nodes and
    /// handles, so the field updates in place.
    fn rebuild(&mut self, configure: impl FnOnce(EditableText) -> EditableText) {
        let field = EditableText::new(self.controller.clone(), Rc::clone(&self.field_focus))
            .text_style(style())
            .handles(self.marked.clone())
            // The rows count the handles' followers; the toolbar would add one.
            .no_menu();
        let page = Column::new((
            SizedBox::new(400.0, 40.0).child(configure(field)),
            Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&self.elsewhere)),
        ))
        .boxed();
        let page = match self.controls {
            Some(controls) => controls(DefaultSelectionControls::new(page)).boxed(),
            None => page,
        };
        self.laid.pump_widget(WidgetsApp::new(page));
        self.laid.pump();
    }

    fn editable(&self) -> flui_foundation::RenderId {
        self.laid.find_all_by_render_type("RenderEditable")[0]
    }

    /// The point `width` along the field's text, at the line's middle.
    fn along(&self, width: f64) -> Offset<f64> {
        let editable = self.editable();
        let height = self.laid.size(editable).height;
        self.laid.absolute_offset(editable) + Offset::new(width, height / 2.0)
    }

    /// The middle of the handle under the end `width` along the line: its
    /// top centre is at the bottom of the caret there.
    fn handle_at(&self, width: f64) -> Offset<f64> {
        self.laid.absolute_offset(self.editable())
            + Offset::new(width, self.marked.line_height() + Scene::HANDLE / 2.0)
    }

    /// The handles in the overlay.
    fn handles(&self) -> usize {
        self.laid
            .find_all_by_render_type("RenderFollowerLayer")
            .len()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.laid.pump_for(Duration::from_millis(16));
        }
    }

    fn tap(&mut self, at: Offset<f64>) {
        self.laid.replay(&PointerScript::tap(at));
        self.settle();
    }
    fn selection(&self) -> std::ops::Range<usize> {
        self.controller.selection()
    }
}

/// Where the text after `prefix` begins: a paragraph's width leaves out
/// trailing spaces, so this measures the prefix with a letter after it.
fn start_of(prefix: &str) -> f64 {
    width_of(&format!("{prefix}x")) - width_of("x")
}

/// A touch tap places the caret and shows a handle under it, built for the
/// collapsed side; dragging the handle moves the caret.
///
/// Red-check: show no handle after a tap (no follower in the overlay).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if self.caret_handle.get().shows_on_tap() {
/// +if false {
/// ```
#[test]
pub(crate) fn a_tap_shows_a_caret_handle_that_a_drag_moves() {
    let mut scene = Scene::over(CaretHandle::on_tap());
    let caret = start_of("alpha ");
    let at = scene.along(caret);
    scene.tap(at);
    assert_eq!(scene.controller.caret_byte_offset(), 6);
    assert_eq!(scene.handles(), 1);
    assert_eq!(scene.marked.sides().last(), Some(&HandleSide::Collapsed));
    assert!(scene.field_focus.has_primary_focus());

    let from = scene.handle_at(caret);
    let to = shifted(from, start_of("alpha beta ") - caret);
    scene.touch_drag(from, to);
    assert_eq!(scene.controller.caret_byte_offset(), 11);
    // The timer's run starts on the frame after it was started.
    scene.settle();
    assert_eq!(
        scene.handles(),
        1,
        "the handle stays with the caret it moved"
    );
    scene.t.finish();
}

/// A field whose caret handle is `NEVER`, as on iOS, shows none after a tap,
/// and a `DefaultSelectionControls` above a field chooses its caret handle.
///
/// Red-check: ignore the field's `CaretHandle` (the `NEVER` tap shows one).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if self.caret_handle.get().shows_on_tap() {
/// +if true {
/// ```
#[test]
pub(crate) fn a_caret_handle_follows_the_field_or_its_default() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let at = scene.along(start_of("alpha "));
    scene.tap(at);
    assert_eq!(scene.controller.caret_byte_offset(), 6);
    assert_eq!(scene.handles(), 0);
    scene.t.finish();

    assert_eq!(
        CaretHandle::for_platform(TargetPlatform::iOS),
        CaretHandle::NEVER
    );
    assert_eq!(
        CaretHandle::for_platform(TargetPlatform::Android).hides_after(),
        Some(Duration::from_secs(4))
    );

    let controller = TextEditingController::with_text(WORDS);
    let marked = Marked::default();
    let field = EditableText::new(controller.clone(), FocusNode::with_debug_label("field"))
        .text_style(style())
        .handles(marked);
    let app = WidgetsApp::new(Column::new((DefaultSelectionControls::new(
        SizedBox::new(400.0, 40.0).child(Semantics::new().label("Field").child(field)),
    )
    .handles(Marked::default())
    .caret_handle(CaretHandle::NEVER),)));
    let mut t = Tester::mount_in(app, window());
    let editable = t
        .frame()
        .only::<RenderEditable>()
        .expect("the page forms one field")
        .rect()
        .expect("the field is laid out and placed");
    let at = LogicalPoint::new(editable.left() + start_of("alpha "), editable.top() + 5.0);
    t.perform(&tap_at(at));
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    assert_eq!(controller.caret_byte_offset(), 6);
    assert_eq!(
        t.frame().render_all::<Mounted<RenderFollowerLayer>>().len(),
        0,
        "the default's NEVER holds"
    );
    t.finish();
}

/// A caret handle with a timeout goes once that time passes without a
/// touch, and one dragged meanwhile starts its time again.
///
/// Red-check: never start the timer (the handle stays).
/// ```diff
/// src/text/editable_text/handles.rs
/// -let _ = controller.forward_from(0.0);
/// ```
#[test]
pub(crate) fn a_caret_handle_hides_after_its_timeout() {
    let mut scene = Scene::over(CaretHandle::on_tap().hide_after(Duration::from_secs(1)));
    let at = scene.along(start_of("alpha "));
    scene.tap(at);
    assert_eq!(scene.handles(), 1);
    scene.t.pump_for(Duration::from_millis(600));
    assert_eq!(scene.handles(), 1, "still within its time");
    scene.t.pump_for(Duration::from_millis(600));
    scene.settle();
    assert_eq!(scene.handles(), 0, "its time without a touch is up");
    scene.t.finish();
}

/// A touch long press selects the word under it and shows a handle under
/// each end; dragging the end's handle moves the end, and the start's
/// handle the start, neither passing the other.
///
/// Red-check: let a long press place only the caret (no word, no handles).
/// ```diff
/// src/text/editable_text/handles.rs
/// -let (press, side) = match self.press_selects.get() {
/// +let (press, side) = match LongPressSelection::Caret {
/// ```
#[test]
pub(crate) fn a_long_press_selects_a_word_whose_handles_move_its_ends() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selection(), 6..10);
    assert_eq!(scene.handles(), 2);
    let sides = scene.marked.sides();
    assert!(sides.contains(&HandleSide::Start) && sides.contains(&HandleSide::End));

    let end = width_of("alpha beta");
    let from = scene.handle_at(end);
    scene.touch_drag(from, shifted(from, width_of(WORDS) - end));
    assert_eq!(scene.selection(), 6..16);

    let start = start_of("alpha ");
    let from = scene.handle_at(start);
    scene.touch_drag(from, shifted(from, -start));
    assert_eq!(scene.selection(), 0..16);
    assert_eq!(scene.handles(), 2);

    // Dragged onto the other end, neither takes the selection away.
    let whole = width_of(WORDS);
    let from = scene.handle_at(whole);
    scene.touch_drag(from, shifted(from, -whole));
    let left = scene.selection();
    assert!(left.start == 0 && !left.is_empty(), "{left:?}");
    scene.long_press(at);
    assert_eq!(scene.selection(), 6..10);
    let from = scene.handle_at(start);
    scene.touch_drag(from, shifted(from, end - start));
    let right = scene.selection();
    assert!(right.end == 10 && !right.is_empty(), "{right:?}");
    scene.t.finish();
}

/// A long press that puts a caret puts it where it rests, with no word
/// selected, before the touch moves or leaves.
#[test]
pub(crate) fn a_long_press_at_rest_puts_a_caret_where_it_asks_for_one() {
    let mut scene = Scene::with(|field| {
        field
            .caret_handle(CaretHandle::NEVER)
            .long_press(flui_widgets::LongPressSelection::Caret)
    });
    let _ = scene.field_focus.request_focus();
    scene.settle();
    let at = scene.along(width_of("alpha be"));
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at);
    scene.t.pump_for(Duration::from_millis(800));
    assert_eq!(scene.selection(), 8..8);
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.selection(), 8..8);
    scene.t.finish();
}

/// A key, even one that leaves the selection alone, a mouse press or the
/// focus leaving takes the handles away.
///
/// Red-check: leave the handles on a key (the first case keeps two).
/// ```diff
/// src/text/editable_text.rs
/// -handles.hide(&mut failure);
/// ```
#[test]
pub(crate) fn a_key_a_mouse_or_the_focus_leaving_hides_the_handles() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let word = scene.along(width_of("alpha be"));
    scene.long_press(word);
    assert_eq!(scene.handles(), 2);
    scene.t.press_keys(&["Shift"]);
    scene.settle();
    assert_eq!(
        scene.selection(),
        6..10,
        "a key that leaves the selection alone"
    );
    assert_eq!(scene.handles(), 0, "a key");

    scene.long_press(word);
    assert_eq!(scene.handles(), 2);
    let at = scene.along(width_of("al"));
    scene.click(at);
    assert_eq!(scene.handles(), 0, "a mouse press");

    scene.long_press(word);
    assert_eq!(scene.handles(), 2);
    let _ = scene.elsewhere.request_focus();
    scene.settle();
    assert_eq!(scene.handles(), 0, "the focus leaving");
    scene.t.finish();
}

/// A press past the text's end, where the caret already stands, moves
/// nothing, so only what pressed decides about the handle: a finger leaves
/// it, a mouse takes it.
#[test]
pub(crate) fn a_press_on_the_caret_hides_its_handle_only_from_a_mouse() {
    let mut scene = Scene::over(CaretHandle::on_tap());
    let end = WORDS.len()..WORDS.len();
    // Clear of the handle's own touch target.
    let at = scene.along(width_of(WORDS) + 80.0);
    scene.tap(at);
    assert_eq!(scene.handles(), 1);
    // Past the double-tap window.
    scene.t.pump_for(Duration::from_secs(1));

    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at);
    scene.settle();
    assert_eq!(
        (scene.selection(), scene.handles()),
        (end.clone(), 1),
        "a finger"
    );
    finger.release(&mut scene.t);
    scene.t.pump_for(Duration::from_secs(1));

    scene.click(at);
    assert_eq!((scene.selection(), scene.handles()), (end, 0), "a mouse");
    scene.t.finish();
}

/// A long press in an obscured field selects its whole text, not a word.
///
/// Red-check: select the word under the press in an obscured field.
/// ```diff
/// src/text/editable_text/handles.rs
/// -obscured_text.as_ref().map(|value| value.as_str()),
/// +None,
/// ```
#[test]
pub(crate) fn a_long_press_in_an_obscured_field_selects_all_of_it() {
    let mut scene = Scene::with(|field| field.caret_handle(CaretHandle::NEVER).obscure_text(true));
    let width = scene.editable().width();
    let at = scene.along(width.min(40.0));
    scene.long_press(at);
    assert_eq!(scene.selection(), 0..WORDS.len());
    assert_eq!(scene.handles(), 2);
    scene.t.finish();
}

/// An edit the handles didn't make takes them away, even one that leaves
/// the selection's offsets where they were.
///
/// Red-check: compare only the offsets (the handle survives the edit).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if current != *self.expected.borrow() {
/// +let offsets = |state: &Option<(Range<usize>, TextPosition, u64)>| {
/// +    state.as_ref().map(|(selection, caret, _)| (selection.clone(), caret.offset))
/// +};
/// +if offsets(&current) != offsets(&self.expected.borrow()) {
/// ```
#[test]
pub(crate) fn an_edit_that_keeps_the_offsets_still_hides_the_handles() {
    let mut scene = Scene::over(CaretHandle::on_tap());
    let at = scene.along(width_of(WORDS) + 4.0);
    scene.tap(at);
    assert_eq!(scene.controller.caret_byte_offset(), WORDS.len());
    assert_eq!(scene.handles(), 1);
    let replacement = "ALPHA BETA GAMMA";
    assert_eq!(replacement.len(), WORDS.len());
    scene.controller.set_text(replacement);
    scene.settle();
    assert_eq!(scene.controller.caret_byte_offset(), WORDS.len());
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// A finger resting on a caret handle keeps it past its timeout, and its
/// time starts again once the finger lifts.
///
/// Red-check: let the timer run while a finger rests on the caret handle.
/// ```diff
/// src/text/editable_text/handles.rs
///  self.touch_dragged.set(false);
/// -let _ = self.timer.borrow().controller().stop();
/// @@
/// -&& !handles.held.get()
/// ```
#[test]
pub(crate) fn a_finger_resting_on_the_caret_handle_keeps_it() {
    let mut scene = Scene::over(CaretHandle::on_tap().hide_after(Duration::from_secs(1)));
    let caret = start_of("alpha ");
    let at = scene.along(caret);
    scene.tap(at);
    assert_eq!(scene.handles(), 1);
    let handle = scene.handle_at(caret);
    HeldPointer::touch().press(&mut scene.t, handle);
    for _ in 0..3 {
        scene.t.pump_for(Duration::from_millis(500));
    }
    assert_eq!(scene.handles(), 1, "the finger keeps it");
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    scene.t.pump_for(Duration::from_millis(600));
    assert_eq!(scene.handles(), 1, "its time starts again on the lift");
    scene.t.pump_for(Duration::from_millis(600));
    scene.settle();
    assert_eq!(scene.handles(), 0, "its time without a touch is up");
    scene.t.finish();
}

/// A long press under way when the focus leaves selects nothing at its
/// deadline and shows no handles.
///
/// Red-check: only hide the handles when the focus leaves (the press
/// selects at its deadline).
/// ```diff
/// src/text/editable_text/view_state.rs
/// -handles.abandon(&mut failure);
/// +handles.hide(&mut failure);
/// ```
#[test]
pub(crate) fn the_focus_leaving_mid_press_cancels_the_long_press() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let _ = scene.field_focus.request_focus();
    scene.settle();
    assert!(scene.field_focus.has_primary_focus());
    let at = scene.along(width_of("alpha be"));
    HeldPointer::touch().press(&mut scene.t, at);
    let _ = scene.elsewhere.request_focus();
    scene.t.pump_for(Duration::from_millis(1000));
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    assert!(!scene.field_focus.has_focus());
    assert!(scene.selection().is_empty(), "{:?}", scene.selection());
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// A field given a new caret-handle timeout while its handle shows runs on
/// the new one: a handle that stops timing out stays past the old deadline,
/// and one that starts timing out goes once the new time passes.
///
/// Red-check: leave the timer alone when the policy changes (the handle goes
/// at the old deadline).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if retimed && let Some(post_frame) = post_frame {
/// +if false && let Some(post_frame) = post_frame {
/// ```
#[test]
pub(crate) fn a_new_caret_handle_timeout_applies_to_the_shown_handle() {
    let timed = CaretHandle::on_tap().hide_after(Duration::from_secs(1));
    let mut scene = Scene::over(timed);
    let at = scene.along(start_of("alpha "));
    scene.tap(at);
    assert_eq!(scene.handles(), 1);
    scene.t.pump_for(Duration::from_millis(600));
    scene.rebuild(|field| field.caret_handle(CaretHandle::on_tap()));
    scene.t.pump_for(Duration::from_millis(1200));
    scene.settle();
    assert_eq!(
        scene.handles(),
        1,
        "an untimed handle outlives the old time"
    );

    scene.rebuild(|field| field.caret_handle(timed));
    scene.t.pump_for(Duration::from_millis(600));
    assert_eq!(scene.handles(), 1, "within the new time");
    scene.t.pump_for(Duration::from_millis(600));
    scene.settle();
    assert_eq!(scene.handles(), 0, "the new time is up");
    scene.t.finish();
}

/// A touch whose field loses focus before it lifts shows no handles on
/// the unfocused field.
///
/// Red-check: keep the contact when the focus leaves (its release shows the
/// caret handle).
/// ```diff
/// src/text/editable_text/view_state.rs
/// -drag.set(None);
/// ```
#[test]
pub(crate) fn the_focus_leaving_before_a_tap_lifts_shows_no_handles() {
    let mut scene = Scene::over(CaretHandle::on_tap());
    let at = scene.along(start_of("alpha "));
    HeldPointer::touch().press(&mut scene.t, at);
    let _ = scene.elsewhere.request_focus();
    scene.t.pump_for(Duration::from_millis(50));
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    assert!(!scene.field_focus.has_focus());
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// A handle drag whose release lands past its last move ends though the
/// controller's listener panics on that last change: the timed caret handle
/// goes once its time is up, rather than staying held by a finished drag.
///
/// Red-check: let the last move's panic skip the drag's end (the handle
/// stays past its time).
/// ```diff
/// src/text/editable_text/handles.rs
/// -failure.contain(|| handles.dragged(side, details.global_position));
/// +handles.dragged(side, details.global_position);
/// ```
#[test]
pub(crate) fn a_panic_on_the_last_drag_move_still_ends_the_drag() {
    use flui_foundation::Listenable;
    use flui_platform::input::pointer::PointerMove;

    let mut scene = HarnessScene::over(CaretHandle::on_tap().hide_after(Duration::from_secs(1)));
    let caret = start_of("alpha ");
    scene.tap(scene.along(caret));
    assert_eq!(scene.handles(), 1);

    let armed = Rc::new(std::cell::Cell::new(true));
    let fired = Rc::new(std::cell::Cell::new(false));
    let watched = scene.controller.clone();
    let listener = scene.controller.listen(Rc::new({
        let armed = Rc::clone(&armed);
        let fired = Rc::clone(&fired);
        move || {
            if armed.get() && watched.caret_byte_offset() == 11 {
                fired.set(true);
                panic!("a listener fails on the last change");
            }
        }
    }));
    let from = scene.handle_at(caret);
    let shift = |prefix: &str| from + Offset::new(start_of(prefix) - caret, 0.0);
    let info = PointerSource::new(
        PointerId::try_from(5_u64).expect("a nonzero id"),
        PointerKind::Touch,
    );
    let held = PointerButtons::only(PointerButton::PRIMARY);
    let sample = |millis: u64, at: Offset<f64>| {
        PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        )
    };
    scene
        .laid
        .dispatch_pointer_event(&PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample(0, from),
        )));
    for (millis, prefix) in [(16, "alpha bet"), (32, "alpha beta")] {
        scene
            .laid
            .dispatch_pointer_event(&PointerEvent::Move(PointerMove::new(
                info,
                held,
                sample(millis, shift(prefix)),
            )));
    }
    let released = flui_foundation::panic::catch(|| {
        scene
            .laid
            .dispatch_pointer_event(&PointerEvent::Up(PointerRelease::new(
                info,
                PointerButton::PRIMARY,
                held,
                sample(48, shift("alpha beta ")),
            )));
    });
    // Whether the panic reaches here or the input path contains it, the
    // listener failed on the release's change.
    drop(released);
    assert!(fired.get(), "the release made the last change");
    armed.set(false);
    listener.detach();
    assert_eq!(scene.controller.caret_byte_offset(), 11);
    // The timer's run starts on the frame after it was started.
    scene.settle();
    scene.laid.pump_for(Duration::from_millis(1200));
    scene.settle();
    assert_eq!(scene.handles(), 0, "the ended drag lets its time run out");
}

/// A long press whose release lands over another word ends though the
/// controller's listener panics on that last change: the selection it made
/// gets its handles.
///
/// Red-check: let the release's panic skip the press's end (no handles).
/// ```diff
/// src/text/editable_text/handles.rs
/// -failure.contain(|| handles.press_moved(details.global_position));
/// +handles.press_moved(details.global_position);
/// ```
#[test]
pub(crate) fn a_panic_on_a_long_press_release_still_ends_the_press() {
    use flui_foundation::Listenable;

    let mut scene = HarnessScene::over(CaretHandle::NEVER);
    let armed = Rc::new(std::cell::Cell::new(true));
    let fired = Rc::new(std::cell::Cell::new(false));
    let watched = scene.controller.clone();
    let listener = scene.controller.listen(Rc::new({
        let armed = Rc::clone(&armed);
        let fired = Rc::clone(&fired);
        move || {
            if armed.get() && watched.selection().end > 10 {
                fired.set(true);
                panic!("a listener fails on the release's change");
            }
        }
    }));
    let info = PointerSource::new(
        PointerId::try_from(6_u64).expect("a nonzero id"),
        PointerKind::Touch,
    );
    let sample = |millis: u64, at: Offset<f64>| {
        PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        )
    };
    scene
        .laid
        .dispatch_pointer_event(&PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample(0, scene.along(start_of("alpha be"))),
        )));
    scene.laid.pump_for(Duration::from_millis(1000));
    assert_eq!(
        scene.controller.selection(),
        6..10,
        "the press selected beta"
    );
    let gamma = scene.along(start_of("alpha beta ga"));
    let released = flui_foundation::panic::catch(|| {
        scene
            .laid
            .dispatch_pointer_event(&PointerEvent::Up(PointerRelease::new(
                info,
                PointerButton::PRIMARY,
                PointerButtons::only(PointerButton::PRIMARY),
                sample(1050, gamma),
            )));
    });
    // Whether the panic reaches here or the input path contains it, the
    // listener failed on the release's change.
    drop(released);
    assert!(fired.get(), "the release made the last change");
    armed.set(false);
    listener.detach();
    scene.settle();
    assert_eq!(scene.handles(), 2, "the ended press shows its handles");
}

/// A long press keeps its contact though the controller's listener panics
/// on the word it selects: the field's own drag stays silent, so moving
/// and lifting extend the word as a long press does.
///
/// Red-check: let the selection's panic skip silencing the field's drag
/// (the move selects from the old caret).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if handles.long_pressed(details.global_position, &mut failure) {
/// -silence();
/// -}
/// -failure.resume();
/// +let selected = handles.long_pressed(details.global_position, &mut failure);
/// +failure.resume();
/// +if selected {
/// +    silence();
/// +}
/// ```
#[test]
pub(crate) fn a_panic_on_the_long_press_selection_still_claims_the_contact() {
    use flui_foundation::Listenable;
    use flui_platform::input::pointer::PointerMove;

    let mut scene = HarnessScene::over(CaretHandle::NEVER);
    let armed = Rc::new(std::cell::Cell::new(true));
    let fired = Rc::new(std::cell::Cell::new(false));
    let watched = scene.controller.clone();
    let listener = scene.controller.listen(Rc::new({
        let armed = Rc::clone(&armed);
        let fired = Rc::clone(&fired);
        move || {
            if armed.get() && watched.selection() == (6..10) {
                armed.set(false);
                fired.set(true);
                panic!("a listener fails on the pressed word");
            }
        }
    }));
    let info = PointerSource::new(
        PointerId::try_from(7_u64).expect("a nonzero id"),
        PointerKind::Touch,
    );
    let held = PointerButtons::only(PointerButton::PRIMARY);
    let sample = |millis: u64, at: Offset<f64>| {
        PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        )
    };
    let press = scene.along(start_of("alpha be"));
    scene
        .laid
        .dispatch_pointer_event(&PointerEvent::Down(PointerPress::new(
            info,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample(0, press),
        )));
    let pressed = flui_foundation::panic::catch(|| {
        scene.laid.pump_for(Duration::from_millis(1000));
    });
    // Whether the panic reaches here or the frame contains it, the listener
    // failed on the pressed word.
    drop(pressed);
    assert!(fired.get(), "the press selected beta");
    listener.detach();
    let gamma = scene.along(start_of("alpha beta ga"));
    for (millis, at) in [(1016, gamma), (1032, gamma)] {
        scene
            .laid
            .dispatch_pointer_event(&PointerEvent::Move(PointerMove::new(
                info,
                held,
                sample(millis, at),
            )));
    }
    scene
        .laid
        .dispatch_pointer_event(&PointerEvent::Up(PointerRelease::new(
            info,
            PointerButton::PRIMARY,
            held,
            sample(1048, gamma),
        )));
    scene.settle();
    assert_eq!(scene.controller.selection(), 6..16, "beta through gamma");
    assert_eq!(scene.handles(), 2);
}

/// An edit the long press's own selection provokes in a controller listener
/// ends the press, as an edit from anywhere else does: lifting after moving
/// keeps the selection the edit left and shows no handles.
///
/// Red-check: count every change made while the handles move the
/// controller as theirs (the move selects from the old word and the
/// release shows handles).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if own.is_some() && own == self.controller_state().map(|(.., revision)| revision) {
/// +if own.is_some() {
/// ```
#[test]
pub(crate) fn an_edit_in_reply_to_a_long_press_ends_it() {
    use flui_foundation::Listenable;

    let mut scene = Scene::over(CaretHandle::NEVER);
    let armed = Rc::new(std::cell::Cell::new(true));
    let watched = scene.controller.clone();
    let listener = scene.controller.listen(Rc::new({
        let armed = Rc::clone(&armed);
        move || {
            if armed.get() && watched.selection() == (6..10) {
                armed.set(false);
                watched.set_text("one two three");
            }
        }
    }));
    let at = scene.along(start_of("alpha be"));
    HeldPointer::touch().press(&mut scene.t, at);
    scene.t.pump_for(Duration::from_millis(1000));
    scene.t.pump();
    let after_edit = scene.selection();
    let gamma = scene.along(start_of("alpha beta ga"));
    HeldPointer::touch().move_to(&mut scene.t, gamma);
    scene.t.pump_for(Duration::from_millis(50));
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    listener.detach();
    assert!(!armed.get(), "the press selected beta");
    assert_eq!(scene.controller.text(), "one two three");
    assert_eq!(scene.selection(), after_edit);
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// An edit made while a long press holds its word ends the press: lifting
/// after moving neither selects in the new text from the old word nor
/// shows handles.
///
/// Red-check: keep the pressed word across the edit (the move selects
/// from it and the release shows handles).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if self.press.borrow_mut().take().is_some() {
/// +if false {
/// ```
#[test]
pub(crate) fn an_edit_during_a_long_press_ends_it() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let at = scene.along(start_of("alpha be"));
    HeldPointer::touch().press(&mut scene.t, at);
    scene.t.pump_for(Duration::from_millis(1000));
    scene.t.pump();
    assert_eq!(scene.selection(), 6..10, "the press selected beta");
    scene.controller.set_text("one two three");
    let after_edit = scene.selection();
    let gamma = scene.along(start_of("alpha beta ga"));
    HeldPointer::touch().move_to(&mut scene.t, gamma);
    scene.t.pump_for(Duration::from_millis(50));
    HeldPointer::touch().release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.controller.text(), "one two three");
    assert_eq!(scene.selection(), after_edit);
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// Shown handles follow a new line height once the field lays out again:
/// the handle a larger font gives is built for its taller line.
///
/// Red-check: never rebuild the handles after a layout (they keep the old
/// line height).
/// ```diff
/// src/text/editable_text/handles.rs
/// -if handles.shown.get().is_some() && placed {
/// +if false {
/// ```
#[test]
pub(crate) fn shown_handles_follow_a_new_line_height() {
    let mut scene = Scene::over(CaretHandle::NEVER);
    let at = scene.along(start_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let before = scene.marked.line_height();
    scene.rebuild(|field| {
        field
            .caret_handle(CaretHandle::NEVER)
            .text_style(TextStyle::default().with_font_size(32.0))
    });
    scene.settle();
    assert_eq!(scene.handles(), 2);
    let after = scene.marked.line_height();
    assert!(after > before * 1.5, "{before} then {after}");
    scene.t.finish();
}

/// The magnifiers in the frame `laid` last painted, as the rectangle each
/// enlarges, in the app's coordinates: each backdrop filter's bounds,
/// moved by the layers up to the follower that places it, and by where
/// that follower resolves.
pub(crate) fn magnifiers(laid: &LaidOut) -> Vec<flui_foundation::geometry::Rect<f64>> {
    magnified(laid)
        .into_iter()
        .map(|(loupe, _)| loupe)
        .collect()
}

/// The magnifiers in the frame `laid` last painted, as [`magnifiers`] reads
/// them, each with the point in the app's coordinates that its centre shows.
fn magnified(laid: &LaidOut) -> Vec<(flui_foundation::geometry::Rect<f64>, (f64, f64))> {
    use flui_layer::{Layer, resolve_follower_transform};
    use flui_painting::paint::ImageFilter;

    let tree = laid.layer_tree().expect("a painted frame");
    let mut found = Vec::new();
    for (id, node) in tree.iter() {
        let Layer::BackdropFilter(filter) = node.layer() else {
            continue;
        };
        let mut moved = Offset::ZERO;
        let mut up = tree.parent(id);
        let follower = loop {
            let parent = up.expect("a magnifier sits under a follower");
            let layer = tree.layer(parent).expect("a parent layer");
            if matches!(layer, Layer::Follower(_)) {
                break parent;
            }
            moved += layer.local_translation();
            up = tree.parent(parent);
        };
        let placed = resolve_follower_transform(tree, follower).expect("a resolved follower");
        let bounds = filter.bounds();
        let (left, top) = placed.transform_point(bounds.left() + moved.dx, bounds.top() + moved.dy);
        let ImageFilter::Transform { transform, .. } = filter.filter() else {
            panic!(
                "a magnifier enlarges with a transform: {:?}",
                filter.filter()
            );
        };
        // The inverse takes a point of the loupe to the one it shows.
        let [xx, yx, xy, yy, x0, y0] = transform.inverse_coefficients();
        let centre = bounds.center();
        let shown = placed.transform_point(
            xx * centre.x + xy * centre.y + x0 + moved.dx,
            yx * centre.x + yy * centre.y + y0 + moved.dy,
        );
        found.push((
            flui_foundation::geometry::Rect::from_xywh(left, top, bounds.width(), bounds.height()),
            shown,
        ));
    }
    found
}

/// A drag of the caret's handle shows the scope's magnifier over the caret
/// as it moves, its bottom centre a gap above the line at the caret, and
/// takes it away with the drag; a desktop platform shows none by default,
/// and the field's own choice wins over the scope's.
///
/// A plain magnifier that its parent lays out lower than it asks still
/// shows the middle of the line under the finger at its centre.
///
/// Red-check: leave the magnifier out of the handles (none during the drag).
/// ```diff
/// src/text/editable_text/handles.rs
/// -shown.extend(drag_magnifier(&handles, ctx));
/// ```
/// Red-check: keep the magnifier after the drag (one after the release).
/// ```diff
/// src/text/editable_text/handles.rs
/// -self.grip.set(None);
///  self.magnifier_along.set(0.0);
/// ```
/// Red-check: ignore the field's own choice (the scope's look).
/// ```diff
/// src/text/editable_text/view_state.rs
/// -view.magnifier.as_ref(),
/// +None,
/// ```
/// Red-check: focus a plain magnifier for the height it asks for (a squeezed
/// one shows the line 9 below its centre).
/// ```diff
/// src/text/selection_menu/magnifier.rs
/// -look.focused(&info, constraints.constrain(look.size))
/// +look.focused(&info, look.size)
/// ```
#[test]
pub(crate) fn a_handle_drag_shows_the_magnifier_over_the_dragged_end() {
    use flui_foundation::geometry::Size;
    use flui_rendering::constraints::BoxConstraints;
    use flui_widgets::{ConstrainedBox, MagnifierInfo, PlainMagnifier, SelectionMagnifier};

    // What each magnifier showed at its centre in the last drag's last frame.
    let views = RefCell::new(Vec::new());
    let drag_caret = |scene: &mut HarnessScene| {
        let caret = start_of("alpha ");
        scene.tap(scene.along(caret));
        let from = scene.handle_at(caret);
        let to = from + Offset::new(start_of("alpha beta ") - caret, 0.0);
        // The finger rests where it moved for two frames, so the field
        // has published where the caret went before the last one.
        let mut script = TouchScript::new("drag the caret handle").down(1, from);
        for step in 1..=6_u32 {
            let along = f64::from(step) / 6.0;
            script = script
                .wait(Duration::from_millis(16))
                .move_to(1, from + (to - from) * along)
                .frame();
        }
        let drag = script
            .wait(Duration::from_millis(16))
            .frame()
            .wait(Duration::from_millis(16))
            .frame()
            .up(1)
            .build()
            .expect("a valid script");
        let last = drag.steps().len() - 1;
        let mut during = None;
        let controller = scene.controller.clone();
        scene.laid.replay_with(&drag, |laid, index| {
            // The last frame before the release.
            if index + 1 == last {
                during = Some((magnifiers(laid), controller.caret_byte_offset()));
                *views.borrow_mut() = magnified(laid);
            }
        });
        scene.settle();
        (during.expect("the drag ran"), magnifiers(&scene.laid))
    };

    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field.caret_handle(CaretHandle::on_tap())
        });
    let ((shown, caret), after) = drag_caret(&mut scene);
    assert_eq!(shown.len(), 1, "one magnifier during the drag: {shown:?}");
    let field = scene.laid.absolute_offset(scene.editable());
    let loupe = shown[0];
    assert_eq!((loupe.width(), loupe.height()), (78.0, 38.0));
    let caret_x = field.dx + start_of(&WORDS[..caret]);
    assert!(
        (loupe.center().x - caret_x).abs() < 0.5,
        "centred on the caret at {caret_x}: {loupe:?}"
    );
    assert!(
        (loupe.bottom() - (field.dy - MagnifierInfo::GAP)).abs() < 0.5,
        "a gap above the line at {}: {loupe:?}",
        field.dy
    );
    assert!(after.is_empty(), "the release takes it: {after:?}");

    let mut scene = HarnessScene::over(CaretHandle::on_tap());
    let ((shown, _), _) = drag_caret(&mut scene);
    assert_eq!(
        PlainMagnifier::for_platform(TargetPlatform::Unknown),
        None,
        "the tree follows no platform, so it takes the neutral conventions"
    );
    assert!(shown.is_empty(), "a desktop shows none: {shown:?}");

    // The field's own choice wins over the scope's.
    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field
                .caret_handle(CaretHandle::on_tap())
                .magnifier(PlainMagnifier::capsule())
        });
    let ((shown, _), _) = drag_caret(&mut scene);
    let sizes = shown
        .iter()
        .map(|loupe| (loupe.width(), loupe.height()))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [(80.0, 48.0)], "the field's own look");
    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field.caret_handle(CaretHandle::on_tap()).no_magnifier()
        });
    let ((shown, _), _) = drag_caret(&mut scene);
    assert!(shown.is_empty(), "the field turned it off: {shown:?}");

    // A parent that lays a plain magnifier out lower than it asks.
    struct Squeezed;
    impl SelectionMagnifier for Squeezed {
        fn build(&self, info: &MagnifierInfo, ctx: &dyn BuildContext) -> BoxedView {
            ConstrainedBox::new(BoxConstraints::tight(Size::new(78.0, 20.0)))
                .child(PlainMagnifier::rounded().build(info, ctx))
                .boxed()
        }
    }
    let mut scene = HarnessScene::build(Some(|c| c.magnifier(Squeezed)), |field| {
        field.caret_handle(CaretHandle::on_tap())
    });
    drag_caret(&mut scene);
    let views = views.borrow().clone();
    let [(loupe, (_, shows))] = views[..] else {
        panic!("one magnifier during the drag: {views:?}");
    };
    let field = scene.laid.absolute_offset(scene.editable());
    let middle = field.dy + scene.marked.line_height() / 2.0;
    assert_eq!(loupe.height(), 20.0, "laid out at the height it is given");
    assert!(
        (shows - middle).abs() < 0.5,
        "its centre shows the middle of the line at {middle}, not {shows}: {loupe:?}"
    );
}

/// While a drag of the caret's handle steps the caret over characters, each
/// step plays one selection click, and the magnifier follows the finger
/// between characters: a finger resting a third of a letter past the caret
/// has the magnifier centred under it, not on the caret.
///
/// Red-check: play no click on a step (none heard).
/// ```diff
/// src/text/editable_text/handles.rs
/// -failure.contain(|| play_step(haptics.as_ref()));
/// ```
/// Red-check: keep the magnifier on the caret (centred a third of a letter
/// short).
/// ```diff
/// src/text/editable_text/handles.rs
/// -let along = held.dx - end.dx;
/// +let along = 0.0;
/// ```
#[test]
pub(crate) fn a_handle_drag_s_magnifier_follows_the_finger_and_each_step_clicks() {
    use flui_platform::HapticFeedback;
    use flui_widgets::PlainMagnifier;

    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field.caret_handle(CaretHandle::on_tap())
        });
    let caret = start_of("alpha ");
    scene.tap(scene.along(caret));
    let from = scene.handle_at(caret);
    let letter = start_of("alpha beta") - start_of("alpha bet");
    // Three letters, one a step, then a third of the next.
    let stops = [
        start_of("alpha b"),
        start_of("alpha be"),
        start_of("alpha bet"),
        start_of("alpha bet") + letter / 3.0,
    ];
    // The finger first goes down past the drag slop, which the line's
    // letters keep: a step of one letter alone would not start the drag.
    let below = from + Offset::new(0.0, 30.0);
    let mut script = TouchScript::new("step the caret handle")
        .down(1, from)
        .wait(Duration::from_millis(16))
        .move_to(1, below)
        .frame();
    for stop in stops {
        script = script
            .wait(Duration::from_millis(16))
            .move_to(1, below + Offset::new(stop - caret, 0.0))
            .frame();
    }
    let drag = script
        .wait(Duration::from_millis(16))
        .frame()
        .wait(Duration::from_millis(16))
        .frame()
        .up(1)
        .build()
        .expect("a valid script");
    let last = drag.steps().len() - 1;
    let mut during = None;
    let controller = scene.controller.clone();
    scene.laid.replay_with(&drag, |laid, index| {
        if index + 1 == last {
            during = Some((magnifiers(laid), controller.caret_byte_offset()));
        }
    });
    scene.settle();
    let (shown, at) = during.expect("the drag ran");
    assert_eq!(at, "alpha bet".len(), "the caret stopped on a letter");
    let clicks = scene
        .laid
        .window()
        .haptic_actuator()
        .feedback()
        .iter()
        .filter(|kind| **kind == HapticFeedback::SelectionClick)
        .count();
    assert_eq!(clicks, 3, "one click a step over a letter");
    assert_eq!(shown.len(), 1, "one magnifier during the drag: {shown:?}");
    let field = scene.laid.absolute_offset(scene.editable());
    let finger_x = field.dx + stops[3];
    assert!(
        (shown[0].center().x - finger_x).abs() < 0.5,
        "centred under the finger at {finger_x}, the caret at {}: {:?}",
        field.dx + stops[2],
        shown[0]
    );
}

/// Under [`LongPressSelection::Caret`], a long press places the caret under
/// the finger, and the touch moves it between characters with the
/// magnifier over it, following the finger; letting go takes the magnifier
/// away and leaves the caret where the touch did, which assistive
/// technology reads too. Under [`LongPressSelection::Word`], the magnifier
/// shows over the end the touch extends, and the handles show once it
/// lifts.
///
/// Red-check: select the word whatever the choice (a selection under
/// `Caret`).
/// ```diff
/// src/text/editable_text/handles.rs
/// -let (press, side) = match self.press_selects.get() {
/// +let (press, side) = match LongPressSelection::Word {
/// ```
/// Red-check: show no magnifier while the touch is down (none during).
/// ```diff
/// src/text/editable_text/handles.rs
/// -failure.contain(|| self.magnify_press(side, global));
/// ```
#[test]
pub(crate) fn a_long_press_moves_the_caret_or_extends_the_word_under_the_magnifier() {
    use flui_widgets::{LongPressSelection, PlainMagnifier};

    // Presses at `at`, waits out the long press, moves through `stops`
    // and rests; the magnifiers and the selection the frame before the
    // release, then the magnifiers after it.
    let press = |scene: &mut HarnessScene, at: f64, stops: &[f64]| {
        let mut script = TouchScript::new("long press and move")
            .down(1, scene.along(at))
            .wait(Duration::from_millis(800))
            .frame();
        for &stop in stops {
            script = script
                .wait(Duration::from_millis(16))
                .move_to(1, scene.along(stop))
                .frame();
        }
        let gesture = script
            .wait(Duration::from_millis(16))
            .frame()
            .wait(Duration::from_millis(16))
            .frame()
            .up(1)
            .build()
            .expect("a valid script");
        let last = gesture.steps().len() - 1;
        let mut during = None;
        let controller = scene.controller.clone();
        scene.laid.replay_with(&gesture, |laid, index| {
            if index + 1 == last {
                let kinds = laid.layer_kinds();
                let leaders = kinds.iter().filter(|kind| **kind == "Leader").count();
                during = Some((magnifiers(laid), controller.selection(), leaders));
            }
        });
        scene.settle();
        (during.expect("the press ran"), magnifiers(&scene.laid))
    };
    let letter = start_of("alpha beta") - start_of("alpha bet");

    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field
                .caret_handle(CaretHandle::NEVER)
                .long_press(LongPressSelection::Caret)
        });
    scene.laid.enable_semantics();
    let stops = [
        start_of("alpha be"),
        start_of("alpha bet"),
        start_of("alpha bet") + letter / 3.0,
    ];
    let ((shown, selection, leaders), after) = press(&mut scene, start_of("alpha b"), &stops);
    let caret = "alpha bet".len();
    assert_eq!(selection, caret..caret, "a caret moved with the touch");
    assert_eq!(leaders, 1, "the field publishes its caret, not two ends");
    assert_eq!(shown.len(), 1, "one magnifier during the press: {shown:?}");
    let field = scene.laid.absolute_offset(scene.editable());
    let finger_x = field.dx + stops[2];
    assert!(
        (shown[0].center().x - finger_x).abs() < 0.5,
        "centred under the finger at {finger_x}: {:?}",
        shown[0]
    );
    assert!(after.is_empty(), "the release takes it: {after:?}");
    assert_eq!(scene.selection(), caret..caret);
    let tree = accesskit_consumer::Tree::new(
        scene
            .laid
            .a11y_tree()
            .expect("semantics enabled")
            .raw()
            .clone(),
        true,
    );
    let state = tree.state();
    let mut pending = vec![state.root()];
    let mut focus = None;
    while let Some(node) = pending.pop() {
        if let Some(at) = node.text_selection_focus() {
            focus.get_or_insert(at.to_global_usv_index());
        }
        pending.extend(node.children());
    }
    assert_eq!(
        focus.expect("the field publishes its caret"),
        caret,
        "assistive technology agrees"
    );

    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field
                .caret_handle(CaretHandle::NEVER)
                .long_press(LongPressSelection::Word)
        });
    let ((shown, selection, leaders), after) = press(
        &mut scene,
        width_of("alpha be"),
        &[start_of("alpha beta ga")],
    );
    assert_eq!(selection, 6..16, "the word extended to the next");
    assert_eq!(leaders, 2, "both ends of the word");
    assert_eq!(shown.len(), 1, "one magnifier during the press: {shown:?}");
    let finger_x = field.dx + start_of("alpha beta ga");
    assert!(
        (shown[0].center().x - finger_x).abs() < 0.5,
        "centred under the finger at {finger_x}: {:?}",
        shown[0]
    );
    assert!(after.is_empty(), "the release takes it: {after:?}");
    assert_eq!(scene.handles(), 2, "the handles show once it lifts");

    // The scope's choice reaches a field that makes none.
    let mut scene = HarnessScene::build(
        Some(|c| {
            c.magnifier(PlainMagnifier::rounded())
                .long_press(LongPressSelection::Caret)
        }),
        |field| field.caret_handle(CaretHandle::NEVER),
    );
    let ((_, selection, _), _) = press(&mut scene, start_of("alpha b"), &[start_of("alpha be")]);
    assert_eq!(selection, 8..8, "the scope's caret press");

    // The focus leaving mid-press takes the magnifier with the press.
    let mut scene =
        HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
            field
                .caret_handle(CaretHandle::NEVER)
                .long_press(LongPressSelection::Caret)
        });
    let gesture = TouchScript::new("press while the focus leaves")
        .down(1, scene.along(start_of("alpha b")))
        .wait(Duration::from_millis(800))
        .frame()
        .wait(Duration::from_millis(16))
        .frame()
        .wait(Duration::from_millis(16))
        .frame()
        .up(1)
        .build()
        .expect("a valid script");
    let (elsewhere, mut magnified, mut left) = (Rc::clone(&scene.elsewhere), false, Vec::new());
    scene.laid.replay_with(&gesture, |laid, step| match step {
        2 => {
            magnified = magnifiers(laid).len() == 1;
            let _ = elsewhere.request_focus();
        }
        4 => left = magnifiers(laid),
        _ => {}
    });
    scene.settle();
    assert!(magnified, "the press showed the magnifier");
    assert!(left.is_empty(), "the focus took it: {left:?}");
    assert_eq!(scene.handles(), 0);
    assert_eq!(
        (
            LongPressSelection::for_platform(TargetPlatform::iOS),
            LongPressSelection::for_platform(TargetPlatform::Android),
        ),
        (LongPressSelection::Caret, LongPressSelection::Word),
        "iOS moves the caret, Android selects the word"
    );
}

/// A field's handles and its magnifier are built for the direction the field
/// lays its line out in, read at the field: a right-to-left field in a
/// left-to-right app, whose overlay they are built in, gives its handle and
/// magnifier builders right-to-left, and a shown handle is built again when
/// the field's direction flips, with no toolbar up and the same look.
///
/// Red-check: build the handles for left-to-right, the overlay's direction.
/// ```diff
/// src/text/editable_text/handles.rs
/// -direction: handles.handle_direction(side),
/// +direction: TextDirection::Ltr,
/// ```
/// Red-check: build the magnifier for the overlay's direction.
/// ```diff
/// src/text/editable_text/handles.rs
/// -let info = MagnifierInfo::new(side, handles.menu.direction(), line_height);
/// +let info = MagnifierInfo::new(side, TextDirection::Ltr, line_height);
/// ```
/// Red-check: leave a shown handle alone on a flip.
/// ```diff
/// src/text/editable_text/handles.rs
/// -if self.menu.direction() != direction {
/// +if false {
/// ```
#[test]
pub(crate) fn a_fields_handles_take_the_fields_direction_not_the_overlays() {
    use flui_foundation::TextDirection;
    use flui_widgets::{Directionality, LongPressSelection, MagnifierInfo, SelectionMagnifier};

    /// Magnifiers that note each one they build.
    #[derive(Clone, Default)]
    struct Noted(Rc<RefCell<Vec<MagnifierInfo>>>);
    impl SelectionMagnifier for Noted {
        fn build(&self, info: &MagnifierInfo, _ctx: &dyn BuildContext) -> BoxedView {
            self.0.borrow_mut().push(*info);
            SizedBox::new(10.0, 10.0).boxed()
        }
    }

    let (marked, noted) = (Marked::default(), Noted::default());
    let controller = TextEditingController::with_text(WORDS);
    let focus = FocusNode::with_debug_label("field");
    let app = |direction: TextDirection| {
        let field = EditableText::new(controller.clone(), Rc::clone(&focus))
            .text_style(style())
            .handles(marked.clone())
            .caret_handle(CaretHandle::on_tap())
            .long_press(LongPressSelection::Caret)
            .no_menu();
        // Preserved below the `Directionality`, so a flip reaches the field
        // through its dependency alone, with the look it had.
        let field = crate::media_query_fields::StaticChild {
            inner: Semantics::new().label("Field").child(field).boxed(),
        };
        let page =
            Column::new((SizedBox::new(400.0, 40.0).child(Directionality::new(direction, field)),))
                .boxed();
        WidgetsApp::new(
            DefaultSelectionControls::new(page)
                .magnifier(noted.clone())
                .boxed(),
        )
    };
    let last_handle_direction = || {
        marked
            .0
            .borrow()
            .last()
            .expect("a tap on the field shows its caret handle")
            .direction
    };
    let mut t = Tester::mount_in(app(TextDirection::Rtl), window());
    let line = t
        .frame()
        .only::<RenderEditable>()
        .expect("the page forms one field")
        .rect()
        .expect("the field is laid out and placed");
    let at = |x: f64| LogicalPoint::new(line.left() + x, line.top() + line.height() / 2.0);
    let (middle, beside) = (at(200.0), at(190.0));
    t.perform(&tap_at(middle));
    for _ in 0..4 {
        t.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        marked.sides().last(),
        Some(&HandleSide::Collapsed),
        "a tap shows the caret handle"
    );
    assert_eq!(last_handle_direction(), TextDirection::Rtl, "the handle");

    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        t.replace_root(app(direction));
        assert_eq!(
            last_handle_direction(),
            direction,
            "the shown handle is built again for a flip to {direction:?}"
        );
    }

    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(middle)
                    .down()
                    .hold(Duration::from_millis(800))
                    .move_to(beside, Duration::from_millis(16))
                    .hold(Duration::from_millis(32))
                    .up(),
            )
            .build(),
    );
    let magnifier = *noted
        .0
        .borrow()
        .last()
        .expect("a long press on the field shows its magnifier");
    assert_eq!(
        magnifier.text_direction,
        TextDirection::Rtl,
        "the magnifier"
    );
    t.finish();
}

/// A selection's handles in a field are built for the direction of the run
/// each end sits in, read from the field's layout, not for the field's own:
/// a word read against the field's line gives both its ends its direction.
///
/// Red-check: build a selection's handles for the field's direction (the
/// right-to-left word in a left-to-right field gives left-to-right handles).
/// ```diff
/// src/text/editable_text/handles.rs
/// -HandleSide::Start | HandleSide::End => self.end_run_direction(side),
/// +HandleSide::Start | HandleSide::End => None,
/// ```
#[test]
pub(crate) fn a_selections_handles_take_the_direction_of_the_run_at_each_end() {
    use flui_foundation::TextDirection::{self, Ltr, Rtl};
    use flui_painting::typography::TextPosition;
    use flui_widgets::Directionality;

    /// The caret in the middle of the field's second word, in the field's
    /// own coordinates.
    fn inside_the_middle_word(editable: &RenderEditable) -> Option<Rect<f64>> {
        let text = editable.plain_text();
        let start = text.find(' ')? + 1;
        let end = start + text[start..].find(' ')?;
        let middle = text.floor_char_boundary(usize::midpoint(start, end));
        editable.caret_rect_at(TextPosition::downstream(middle))
    }

    // The field's direction, its text and the direction its middle word
    // reads in.
    for (direction, text, word) in [
        (Ltr, "alpha שלום alpha", Rtl),
        (Rtl, "שלום alpha שלום", Ltr),
    ] {
        let marked = Marked::default();
        let field = EditableText::new(
            TextEditingController::with_text(text),
            FocusNode::with_debug_label("field"),
        )
        .text_style(style())
        .handles(marked.clone())
        .no_menu();
        let field = Semantics::new().label("Field").child(field);
        let page = Column::new((SizedBox::new(400.0, 40.0).child(field),));
        let app = WidgetsApp::new(Directionality::new(direction, page));
        let mut t = Tester::mount_in(app, window());
        let fields = t
            .frame()
            .read_all::<RenderEditable, _>(inside_the_middle_word);
        let [(geometry, Some(caret))] = fields.as_slice() else {
            panic!("{text:?}: one field lays out its middle word, saw {fields:?}");
        };
        let (x, y) = geometry
            .to_window
            .expect("the field is placed")
            .transform_point(caret.center().x, caret.center().y);
        t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(LogicalPoint::new(x, y))
                        .down()
                        .hold(Duration::from_millis(800))
                        .up(),
                )
                .build(),
        );
        for _ in 0..4 {
            t.pump_for(Duration::from_millis(16));
        }
        let built = marked.0.borrow().clone();
        let last: Vec<(HandleSide, TextDirection)> = built
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(|info| (info.side, info.direction))
            .collect();
        assert_eq!(
            last,
            [(HandleSide::Start, word), (HandleSide::End, word)],
            "{text:?} in a {direction:?} field"
        );
        t.finish();
    }
}

/// A handle dragged from a word of one direction into a word of the other
/// is built for its new run once the drag ends, while the other end keeps
/// its own: the build a drag's move asks for can run before the field takes
/// that move, and the line keeps its height, so only the end's new run has
/// the handles built again after the frame.
///
/// Red-check: rebuild shown handles after a relayout only for a new line
/// height or a toolbar (the end's handle keeps left-to-right).
/// ```diff
/// src/text/editable_text/handles.rs
/// -let rebuilt = built.replace(now) != now;
/// +let rebuilt = built.replace(now).0 != now.0;
/// ```
#[test]
pub(crate) fn a_dragged_handle_takes_the_direction_of_the_run_it_moves_into() {
    use flui_foundation::TextDirection::{Ltr, Rtl};
    use flui_painting::typography::TextPosition;

    /// The caret after "alpha", where the end of the word selected under
    /// it sits, in the field's own coordinates.
    fn after_the_first_word(editable: &RenderEditable) -> Option<Rect<f64>> {
        editable.caret_rect_at(TextPosition::upstream("alpha".len()))
    }

    /// The caret in the middle of the Hebrew word.
    fn inside_the_second_word(editable: &RenderEditable) -> Option<Rect<f64>> {
        editable.caret_rect_at(TextPosition::downstream("alpha של".len()))
    }

    /// Where `caret` of the one field is, in the window: its centre, and
    /// the middle of a handle hanging from its bottom.
    fn located(t: &mut Tester, caret: fn(&RenderEditable) -> Option<Rect<f64>>) -> (f64, f64) {
        let fields = t.frame().read_all::<RenderEditable, _>(caret);
        let [(geometry, Some(caret))] = fields.as_slice() else {
            panic!("one field lays out the caret, saw {fields:?}");
        };
        let to_window = geometry.to_window.expect("the field is placed");
        let (x, _) = to_window.transform_point(caret.center().x, caret.center().y);
        let (_, bottom) = to_window.transform_point(caret.left(), caret.bottom());
        (x, bottom + Scene::HANDLE / 2.0)
    }

    let marked = Marked::default();
    let field = EditableText::new(
        TextEditingController::with_text("alpha שלום"),
        FocusNode::with_debug_label("field"),
    )
    .text_style(style())
    .handles(marked.clone())
    .no_menu();
    let field = Semantics::new().label("Field").child(field);
    let mut t = Tester::mount_in(
        WidgetsApp::new(Column::new((SizedBox::new(400.0, 40.0).child(field),))),
        window(),
    );
    let settle = |t: &mut Tester| {
        for _ in 0..4 {
            t.pump_for(Duration::from_millis(16));
        }
    };
    let (end_x, handle_y) = located(&mut t, after_the_first_word);
    let word = LogicalPoint::new(end_x - 10.0, handle_y - Scene::HANDLE);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(word)
                    .down()
                    .hold(Duration::from_millis(800))
                    .up(),
            )
            .build(),
    );
    settle(&mut t);
    let last = |marked: &Marked| -> Vec<(HandleSide, flui_foundation::TextDirection)> {
        let built = marked.0.borrow();
        built[built.len() - 2..]
            .iter()
            .map(|info| (info.side, info.direction))
            .collect()
    };
    assert_eq!(
        last(&marked),
        [(HandleSide::Start, Ltr), (HandleSide::End, Ltr)],
        "a Latin word's ends"
    );

    let (into_x, _) = located(&mut t, inside_the_second_word);
    let from = LogicalPoint::new(end_x, handle_y);
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(from)
                    .down()
                    .move_to(
                        LogicalPoint::new(into_x, handle_y),
                        Duration::from_millis(192),
                    )
                    .up(),
            )
            .build(),
    );
    settle(&mut t);
    assert_eq!(
        last(&marked),
        [(HandleSide::Start, Ltr), (HandleSide::End, Rtl)],
        "the end dragged into the Hebrew word"
    );
    t.finish();
}

/// While a finger drags on from a double tap the magnifier shows over the end it moves, with
/// the handles away; the release, or a contact taken away, takes the magnifier and shows the
/// handles for what is selected. An edit from the application ends the drag.
///
/// Red-check: leave the magnifier when the finger lifts.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if held_at.is_none() {
/// +if held_at.is_some() {
/// ```
/// Red-check: leave it when the contact is taken away.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if matches!(drag.motion, ContactMotion::DragsWord { held_at: None, .. }) {
/// +if matches!(drag.motion, ContactMotion::Scrolls { .. }) {
/// ```
#[test]
pub(crate) fn a_double_taps_drag_shows_the_magnifier_and_then_the_handles() {
    use flui_widgets::PlainMagnifier;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        Lift,
        Cancel,
        EditThenLift,
    }
    for end in [End::Lift, End::Cancel, End::EditThenLift] {
        let mut scene =
            HarnessScene::build(Some(|c| c.magnifier(PlainMagnifier::rounded())), |field| {
                field.caret_handle(CaretHandle::on_tap())
            });
        // On the letters: the handle the first tap shows is under them.
        let up = Offset::new(0.0, -12.0);
        let from = scene.along(start_of("alpha b")) + up;
        let to = scene.along(start_of("alpha beta g")) + up;
        let script = TouchScript::new("double tap and drag")
            .down(1, from)
            .wait(Duration::from_millis(16))
            .up(1)
            .wait(Duration::from_millis(60))
            .down(1, from)
            .frame()
            .wait(Duration::from_millis(16))
            .move_to(1, to)
            .frame()
            .wait(Duration::from_millis(16))
            .frame();
        let script = match end {
            End::Cancel => script.cancel(1),
            End::Lift | End::EditThenLift => script.up(1),
        }
        .build()
        .expect("a valid script");
        let last = script.steps().len() - 1;
        let edited = last - 2;
        let mut after_edit = None;
        let mut during = None;
        let controller = scene.controller.clone();
        scene.laid.replay_with(&script, |laid, index| {
            if index == edited {
                during = Some((magnifiers(laid).len(), controller.selection()));
                if end == End::EditThenLift {
                    controller.set_text("new");
                }
            } else if index + 1 == last {
                after_edit = Some(magnifiers(laid).len());
            }
        });
        scene.settle();
        let two_words = "alpha ".len()..WORDS.len();
        assert_eq!(during, Some((1, two_words.clone())), "{end:?}");
        let left = usize::from(end != End::EditThenLift);
        assert_eq!(after_edit, Some(left), "{end:?}: the finger is still down");
        assert!(magnifiers(&scene.laid).is_empty(), "{end:?}");
        if end == End::EditThenLift {
            assert!(scene.handles() == 0, "nothing is selected");
        } else {
            assert_eq!(scene.selection(), two_words, "{end:?}");
            assert_eq!(scene.handles(), 2, "{end:?}");
        }
    }
}
