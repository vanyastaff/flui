//! `SelectionController`: reads and moves a `SelectionArea`'s selection from
//! outside, refuses ends the area does not present, and reports every change
//! with what made it. The tests run on the scenario tester.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::ValueKey;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerButton;
use flui_semantics::{DocumentPosition, DocumentSelection, SemanticsAnchor};
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::prelude::{BuildContext, IntoView, StatelessView};
use flui_widgets::{
    Column, Offstage, SelectError, SelectionArea, SelectionChangeCause, SelectionController,
    SelectionInput, SizedBox, Text, WidgetsApp,
};

use crate::common::paragraphs::paragraph_with;

const FIRST: &str = "Hello world";
const SECOND: &str = "Grüße";

/// What `on_selection_changed` heard, in order.
type Heard = Rc<RefCell<Vec<(Option<String>, SelectionChangeCause)>>>;

/// A 400 by 300 window.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 300))
}

struct Scene {
    t: Tester,
    heard: Heard,
    controller: SelectionController,
    /// How often the controller's listenable notified.
    notified: Rc<Cell<usize>>,
    /// Held for its detach; nothing reads it.
    #[expect(
        dead_code,
        reason = "the listener's subscription detaches at the struct's drop"
    )]
    listening: flui_foundation::Subscription,
}

impl Scene {
    /// An area over [`FIRST`] above [`SECOND`] with a controller.
    fn new() -> Self {
        let heard: Heard = Rc::default();
        let controller = SelectionController::new();
        let notified = Rc::new(Cell::new(0));
        let counter = Rc::clone(&notified);
        let listening = controller
            .listenable()
            .listen(Rc::new(move || counter.set(counter.get() + 1)));
        let app = Self::app(two_texts(), &heard, &controller);
        Self {
            t: Tester::mount_in(app, window()),
            heard,
            controller,
            notified,
            listening,
        }
    }

    fn app(content: BoxedView, heard: &Heard, controller: &SelectionController) -> WidgetsApp {
        let recorded = Rc::clone(heard);
        WidgetsApp::new(
            SelectionArea::new(content)
                .controller(controller.clone())
                .on_selection_changed(move |_ctx, change| {
                    recorded.borrow_mut().push((
                        change
                            .selected
                            .as_ref()
                            .map(|selected| selected.text.clone()),
                        change.cause,
                    ));
                }),
        )
    }

    /// The same area over `content` instead, its state kept.
    fn replace(&mut self, content: BoxedView) {
        let app = Self::app(content, &self.heard, &self.controller);
        self.t.replace_root(app);
        self.settle();
    }

    /// The listener's last report.
    fn last(&self) -> Option<(Option<String>, SelectionChangeCause)> {
        self.heard.borrow().last().cloned()
    }

    /// The bytes of the paragraph showing `words` that paint highlighted.
    fn painted(&mut self, words: &str) -> Option<std::ops::Range<usize>> {
        paragraph_with(&mut self.t, words).selection
    }

    /// A point `fraction` of the way across the paragraph showing `words`.
    fn at(&mut self, words: &str, fraction: f64) -> LogicalPoint {
        paragraph_with(&mut self.t, words).at(fraction)
    }

    fn drag(&mut self, from: LogicalPoint, to: LogicalPoint) {
        let middle = LogicalPoint::new(f64::midpoint(from.x, to.x), f64::midpoint(from.y, to.y));
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::mouse(from)
                        .press(PointerButton::Primary)
                        .move_to(middle, Duration::from_millis(16))
                        .move_to(to, Duration::from_millis(16))
                        .release(PointerButton::Primary),
                )
                .build(),
        );
        self.settle();
    }

    /// Press the chord to the window's focused element.
    fn key(&mut self, chord: &str) {
        self.t.press_keys(&[chord]);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }
}

fn two_texts() -> BoxedView {
    Column::new(vec![Text::new(FIRST).boxed(), Text::new(SECOND).boxed()]).boxed()
}

fn span(anchor: &SemanticsAnchor, from: usize, to: usize) -> DocumentSelection {
    DocumentSelection::new(
        DocumentPosition::new(anchor.clone(), from),
        DocumentPosition::new(anchor.clone(), to),
    )
}

/// A controller lists the texts in reading order, selects a range, every
/// text and nothing, and reads back what the area holds; the area's listener
/// hears each change as programmatic and the controller notifies after each,
/// and a selection the area already holds is no change.
#[test]
pub(crate) fn a_controller_selects_reads_and_clears() {
    let mut scene = Scene::new();
    let texts = scene.controller.texts();
    assert_eq!(texts.len(), 2, "both texts are presented");
    assert_eq!(
        scene.controller.selection(),
        None,
        "nothing is selected yet"
    );

    let hello = span(&texts[0], 0, 5);
    scene
        .controller
        .select(hello.clone())
        .expect("a range of a presented text");
    scene.settle();
    assert_eq!(scene.controller.selection(), Some(hello.clone()));
    assert_eq!(
        scene
            .controller
            .selected_text()
            .map(|selected| selected.text),
        Some("Hello".to_owned())
    );
    assert_eq!(scene.painted(FIRST), Some(0..5), "it paints");
    assert_eq!(
        scene.last(),
        Some((Some("Hello".to_owned()), SelectionChangeCause::Programmatic))
    );
    assert_eq!(
        scene.notified.get(),
        1,
        "the controller notifies the change"
    );

    scene.controller.select(hello).expect("the same range");
    assert_eq!(
        scene.heard.borrow().len(),
        1,
        "the same selection is no change"
    );
    assert_eq!(scene.notified.get(), 1, "nor a notification");

    scene.controller.select_all().expect("attached");
    scene.settle();
    assert_eq!(
        scene.last(),
        Some((
            Some(format!("{FIRST}\n{SECOND}")),
            SelectionChangeCause::Programmatic
        )),
        "every text is selected whole, in reading order"
    );

    scene.controller.clear().expect("attached");
    scene.settle();
    assert_eq!(scene.controller.selection(), None);
    assert_eq!(scene.painted(FIRST), None, "nothing paints");
    assert_eq!(
        scene.last(),
        Some((None, SelectionChangeCause::Programmatic))
    );
    assert_eq!(scene.notified.get(), 3);
    scene.t.finish();
}

/// A controller's selection does not take the focus, so the keys do not
/// reach the area until the user selects in it.
#[test]
pub(crate) fn a_controller_selection_leaves_the_focus_where_it_is() {
    let mut scene = Scene::new();
    let first = scene.controller.texts()[0].clone();
    scene
        .controller
        .select(span(&first, 0, 5))
        .expect("a range");
    scene.settle();
    scene.key("Shift+ArrowRight");
    assert_eq!(
        scene.painted(FIRST),
        Some(0..5),
        "the unfocused area does not take Shift+Right"
    );
    assert_eq!(scene.heard.borrow().len(), 1, "and hears no other change");
    scene.t.finish();
}

/// Ends the area does not present are refused, and so are bytes past a
/// text's end or inside a character; the selection and the listener are
/// left alone. A controller given to no area, or to an area that left, is
/// not attached.
#[test]
pub(crate) fn a_controller_refuses_ends_the_area_does_not_present() {
    let detached = SelectionController::new();
    assert_eq!(
        detached.select(span(&SemanticsAnchor::new(), 0, 0)),
        Err(SelectError::NotAttached)
    );
    assert_eq!(detached.select_all(), Err(SelectError::NotAttached));
    assert_eq!(detached.clear(), Err(SelectError::NotAttached));
    assert_eq!(detached.texts(), Vec::new());

    let mut scene = Scene::new();
    let texts = scene.controller.texts();
    let stranger = SemanticsAnchor::new();
    assert_eq!(
        scene.controller.select(DocumentSelection::new(
            DocumentPosition::new(texts[0].clone(), 0),
            DocumentPosition::new(stranger.clone(), 0),
        )),
        Err(SelectError::UnknownText(stranger))
    );
    // "ü" takes bytes 2..4 of SECOND.
    assert_eq!(
        scene.controller.select(span(&texts[1], 0, 3)),
        Err(SelectError::NotABoundary {
            text: texts[1].clone(),
            byte: 3,
        })
    );
    assert_eq!(
        scene.controller.select(span(&texts[0], 0, FIRST.len() + 1)),
        Err(SelectError::NotABoundary {
            text: texts[0].clone(),
            byte: FIRST.len() + 1,
        })
    );
    scene.settle();
    assert_eq!(scene.controller.selection(), None, "nothing was selected");
    assert!(
        scene.heard.borrow().is_empty(),
        "the listener heard nothing"
    );
    assert_eq!(scene.notified.get(), 0);

    scene
        .controller
        .select(span(&texts[1], 0, 4))
        .expect("a boundary after the two-byte character");
    scene
        .t
        .replace_root(WidgetsApp::new(SizedBox::new(10.0, 10.0)));
    scene.settle();
    assert_eq!(scene.controller.selection(), None, "the area left");
    assert_eq!(
        scene.controller.select(span(&texts[1], 0, 1)),
        Err(SelectError::NotAttached)
    );
    scene.t.finish();
}

/// The listener hears what made each change: a mouse drag, a key, a text
/// that left while holding an end, and a controller.
#[test]
pub(crate) fn the_listener_hears_what_changed_the_selection() {
    let mut scene = Scene::new();
    let (from, to) = (scene.at(FIRST, 0.0), scene.at(SECOND, 1.0));
    scene.drag(from, to);
    assert_eq!(
        scene.last().map(|(_, cause)| cause),
        Some(SelectionChangeCause::User(SelectionInput::Pointer))
    );
    scene.key("Shift+ArrowLeft");
    assert_eq!(
        scene.last().map(|(_, cause)| cause),
        Some(SelectionChangeCause::User(SelectionInput::Keyboard))
    );
    scene.replace(Column::new(vec![Text::new(FIRST).boxed()]).boxed());
    assert_eq!(
        scene.last(),
        Some((Some(FIRST.to_owned()), SelectionChangeCause::TextRemoved)),
        "the end on the text that left moves onto the one that stays"
    );
    scene.controller.clear().expect("attached");
    assert_eq!(
        scene.last().map(|(_, cause)| cause),
        Some(SelectionChangeCause::Programmatic)
    );
    assert_eq!(
        scene.notified.get(),
        scene.heard.borrow().len(),
        "one notification per change"
    );
    scene.t.finish();
}

/// A listener that panics on a controller's change still lets the
/// controller notify; the panic reaches the caller afterwards.
#[test]
pub(crate) fn a_panicking_listener_still_lets_the_controller_notify() {
    let controller = SelectionController::new();
    let notified = Rc::new(Cell::new(0));
    let counter = Rc::clone(&notified);
    let _listening = controller
        .listenable()
        .listen(Rc::new(move || counter.set(counter.get() + 1)));
    let area = SelectionArea::new(two_texts())
        .controller(controller.clone())
        .on_selection_changed(|_ctx, _change| -> () { panic!("the listener fails") });
    let t = Tester::mount_in(WidgetsApp::new(area), window());
    let first = controller.texts()[0].clone();
    let failed = flui_foundation::panic::catch(|| controller.select(span(&first, 0, 5)));
    assert!(failed.is_err(), "the listener's panic reaches the caller");
    assert_eq!(notified.get(), 1, "the controller still notified");
    assert_eq!(
        controller.selection(),
        Some(span(&first, 0, 5)),
        "it is committed"
    );
    t.finish();
}

/// Calls `select_all` on its controller from `build`, keeping the answer.
#[derive(Clone, Debug, StatelessView)]
struct SelectsInBuild {
    controller: SelectionController,
    answer: Rc<RefCell<Option<Result<(), SelectError>>>>,
}

impl StatelessView for SelectsInBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        *self.answer.borrow_mut() = Some(self.controller.select_all());
        SizedBox::new(10.0, 10.0)
    }
}

/// A controller called while an element builds refuses before anything
/// changes: no selection, no report, no notification.
#[test]
pub(crate) fn a_controller_refuses_a_change_during_a_build() {
    let mut scene = Scene::new();
    let answer = Rc::new(RefCell::new(None));
    scene.replace(
        Column::new(vec![
            Text::new(FIRST).boxed(),
            Text::new(SECOND).boxed(),
            SelectsInBuild {
                controller: scene.controller.clone(),
                answer: Rc::clone(&answer),
            }
            .boxed(),
        ])
        .boxed(),
    );
    assert!(
        matches!(*answer.borrow(), Some(Err(SelectError::DuringBuild { .. }))),
        "refused during the build, answered {:?}",
        answer.borrow()
    );
    assert_eq!(scene.controller.selection(), None);
    assert_eq!(*scene.heard.borrow(), Vec::new());
    assert_eq!(scene.notified.get(), 0);
    scene.t.finish();
}

/// A linked text that holds a box of a stated size alone says nothing and is a text of the area all
/// the same, as one that holds a widget is.
#[test]
fn a_link_with_no_words_is_a_text_of_the_area() {
    use flui_painting::typography::{PlaceholderAlignment, PlaceholderSpan, TextSpan};

    let icon = PlaceholderSpan::fixed(20.0, 10.0, PlaceholderAlignment::Baseline);
    let link = TextSpan::with_children(vec![icon]).with_link("app://ada");
    let mut scene = Scene::new();
    let linked = Text::rich(link).on_link(|_, _| {});
    scene.replace(Column::new((Text::new(FIRST), linked)).boxed());
    assert_eq!(scene.controller.texts().len(), 2);
    scene
        .t
        .finish_unchecked("the link has no name, which is the case under test");
}

/// A text the application rewords, puts elsewhere and takes out by its name.
#[derive(Clone, StatelessView)]
struct Named {
    #[view(key)]
    name: ValueKey<&'static str>,
    words: &'static str,
}

impl StatelessView for Named {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.words)
    }
}

/// A column of texts, each its own name.
fn named(names: &[&'static str]) -> BoxedView {
    let texts = names.iter().map(|&words| {
        let name = ValueKey::new(words);
        Named { name, words }.into_view().boxed()
    });
    Column::new(texts.collect::<Vec<_>>()).boxed()
}

/// An end that new words leave inside a character stands before it, for the highlight, the copy and
/// the next key alike.
///
/// Red-check: highlight the bytes of the end as they are.
/// ```diff
/// src/text/selection_area/covered_part.rs
/// -        self.bytes = start..text_boundaries::grapheme_floor(text, end).max(start);
/// +        self.bytes = start..end.min(text.len()).max(start);
/// ```
/// Red-check: go from the end as it is.
/// ```diff
/// src/text/selection_area/input.rs
/// -        let Some(selection) = selection.and_then(|it| self.registry.snap(&it)) else {
/// +        let Some(selection) = selection else {
/// ```
#[test]
pub(crate) fn an_end_inside_a_new_character_stands_before_it() {
    let shown = |words| Column::new(vec![Text::new(words).boxed()]).boxed();
    let mut scene = Scene::new();
    scene.replace(shown("ab"));
    let start = scene.at("ab", 0.0);
    // A click gives the area the keys.
    scene.drag(start, start);
    let text = scene.controller.texts()[0].clone();
    scene.controller.select(span(&text, 0, 1)).expect("a range");
    scene.replace(shown("éb"));
    assert_eq!(scene.controller.selected_text(), None);
    assert_eq!(scene.painted("éb"), None, "nor is half of it highlighted");
    let heard = scene.heard.borrow().len();
    scene.key("Shift+ArrowLeft");
    assert_eq!(scene.heard.borrow().len(), heard, "it is at the start");
    scene.key("Shift+ArrowRight");
    let by_key = SelectionChangeCause::User(SelectionInput::Keyboard);
    assert_eq!(scene.last(), Some((Some("é".to_owned()), by_key)));
    assert_eq!(scene.painted("éb"), Some(0..2));

    // The text of the other end leaves: what was highlighted stays selected.
    let texts = |words: &[&'static str]| {
        let texts = words.iter().map(|&words| Text::new(words).boxed());
        Column::new(texts.collect::<Vec<_>>()).boxed()
    };
    scene.replace(texts(&["ab", "two", "three"]));
    let names = scene.controller.texts();
    let at = |text: usize, byte| DocumentPosition::new(names[text].clone(), byte);
    let across = DocumentSelection::new(at(0, 1), at(2, 2));
    scene.controller.select(across).expect("a range");
    scene.replace(texts(&["éb", "two", "three"]));
    scene.replace(texts(&["éb", "two"]));
    let removed = SelectionChangeCause::TextRemoved;
    assert_eq!(scene.last(), Some((Some("éb\ntwo".to_owned()), removed)));
    scene.t.finish();
}

/// Texts that change places under a selection of several take the part of it they stand in now, as
/// a copy does.
///
/// Red-check: leave each text the part it had.
/// ```diff
/// src/text/selection_area/mod.rs
/// -            this.follow_order();
/// +            let _ = this;
/// ```
#[test]
pub(crate) fn texts_that_change_places_take_their_part_of_the_selection() {
    let mut scene = Scene::new();
    scene.replace(named(&["one", "two", "three", "four"]));
    let texts = scene.controller.texts();
    let at = |text: usize, byte| DocumentPosition::new(texts[text].clone(), byte);
    scene
        .controller
        .select(DocumentSelection::new(at(0, 1), at(2, 2)))
        .expect("a range");
    scene.settle();
    for (order, copy, parts) in [
        (
            ["two", "one", "three", "four"],
            "ne\nth",
            [None, Some(1..3), Some(0..2), None],
        ),
        (
            ["three", "four", "two", "one"],
            "ree\nfour\ntwo\no",
            [Some(2..5), Some(0..4), Some(0..3), Some(0..1)],
        ),
    ] {
        let heard = scene.heard.borrow().len();
        scene.replace(named(&order));
        let copied = scene.controller.selected_text().map(|it| it.text);
        assert_eq!(copied.as_deref(), Some(copy), "{order:?}");
        for (words, part) in order.into_iter().zip(parts) {
            assert_eq!(scene.painted(words), part, "{words} of {order:?}");
        }
        assert_eq!(scene.heard.borrow().len(), heard, "its ends are the same");
    }
    scene.t.finish();
}

/// A text between the ends that is hidden is left out of the copy, and has its part in the first
/// frame that shows it again.
///
/// Red-check: give the parts anew for a text that is hidden.
/// ```diff
/// src/text/selection_area/mod.rs
/// -        self.ordered().iter().all(follows)
/// +        self.ordered().len() == self.parts_order.borrow().len()
/// ```
#[test]
pub(crate) fn a_hidden_text_is_highlighted_in_the_frame_it_is_shown_in() {
    let page = |hides: bool| {
        Column::new((
            Text::new("one"),
            Offstage::new().offstage(hides).child(Text::new("two")),
            Text::new("three"),
        ))
        .boxed()
    };
    let mut scene = Scene::new();
    scene.replace(page(false));
    scene.controller.select_all().expect("attached");
    scene.settle();
    assert_eq!(scene.painted("two"), Some(0..3));

    scene.replace(page(true));
    let copied = scene.controller.selected_text().map(|it| it.text);
    assert_eq!(copied.as_deref(), Some("one\nthree"));

    let shown = Scene::app(page(false), &scene.heard, &scene.controller);
    scene.t.replace_root(shown);
    assert_eq!(scene.painted("two"), Some(0..3));
    scene.t.finish();
}

/// A drag whose first text leaves goes on from the anchor of the selection, also where neither
/// end of it was in that text.
///
/// Red-check: leave the drag on a text that is gone.
/// ```diff
/// src/text/selection_area/mod.rs
/// -            TextsChange::Left(text) => holds_an_end(text) || self.drag_began_in(text),
/// +            TextsChange::Left(text) => holds_an_end(text),
/// ```
#[test]
pub(crate) fn a_drag_goes_on_from_a_selection_its_first_text_held_no_end_of() {
    let mut scene = Scene::new();
    scene.replace(named(&["one", "two", "three"]));
    let mouse = HeldPointer::mouse();
    let (from, to) = (scene.at("two", 0.0), scene.at("two", 1.0));
    mouse.press(&mut scene.t, from);
    mouse.move_to(&mut scene.t, to);
    scene.controller.select_all().expect("attached");
    scene.replace(named(&["one", "three"]));
    let to = scene.at("three", 1.0);
    let short = LogicalPoint::new(to.x - 12.0, to.y);
    mouse.move_to(&mut scene.t, short);
    mouse.release(&mut scene.t);
    scene.settle();
    let (selected, cause) = scene.last().expect("the drag selected");
    let selected = selected.expect("from the first text on");
    assert!(
        selected.starts_with("one\nt") && selected.len() < "one\nthree".len(),
        "{selected:?}"
    );
    assert_eq!(cause, SelectionChangeCause::User(SelectionInput::Pointer));
    scene.t.finish();
}
