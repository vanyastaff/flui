//! `SelectionArea` by touch: a long press selects a word and shows a handle
//! under each end, dragging a handle moves its end, and a tap, Esc or a mouse
//! selection hides them. The handles live in the app's overlay and follow
//! their ends through layer links, so every touch below lands where the
//! handle is painted.
//!
//! The tests run on the scenario tester, except nine that stay on the widget
//! harness (`HarnessScene`), each for a read or a verb the tester does not give;
//! what is missing is listed under ADR-0400 in `docs/gaps.md`:
//!
//! - the five that fail a frame request or the primary selection's release, or
//!   take a panic of the application through a touch
//!   (`a_panicking_listener_still_shows_the_handles`,
//!   `a_failing_wake_while_the_handles_follow_still_commits`,
//!   `a_failing_primary_release_still_takes_the_handles_away`,
//!   `a_failing_wake_as_the_handles_appear_still_shows_them`,
//!   `failing_wakes_as_the_focus_leaves_are_reported_not_raised`) install a hook on
//!   the build owner or the primary selection, which a `TestWindow` does not give,
//!   and take the panic a step raises;
//! - the three that release a touch at a point no move reported
//!   (`a_handle_released_past_its_last_move_ends_there`,
//!   `an_end_inside_a_new_cluster_sits_where_the_highlight_ends`,
//!   `a_long_press_extends_by_words_as_the_touch_moves`: a release carries no position
//!   of its own, so a move before it is an event the harness's release does not send)
//!   and the second also reads where the leaders stand (`Frame::layers` names the
//!   kinds only), the third the paragraph's inspected `leaders`
//!   field;
//! - `shown_handles_follow_a_relayout_without_a_build` reads whether the scheduler has
//!   a frame requested after a steady layout, which `Settled` does not read.

use flui_view::LifecycleContext;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point};
use flui_interaction::events::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_objects::RenderFollowerLayer;
use flui_painting::typography::TextStyle;
use flui_platform::EventTime;
use flui_platform::TargetPlatform;
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
    PointerPosition, PointerPress, PointerRelease, PointerSample, PointerSource,
};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_rendering::layout::Mounted;
use flui_semantics::{DocumentPosition, DocumentSelection};
use flui_testing::replay::PointerScript;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer, tap_at};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::{BoxedView, BuildContext, GlobalKey, ViewExt};
use flui_widgets::{
    Column, DefaultSelectionControls, DefaultTextStyle, Directionality, Focus, HandleInfo,
    HandleSide, SelectionArea, SelectionChangeCause, SelectionController, SelectionHandles,
    SelectionInput, SizedBox, Text, WidgetsApp,
};

use crate::common::paragraphs::{Shown, paragraphs};
use crate::common::{LaidOut, lay_out_on, tight};
use crate::selection_area_input::Moving;
use flui_testing::scenario::HeldPointer;

const WORDS: &str = "alpha beta gamma";

/// The side of the square handles, as wide as the default dots.
const HANDLE: f64 = 22.0;

/// What `on_selection_changed` heard, in order.
type Heard = Rc<RefCell<Vec<Option<String>>>>;

/// Handles that note each one they build, as a square.
#[derive(Clone, Default)]
struct Marked(Rc<RefCell<Vec<HandleInfo>>>);

impl SelectionHandles for Marked {
    fn build(&self, info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        self.0.borrow_mut().push(*info);
        SizedBox::new(HANDLE, HANDLE).boxed()
    }
}

/// A 400 by 300 window that follows Linux's conventions.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 300).platform(TargetPlatform::Linux))
}

/// An area over [`WORDS`] with no menu, its handles built by `handles`, that
/// records what it heard into `heard`.
fn area(heard: &Heard, handles: Option<Marked>) -> SelectionArea {
    let recorded = Rc::clone(heard);
    let area =
        menuless(Column::new((Text::new(WORDS),))).on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
        });
    match handles {
        Some(handles) => area.handles(handles),
        None => area,
    }
}

struct Scene {
    t: Tester,
    heard: Heard,
}

impl Scene {
    /// An area over [`WORDS`] in an app with an overlay, its handles
    /// built by `handles`.
    fn over(handles: Option<Marked>) -> Self {
        let heard: Heard = Rc::default();
        let app = WidgetsApp::new(area(&heard, handles));
        Self::mounted(app, heard)
    }

    fn mounted(app: WidgetsApp, heard: Heard) -> Self {
        Self {
            t: Tester::mount_in(app, window()),
            heard,
        }
    }

    /// The text's paragraph, the first of the window.
    fn paragraph(&mut self) -> Shown {
        paragraphs(&mut self.t).remove(0)
    }

    /// The point `width` along the text's line, at the line's middle.
    fn along(&mut self, width: f64) -> LogicalPoint {
        self.paragraph().along(width)
    }

    /// The middle of the handle under the end `width` along the line: its
    /// top centre is at the bottom of the line.
    fn handle_at(&mut self, width: f64) -> LogicalPoint {
        let paragraph = self.paragraph();
        LogicalPoint::new(
            paragraph.rect.left() + width,
            paragraph.rect.top() + paragraph.rect.height() + HANDLE / 2.0,
        )
    }

    /// The handles in the overlay.
    fn handles(&mut self) -> usize {
        self.t
            .frame()
            .render_all::<Mounted<RenderFollowerLayer>>()
            .len()
    }

    /// The leader layers the paragraph pushes at its selection's ends.
    fn leaders(&mut self) -> usize {
        self.t
            .frame()
            .layers()
            .kinds()
            .filter(|kind| *kind == "Leader")
            .count()
    }

    fn selected(&self) -> Option<String> {
        self.heard.borrow().last().cloned().flatten()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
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

    fn tap(&mut self, at: LogicalPoint) {
        self.t.perform(&tap_at(at));
        self.settle();
    }

    fn escape(&mut self) {
        self.t.press_keys(&["Escape"]);
        self.settle();
    }

    /// A primary mouse click at `at` with Shift held. The mouse is the
    /// [`HeldPointer`] one: a pointer source keeps its kind, and the touch
    /// gestures above used `gesture-pointer-0`.
    fn shift_click(&mut self, at: LogicalPoint) {
        self.t
            .perform(&Gesture::new().keys(Keys::new().down("Shift")).build());
        let mouse = HeldPointer::mouse();
        mouse.press(&mut self.t, at);
        mouse.release(&mut self.t);
        self.t
            .perform(&Gesture::new().keys(Keys::new().up("Shift")).build());
        self.settle();
    }
}

/// `at` moved by `dx` along the line and `dy` down.
fn shifted(at: LogicalPoint, dx: f64, dy: f64) -> LogicalPoint {
    LogicalPoint::new(at.x + dx, at.y + dy)
}

/// The laid-out width of `words` in the default style, the x of the caret
/// after them in [`WORDS`].
fn width_of(words: &str) -> f64 {
    let mut measured =
        Tester::mount_in(WidgetsApp::new(Column::new((Text::new(words),))), window());
    let width = paragraphs(&mut measured)[0].rect.width();
    measured.finish();
    width
}

/// A touch long press selects the word under it and shows a handle under
/// each end, built for its side, for the direction of its run and its line's
/// height; the paragraph publishes both ends.
///
/// Red-check: never show the handles after a long press (no handle is in the
/// overlay).
/// ```diff
/// src/text/selection_area/input.rs
/// -            *self.pointer.drag.borrow_mut() = Some(held);
/// -            self.show_handles(&mut failure);
/// +            *self.pointer.drag.borrow_mut() = Some(held);
/// ```
#[test]
pub(crate) fn a_long_press_selects_a_word_and_shows_a_handle_under_each_end() {
    let marked = Marked::default();
    let mut scene = Scene::over(Some(marked.clone()));
    assert_eq!(scene.leaders(), 0, "no end is published before a selection");
    let beta = width_of("alpha be");
    let at = scene.along(beta);
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 2);
    let built = marked.0.borrow().clone();
    let last = &built[built.len() - 2..];
    assert_eq!(
        last.iter().map(|info| info.side).collect::<Vec<_>>(),
        [HandleSide::Start, HandleSide::End]
    );
    let line = scene.paragraph().rect.height();
    for info in last {
        assert_eq!(info.direction, TextDirection::Ltr);
        assert!((info.line_height - line).abs() < 0.5, "{info:?} on {line}");
    }
    assert_eq!(scene.leaders(), 2, "the paragraph reports its handles");
    scene.t.finish();
}

/// A text that leaves its area with the handles shown takes neither end
/// along: the handles are gone, and its paragraph publishes no end.
///
/// Red-check: leave the paragraph's handles set as the text leaves (its two
/// leaders stay in the frame).
/// ```diff
/// src/text/text.rs
/// -                | paragraph.set_selection(None)
/// -                | paragraph.set_leaders(&anchored.collect::<SmallVec<[TextLeader; 2]>>());
/// +                | paragraph.set_selection(None);
/// ```
#[test]
pub(crate) fn a_text_that_leaves_its_area_publishes_no_end() {
    let heard = Heard::default();
    let key = GlobalKey::new();
    let page = |inside: bool| {
        let moving = |here: bool| {
            if here {
                Moving { key: key.clone() }.boxed()
            } else {
                SizedBox::shrink().boxed()
            }
        };
        WidgetsApp::new(Column::new((
            menuless(Column::new((moving(inside), Text::new(WORDS)))),
            moving(!inside),
        )))
    };
    let mut scene = Scene::mounted(page(true), heard);
    let at = scene.along(5.0);
    scene.long_press(at);
    assert_eq!((scene.handles(), scene.leaders()), (2, 2));

    scene.t.replace_root(page(false));
    scene.settle();

    assert_eq!((scene.handles(), scene.leaders()), (0, 0));
    scene.t.finish();
}

/// New words that leave nothing selected of the last text hand its handle to the text before it,
/// and words that end the selection in it again take the handle back.
///
/// Red-check: give the parts anew for the words of a text with widgets alone.
/// ```diff
/// src/text/selection_area/membership.rs
/// -        if is_other && (hosts || hosted_before || is_covered) {
/// +        if is_other && (hosts || hosted_before) {
/// ```
/// Red-check: end the selection at the byte inside the new character.
/// ```diff
/// src/text/selection_area/order.rs
/// -            let edge = |byte| text_boundaries::grapheme_floor(&text.text, byte);
/// +            let edge = |byte| byte;
/// ```
#[test]
pub(crate) fn a_handle_goes_to_the_text_the_selection_ends_in_after_new_words() {
    let page = |last: &'static str| {
        let texts = Column::new((Text::new(WORDS), Text::new(last)));
        WidgetsApp::new(menuless(texts))
    };
    let mut scene = Scene::mounted(page("ab"), Heard::default());
    let gamma = scene.along(width_of("alpha beta ga"));
    scene.long_press(gamma);
    let last = paragraphs(&mut scene.t).remove(1);
    let end = scene.handle_at(width_of(WORDS));
    // The handle holds its end by the middle of the line above it.
    let grip = end.y - scene.along(0.0).y;
    let to = last.along(width_of("a"));
    scene.touch_drag(end, shifted(to, 0.0, grip));
    assert_eq!(paragraphs(&mut scene.t)[1].selection, Some(0..1));
    assert_eq!((scene.handles(), scene.leaders()), (2, 2));

    scene.t.replace_root(page("éb"));
    scene.settle();

    assert_eq!(paragraphs(&mut scene.t)[1].selection, None);
    assert_eq!((scene.handles(), scene.leaders()), (2, 2));

    scene.t.replace_root(page("ab"));
    scene.settle();
    assert_eq!(paragraphs(&mut scene.t)[1].selection, Some(0..1));
    // Past the end of the line, so the touch goes further than a tap may.
    let whole = shifted(to, 80.0, grip);
    scene.touch_drag(shifted(to, 0.0, grip), whole);
    assert_eq!(paragraphs(&mut scene.t)[1].selection, Some(0..2));
    scene.t.finish();
}

/// Dragging a handle moves its end and leaves the other; an end never
/// passes the other.
///
/// Red-check: leave the handle's box deferring to its child (the square paints
/// nothing that takes a touch, so the drag reaches nothing).
/// ```diff
/// src/text/selection_area/handles.rs
/// -        .behavior(HitTestBehavior::Opaque)
/// ```
#[test]
pub(crate) fn dragging_a_handle_moves_its_end() {
    let mut scene = Scene::over(Some(Marked::default()));
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let end = width_of("alpha beta");
    let past = width_of(WORDS) + 10.0;
    let from = scene.handle_at(end);
    scene.touch_drag(from, shifted(from, past - end, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));

    let start = width_of("alpha ");
    let from = scene.handle_at(start);
    scene.touch_drag(from, shifted(from, -(start + 10.0), 0.0));
    assert_eq!(scene.selected().as_deref(), Some(WORDS));

    // The start dragged past the end stops short of it.
    let from = scene.handle_at(0.0);
    scene.touch_drag(from, shifted(from, past, 0.0));
    let kept = scene.selected().expect("still selected");
    assert!(!kept.is_empty() && WORDS.ends_with(&kept), "{kept:?}");
    assert_eq!(scene.handles(), 2);
    scene.t.finish();
}

/// A tap, Esc or a mouse selection hides the handles, a Shift+click too,
/// though it keeps a selection.
///
/// Red-check: keep the handles for a tap with Shift held (the Shift+click).
/// ```diff
/// src/text/selection_area/input.rs
/// -        self.hide_handles(&mut failure);
/// -        failure.contain(|| self.tap_selects(pointer, count, input));
/// +        if !self.pointer.shift.get() {
/// +            self.hide_handles(&mut failure);
/// +        }
/// +        failure.contain(|| self.tap_selects(pointer, count, input));
/// ```
/// Red-check: keep the handles for a mouse drag.
/// ```diff
/// src/text/selection_area/input.rs
/// -        self.hide_handles(&mut failure);
/// -        failure.contain(|| self.drag_selects(pressed, unit));
/// +        failure.contain(|| self.drag_selects(pressed, unit));
/// ```
#[test]
pub(crate) fn a_tap_esc_or_the_mouse_hides_the_handles() {
    let mut scene = Scene::over(None);
    let beta = scene.along(width_of("alpha be"));

    scene.long_press(beta);
    assert_eq!(scene.handles(), 2);
    scene.tap(beta);
    assert_eq!((scene.selected(), scene.handles()), (None, 0), "a tap");

    scene.long_press(beta);
    assert_eq!(scene.handles(), 2);
    let end = scene.along(width_of(WORDS) - 1.0);
    scene.shift_click(end);
    assert_eq!(
        (scene.selected().as_deref(), scene.handles()),
        (Some("beta gamma"), 0),
        "a Shift+click extends without handles"
    );

    scene.long_press(beta);
    assert_eq!(scene.handles(), 2);
    scene.escape();
    assert_eq!((scene.selected(), scene.handles()), (None, 0), "Esc");

    scene.long_press(beta);
    assert_eq!(scene.handles(), 2);
    let (from, to) = (scene.along(1.0), scene.along(width_of("alpha")));
    let mouse = HeldPointer::mouse();
    mouse.press(&mut scene.t, from);
    mouse.move_to(&mut scene.t, to);
    mouse.release(&mut scene.t);
    scene.settle();
    assert!(scene.selected().is_some(), "the mouse selected");
    assert_eq!(scene.handles(), 0, "a mouse selection");
    scene.t.finish();
}

/// A long press is reported as touch; a controller's selection, even of the
/// range a touch selected, is under no
/// finger, so it hides the handles.
///
/// Red-check: leave the handles shown for a controller selection of the same
/// range.
/// ```diff
/// src/text/selection_area/mod.rs
/// -            if cause == SelectionChangeCause::Programmatic {
/// +            if false {
/// ```
/// Red-check: leave the handles shown for a controller selection of another
/// range.
/// ```diff
/// src/text/selection_area/mod.rs
/// -        if selected_any && cause != SelectionChangeCause::Programmatic {
/// +        if selected_any {
/// ```
#[test]
pub(crate) fn a_controller_selection_hides_the_handles() {
    let controller = SelectionController::new();
    let heard: Heard = Rc::default();
    let causes = Rc::new(RefCell::new(Vec::new()));
    let (recorded, noted) = (Rc::clone(&heard), Rc::clone(&causes));
    let area = menuless(Column::new((Text::new(WORDS),)))
        .controller(controller.clone())
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
            noted.borrow_mut().push(change.cause);
        });
    let mut scene = Scene::mounted(WidgetsApp::new(area), heard);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    assert_eq!(
        causes.borrow().last(),
        Some(&SelectionChangeCause::User(SelectionInput::Touch))
    );
    // The same range from a controller is no change, yet it hides them.
    let reports = causes.borrow().len();
    controller
        .select(controller.selection().expect("the word is selected"))
        .expect("the same range");
    scene.settle();
    assert_eq!((scene.handles(), causes.borrow().len()), (0, reports));

    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let text = controller.texts()[0].clone();
    controller
        .select(DocumentSelection::new(
            DocumentPosition::new(text.clone(), 0),
            DocumentPosition::new(text, 5),
        ))
        .expect("a range of the text");
    scene.settle();
    assert_eq!(
        (scene.selected().as_deref(), scene.handles()),
        (Some("alpha"), 0)
    );
    scene.t.finish();
}

/// A listener that answers a long press by selecting another range through
/// a controller leaves no handles: the word they were for is gone.
///
/// Red-check: show the handles though the listener replaced the word (read
/// while the touch is down).
/// ```diff
/// src/text/selection_area/input.rs
/// -        if still_the_word && self.focus.has_primary_focus() {
/// +        if self.focus.has_primary_focus() {
/// ```
#[test]
pub(crate) fn a_listener_selecting_elsewhere_leaves_no_handles() {
    let controller = SelectionController::new();
    let heard: Heard = Rc::default();
    let (recorded, redirect) = (Rc::clone(&heard), controller.clone());
    let area = menuless(Column::new((Text::new(WORDS),)))
        .controller(controller)
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
            if change.cause == SelectionChangeCause::User(SelectionInput::Touch) {
                let text = redirect.texts()[0].clone();
                redirect
                    .select(DocumentSelection::new(
                        DocumentPosition::new(text.clone(), 0),
                        DocumentPosition::new(text, 5),
                    ))
                    .expect("a range of the text");
            }
        });
    let mut scene = Scene::mounted(WidgetsApp::new(area), heard);
    let at = scene.along(width_of("alpha be"));
    // The touch is held down: lifting it would select the word again and
    // hide the handles whichever way the press ended.
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, at);
    scene.t.pump_for(Duration::from_millis(800));
    scene.settle();
    assert_eq!(
        (scene.selected().as_deref(), scene.handles()),
        (Some("alpha"), 0),
        "while the touch is down"
    );
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(
        (scene.selected().as_deref(), scene.handles()),
        (Some("alpha"), 0)
    );
    scene.t.finish();
}

/// The handles are the area's own, else the nearest default's, else dots;
/// without an overlay there are none, and the long press still selects.
///
/// Red-check: skip the default (the area without handles of its own builds
/// dots).
/// ```diff
/// src/text/selection_area/mod.rs
/// -            .or_else(|| DefaultSelectionControls::handles_of(ctx))
/// ```
/// Red-check: take the default over the area's own.
/// ```diff
/// src/text/selection_area/mod.rs
/// -        let look = view
/// -            .handles
/// -            .clone()
/// -            .or_else(|| DefaultSelectionControls::handles_of(ctx))
/// +        let look = DefaultSelectionControls::handles_of(ctx)
/// +            .or_else(|| view.handles.clone())
/// ```
#[test]
pub(crate) fn handles_come_from_the_area_then_the_default_and_need_an_overlay() {
    let (own, default) = (Marked::default(), Marked::default());
    let app = |own: Option<Marked>, heard: &Heard| {
        let area = area(heard, own);
        let default = default.clone();
        WidgetsApp::new(DefaultSelectionControls::new(area).handles(default))
    };
    let at = width_of("alpha be");

    let heard: Heard = Rc::default();
    let mut scene = Scene::mounted(app(Some(own.clone()), &heard), heard);
    let point = scene.along(at);
    scene.long_press(point);
    assert_eq!(scene.handles(), 2);
    assert!(!own.0.borrow().is_empty() && default.0.borrow().is_empty());
    scene.t.finish();

    let heard: Heard = Rc::default();
    let mut scene = Scene::mounted(app(None, &heard), heard);
    let point = scene.along(at);
    scene.long_press(point);
    assert_eq!(scene.handles(), 2);
    assert!(!default.0.borrow().is_empty(), "the default builds them");
    scene.t.finish();

    let heard: Heard = Rc::default();
    let area = area(&heard, None);
    let mut scene = Scene::mounted(
        WidgetsApp::with_builder(move |_ctx, _routes| area.clone().boxed()),
        heard,
    );
    let point = scene.along(at);
    scene.long_press(point);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 0, "no overlay, no handles");
    scene.t.finish();
}

/// Shown handles rebuild when the area is given other handles.
///
/// Red-check: store the new look without rebuilding the shown handles (the
/// second handles never build).
/// ```diff
/// src/text/selection_area/handles.rs
/// -        if !old.is_some_and(|old| old.same(&look)) {
/// +        if !old.is_some_and(|old| old.same(&look)) && false {
/// ```
#[test]
pub(crate) fn shown_handles_rebuild_with_new_handles() {
    let (first, second) = (Marked::default(), Marked::default());
    let heard: Heard = Rc::default();
    let mut scene = Scene::mounted(
        WidgetsApp::new(area(&heard, Some(first))),
        Rc::clone(&heard),
    );
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    assert!(second.0.borrow().is_empty());

    scene
        .t
        .replace_root(WidgetsApp::new(area(&heard, Some(second.clone()))));
    scene.settle();
    assert_eq!(scene.handles(), 2);
    assert_eq!(second.0.borrow().len(), 2, "both handles rebuilt");
    scene.t.finish();
}

/// A start dragged to the end of the text before it selects nothing
/// there: its handle is published at the next text's start, and a drag
/// from that handle moves the end from there.
///
/// Red-check: resolve the dragged end where the selection keeps it (the second
/// drag, gripped against the first text's end, lands past "beta").
/// ```diff
/// src/text/selection_area/input.rs
/// -        let covered = self.covered(&selection)?;
/// -        let (start, end) = covered.bounds()?;
/// -        let (rank, byte) = if side == HandleSide::End { end } else { start };
/// -        let at = covered.order[rank].at(byte);
/// -        Some((covered.order, rank, at))
/// +        let order = self.ordered();
/// +        let (first, last) = order.sorted(selection.anchor(), selection.focus());
/// +        let at = if side == HandleSide::End { last } else { first }.clone();
/// +        let rank = order.rank_of(&at)?;
/// +        Some((order, rank, at))
/// ```
#[test]
pub(crate) fn an_end_at_a_text_edge_drags_from_where_its_handle_is() {
    const NEXT: &str = "delta epsilon";
    let heard: Heard = Rc::default();
    let recorded = Rc::clone(&heard);
    let area = menuless(Column::new((Text::new(WORDS), Text::new(NEXT))))
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
        })
        .handles(Marked::default());
    let mut scene = Scene::mounted(WidgetsApp::new(area), heard);
    // Each text's line origin and height, which no drag below changes.
    let lines = paragraphs(&mut scene.t);
    let middle = |index: usize, width: f64| lines[index].along(width);
    // The middle of the handle under the second text's start.
    let second_start = LogicalPoint::new(
        lines[1].rect.left(),
        lines[1].rect.top() + lines[1].rect.height() + HANDLE / 2.0,
    );

    scene.long_press(middle(1, width_of("del")));
    assert_eq!(scene.selected().as_deref(), Some("delta"));

    // Past the first text's end, on its line: the start selects nothing
    // of it.
    scene.touch_drag(second_start, middle(0, width_of(WORDS) + 4.0));
    let selected = scene.selected().expect("still selected");
    assert!(selected.trim_start().starts_with("delta"), "{selected:?}");

    // The handle is painted at the second text's start; dragged from
    // there by as much as "alpha beta"'s start lies from it, it lands
    // before "beta".
    let (to, line) = (middle(0, width_of("alpha ")), middle(1, 0.0));
    let to = shifted(second_start, to.x - line.x, to.y - line.y);
    scene.touch_drag(second_start, to);
    let selected = scene.selected().expect("still selected");
    assert!(
        selected.trim_start().starts_with("beta gamma"),
        "{selected:?}"
    );
    scene.t.finish();
}

/// Shown handles are built again when the direction the area reads in
/// changes, though the handles stay the same: an end whose grapheme paints
/// no box takes that direction. A word's ends keep the direction of its run.
///
/// Red-check: store the new direction without rebuilding the shown handles (no
/// handle is built after the flip).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        if self.model.direction.replace(direction) != direction {
/// +        if self.model.direction.replace(direction) != direction && false {
/// ```
#[test]
pub(crate) fn shown_handles_rebuild_with_a_new_direction() {
    let marked = Marked::default();
    let heard: Heard = Rc::default();
    let area = area(&heard, Some(marked.clone()));
    let mut scene = Scene::mounted(
        WidgetsApp::new(Directionality::new(TextDirection::Ltr, area.clone())),
        heard,
    );
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let before = marked.0.borrow().len();

    scene.t.replace_root(WidgetsApp::new(Directionality::new(
        TextDirection::Rtl,
        area,
    )));
    scene.settle();
    let built = marked.0.borrow().clone();
    assert!(built.len() >= before + 2, "built again: {built:?}");
    let last = &built[built.len() - 2..];
    assert!(
        last.iter().all(|info| info.direction == TextDirection::Ltr),
        "a Latin word's ends read left to right: {last:?}"
    );
    scene.t.finish();
}

/// Shown handles are built again when the runs their ends sit in change
/// direction in a relayout no build of theirs caused: the text under a
/// selection that stays turns its selected bytes right-to-left.
///
/// Red-check: rebuild shown handles after a relayout only for a new line height
/// (the handles keep left-to-right).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                let changed = built.replace(now) != now;
/// +                let changed = built.replace(now).0 != now.0;
/// ```
#[test]
pub(crate) fn shown_handles_follow_the_direction_of_their_runs_laid_out_anew() {
    use flui_testing::widgets::SharedSignal;
    use flui_view::prelude::*;

    /// A text read from a signal, built again when the signal is written.
    #[derive(Clone, StatefulView)]
    struct Swapped {
        text: SharedSignal<&'static str>,
    }

    struct SwappedState {
        text: Signal<&'static str>,
    }

    impl StatefulView for Swapped {
        type State = SwappedState;

        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            SwappedState {
                text: self.text.bind(ctx),
            }
        }
    }

    impl ViewState<Swapped> for SwappedState {
        fn build(&self, _view: &Swapped, ctx: &dyn BuildContext) -> impl IntoView {
            Text::new(self.text.get(ctx))
        }
    }

    let text = SharedSignal::new(WORDS);
    let marked = Marked::default();
    let area = menuless(Column::new((Swapped { text: text.clone() },))).handles(marked.clone());
    let mut scene = Scene::mounted(WidgetsApp::new(area), Rc::default());
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let built = marked.0.borrow().clone();
    assert!(
        built[built.len() - 2..]
            .iter()
            .all(|info| info.direction == TextDirection::Ltr),
        "{built:?}"
    );

    // The bytes of "beta" hold the start of a Hebrew word now.
    text.set("alpha בטאל gamma");
    scene.settle();
    assert_eq!(scene.handles(), 2);
    let built = marked.0.borrow().clone();
    let last = &built[built.len() - 2..];
    assert!(
        last.iter().all(|info| info.direction == TextDirection::Rtl),
        "{last:?}"
    );
    scene.t.finish();
}

/// Each handle is built for the direction of the run its end sits in, read
/// from the paragraph's layout, not for the area's: a word read against its
/// line gives both its ends its own direction, and a selection from a word
/// of one direction into a word of the other gives each end its word's.
///
/// Red-check: build the handles for the area's direction (the right-to-left
/// word in a left-to-right area gives left-to-right handles).
/// ```diff
/// src/text/selection_area/handles.rs
/// -        direction: model
/// -            .end_run_direction(side)
/// -            .unwrap_or_else(|| model.text_direction()),
/// +        direction: model.text_direction(),
/// ```
#[test]
pub(crate) fn each_handle_takes_the_direction_of_the_run_at_its_end() {
    use TextDirection::{Ltr, Rtl};
    // The area's direction, its text, where across the line a long press
    // lands and where it moves to, and the directions the start's and the
    // end's handles are built for.
    for (direction, text, from, to, ends) in [
        (Ltr, "alpha שלום alpha", 0.5, 0.5, [Rtl, Rtl]),
        (Rtl, "שלום alpha שלום", 0.5, 0.5, [Ltr, Ltr]),
        (Ltr, "alpha שלום", 0.1, 0.9, [Ltr, Rtl]),
    ] {
        let marked = Marked::default();
        let area = menuless(Column::new((Text::new(text),))).handles(marked.clone());
        let mut scene = Scene::mounted(
            WidgetsApp::new(Directionality::new(direction, area)),
            Rc::default(),
        );
        let line = scene.paragraph();
        scene.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(line.at(from))
                        .down()
                        .hold(Duration::from_millis(800))
                        .move_to(line.at(to), Duration::from_millis(192))
                        .up(),
                )
                .build(),
        );
        scene.settle();
        assert_eq!(scene.handles(), 2, "{text:?}");
        let built = marked.0.borrow().clone();
        let last = &built[built.len() - 2..];
        assert_eq!(
            last.iter()
                .map(|info| (info.side, info.direction))
                .collect::<Vec<_>>(),
            [(HandleSide::Start, ends[0]), (HandleSide::End, ends[1])],
            "{text:?} in a {direction:?} area"
        );
        scene.t.finish();
    }
}

/// Handles built in the frame that lays their text out anew read the old
/// line, since a build runs before layout; after the frame they are sized
/// to the new one.
///
/// Red-check: skip the rebuild after the frame (the handles keep the old line).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                if changed || (moved && model.handles.menu.toolbar_shown()) {
/// +                if false {
/// ```
#[test]
pub(crate) fn shown_handles_follow_their_text_laid_out_anew() {
    let area = |handles: Marked, size: f64| {
        menuless(Column::new((
            Text::new(WORDS).style(TextStyle::new().with_font_size(size)),
        )))
        .handles(handles)
    };
    let (first, second) = (Marked::default(), Marked::default());
    let mut scene = Scene::mounted(WidgetsApp::new(area(first.clone(), 14.0)), Rc::default());
    let at = scene.along(width_of("al"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let before = first.0.borrow().last().expect("built").line_height;

    scene
        .t
        .replace_root(WidgetsApp::new(area(second.clone(), 28.0)));
    scene.settle();
    assert_eq!(scene.handles(), 2);
    let built = second.0.borrow().clone();
    assert!(
        built.len() >= 2
            && built
                .iter()
                .rev()
                .take(2)
                .all(|info| info.line_height > before * 1.5),
        "{built:?} after {before}"
    );

    // The same handles over text laid out anew.
    scene
        .t
        .replace_root(WidgetsApp::new(area(second.clone(), 14.0)));
    scene.settle();
    let last = second.0.borrow().last().expect("built").line_height;
    assert!((last - before).abs() < 0.5, "{last} after {before}");
    scene.t.finish();
}

/// Shown handles follow a text laid out anew by a style it inherits,
/// with the same handles.
///
/// Red-check: leave the check after the frame to the handles' own builds (the
/// handles keep the old line).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        self.model.watch_handle_lines();
/// ```
#[test]
pub(crate) fn shown_handles_follow_an_inherited_style() {
    let marked = Marked::default();
    let area = menuless(Column::new((Text::new(WORDS),))).handles(marked.clone());
    let styled = |size: f64| {
        WidgetsApp::new(DefaultTextStyle::new(
            TextStyle::new().with_font_size(size),
            area.clone(),
        ))
    };
    let mut scene = Scene::mounted(styled(14.0), Rc::default());
    let at = scene.along(width_of("al"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);
    let before = marked.0.borrow().last().expect("built").line_height;
    let builds = marked.0.borrow().len();

    scene.t.replace_root(styled(28.0));
    scene.settle();
    let built = marked.0.borrow().clone();
    let last = built.last().expect("built").line_height;
    assert!(
        last > before * 1.5,
        "{last} after {before}, {} builds after {builds}",
        built.len()
    );
    scene.t.finish();
}

/// A handle let go after the other handle's drag began leaves that drag
/// holding its end.
///
/// Red-check: clear the grip on any handle's release (the second drag stops
/// moving its end).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                            .is_some_and(|(gripped, _)| gripped == side)
/// +                            .is_some()
/// ```
#[test]
pub(crate) fn letting_go_of_one_handle_keeps_the_other_dragging() {
    use flui_protocol::input::PointerDevice;

    let mut scene = Scene::over(Some(Marked::default()));
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let start = scene.handle_at(width_of("alpha "));
    let end = scene.handle_at(width_of("alpha beta"));
    let (first, second) = (
        HeldPointer::named("finger-1", PointerDevice::Touch),
        HeldPointer::named("finger-2", PointerDevice::Touch),
    );
    first.press(&mut scene.t, start);
    first.move_to(&mut scene.t, shifted(start, 0.0, 30.0));
    second.press(&mut scene.t, end);
    second.move_to(&mut scene.t, shifted(end, 0.0, 30.0));
    first.release(&mut scene.t);
    let past = scene.handle_at(width_of(WORDS) + 10.0);
    second.move_to(&mut scene.t, past);
    second.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    scene.t.finish();
}

/// The focus moving elsewhere, as to a route pushed over the area, takes
/// the handles away and keeps the selection.
///
/// Red-check: leave the handles shown when the area loses the focus.
/// ```diff
/// src/text/selection_area/mod.rs
/// -            self.drag_ended(SelectionInput::Touch);
/// -            self.hide_handles(&mut failure);
/// +            self.drag_ended(SelectionInput::Touch);
/// ```
#[test]
pub(crate) fn losing_the_focus_hides_the_handles() {
    let heard: Heard = Rc::default();
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    let app = WidgetsApp::new(Column::new((
        area(&heard, Some(Marked::default())),
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&elsewhere)),
    )));
    let mut scene = Scene::mounted(app, heard);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.handles(), 2);

    let _ = elsewhere.request_focus();
    scene.settle();
    assert_eq!(scene.handles(), 0);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    scene.t.finish();
}

/// A listener that moves the focus away as a long press selects leaves
/// the selection without handles.
///
/// Red-check: show the handles whether or not the area kept the focus.
/// ```diff
/// src/text/selection_area/input.rs
/// -        if still_the_word && self.focus.has_primary_focus() {
/// +        if still_the_word {
/// ```
#[test]
pub(crate) fn a_listener_taking_the_focus_away_leaves_no_handles() {
    let heard: Heard = Rc::default();
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    let (recorded, moved) = (Rc::clone(&heard), Rc::clone(&elsewhere));
    let area = menuless(Column::new((Text::new(WORDS),)))
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
            let _ = moved.request_focus();
        })
        .handles(Marked::default());
    let app = WidgetsApp::new(Column::new((
        area,
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&elsewhere)),
    )));
    let mut scene = Scene::mounted(app, heard);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 0);
    assert!(elsewhere.has_primary_focus());
    scene.t.finish();
}

/// A handle whose end scrolls out of its viewport takes no touch where it
/// would paint, and takes them again once the end scrolls back.
///
/// Red-check: let the handles escape their ends' clips (the drag above the
/// viewport moves the end).
/// ```diff
/// src/text/selection_area/handles.rs
/// -            .with_leader_clip(LeaderClip::Hide)
/// ```
#[test]
pub(crate) fn a_handle_scrolled_out_of_view_takes_no_touch() {
    use flui_widgets::{ScrollController, ScrollView, SingleChildScrollView};

    const ABOVE: f64 = 150.0;
    const SCROLLED: f64 = 100.0;
    let heard: Heard = Rc::default();
    let controller = ScrollController::new();
    let area = menuless(Column::new((Text::new(WORDS), SizedBox::new(400.0, 300.0))))
        .handles(Marked::default())
        .on_selection_changed({
            let recorded = Rc::clone(&heard);
            move |_ctx, change| {
                recorded.borrow_mut().push(
                    change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone()),
                );
            }
        });
    let app = WidgetsApp::new(Column::new((
        SizedBox::new(400.0, ABOVE),
        SizedBox::new(400.0, 60.0).child(
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(area),
        ),
    )));
    let mut scene = Scene::mounted(app, heard);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let end = width_of("alpha beta");
    let past = width_of(WORDS) + 10.0 - end;
    let shown = scene.handle_at(end);
    let scrolled = shifted(shown, 0.0, -SCROLLED);
    assert!(
        scrolled.y < ABOVE,
        "the handle would paint above the viewport"
    );
    controller.jump_to(SCROLLED).expect("no build is running");
    scene.settle();
    scene.touch_drag(scrolled, shifted(scrolled, past, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    controller.jump_to(0.0).expect("no build is running");
    scene.settle();
    scene.touch_drag(shown, shifted(shown, past, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    scene.t.finish();
}

/// A handle whose end lies past the edge of the box that clips its text takes no touch where it
/// would paint; the one at the end that is shown does.
///
/// Red-check: push the leaders of the ends outside the clip of the text (the
/// drag beside the box moves the end).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -                    ctx.with_clip_rect(rect, Clip::HardEdge, |ctx| {
/// -                        self.paint_leaders(ctx);
/// -                    });
/// +                    self.paint_leaders(ctx);
/// ```
#[test]
pub(crate) fn a_handle_past_the_edge_of_a_clipped_text_takes_no_touch() {
    use flui_painting::typography::{TextOverflow, TextWrap};

    let mut measured = Tester::mount_in(
        WidgetsApp::new(Column::new((Text::new("alpha be"),))),
        window(),
    );
    let shown = paragraphs(&mut measured)[0].rect;
    measured.finish();

    let heard: Heard = Rc::default();
    let recorded = Rc::clone(&heard);
    let text = Text::new(WORDS)
        .wrap(TextWrap::NoWrap)
        .overflow(TextOverflow::Clip);
    let area = menuless(Column::new((SizedBox::new(
        shown.width().floor(),
        shown.height(),
    )
    .child(text),)))
    .handles(Marked::default())
    .on_selection_changed(move |_ctx, change| {
        let selected = change.selected.as_ref();
        recorded
            .borrow_mut()
            .push(selected.map(|selected| selected.text.clone()));
    });
    let mut scene = Scene::mounted(WidgetsApp::new(area), heard);
    let (start, end) = (width_of("alpha b") - width_of("b"), width_of("alpha beta"));
    let at = scene.along(start + 4.0);
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let hidden = scene.handle_at(end);
    scene.touch_drag(hidden, shifted(hidden, start + 4.0 - end, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    let first = scene.handle_at(start);
    scene.touch_drag(first, shifted(first, -start, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("alpha beta"));
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();
}

/// A handle is built for as much of its line as the box of a clipped text shows, and hangs from
/// there.
///
/// Red-check: build it for the whole line (it is told twice the height).
/// ```diff
/// /crates/flui-objects/src/text/paragraph.rs
/// -        Rect::from_ltrb(x, top, x, bottom)
/// +        whole
/// ```
#[test]
pub(crate) fn a_handle_hangs_from_the_shown_part_of_a_clipped_line() {
    use flui_painting::typography::TextOverflow;

    let mut measured =
        Tester::mount_in(WidgetsApp::new(Column::new((Text::new(WORDS),))), window());
    let line = paragraphs(&mut measured)[0].rect;
    measured.finish();

    let heard: Heard = Rc::default();
    let recorded = Rc::clone(&heard);
    let handles = Marked::default();
    let half = (line.height() / 2.0).round();
    let text = Text::new(WORDS).overflow(TextOverflow::Clip);
    let area = menuless(Column::new((
        SizedBox::new(line.width() + 1.0, half).child(text),
    )))
    .handles(handles.clone())
    .on_selection_changed(move |_ctx, change| {
        let selected = change.selected.as_ref();
        recorded
            .borrow_mut()
            .push(selected.map(|selected| selected.text.clone()));
    });
    let mut scene = Scene::mounted(WidgetsApp::new(area), heard);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    let built: Vec<f64> = handles
        .0
        .borrow()
        .iter()
        .map(|info| info.line_height)
        .collect();
    assert!(
        !built.is_empty() && built.iter().all(|height| (height - half).abs() < 0.01),
        "half a line is {half}: {built:?}"
    );

    let end = width_of("alpha beta");
    let shown = scene.handle_at(end);
    scene.touch_drag(shown, shifted(shown, width_of(WORDS) + 10.0 - end, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();
}

/// A listener that moves the focus away during a long press's extension
/// ends it: the same touch moving on or releasing selects nothing more and
/// leaves the focus where the listener put it.
///
/// Red-check: keep the extension when the focus leaves (the release takes the
/// focus back and selects "alpha beta").
/// ```diff
/// src/text/selection_area/mod.rs
/// -            self.drag_ended(SelectionInput::Touch);
/// -            self.hide_handles(&mut failure);
/// +            self.hide_handles(&mut failure);
/// ```
#[test]
pub(crate) fn losing_the_focus_ends_a_long_press_extension() {
    let heard: Heard = Rc::default();
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    let (recorded, moved) = (Rc::clone(&heard), Rc::clone(&elsewhere));
    let area = menuless(Column::new((Text::new(WORDS),)))
        .on_selection_changed(move |_ctx, change| {
            let selected = change
                .selected
                .as_ref()
                .map(|selected| selected.text.clone());
            if selected.as_deref() == Some("beta gamma") {
                let _ = moved.request_focus();
            }
            recorded.borrow_mut().push(selected);
        })
        .handles(Marked::default());
    let app = WidgetsApp::new(Column::new((
        area,
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&elsewhere)),
    )));
    let mut scene = Scene::mounted(app, heard);

    let finger = HeldPointer::touch();
    let at = scene.along(width_of("alpha be"));
    finger.press(&mut scene.t, at);
    scene.t.pump_for(Duration::from_millis(800));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    let to = scene.along(width_of("alpha beta ga"));
    finger.move_to(&mut scene.t, to);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    assert!(elsewhere.has_primary_focus());

    let back = scene.along(width_of("al"));
    finger.move_to(&mut scene.t, back);
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    assert!(elsewhere.has_primary_focus());
    assert_eq!(scene.handles(), 0);
    scene.t.finish();
}

/// An area over `child` with no selection menu, so the overlay holds only
/// its handles (the menu's toolbar is the `selection_menu` table's).
fn menuless(child: impl flui_view::IntoView) -> SelectionArea {
    SelectionArea::new(child).no_menu()
}

// ============================================================================
// Tests that stay on the widget harness
// ============================================================================

struct HarnessScene {
    laid: LaidOut,
    heard: Heard,
}

impl HarnessScene {
    /// An area over [`WORDS`] in an app with an overlay, its handles
    /// built by `handles`.
    fn over(handles: Option<Marked>) -> Self {
        let heard: Heard = Rc::default();
        let area = Self::area(&heard, handles);
        Self::laid_out(WidgetsApp::new(area), heard)
    }

    fn laid_out(app: WidgetsApp, heard: Heard) -> Self {
        let mut laid = lay_out_on(
            app,
            tight(400.0, 300.0),
            flui_platform::TargetPlatform::Linux,
        );
        laid.pump();
        Self { laid, heard }
    }

    fn area(heard: &Heard, handles: Option<Marked>) -> SelectionArea {
        let recorded = Rc::clone(heard);
        let area =
            menuless(Column::new((Text::new(WORDS),))).on_selection_changed(move |_ctx, change| {
                recorded.borrow_mut().push(
                    change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone()),
                );
            });
        match handles {
            Some(handles) => area.handles(handles),
            None => area,
        }
    }

    /// The text's paragraph.
    fn paragraph(&self) -> flui_foundation::RenderId {
        self.laid.find_all_by_render_type("RenderParagraph")[0]
    }

    /// The point `width` along the text's line, at the line's middle.
    fn along(&self, width: f64) -> Offset<f64> {
        let paragraph = self.paragraph();
        let height = self.laid.size(paragraph).height;
        self.laid.absolute_offset(paragraph) + Offset::new(width, height / 2.0)
    }

    /// The middle of the handle under the end `width` along the line: its
    /// top centre is at the bottom of the line.
    fn handle_at(&self, width: f64) -> Offset<f64> {
        let paragraph = self.paragraph();
        let height = self.laid.size(paragraph).height;
        self.laid.absolute_offset(paragraph) + Offset::new(width, height + HANDLE / 2.0)
    }

    /// The handles in the overlay.
    fn handles(&self) -> usize {
        self.laid
            .find_all_by_render_type("RenderFollowerLayer")
            .len()
    }

    fn selected(&self) -> Option<String> {
        self.heard.borrow().last().cloned().flatten()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.laid.pump_for(Duration::from_millis(16));
        }
    }

    fn long_press(&mut self, at: Offset<f64>) {
        self.laid
            .replay(&PointerScript::long_press(at, Duration::from_millis(800)));
        self.settle();
    }

    fn touch_drag(&mut self, from: Offset<f64>, to: Offset<f64>) {
        self.laid.replay(&PointerScript::drag(
            from,
            to,
            12,
            Duration::from_millis(16),
        ));
        self.settle();
    }

    fn escape(&mut self) {
        let event: KeyEvent = KeyEventBuilder::new(Code::Escape)
            .key(Key::Named(NamedKey::Escape))
            .state(KeyState::Down(KeyPress::First))
            .modifiers(Modifiers::NONE)
            .build();
        let _handled = self.laid.focus_manager().dispatch_key_event(&event);
        self.settle();
    }

    /// One step of touch contact `finger` by hand, `millis` into it, for a test
    /// whose release lands where no move reported.
    fn touch(&mut self, finger: u64, step: Touch, millis: u64, at: Offset<f64>) {
        let finger = PointerSource::new(
            PointerId::try_from(finger).expect("a nonzero id"),
            PointerKind::Touch,
        );
        let sample = PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        );
        let held = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let event = match step {
            Touch::Down => PointerEvent::Down(PointerPress::new(
                finger,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                sample,
            )),
            Touch::Move => PointerEvent::Move(PointerMove::new(finger, held, sample)),
            Touch::Up => PointerEvent::Up(PointerRelease::new(
                finger,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                sample,
            )),
        };
        self.laid.dispatch_pointer_event(&event);
    }
}

/// Whether `paragraph` reports a link for both selection handles, read from its typed
/// `leaders` field.
fn publishes_both_handles(laid: &LaidOut, paragraph: flui_foundation::RenderId) -> bool {
    let node = laid.render_node(paragraph);
    node.field("leaders").is_some_and(|field| {
        matches!(&field.value, flui_foundation::inspect::OwnedValue::Seq(links) if links.len() == 2)
    })
}

/// A listener that panics while a long press selects still leaves the word
/// selected with its handles shown.
///
/// Red-check: show the handles after the selection's failure is resumed (no
/// handle is in the overlay).
/// ```diff
/// src/text/selection_area/input.rs
/// -        self.select_contained(Some(word), caret, SelectionInput::Touch, &mut failure);
/// +        self.select_contained(Some(word), caret, SelectionInput::Touch, &mut failure);
/// +        failure.resume();
/// +        let mut failure = FirstPanic::new();
/// ```
#[test]
pub(crate) fn a_panicking_listener_still_shows_the_handles() {
    let heard: Heard = Rc::default();
    let recorded = Rc::clone(&heard);
    let area = menuless(Column::new((Text::new(WORDS),)))
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
            assert!(recorded.borrow().is_empty(), "the listener fails");
        })
        .handles(Marked::default());
    let mut scene = HarnessScene::laid_out(WidgetsApp::new(area), heard);
    let at = scene.along(width_of("alpha be"));
    // Wherever the gesture layer contains the panic, the area has done its
    // own work first.
    let _contained = flui_foundation::panic::catch(|| scene.long_press(at));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 2);
}

/// An area in an app whose frame request fails while `armed` is set. An
/// element keeps the hook of its mount, so the hook is installed before
/// the app mounts.
fn with_failing_wake() -> (HarnessScene, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let armed = Arc::new(AtomicBool::new(false));
    let mut laid = lay_out_on(
        SizedBox::new(1.0, 1.0),
        tight(400.0, 300.0),
        flui_platform::TargetPlatform::Linux,
    );
    let arm = Arc::clone(&armed);
    laid.with_build_owner_mut(|owner| {
        owner.set_on_build_scheduled(move || {
            assert!(!arm.load(Ordering::SeqCst), "the frame request failed");
        });
    });
    let heard: Heard = Rc::default();
    laid.pump_widget(WidgetsApp::new(HarnessScene::area(
        &heard,
        Some(Marked::default()),
    )));
    laid.pump();
    (HarnessScene { laid, heard }, armed)
}

/// A frame request that fails while the handles follow a change still
/// lets the change commit and be heard: a handle drag moves its end (the
/// failure stops the drag after its first move), and
/// a tap clears.
///
/// The frame request is contained where a rebuild is scheduled and again where the area updates
/// its handles, so the drag is lost only when both let it unwind.
#[test]
pub(crate) fn a_failing_wake_while_the_handles_follow_still_commits() {
    use std::sync::atomic::Ordering;

    let (mut scene, armed) = with_failing_wake();
    let beta = scene.along(width_of("alpha be"));
    scene.long_press(beta);
    assert_eq!(scene.handles(), 2);

    let end = width_of("alpha beta");
    let past = width_of(WORDS) + 10.0;
    let (from, to) = (
        scene.handle_at(end),
        scene.handle_at(end) + Offset::new(past - end, 0.0),
    );
    armed.store(true, Ordering::SeqCst);
    let _contained = flui_foundation::panic::catch(|| scene.touch_drag(from, to));
    armed.store(false, Ordering::SeqCst);
    scene.settle();
    let dragged = scene.selected().expect("still selected");
    assert!(dragged.starts_with("beta g"), "the drag: {dragged:?}");

    armed.store(true, Ordering::SeqCst);
    let _contained = flui_foundation::panic::catch(|| {
        scene.laid.replay(&PointerScript::tap(beta));
    });
    armed.store(false, Ordering::SeqCst);
    scene.settle();
    assert_eq!((scene.selected(), scene.handles()), (None, 0), "the tap");
}

/// An area unmounted while it shows its handles takes them out of the
/// overlay even when releasing its primary selection fails.
///
/// Red-check: release the primary selection outside the containment (the
/// handles stay in the overlay).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        failure.contain(|| primary.release());
/// +        primary.release();
/// ```
#[test]
pub(crate) fn a_failing_primary_release_still_takes_the_handles_away() {
    let mut scene = HarnessScene::over(Some(Marked::default()));
    // The overlay's stacks with nothing selected: a handles entry left behind adds one, though an
    // entry whose area is gone holds no handle.
    let stacks = |scene: &HarnessScene| scene.laid.find_all_by_render_type("RenderStack").len();
    let mut bare = HarnessScene::over(None);
    bare.laid.pump_widget(WidgetsApp::new(Text::new(WORDS)));
    bare.settle();
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.handles(), 2);
    let primary = scene.laid.primary_selection();
    assert!(primary.is_claimed());

    primary.fail_releases();
    let _failed = flui_foundation::panic::catch(|| {
        scene.laid.pump_widget(WidgetsApp::new(Text::new(WORDS)));
    });
    scene.settle();
    assert_eq!(scene.handles(), 0);
    assert_eq!(
        stacks(&scene),
        stacks(&bare),
        "no entry stays in the overlay"
    );
}

/// A step of a touch contact made by hand.
#[derive(Clone, Copy)]
enum Touch {
    Down,
    Move,
    Up,
}

/// A handle released where no update reported moves its end there.
///
/// Red-check: clear the grip on the release without applying its position (the
/// end stays where the last move left it).
/// ```diff
/// src/text/selection_area/handles.rs
/// -                        if details.reason == GestureEndReason::Completed {
/// +                        if false {
/// ```
#[test]
pub(crate) fn a_handle_released_past_its_last_move_ends_there() {
    let mut scene = HarnessScene::over(Some(Marked::default()));
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.selected().as_deref(), Some("beta"));

    let from = scene.handle_at(width_of("alpha beta"));
    let released = scene.handle_at(width_of(WORDS) + 10.0);
    scene.touch(1, Touch::Down, 0, from);
    scene.touch(1, Touch::Move, 16, from + Offset::new(20.0, 0.0));
    scene.touch(1, Touch::Move, 32, from + Offset::new(24.0, 0.0));
    scene.touch(1, Touch::Up, 48, released);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
}

/// An end kept from an older text sits on the current text's grapheme
/// boundary, where the highlight ends: its handle is published there, and
/// a drag of it grips from there.
///
/// Red-check: publish the end at its stored byte (a leader sits inside the
/// accented cluster).
/// ```diff
/// /crates/flui-objects/src/text/leaders.rs
/// -    let asked = grapheme_floor(plain, position.offset);
/// +    let asked = position.offset;
/// ```
/// Red-check: grip the end at its stored byte (the drag lands a cluster on).
/// ```diff
/// src/text/selection_area/input.rs
/// -            let byte = text_boundaries::grapheme_floor(&laid.paragraph.plain_text(), at.byte());
/// +            let byte = at.byte();
/// ```
#[test]
pub(crate) fn an_end_inside_a_new_cluster_sits_where_the_highlight_ends() {
    const NEW: &str = "ae\u{301} cd";
    let heard: Heard = Rc::default();
    let area = |text: &'static str, heard: &Heard| {
        let recorded = Rc::clone(heard);
        menuless(Column::new((Text::new(text),)))
            .on_selection_changed(move |_ctx, change| {
                recorded.borrow_mut().push(
                    change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone()),
                );
            })
            .handles(Marked::default())
    };
    let mut scene =
        HarnessScene::laid_out(WidgetsApp::new(area("ab cd", &heard)), Rc::clone(&heard));
    scene.long_press(scene.along(width_of("a")));
    assert_eq!(scene.selected().as_deref(), Some("ab"));

    // The same bytes now end inside "e\u{301}", which the highlight drops.
    scene.laid.pump_widget(WidgetsApp::new(area(NEW, &heard)));
    scene.settle();
    let (floor, cluster) = (width_of("a"), width_of("ae\u{301}"));
    let tree = scene.laid.layer_tree().expect("the texts are painted");
    let leaders: Vec<f64> = tree
        .iter()
        .filter_map(|(_, node)| match node.layer() {
            flui_layer::Layer::Leader(leader) => Some(leader.offset().dx),
            _ => None,
        })
        .collect();
    // The selection starts the line, so its first leader stands where the text does.
    let text = leaders.iter().copied().fold(f64::INFINITY, f64::min);
    let leaders: Vec<f64> = leaders.iter().map(|x| x - text).collect();
    assert!(
        leaders.iter().any(|x| (x - floor).abs() < 0.5)
            && !leaders
                .iter()
                .any(|x| *x > floor + 0.5 && *x < cluster - 0.5),
        "{leaders:?}, the end at {floor}"
    );

    // Released just before the middle of "d", the end stays before it.
    let between = f64::midpoint(width_of("ae\u{301} c"), width_of(NEW)) - 1.0;
    let from = scene.handle_at(floor);
    scene.touch(1, Touch::Down, 0, from);
    scene.touch(1, Touch::Move, 16, from + Offset::new(20.0, 0.0));
    scene.touch(1, Touch::Up, 32, scene.handle_at(between));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("ae\u{301} c"));
}

/// A frame request that fails as a long press shows the handles leaves
/// them shown and owned by the area: Esc takes them away.
///
/// The area holds the entry before it tells the overlay, so a failure that unwound from there
/// would still leave an entry a hide removes. The request is also contained where the rebuild is
/// scheduled, so this shows only when that containment is gone too.
#[test]
pub(crate) fn a_failing_wake_as_the_handles_appear_still_shows_them() {
    use std::sync::atomic::Ordering;

    let (mut scene, armed) = with_failing_wake();
    armed.store(true, Ordering::SeqCst);
    let _contained = flui_foundation::panic::catch(|| {
        scene.long_press(scene.along(width_of("alpha be")));
    });
    armed.store(false, Ordering::SeqCst);
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 2);

    scene.escape();
    assert_eq!((scene.selected(), scene.handles()), (None, 0));
}

/// Every frame request failing as the focus leaves the area (the focus
/// nodes' own, the area's as it takes its handles away, and its rebuild) is
/// reported, not raised into the code that moved the focus, and the handles
/// still go.
///
/// Red-check: let a failing frame request unwind into its caller (the focus
/// move raises the failure).
/// ```diff
/// /crates/flui-view/src/owner/external_build_inbox.rs
/// -            wake.contain(|| self.request_frame_if_needed(has_fresh_work, request_frame));
/// +            let _ = self.request_frame_if_needed(has_fresh_work, request_frame);
/// ```
#[test]
pub(crate) fn failing_wakes_as_the_focus_leaves_are_reported_not_raised() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let (armed, failures) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicUsize::new(0)),
    );
    let mut laid = lay_out_on(
        SizedBox::new(1.0, 1.0),
        tight(400.0, 300.0),
        flui_platform::TargetPlatform::Linux,
    );
    let (arm, count) = (Arc::clone(&armed), Arc::clone(&failures));
    laid.with_build_owner_mut(|owner| {
        owner.set_on_build_scheduled(move || {
            if arm.load(Ordering::SeqCst) {
                let request = count.fetch_add(1, Ordering::SeqCst) + 1;
                panic!("frame request {request} failed");
            }
        });
    });
    let heard: Heard = Rc::default();
    let elsewhere = FocusNode::with_debug_label("elsewhere");
    laid.pump_widget(WidgetsApp::new(Column::new((
        HarnessScene::area(&heard, Some(Marked::default())),
        Focus::new(SizedBox::new(10.0, 10.0)).focus_node(Rc::clone(&elsewhere)),
    ))));
    laid.pump();
    let mut scene = HarnessScene { laid, heard };
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.handles(), 2);

    armed.store(true, Ordering::SeqCst);
    let ((), log) = flui_testing::log_capture::capture(|| {
        let _ = elsewhere.request_focus();
    });
    armed.store(false, Ordering::SeqCst);
    assert!(failures.load(Ordering::SeqCst) >= 3, "a request failed");
    assert!(log.contains("a frame request failed"), "{log}");
    scene.settle();
    assert_eq!(scene.handles(), 0);
    assert!(elsewhere.has_primary_focus());
}

/// A box `width` wide that rebuilds alone, so its row lays the rest out
/// anew without building it.
#[derive(Clone)]
struct Gap {
    width: Rc<Cell<f64>>,
    rebuild: Rc<RefCell<Option<flui_view::RebuildHandle>>>,
}

impl flui_view::View for Gap {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }
}

impl flui_view::StatefulView for Gap {
    type State = GapState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        GapState(Rc::clone(&self.rebuild))
    }
}

struct GapState(Rc<RefCell<Option<flui_view::RebuildHandle>>>);

impl flui_view::ViewState<Gap> for GapState {
    fn init_state(&mut self, ctx: &dyn flui_view::LifecycleContext) {
        *self.0.borrow_mut() = Some(ctx.rebuild_handle());
    }

    fn build(&self, view: &Gap, _ctx: &dyn BuildContext) -> impl flui_view::IntoView {
        SizedBox::new(view.width.get(), 10.0)
    }
}

/// Text narrowed by a sibling, with no build of the area or its text, wraps
/// a tall span off an end's line: the handles rebuild for the shorter line
/// once the frame that laid it out has painted, and a steady layout after
/// it schedules no frame.
///
/// Red-check: rebuild the handles only after their own or their text's build
/// (they keep the tall line).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        self.model.watch_handle_lines();
/// ```
#[test]
pub(crate) fn shown_handles_follow_a_relayout_without_a_build() {
    use flui_painting::typography::TextSpan;
    use flui_widgets::{Expanded, Row, Text};

    let width = Rc::new(Cell::new(0.0));
    let rebuild = Rc::default();
    let marked = Marked::default();
    let tall = TextStyle::new().with_font_size(40.0);
    let text = Text::rich(TextSpan::new("alpha beta ").with_child(TextSpan::styled("GAMMA", tall)));
    let app = WidgetsApp::new(Row::new((
        Gap {
            width: Rc::clone(&width),
            rebuild: Rc::clone(&rebuild),
        },
        Expanded::new(menuless(Column::new((text,))).handles(marked.clone())),
    )));
    let mut scene = HarnessScene::laid_out(app, Rc::default());
    let paragraph = scene.paragraph();
    let line = scene.laid.size(paragraph).height;
    scene.long_press(
        scene.laid.absolute_offset(paragraph) + Offset::new(width_of("alpha be"), line / 2.0),
    );
    assert_eq!(scene.handles(), 2);
    let before = marked.0.borrow().last().expect("built").line_height;
    assert!(
        before > 40.0,
        "the end's line holds the tall span: {before}"
    );

    width.set(300.0);
    rebuild
        .borrow()
        .as_ref()
        .expect("the gap is mounted")
        .schedule(flui_view::RebuildReason::StateChange);
    scene.settle();
    let after = marked.0.borrow().last().expect("built").line_height;
    assert!(after < before / 2.0, "{after} after {before}");

    let built = marked.0.borrow().len();
    scene.settle();
    assert_eq!(
        marked.0.borrow().len(),
        built,
        "a steady layout rebuilds nothing"
    );
    assert!(
        !scene.laid.scheduler().is_frame_scheduled(),
        "a steady layout schedules no frame"
    );
}

/// The touch that long-pressed a word goes on to extend the selection by
/// words as it moves, keeping that word whichever way it goes, and the
/// handles follow; the release ends the extension where it lands.
///
/// Red-check: leave the long press without a drag (the selection stays "beta").
/// ```diff
/// src/text/selection_area/input.rs
/// -            *self.pointer.drag.borrow_mut() = Some(held);
/// +            let _ = held;
/// ```
/// Red-check: report the moves as a pointer's (the cause is not touch).
/// ```diff
/// src/text/selection_area/input.rs
/// -        self.select_from_input(Some(selection), caret, input);
/// -    }
/// +        self.select_from_input(Some(selection), caret, SelectionInput::Pointer);
/// +    }
/// ```
#[test]
pub(crate) fn a_long_press_extends_by_words_as_the_touch_moves() {
    let heard: Heard = Rc::default();
    let causes = Rc::new(RefCell::new(Vec::new()));
    let (recorded, noted) = (Rc::clone(&heard), Rc::clone(&causes));
    let area = menuless(Column::new((Text::new(WORDS),)))
        .handles(Marked::default())
        .on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
            noted.borrow_mut().push(change.cause);
        });
    let mut scene = HarnessScene::laid_out(WidgetsApp::new(area), heard);

    scene.touch(1, Touch::Down, 0, scene.along(width_of("alpha be")));
    scene.laid.pump_for(Duration::from_millis(800));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta"));
    assert_eq!(scene.handles(), 2);

    scene.touch(1, Touch::Move, 900, scene.along(width_of("alpha beta ga")));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    assert_eq!(
        causes.borrow().last(),
        Some(&SelectionChangeCause::User(SelectionInput::Touch))
    );

    scene.touch(1, Touch::Move, 950, scene.along(width_of("al")));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("alpha beta"));

    scene.touch(1, Touch::Up, 1000, scene.along(width_of("alpha beta ga")));
    scene.settle();
    assert_eq!(scene.selected().as_deref(), Some("beta gamma"));
    assert_eq!(scene.handles(), 2);
    assert!(
        publishes_both_handles(&scene.laid, scene.paragraph()),
        "the paragraph reports its handles"
    );
}
