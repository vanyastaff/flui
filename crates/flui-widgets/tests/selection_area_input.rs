//! `SelectionArea` with a mouse and the keyboard: drags and clicks select,
//! Shift extends, keys move the moving end, select all, copy and clear, and a
//! blur dims the highlight. Every position comes from where the texts are laid
//! out.
//!
//! The tests run on the scenario tester, except five that stay on the widget
//! harness (`HarnessScene`), each for a read or a verb the tester does not give;
//! what is missing is listed under ADR-0400 in `docs/gaps.md`:
//!
//! - `keys_extend_select_everything_copy_and_clear` reads the platform clipboard;
//! - `a_blur_dims_the_highlight_and_keeps_the_selection` takes the focus away
//!   from the window's focused element, which no verb does;
//! - `a_drag_ends_where_it_is_released` and `a_panicking_blur_listener_keeps_the_clicked_selection`
//!   and `a_panicking_listener_keeps_what_the_keys_remember` need a pointer
//!   release at a point no move reported, and a panic of the application that a
//!   step takes, which `Tester::perform` and `Tester::press_keys` neither send nor
//!   take (the last two need only the panic).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point};
use flui_interaction::events::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_objects::{RenderEditable, RenderParagraph};
use flui_platform::EventTime;
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
    PointerPosition, PointerPress, PointerRelease, PointerSample, PointerSource,
};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::replay::MouseScript;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer};
use flui_testing::scenario::{
    Headless, Observed, Target, TestWindow, Tester, Unobserved, WindowSpec,
};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, LifecycleContext, ViewExt};
use flui_widgets::{
    Column, EditableText, FieldLines, SelectionArea, Semantics, SizedBox, Text,
    TextEditingController, WidgetsApp,
};

use crate::common::paragraphs::{Shown, paragraphs};
use crate::common::{LaidOut, lay_out, painted_selection, rgba, tight};
use flui_foundation::inspect::Rgba;
use flui_testing::scenario::HeldPointer;

const FIRST: &str = "Hello world";
const SECOND: &str = "Second line";

/// What `on_selection_changed` heard, in order.
pub(crate) type Heard = Rc<RefCell<Vec<Option<String>>>>;

/// A 400 by 300 window.
pub(crate) fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 300))
}

/// The app with an area over `content` that records into `heard`.
fn area(content: impl Into<BoxedView>, heard: &Heard) -> WidgetsApp {
    let recorded = Rc::clone(heard);
    WidgetsApp::new(
        SelectionArea::new(content.into()).on_selection_changed(move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
        }),
    )
}

pub(crate) struct Scene<S = Observed>
where
    Headless<S>: Target,
{
    pub(crate) t: Tester<Headless<S>>,
    heard: Heard,
}

impl Scene {
    /// An area over `content`, in an app that binds the platform shortcuts.
    pub(crate) fn over(content: impl Into<BoxedView>) -> Self {
        Self::in_window(content, window())
    }

    /// [`over`](Self::over) in `window`.
    pub(crate) fn in_window(content: impl Into<BoxedView>, window: TestWindow) -> Self {
        let heard: Heard = Rc::default();
        let t = Tester::mount_in(area(content, &heard), window);
        Self { t, heard }
    }

    /// An area over [`FIRST`] above [`SECOND`].
    fn two_texts() -> Self {
        Self::over(Column::new((Text::new(FIRST), Text::new(SECOND))).boxed())
    }
}

impl Scene<Unobserved> {
    /// [`over`](Scene::over) in a window that collects no semantics.
    pub(crate) fn without_semantics(content: impl Into<BoxedView>) -> Self {
        let heard: Heard = Rc::default();
        let t = Tester::mount_unobserved(area(content, &heard), window());
        Self { t, heard }
    }
}

impl<S> Scene<S>
where
    Headless<S>: Target,
{
    /// The same area over `content` instead, its state kept.
    pub(crate) fn replace(&mut self, content: impl Into<BoxedView>) {
        self.replace_in_one_frame(content);
        self.settle();
    }

    /// [`replace`](Self::replace), with the frame that builds `content` and no other.
    pub(crate) fn replace_in_one_frame(&mut self, content: impl Into<BoxedView>) {
        let app = area(content, &self.heard);
        self.t.replace_root(app);
    }

    /// Press `chord` to the window's focused element.
    pub(crate) fn key(&mut self, chord: &str) {
        let mut keys = Keys::new();
        for key in chord.split('+') {
            keys = keys.down(key);
        }
        for key in chord.rsplit('+') {
            keys = keys.up(key);
        }
        self.t.perform(&Gesture::new().keys(keys).build());
        self.settle();
    }

    /// The laid-out paragraphs, in tree order.
    pub(crate) fn paragraphs(&mut self) -> Vec<Shown> {
        paragraphs(&mut self.t)
    }

    /// The index in [`paragraphs`](Self::paragraphs) of the paragraph
    /// showing `words`.
    pub(crate) fn index_of(&mut self, words: &str) -> usize {
        self.paragraphs()
            .iter()
            .position(|paragraph| paragraph.text.contains(words))
            .expect("a paragraph shows the words")
    }

    /// A point `fraction` of the way across paragraph `index`, at its
    /// vertical middle.
    pub(crate) fn at(&mut self, index: usize, fraction: f64) -> LogicalPoint {
        self.paragraphs()[index].at(fraction)
    }

    /// The selected text the listener last heard of.
    pub(crate) fn selected(&self) -> Option<String> {
        self.heard.borrow().last().cloned().flatten()
    }

    /// The part of paragraph `index` that paints highlighted.
    pub(crate) fn painted(&mut self, index: usize) -> Option<std::ops::Range<usize>> {
        self.paragraphs()[index].selection.clone()
    }

    pub(crate) fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    pub(crate) fn drag(&mut self, from: LogicalPoint, to: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::mouse(from)
                        .press(flui_protocol::input::PointerButton::Primary)
                        .move_to(to, Duration::from_millis(128))
                        .release(flui_protocol::input::PointerButton::Primary),
                )
                .build(),
        );
        self.settle();
    }

    /// `count` clicks at `at`, close enough together to count as one
    /// multi-click, then the double-click window closes so that the next
    /// click starts a count of its own.
    pub(crate) fn clicks(&mut self, at: LogicalPoint, count: usize) {
        let mut mouse = Pointer::mouse(at);
        for _ in 0..count {
            mouse = mouse
                .down()
                .hold(Duration::from_millis(16))
                .up()
                .hold(Duration::from_millis(40));
        }
        self.t.perform(&Gesture::new().pointer(mouse).build());
        self.t
            .pump_for(flui_interaction::gesture::DEFAULT_DOUBLE_TAP_TIMEOUT * 2);
        self.settle();
    }

    /// A primary click at `at` with Shift held.
    pub(crate) fn shift_click(&mut self, at: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::mouse(at)
                        .hold(Duration::from_millis(16))
                        .down()
                        .up(),
                )
                .keys(
                    Keys::new()
                        .down("Shift")
                        .hold(Duration::from_millis(16))
                        .hold(Duration::from_millis(16))
                        .hold(Duration::from_millis(16))
                        .up("Shift"),
                )
                .build(),
        );
        self.settle();
    }
}

/// The platform's command chord for `key`, as the app's shortcuts bind it.
fn command(key: &str) -> String {
    // A tree outside a runtime follows the platform-neutral conventions.
    format!("Control+{key}")
}

/// `at` moved by `dx` along the line.
pub(crate) fn shifted(at: LogicalPoint, dx: f64) -> LogicalPoint {
    LogicalPoint::new(at.x + dx, at.y)
}

/// A drag selects across texts and highlights them; a drag back toward its
/// start selects less and keeps the start; a single click clears, and the
/// clear is reported.
///
/// Red-check: never start a drag's selection (nothing is selected).
/// ```diff
/// src/text/selection_area/input.rs
/// -        failure.contain(|| self.drag_selects(pressed, unit));
/// +        let _ = (pressed, unit);
/// ```
#[test]
pub(crate) fn a_drag_selects_across_texts_and_a_click_clears() {
    let mut scene = Scene::two_texts();
    let (from, to) = (scene.at(0, 0.0), scene.at(1, 1.0));
    scene.drag(shifted(from, -2.0), shifted(to, 2.0));
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line")
    );
    assert_eq!(scene.painted(0), Some(0..FIRST.len()));
    assert_eq!(scene.painted(1), Some(0..SECOND.len()));

    let middle = scene.at(0, 0.5);
    scene.drag(shifted(from, -2.0), middle);
    let partial = scene.selected().expect("part of the first text");
    assert!(
        !partial.is_empty() && FIRST.starts_with(&partial) && partial.len() < FIRST.len(),
        "{partial:?}"
    );

    let second = scene.at(1, 0.5);
    scene.clicks(second, 1);
    assert_eq!(scene.painted(0), None);
    assert_eq!(
        scene.heard.borrow().last(),
        Some(&None),
        "the clear is reported"
    );
    scene.t.finish();
}

/// A double click selects a word, a triple click a text, and Shift+click
/// extends from the anchor.
///
/// Red-check: select by character whatever the click count (the double
/// click selects nothing).
/// ```diff
/// src/text/selection_area/input.rs
/// -            2 => Self::Word,
/// -            _ => Self::Text,
/// +            _ => Self::Character,
/// ```
#[test]
pub(crate) fn multi_clicks_select_a_word_or_a_text_and_shift_click_extends() {
    let mut scene = Scene::two_texts();
    let at = scene.at(0, 0.2);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));
    let at = scene.at(1, 0.3);
    scene.clicks(at, 3);
    assert_eq!(scene.selected().as_deref(), Some(SECOND));

    let at = scene.at(0, 0.2);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));
    let end = scene.at(1, 1.0);
    scene.shift_click(shifted(end, 4.0));
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line")
    );
    scene.t.finish();
}

/// A drag reads the texts where they are laid out even with semantics off:
/// in a column laid out upwards, dragging from the top text to the bottom
/// one selects them top first.
///
/// Red-check: order the texts as registered without semantics, not by where
/// they are laid out (the drag selects "Beta" alone, ending before its
/// start).
/// ```diff
/// src/text/selection_area/order.rs
/// -            return flui_semantics::reading_order(&boxes, self.direction)
/// -                .into_iter()
/// -                .map(|at| indices[at])
/// -                .collect();
/// +            return indices;
/// ```
#[test]
pub(crate) fn a_drag_without_semantics_reads_where_the_texts_are_laid_out() {
    use flui_objects::VerticalDirection;

    let heard: Heard = Rc::default();
    let content = Column::new((Text::new("Alpha"), Text::new("Beta")))
        .vertical_direction(VerticalDirection::Up)
        .boxed();
    let mut t = Tester::mount_unobserved(area(content, &heard), window());
    // Tree order: Alpha is paragraph 0, laid out below Beta.
    let all = paragraphs(&mut t);
    let (top, bottom) = (all[1].at(0.0), all[0].at(1.0));
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::mouse(shifted(top, -2.0))
                    .down()
                    .move_to(shifted(bottom, 2.0), Duration::from_millis(128))
                    .up(),
            )
            .build(),
    );
    assert_eq!(
        heard.borrow().last().cloned().flatten().as_deref(),
        Some("Beta\nAlpha")
    );
    t.finish();
}

/// The text [`SECOND`] under a global key, so it moves with the key.
#[derive(Clone, StatefulView)]
pub(crate) struct Moving {
    #[view(key)]
    pub(crate) key: GlobalKey<MovingState>,
}

pub(crate) struct MovingState;

impl StatefulView for Moving {
    type State = MovingState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> MovingState {
        MovingState
    }
}

impl ViewState<Moving> for MovingState {
    fn build(&self, _view: &Moving, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(SECOND)
    }
}

/// A text belongs to the area above it as it moves: out of an area it drops
/// the highlight and the area drops it, and in the next one it is selected
/// there, whether it stood outside both between them or not. The same
/// paragraph shows it throughout.
///
/// Red-check: follow the area at the first build only (the text stays
/// highlighted once it is out).
/// ```diff
/// src/text/text.rs
/// -    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
/// -        SelectionMembership::follow(&mut self.selection, self.links_anchor.as_ref(), ctx);
/// +    fn did_change_dependencies(&mut self, _ctx: &dyn LifecycleContext) {
/// ```
/// Red-check: stay registered with the area it joined first (the other one
/// selects nothing).
/// ```diff
/// src/text/selection_area/membership.rs
/// -            if !Rc::ptr_eq(&membership.registry, &registry) {
/// +            if false {
/// ```
/// Red-check: leave the paragraph selectable as the text leaves (a screen
/// reader is still offered its runs).
/// ```diff
/// src/text/text.rs
/// -                | paragraph.set_selectable(None)
/// ```
#[test]
pub(crate) fn a_text_that_moves_belongs_to_the_area_above_it() {
    #[derive(Clone, Copy, PartialEq)]
    enum Under {
        Left,
        Nothing,
        Right,
    }
    let heard: [Heard; 2] = Default::default();
    let key = GlobalKey::new();
    let view = |under: Under| {
        let moving = |place: Under| {
            if under == place {
                Moving { key: key.clone() }.boxed()
            } else {
                SizedBox::shrink().boxed()
            }
        };
        let area = |place: Under, heard: &Heard| {
            let recorded = Rc::clone(heard);
            SelectionArea::new(Column::new((Text::new(FIRST).boxed(), moving(place))))
                .on_selection_changed(move |_ctx, change| {
                    let text = change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone());
                    recorded.borrow_mut().push(text);
                })
                .boxed()
        };
        WidgetsApp::new(Column::new((
            area(Under::Left, &heard[0]),
            moving(Under::Nothing),
            area(Under::Right, &heard[1]),
        )))
    };
    let mut t = Tester::mount_in(view(Under::Left), window());
    let double_click = |t: &mut Tester| {
        let at = moving_text(t).1.at(0.1);
        let mut mouse = Pointer::mouse(at);
        for _ in 0..2 {
            mouse = mouse
                .down()
                .hold(Duration::from_millis(16))
                .up()
                .hold(Duration::from_millis(40));
        }
        t.perform(&Gesture::new().pointer(mouse).build());
        t.pump_for(flui_interaction::gesture::DEFAULT_DOUBLE_TAP_TIMEOUT * 2);
    };
    let last = |heard: &Heard| heard.borrow().last().cloned().flatten();
    let word = "Second".len();

    double_click(&mut t);
    let (paragraph, shown) = moving_text(&mut t);
    assert_eq!(shown.selection, Some(0..word), "selected in the first area");
    assert!(selectable(&mut t));
    assert_eq!(last(&heard[0]).as_deref(), Some("Second"));

    t.replace_root(view(Under::Nothing));
    t.pump_for(Duration::from_millis(16));
    double_click(&mut t);
    let (alone, shown) = moving_text(&mut t);
    assert_eq!(alone, paragraph, "the paragraph moved with its text");
    assert_eq!(shown.selection, None, "no area selects a text out of it");
    assert!(
        !selectable(&mut t),
        "a text out of an area publishes no runs to select"
    );
    assert_eq!(last(&heard[0]), None, "the first area let it go");

    t.replace_root(view(Under::Right));
    t.pump_for(Duration::from_millis(16));
    double_click(&mut t);
    let (joined, shown) = moving_text(&mut t);
    assert_eq!(joined, paragraph, "the paragraph moved with its text");
    assert_eq!(
        shown.selection,
        Some(0..word),
        "selected in the second area"
    );
    assert_eq!(last(&heard[0]), None);
    assert_eq!(last(&heard[1]).as_deref(), Some("Second"));

    t.replace_root(view(Under::Left));
    t.pump_for(Duration::from_millis(16));
    let (moved, shown) = moving_text(&mut t);
    assert_eq!(moved, paragraph, "the paragraph moved with its text");
    assert_eq!(shown.selection, None, "the second area let it go");
    assert_eq!(last(&heard[1]), None);
    double_click(&mut t);
    let (_, shown) = moving_text(&mut t);
    assert_eq!(shown.selection, Some(0..word), "selected in the first area");
    assert_eq!(last(&heard[0]).as_deref(), Some("Second"));
    assert_eq!(last(&heard[1]), None);
    t.finish();
}

/// A text whose links open is selected with the pointer like any other: the
/// area reads the glyphs of the paragraph its links read them of.
///
/// Red-check: give the area an anchor of its own, which the paragraph does
/// not publish into (nothing is selected).
/// ```diff
/// src/text/selection_area/membership.rs
/// -            subtree: anchor.cloned().unwrap_or_default(),
/// +            subtree: SubtreeAnchor::default(),
/// ```
#[test]
pub(crate) fn a_text_with_links_is_selected_with_the_pointer() {
    use flui_painting::typography::TextSpan;

    let opened = Rc::new(RefCell::new(0));
    let count = Rc::clone(&opened);
    let linked = Text::rich(
        TextSpan::new("Hello ").with_child(TextSpan::new("world").with_link("app://world")),
    )
    .on_link(move |_ctx, _link| *count.borrow_mut() += 1);
    let mut scene = Scene::over(Column::new((linked, Text::new(SECOND))).boxed());

    let at = scene.at(0, 0.2);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));
    assert_eq!(scene.painted(0), Some(0.."Hello".len()));

    let (from, to) = (scene.at(0, 0.0), scene.at(1, 1.0));
    scene.drag(shifted(from, -2.0), shifted(to, 2.0));
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line")
    );
    assert_eq!(scene.painted(0), Some(0..FIRST.len()));
    assert_eq!(*opened.borrow(), 0, "a selection opens no link");
    scene.t.finish();
}

/// A text clipped to its box is pressed only where the box shows it: what stands below the box is
/// the text a press there finds, though lines of the clipped one are laid out as far down.
#[test]
pub(crate) fn a_press_below_a_clipped_text_finds_the_text_there() {
    use flui_painting::typography::TextOverflow;

    const LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix";
    let mut measured = Scene::over(Column::new((Text::new("one"),)).boxed());
    let line = measured.paragraphs()[0].rect.height();
    measured.t.finish();

    let clipped = SizedBox::new(200.0, line).child(Text::new(LINES).overflow(TextOverflow::Clip));
    let mut scene = Scene::over(Column::new((clipped, Text::new(SECOND))).boxed());
    let at = scene.at(1, 0.2);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Second"));
    assert_eq!(
        (scene.painted(0), scene.painted(1)),
        (None, Some(0.."Second".len()))
    );

    let at = scene.at(0, 0.02);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("one"));
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();

    // Where nothing stands below the box, the nearest line that is shown is pressed.
    let clipped = SizedBox::new(200.0, line).child(Text::new(LINES).overflow(TextOverflow::Clip));
    let mut scene = Scene::over(Column::new((clipped, SizedBox::new(200.0, 200.0))).boxed());
    let top = scene.paragraphs()[0].rect.top();
    scene.clicks(LogicalPoint::new(5.0, top + line * 2.5), 2);
    assert_eq!(scene.selected().as_deref(), Some("one"));
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();
}

/// Whether the paragraph that shows [`SECOND`] publishes its runs to select.
fn selectable(t: &mut Tester) -> bool {
    t.frame()
        .read_all::<RenderParagraph, _>(|paragraph: &RenderParagraph| {
            (&*paragraph.plain_text() == SECOND).then(|| paragraph.selectable().is_some())
        })
        .into_iter()
        .find_map(|(_, selectable)| selectable)
        .expect("a paragraph shows the text")
}

/// The render object of the paragraph that shows [`SECOND`], and what it
/// shows.
fn moving_text(t: &mut Tester) -> (RenderId, Shown) {
    let index = paragraphs(t)
        .iter()
        .position(|shown| shown.text == SECOND)
        .expect("a paragraph shows the text");
    let render = t.frame().render_all::<RenderParagraph>()[index].render;
    (render, paragraphs(t).swap_remove(index))
}

/// A text that leaves while holding an end hands that end to the text it
/// leaves beside, keeping the selection's direction even when both ends
/// leave at once; once no selected text is left, the selection clears.
/// Each move is reported.
///
/// Red-check: never move a departed end (the listener keeps the old text).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        self.rebase_drag(held, next.as_ref());
/// +        if next.is_some() {
/// +            return;
/// +        }
/// +        self.rebase_drag(held, next.as_ref());
/// ```
/// Red-check: leave a drag on the text it started on (the selection stops
/// following the pointer once that text leaves).
/// ```diff
/// src/text/selection_area/input.rs
/// -        if held(&current.start) && held(&current.end) {
/// +        if true {
/// ```
#[test]
pub(crate) fn a_removed_text_hands_its_end_to_the_text_beside_it() {
    const THIRD: &str = "Third one";
    // One children type before and after, so the texts that stay keep their
    // elements and only the last one leaves.
    let texts = |words: &[&str]| {
        Column::new(
            words
                .iter()
                .map(|&words| Text::new(words).boxed())
                .collect::<Vec<BoxedView>>(),
        )
        .boxed()
    };
    let three = || texts(&[FIRST, SECOND, THIRD]);
    let two = || texts(&[FIRST, SECOND]);

    for backward in [false, true] {
        let mut scene = Scene::over(three());
        let (from, to) = (scene.at(0, 0.3), scene.at(2, 0.5));
        if backward {
            scene.drag(to, from);
        } else {
            scene.drag(from, to);
        }
        let selected = scene.selected().expect("a drag across three texts");
        let tail = selected.split('\n').next().expect("the first text's part");
        assert!(
            FIRST.ends_with(tail) && tail.len() < FIRST.len(),
            "{selected:?}"
        );

        scene.replace(two());
        let kept = format!("{tail}\n{SECOND}");
        assert_eq!(scene.selected(), Some(kept.clone()), "backward: {backward}");
        assert_eq!(scene.painted(1), Some(0..SECOND.len()));

        // The moving end stays the one the user moved: in the first text
        // when the drag ran backward, at the second text's end otherwise.
        scene.key("Shift+ArrowLeft");
        let moved = scene.selected().expect("still selected");
        if backward {
            assert_eq!(
                moved,
                format!("{}{kept}", &FIRST[FIRST.len() - tail.len() - 1..][..1])
            );
        } else {
            assert_eq!(moved, kept[..kept.len() - 1]);
        }

        scene.replace(SizedBox::shrink().boxed());
        assert_eq!(
            scene.heard.borrow().last(),
            Some(&None),
            "nothing selected is left"
        );
        scene.t.finish();
    }

    // Both ends leave at once: the middle text keeps the selection, still
    // backward, so the moving end is at its start. The outer texts sit in
    // columns of their own, so emptying those leaves the middle text's
    // element in place.
    let nested = |first: bool, third: bool| {
        let around = |words: &'static str, outer: bool| {
            let children: Vec<BoxedView> = if outer {
                vec![Text::new(words).boxed()]
            } else {
                Vec::new()
            };
            Column::new(children).boxed()
        };
        Column::new(vec![
            around(FIRST, first),
            Text::new(SECOND).boxed(),
            around(THIRD, third),
        ])
        .boxed()
    };
    let mut scene = Scene::over(nested(true, true));
    let (first, third) = (scene.index_of(FIRST), scene.index_of(THIRD));
    let (from, to) = (scene.at(third, 0.5), scene.at(first, 0.3));
    scene.drag(from, to);
    scene.replace(nested(false, false));
    assert_eq!(scene.selected().as_deref(), Some(SECOND));
    scene.key("Shift+ArrowRight");
    assert_eq!(
        scene.selected().as_deref(),
        Some(&SECOND[1..]),
        "still backward"
    );
    scene.t.finish();

    // The text a drag started on leaves while the button is held: the drag
    // goes on from the end that stays and follows the pointer to release.
    let mut scene = Scene::over(nested(true, true));
    let (first, second) = (scene.index_of(FIRST), scene.index_of(SECOND));
    let (from, over) = (scene.at(first, 0.3), scene.at(second, 0.5));
    let mouse = HeldPointer::mouse();
    mouse.press(&mut scene.t, from);
    for step in 1..=4_u32 {
        scene.t.pump_for(Duration::from_millis(16));
        let at = LogicalPoint::new(
            from.x + (over.x - from.x) * (f64::from(step) / 4.0),
            from.y + (over.y - from.y) * (f64::from(step) / 4.0),
        );
        mouse.move_to(&mut scene.t, at);
    }
    scene.replace(nested(false, true));
    let third = scene.index_of(THIRD);
    let release = shifted(scene.at(third, 1.0), 2.0);
    mouse.move_to(&mut scene.t, release);
    mouse.release(&mut scene.t);
    scene.settle();
    assert_eq!(
        scene.selected(),
        Some(format!("{SECOND}\n{THIRD}")),
        "the drag follows the pointer after its first text left"
    );
    scene.t.finish();
}

/// A click that selects nothing still makes the area the keys' target, and
/// the keys cross into the next text at the shown end of a text a line
/// limit cuts, never through its hidden tail.
///
/// Red-check: skip the focus request of a click that selects nothing (select
/// all after a single click is not handled).
/// ```diff
/// src/text/selection_area/input.rs
/// -        if !self.focus.has_primary_focus() {
/// +        if !self.focus.has_primary_focus() && selection.is_some() {
/// ```
/// Red-check: step the keys through the whole text (Shift+Right at the shown
/// end selects nothing more).
/// ```diff
/// src/text/selection_area/order.rs
/// -        text.text.get(..text.shown).unwrap_or(&text.text)
/// +        &text.text
/// ```
#[test]
pub(crate) fn a_click_targets_the_keys_which_cross_at_the_shown_end() {
    let mut scene = Scene::two_texts();
    let at = scene.at(1, 0.5);
    scene.clicks(at, 1);
    scene.key(&command("a"));
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line"),
        "select all is handled"
    );
    scene.t.finish();

    let mut scene = Scene::over(
        Column::new((Text::new("Shown\nhidden").max_lines(1), Text::new(SECOND))).boxed(),
    );
    let at = scene.at(0, 0.3);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Shown"));
    scene.key("Shift+ArrowRight");
    assert_eq!(scene.selected().as_deref(), Some("Shown\n"));
    scene.key("Shift+ArrowLeft");
    assert_eq!(scene.selected().as_deref(), Some("Shown"));
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.finish();
}

/// Near the top left of paragraph 0, on its first line.
fn corner(scene: &mut Scene) -> LogicalPoint {
    let rect = scene.paragraphs()[0].rect;
    LogicalPoint::new(rect.left() + 3.0, rect.top() + 3.0)
}

/// The width of "aaaa" in the default style, plus one pixel: a box that wraps
/// "aaaa b aaaa" into three lines, the middle one short.
fn width_of_aaaa() -> f64 {
    let mut measured = Scene::over(Column::new((Text::new("aaaa"),)).boxed());
    let width = measured.paragraphs()[0].rect.width() + 1.0;
    measured.t.finish();
    width
}

/// Consecutive Shift+Down presses keep to the column they started in across
/// a shorter line, and Shift+End at a soft wrap stays on the line it ended:
/// Shift+End again does not move, and Shift+Home returns to that line's
/// start.
///
/// Red-check: take each line step's column from the current caret (the second
/// step lands near the start of the third line).
/// ```diff
/// src/text/selection_area/input.rs
/// -            let column = memory.column.unwrap_or(caret_x);
/// +            let column = caret_x;
/// ```
/// Red-check: resolve a line end downstream (the second Shift+End selects the
/// next line).
/// ```diff
/// src/text/selection_area/input.rs
/// -                next_memory.upstream = end;
/// +                next_memory.upstream = false;
/// ```
/// Red-check: drop a line step's hit affinity (Shift+Home after landing on a
/// wrapped line's end stays put).
/// ```diff
/// src/text/selection_area/input.rs
/// -            upstream: at.affinity == TextAffinity::Upstream,
/// +            upstream: false,
/// ```
/// Red-check: drop the pointer hit's affinity (Shift+Home after a drag to
/// that line's end stays put).
/// ```diff
/// src/text/selection_area/input.rs
/// -            upstream: *extent == hit.at && hit.affinity == TextAffinity::Upstream,
/// +            upstream: false,
/// ```
/// Red-check: keep the old memory when a key leaves the ends where they were
/// (Shift+Down after Shift+End on the short line keeps the first line's
/// column).
/// ```diff
/// src/text/selection_area/mod.rs
/// -        self.caret.set(caret);
/// -        if *self.selection.borrow() == selection {
/// +        if *self.selection.borrow() == selection {
/// @@
/// -        let covered = selection
/// -            .as_ref()
/// -            .and_then(|selection| self.covered(selection));
/// -        let has_selection = covered.as_ref().is_some_and(Coverage::selects_any);
/// +        self.caret.set(caret);
/// +        let covered = selection
/// +            .as_ref()
/// +            .and_then(|selection| self.covered(selection));
/// +        let has_selection = covered.as_ref().is_some_and(Coverage::selects_any);
/// ```
#[test]
pub(crate) fn line_keys_keep_their_column_and_their_line() {
    let mut scene = Scene::over(Column::new((Text::new("abcdefghij\nx\nabcdefghij"),)).boxed());
    let at = corner(&mut scene);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("abcdefghij"));
    for _ in 0..2 {
        scene.key("Shift+ArrowDown");
    }
    assert_eq!(
        scene.selected().as_deref(),
        Some("abcdefghij\nx\nabcdefghij")
    );
    scene.t.finish();
    // Shift+End on the short line keeps the ends but forgets the column.
    let mut scene = Scene::over(Column::new((Text::new("abcdefghij\nx\nabcdefghij"),)).boxed());
    let at = corner(&mut scene);
    scene.clicks(at, 2);
    scene.key("Shift+ArrowDown");
    assert_eq!(scene.selected().as_deref(), Some("abcdefghij\nx"));
    scene.key("Shift+End");
    scene.key("Shift+ArrowDown");
    assert_eq!(scene.selected().as_deref(), Some("abcdefghij\nx\na"));
    scene.t.finish();

    let mut scene = Scene::over(
        Column::new((SizedBox::width(60.0).child(Text::new("aaaa bbbb cccc dddd")),)).boxed(),
    );
    let at = corner(&mut scene);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("aaaa"));
    scene.key("Shift+End");
    let line = scene.selected().expect("the first line");
    assert!(line.starts_with("aaaa") && !line.contains('b'), "{line:?}");
    scene.key("Shift+End");
    assert_eq!(scene.selected(), Some(line), "a second Shift+End stays");
    scene.key("Shift+Home");
    assert_eq!(
        scene.heard.borrow().last(),
        Some(&None),
        "back to the line's start"
    );
    scene.t.finish();

    // Shift+Down onto the end of a shorter wrapped line keeps the end on
    // that line, so Shift+Home returns to its start.
    let width = width_of_aaaa();
    let mut scene =
        Scene::over(Column::new((SizedBox::width(width).child(Text::new("aaaa b aaaa")),)).boxed());
    let at = corner(&mut scene);
    scene.clicks(at, 2);
    scene.key("Shift+End");
    let first = scene.selected().expect("the first line");
    scene.key("Shift+ArrowDown");
    let two = scene.selected().expect("two lines");
    assert_eq!(two, "aaaa b ", "{first:?} then {two:?}");
    scene.key("Shift+Home");
    assert_eq!(
        scene.selected(),
        Some(first.clone()),
        "back to the second line's start"
    );
    scene.t.finish();

    // A drag released past the end of the short line leaves its end on
    // that line too.
    let mut scene =
        Scene::over(Column::new((SizedBox::width(width).child(Text::new("aaaa b aaaa")),)).boxed());
    let rect = scene.paragraphs()[0].rect;
    let past_short_line =
        LogicalPoint::new(rect.left() + width - 1.0, rect.top() + rect.height() / 2.0);
    let start = corner(&mut scene);
    scene.drag(start, past_short_line);
    assert_eq!(scene.selected().as_deref(), Some("aaaa b "));
    scene.key("Shift+Home");
    assert_eq!(
        scene.selected(),
        Some(first),
        "a dragged end goes back to the second line's start"
    );
    scene.t.finish();
}

/// The pointer finds the nearest text by distance on screen: a text scaled
/// down by an ancestor is near where it paints, not where its own
/// coordinates would put it.
///
/// Red-check: compare distances in each text's own coordinates (the double
/// click selects the unscaled text, which is farther on screen).
/// ```diff
/// src/text/selection_area/input.rs
/// -                    let distance = (
/// -                        gap(global.dy, bounds.top(), bounds.bottom()),
/// -                        gap(global.dx, bounds.left(), bounds.right()),
/// -                    );
/// +                    let (x, y) = laid.to_root.try_inverse()?.transform_point(global.dx, global.dy);
/// +                    let distance = (gap(y, 0.0, laid.size.height), gap(x, 0.0, laid.size.width));
/// ```
#[test]
pub(crate) fn the_nearest_text_is_nearest_on_screen() {
    use flui_painting::Alignment;
    use flui_widgets::Transform;

    let mut scene = Scene::over(
        Column::new((
            Transform::scale(0.1, 0.1)
                .alignment(Alignment::TOP_LEFT)
                .child(Text::new("Tiny")),
            Text::new("Plain"),
        ))
        .boxed(),
    );
    let (tiny, plain) = (scene.index_of("Tiny"), scene.index_of("Plain"));
    let all = scene.paragraphs();
    let tiny_bottom = all[tiny].rect.bottom();
    let plain_top = all[plain].rect.top();
    let gap = plain_top - tiny_bottom;
    assert!(gap > 0.0, "the gap lies between the painted texts");
    scene.clicks(LogicalPoint::new(1.0, tiny_bottom + gap * 0.25), 2);
    assert_eq!(scene.selected().as_deref(), Some("Tiny"));
    scene.t.finish();
}

/// With a selection, Esc clears it; with none, Esc reaches the enclosing
/// dismiss, as a modal route's pop would be.
///
/// Red-check: never forward the intent to the enclosing action when nothing is
/// selected (the second Esc dismisses nothing).
/// ```diff
/// src/text/selection_area/input.rs
/// -            Some(enclosing) if enclosing.is_enabled(intent) => enclosing.invoke(ctx, intent),
/// ```
#[test]
pub(crate) fn esc_clears_then_reaches_the_enclosing_dismiss() {
    use flui_widgets::{Actions, CallbackAction, DismissIntent};

    let dismissed = Rc::new(std::cell::Cell::new(0_u32));
    let counted = Rc::clone(&dismissed);
    let heard: Heard = Rc::default();
    let recorded = Rc::clone(&heard);
    let area = SelectionArea::new(Column::new((Text::new(FIRST),)).boxed()).on_selection_changed(
        move |_ctx, change| {
            recorded.borrow_mut().push(
                change
                    .selected
                    .as_ref()
                    .map(|selected| selected.text.clone()),
            );
        },
    );
    let outer = Actions::new(area).action::<DismissIntent>(CallbackAction::new(
        move |_ctx, _: &DismissIntent| counted.set(counted.get() + 1),
    ));
    let t = Tester::mount_in(WidgetsApp::new(outer), window());
    let mut scene = Scene { t, heard };

    let at = scene.at(0, 0.2);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));
    scene.key("Escape");
    assert_eq!(
        scene.heard.borrow().last(),
        Some(&None),
        "the first Esc clears"
    );
    assert_eq!(dismissed.get(), 0, "the clear does not dismiss");
    scene.key("Escape");
    assert_eq!(dismissed.get(), 1, "the second Esc dismisses");
    scene.t.finish();
}

// ============================================================================
// Tests that stay on the widget harness
// ============================================================================

struct HarnessScene {
    laid: LaidOut,
    heard: Heard,
}

impl HarnessScene {
    /// An area over `content`, in an app that binds the platform shortcuts.
    fn over(content: impl Into<BoxedView>) -> Self {
        let heard: Heard = Rc::default();
        let mut laid = lay_out(Self::area(content, &heard), tight(400.0, 300.0));
        laid.pump();
        Self { laid, heard }
    }

    /// The app with an area over `content` that records into `heard`.
    fn area(content: impl Into<BoxedView>, heard: &Heard) -> WidgetsApp {
        let recorded = Rc::clone(heard);
        WidgetsApp::new(SelectionArea::new(content.into()).on_selection_changed(
            move |_ctx, change| {
                recorded.borrow_mut().push(
                    change
                        .selected
                        .as_ref()
                        .map(|selected| selected.text.clone()),
                );
            },
        ))
    }

    /// An area over [`FIRST`] above [`SECOND`].
    fn two_texts() -> Self {
        Self::over(Column::new((Text::new(FIRST), Text::new(SECOND))).boxed())
    }

    /// The laid-out paragraphs, in tree order.
    fn paragraphs(&self) -> Vec<RenderId> {
        self.laid.find_all_by_render_type("RenderParagraph")
    }

    /// The index in [`paragraphs`](Self::paragraphs) of the paragraph
    /// showing `words`.
    fn index_of(&self, words: &str) -> usize {
        self.paragraphs()
            .iter()
            .position(|&paragraph| {
                self.laid
                    .render_node(paragraph)
                    .get::<&str>("text")
                    .is_ok_and(|text| text.contains(words))
            })
            .expect("a paragraph shows the words")
    }

    /// A point `fraction` of the way across paragraph `index`, at its
    /// vertical middle.
    fn at(&self, index: usize, fraction: f64) -> Offset<f64> {
        let paragraph = self.paragraphs()[index];
        let origin = self.laid.absolute_offset(paragraph);
        let size = self.laid.size(paragraph);
        Offset::new(
            origin.dx + size.width * fraction,
            origin.dy + size.height / 2.0,
        )
    }

    /// The selected text the listener last heard of.
    fn selected(&self) -> Option<String> {
        self.heard.borrow().last().cloned().flatten()
    }

    /// The part of paragraph `index` that paints highlighted.
    fn painted(&self, index: usize) -> Option<std::ops::Range<usize>> {
        painted_selection(&self.laid, self.paragraphs()[index])
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.laid.pump_for(Duration::from_millis(16));
        }
    }

    /// `count` clicks at `at`, close enough together to count as one
    /// multi-click.
    fn clicks(&mut self, at: Offset<f64>, count: usize) {
        let mut script = MouseScript::new("clicks");
        for _ in 0..count {
            script = script
                .press(at)
                .wait(Duration::from_millis(16))
                .release()
                .wait(Duration::from_millis(40));
        }
        let script = script.build().expect("every click releases");
        self.laid.replay(&script);
        self.settle();
    }

    /// A primary click at `at` with Shift held.
    fn shift_click(&mut self, at: Offset<f64>) {
        let mouse = PointerSource::new(
            PointerId::try_from(77_u64).expect("a nonzero id"),
            PointerKind::Mouse,
        );
        let sample = PointerSample::new(
            EventTime::from_nanos(0),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        );
        let down = PointerEvent::Down(
            PointerPress::new(mouse, PointerButton::PRIMARY, PointerButtons::NONE, sample)
                .with_modifiers(Modifiers::SHIFT),
        );
        let up = PointerEvent::Up(PointerRelease::new(
            mouse,
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            sample,
        ));
        self.laid.dispatch_pointer_event(&down);
        self.laid.dispatch_pointer_event(&up);
        self.settle();
    }

    fn key(&mut self, key: Key, code: Code, modifiers: Modifiers) -> bool {
        let event: KeyEvent = KeyEventBuilder::new(code)
            .key(key)
            .state(KeyState::Down(KeyPress::First))
            .modifiers(modifiers)
            .build();
        let handled = self
            .laid
            .focus_manager()
            .dispatch_key_event(&event)
            .is_handled();
        self.settle();
        handled
    }

    /// One step of a mouse contact by hand, `millis` into it, for a test
    /// that changes the tree while the button is held.
    fn contact(&mut self, step: Step, millis: u64, at: Offset<f64>) {
        let mouse = PointerSource::new(
            PointerId::try_from(78_u64).expect("a nonzero id"),
            PointerKind::Mouse,
        );
        let sample = PointerSample::new(
            EventTime::from_nanos(millis * 1_000_000),
            PointerPosition::try_new(Point::new(at.dx, at.dy)).expect("finite"),
        );
        let held = PointerButtons::NONE.with(PointerButton::PRIMARY);
        let event = match step {
            Step::Press => PointerEvent::Down(PointerPress::new(
                mouse,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                sample,
            )),
            Step::Move => PointerEvent::Move(PointerMove::new(mouse, held, sample)),
            Step::Release => PointerEvent::Up(PointerRelease::new(
                mouse,
                PointerButton::PRIMARY,
                PointerButtons::NONE,
                sample,
            )),
        };
        self.laid.dispatch_pointer_event(&event);
    }
}

/// A step of [`HarnessScene::contact`].
#[derive(Clone, Copy)]
enum Step {
    Press,
    Move,
    Release,
}

/// The platform's command modifier, as the app's shortcuts bind it.
fn command_modifier() -> Modifiers {
    // A tree outside a runtime follows the platform-neutral conventions.
    Modifiers::CONTROL
}

/// Shift with the arrows and End moves the moving end, crossing into the
/// next text at an edge; the command chords select all and copy, and Esc
/// clears.
///
/// Red-check: ignore Shift+ArrowRight at a text's end (the selection stays
/// "Hello world").
/// ```diff
/// src/text/selection_area/input.rs
/// -            } => ordered.after(rank, byte, size),
/// +            } => ordered
/// +                .after(rank, byte, size)
/// +                .filter(|_| byte < ordered[rank].shown),
/// ```
#[test]
pub(crate) fn keys_extend_select_everything_copy_and_clear() {
    let mut scene = HarnessScene::two_texts();
    scene.clicks(scene.at(0, 0.2), 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));

    let cases = [
        (Key::Named(NamedKey::ArrowRight), Code::ArrowRight, "Hello "),
        (Key::Named(NamedKey::End), Code::End, "Hello world"),
        (
            Key::Named(NamedKey::ArrowRight),
            Code::ArrowRight,
            "Hello world\n",
        ),
        (
            Key::Named(NamedKey::ArrowLeft),
            Code::ArrowLeft,
            "Hello world",
        ),
    ];
    for (key, code, expected) in cases {
        assert!(
            scene.key(key.clone(), code, Modifiers::SHIFT),
            "{key:?} is handled"
        );
        assert_eq!(scene.selected().as_deref(), Some(expected), "after {key:?}");
    }

    let _ = scene.key(Key::character("a"), Code::KeyA, command_modifier());
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line")
    );
    let _ = scene.key(Key::character("c"), Code::KeyC, command_modifier());
    assert_eq!(
        scene.laid.clipboard().text().as_deref(),
        Some("Hello world\nSecond line")
    );
    let _ = scene.key(Key::Named(NamedKey::Escape), Code::Escape, Modifiers::NONE);
    assert_eq!(scene.heard.borrow().last(), Some(&None));
    assert_eq!(scene.painted(0), None);
}

/// A blur keeps the selection and dims its highlight; selecting again
/// brings the active colour back.
///
/// Red-check: always highlight with the active colour (the blurred area still
/// paints it).
/// ```diff
/// src/text/selection_area/mod.rs
/// -                    color: if self.model.focused.get() {
/// -                        style.active
/// -                    } else {
/// -                        style.inactive
/// -                    },
/// +                    color: style.active,
/// ```
#[test]
pub(crate) fn a_blur_dims_the_highlight_and_keeps_the_selection() {
    use flui_widgets::SelectionStyle;

    let style = SelectionStyle::default();
    let mut scene = HarnessScene::two_texts();
    scene.clicks(scene.at(0, 0.2), 2);
    let colour = |scene: &HarnessScene| {
        scene
            .laid
            .render_node(scene.paragraphs()[0])
            .get::<Rgba>("selection_color")
    };
    assert_eq!(colour(&scene), Ok(rgba(style.active)), "focused");

    scene.laid.focus_manager().unfocus();
    scene.settle();
    assert_eq!(colour(&scene), Ok(rgba(style.inactive)), "blurred");
    assert_eq!(scene.painted(0), Some(0..5), "the selection stays");

    scene.clicks(scene.at(0, 0.8), 2);
    assert_eq!(colour(&scene), Ok(rgba(style.active)), "focused again");
}

/// A drag ends where the button is released, even when the release lies
/// past the last move.
///
/// Red-check: end a drag without applying its release position (the selection
/// stops at the last move, inside the first text).
/// ```diff
/// src/text/selection_area/input.rs
/// -                        model.drag_moved(details.global_position, SelectionInput::Pointer);
/// -                        model.drag_ended(SelectionInput::Pointer);
/// +                        model.drag_ended(SelectionInput::Pointer);
/// ```
#[test]
pub(crate) fn a_drag_ends_where_it_is_released() {
    let mut scene = HarnessScene::two_texts();
    let (from, middle) = (scene.at(0, 0.0) + Offset::new(-2.0, 0.0), scene.at(0, 0.5));
    let release = scene.at(1, 1.0) + Offset::new(2.0, 0.0);
    scene.contact(Step::Press, 0, from);
    for step in 1..=4_u32 {
        let at = from + (middle - from) * (f64::from(step) / 4.0);
        scene.laid.pump_for(Duration::from_millis(16));
        scene.contact(Step::Move, u64::from(step) * 16, at);
    }
    scene.contact(Step::Release, 80, release);
    scene.settle();
    assert_eq!(
        scene.selected().as_deref(),
        Some("Hello world\nSecond line")
    );
}

/// A blur listener elsewhere that panics while the area takes the focus
/// back still lets the click's selection commit and be reported, and the
/// panic reaches the caller.
///
/// Red-check: request the focus outside the panic containment (the Shift+click
/// leaves the selection at the word).
/// ```diff
/// src/text/selection_area/input.rs
/// -            failure.contain(|| {
/// -                let _outcome = self.focus.request_focus();
/// -            });
/// +            let _outcome = self.focus.request_focus();
/// ```
#[test]
pub(crate) fn a_panicking_blur_listener_keeps_the_clicked_selection() {
    use flui_interaction::focus::FocusNode;
    use flui_widgets::Focus;

    let armed = Rc::new(std::cell::Cell::new(false));
    let node = FocusNode::with_debug_label("elsewhere");
    let failing = Rc::clone(&armed);
    let elsewhere = Focus::new(SizedBox::new(10.0, 10.0))
        .focus_node(Rc::clone(&node))
        .on_focus_change(move |_ctx, focused| {
            assert!(focused || !failing.get(), "the blur listener fails");
        });
    let mut scene = HarnessScene::over(Column::new((elsewhere, Text::new(FIRST))).boxed());
    let paragraph = scene.index_of(FIRST);
    scene.clicks(scene.at(paragraph, 0.2), 2);
    assert_eq!(scene.selected().as_deref(), Some("Hello"));

    let _outcome = node.request_focus();
    scene.settle();
    armed.set(true);
    let end = scene.at(paragraph, 1.0) + Offset::new(4.0, 0.0);
    let caught = flui_foundation::panic::catch(|| scene.shift_click(end));
    assert!(
        caught.is_err(),
        "the blur listener's panic reaches the caller"
    );
    assert_eq!(scene.selected().as_deref(), Some(FIRST));
}

/// A listener that panics while Shift+End commits at a soft wrap does not
/// cost the end its line: after the panic, Shift+Home still returns to that
/// line's start.
///
/// Red-check: store the keys' memory after the commit returns (the panic skips
/// it, and Shift+Home stays put).
/// ```diff
/// src/text/selection_area/input.rs
/// -                next_memory,
/// -            );
/// +                CaretMemory::default(),
/// +            );
/// +            self.caret.set(next_memory);
/// ```
#[test]
pub(crate) fn a_panicking_listener_keeps_what_the_keys_remember() {
    let measured = HarnessScene::over(Column::new((Text::new("aaaa"),)).boxed());
    let width = measured.laid.size(measured.paragraphs()[0]).width + 1.0;
    let armed = Rc::new(std::cell::Cell::new(false));
    let heard: Heard = Rc::default();
    let (recorded, failing) = (Rc::clone(&heard), Rc::clone(&armed));
    let area = SelectionArea::new(
        Column::new((SizedBox::width(width).child(Text::new("aaaa b aaaa")),)).boxed(),
    )
    .on_selection_changed(move |_ctx, change| {
        recorded.borrow_mut().push(
            change
                .selected
                .as_ref()
                .map(|selected| selected.text.clone()),
        );
        assert!(!failing.get(), "the listener fails");
    });
    let mut laid = lay_out(WidgetsApp::new(area), tight(400.0, 300.0));
    laid.pump();
    let mut scene = HarnessScene { laid, heard };
    let corner = scene.laid.absolute_offset(scene.paragraphs()[0]) + Offset::new(3.0, 3.0);
    scene.clicks(corner, 2);
    assert_eq!(scene.selected().as_deref(), Some("aaaa"));

    armed.set(true);
    let caught = flui_foundation::panic::catch(|| {
        scene.key(Key::Named(NamedKey::End), Code::End, Modifiers::SHIFT)
    });
    armed.set(false);
    assert!(caught.is_err(), "the listener's panic reaches the caller");
    assert_eq!(scene.selected().as_deref(), Some("aaaa "));
    assert!(scene.key(Key::Named(NamedKey::Home), Code::Home, Modifiers::SHIFT));
    assert_eq!(
        scene.heard.borrow().last(),
        Some(&None),
        "back to the line's start"
    );
}

#[test]
pub(crate) fn blank_lines_are_preserved_when_selecting_with_semantics_enabled() {
    let mut scene =
        Scene::over(Column::new((Text::new("Alpha"), Text::new(""), Text::new("Beta"))).boxed());
    let first = scene.index_of("Alpha");
    let last = scene.index_of("Beta");
    let start = scene.at(first, 0.0);
    let end = scene.at(last, 1.0);
    scene.drag(start, end);
    assert_eq!(
        scene.selected().as_deref(),
        Some("Alpha\n\nBeta"),
        "blank paragraph between selected texts stays in joined text with semantics enabled"
    );
}

/// A mouse drag that begins in a field is the field's: it selects there and nothing in the
/// area around it, though it goes on over the area's texts. A drag from a text of the area
/// still selects in it.
///
/// Red-check: leave the field's drag out of the arena.
/// ```diff
/// src/text/editable_text/drag_claim.rs
/// -self.contact.accept();
/// ```
#[test]
pub(crate) fn a_drag_in_a_field_selects_nothing_in_the_area_around_it() {
    for lines in [FieldLines::ONE, FieldLines::many(..)] {
        let controller = TextEditingController::with_text("one two three");
        let field = EditableText::new(controller.clone(), FocusNode::new()).lines(lines);
        let mut scene = Scene::over(
            Column::new((
                Text::new(FIRST),
                SizedBox::width(300.0).child(Semantics::new().label("Field").child(field)),
                Text::new(SECOND),
            ))
            .boxed(),
        );
        let field = scene
            .t
            .frame()
            .only::<RenderEditable>()
            .expect("the page forms one field")
            .rect()
            .expect("the field is laid out and placed");
        let from = LogicalPoint::new(field.left() + 2.0, field.center().y);
        let last = scene.paragraphs().len() - 1;
        let below = scene.at(last, 0.9);
        let mouse = HeldPointer::mouse();
        mouse.press(&mut scene.t, from);
        for to in [
            LogicalPoint::new(from.x + 40.0, from.y),
            LogicalPoint::new(from.x + 80.0, from.y),
            below,
        ] {
            mouse.move_to(&mut scene.t, to);
        }
        mouse.release(&mut scene.t);
        scene.settle();
        assert!(!controller.selection().is_empty(), "the field selects");
        assert_eq!(
            scene.selected().unwrap_or_default(),
            "",
            "the area does not"
        );

        let from = scene.at(0, 0.0);
        mouse.press(&mut scene.t, from);
        for fraction in [0.3, 0.6, 1.0] {
            let to = scene.at(0, fraction);
            mouse.move_to(&mut scene.t, to);
        }
        mouse.release(&mut scene.t);
        scene.settle();
        assert_eq!(scene.selected().unwrap_or_default(), FIRST);
        scene.t.finish();
    }
}
