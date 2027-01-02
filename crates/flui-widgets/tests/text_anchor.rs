//! Places in a text (ADR-0553) as an application uses them: a [`TextAnchor`] given to a text, a
//! [`TextFollower`] that stands by it in the frame that moves it, and a [`TextAnchorObserver`]
//! that reports it after the frame. What a render object publishes for a place is pinned by the
//! `text_leaders` rows of `flui-objects`, and how a follower resolves by `flui-layer`'s
//! `tests/follower.rs`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_foundation::panic::catch;
use flui_interaction::focus::FocusNode;
use flui_objects::{RenderEditable, RenderParagraph};
use flui_painting::styling::Color;
use flui_painting::typography::{TextBox, TextPosition};
use flui_painting::{Alignment, AlignmentDirectional};
use flui_testing::fixture::SharedSignal;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, ViewExt};
use flui_widgets::{
    Align, AnchoredText, AnimatedBuilder, ColoredBox, CustomScrollView, Directionality,
    EditableText, FieldLines, LeaderPart, Offstage, Padding, Positioned, RawTextField,
    ScrollController, ScrollView, Semantics, SingleChildScrollView, SizedBox, SliverToBoxAdapter,
    Stack, Text, TextAnchor, TextAnchorGeometry, TextAnchorObserver, TextEditingController,
    TextFollower, Transform, WidgetsApp,
};

const MARK: Color = Color::rgb(255, 0, 1);
const SIDE: f64 = 4.0;
const WORDS: &str = "alpha beta gamma";
const BETA: AnchoredText = AnchoredText::Range(6..10);

type Reports = Rc<RefCell<Vec<Option<TextAnchorGeometry>>>>;

fn recording(
    reports: &Reports,
) -> impl Fn(&mut EventContext<'_>, Option<TextAnchorGeometry>) + 'static {
    let reports = Rc::clone(reports);
    move |_ctx, place| reports.borrow_mut().push(place)
}

/// Where `place` stands in the window.
fn in_window(place: &TextAnchorGeometry) -> Rect {
    place
        .to_window
        .expect("no transform hides the place")
        .transform_rect(&place.bounds)
}

/// Where each report put the place, `None` for a place that was gone.
fn places(reports: &Reports) -> Vec<Option<Rect>> {
    let reports = reports.borrow();
    reports
        .iter()
        .map(|place| place.as_ref().map(in_window))
        .collect()
}

fn near(a: Rect, b: Rect) -> bool {
    [
        (a.left(), b.left()),
        (a.top(), b.top()),
        (a.right(), b.right()),
        (a.bottom(), b.bottom()),
    ]
    .into_iter()
    .all(|(a, b)| (a - b).abs() < 0.01)
}

#[track_caller]
fn assert_reported(reports: &Reports, expected: &[Option<Rect>], what: &str) {
    let told = places(reports);
    let same = told.len() == expected.len()
        && told.iter().zip(expected).all(|pair| match pair {
            (Some(told), Some(expected)) => near(*told, *expected),
            (None, None) => true,
            _ => false,
        });
    assert!(same, "{what}: {told:?}, not {expected:?}");
}

/// The mark whose centre stands on the bottom start corner of the place, so that a wrong corner of
/// either shows.
fn mark(anchor: &TextAnchor) -> TextFollower {
    TextFollower::new(
        anchor,
        ColoredBox::new(MARK).child(SizedBox::new(SIDE, SIDE)),
    )
    .child_point(AlignmentDirectional::CENTER)
}

/// `follower` over the page, as an overlay holds it.
fn over(follower: TextFollower) -> BoxedView {
    Positioned::new(follower).left(0.0).top(0.0).boxed()
}

/// `text` at `left` and `top` in the window.
fn at(left: f64, top: f64, text: impl IntoView) -> BoxedView {
    Positioned::new(text).left(left).top(top).boxed()
}

fn page(children: Vec<BoxedView>) -> BoxedView {
    SizedBox::new(600.0, 400.0)
        .child(Stack::new(children))
        .boxed()
}

fn mount(view: BoxedView) -> Tester {
    Tester::mount(Align::new(Alignment::TOP_LEFT).child(view))
}

fn show(t: &mut Tester, view: BoxedView) {
    t.replace_root(Align::new(Alignment::TOP_LEFT).child(view));
}

/// Where the mark is drawn in the frame last shown; `None` while it is hidden.
#[track_caller]
fn marked(t: &mut Tester) -> Option<Point> {
    let drawn = t.frame().draw_list().rects_of(MARK);
    assert!(drawn.len() <= 1, "one mark: {drawn:?}");
    drawn.first().map(Rect::center)
}

#[track_caller]
fn assert_marked(t: &mut Tester, at: Point, what: &str) {
    let drawn = marked(t).unwrap_or_else(|| panic!("{what}: the mark is hidden"));
    assert!(
        (drawn.x - at.x).abs() < 0.01 && (drawn.y - at.y).abs() < 0.01,
        "{what}: the mark is at {drawn:?}, not {at:?}"
    );
}

/// The boxes each paragraph draws its bytes `START..END` in, in the window: what a place is held
/// against, read from the painter and not from the scene.
fn glyphs<const START: usize, const END: usize>(t: &mut Tester) -> Vec<Vec<Rect>> {
    t.frame()
        .read_all::<RenderParagraph, Vec<TextBox>>(|paragraph| {
            paragraph.painter().boxes_for_selection(START, END)
        })
        .into_iter()
        .map(|(geometry, boxes)| {
            let to_window = geometry.to_window.expect("the text is placed");
            boxes
                .iter()
                .map(|part| to_window.transform_rect(&part.rect))
                .collect()
        })
        .collect()
}

fn beta(t: &mut Tester) -> Rect {
    glyphs::<6, 10>(t)[0][0]
}

/// Two texts hold one anchor, as the sides of a cross-fade do: the follower stands by the one it
/// was given to last, and by the other again once that one goes. A text that rebuilds is not given
/// the anchor anew.
#[test]
fn an_anchor_in_two_texts_is_the_newer_ones() {
    let word = TextAnchor::new();
    let reports = Reports::default();
    let view = |newer: bool, older: &str| {
        let text = |words: &str| Text::new(words).anchor(&word, BETA);
        let mut children = vec![
            TextAnchorObserver::new(&word, recording(&reports), SizedBox::shrink()).boxed(),
            over(mark(&word)),
            at(10.0, 20.0, text(older)),
        ];
        children.extend(newer.then(|| at(30.0, 90.0, text(WORDS))));
        page(children)
    };
    let mut t = mount(view(false, WORDS));
    let older = beta(&mut t);
    assert_marked(&mut t, older.bottom_left(), "one text");

    show(&mut t, view(true, WORDS));
    let newer = glyphs::<6, 10>(&mut t)[1][0];
    assert!(newer.top() > older.top() + 50.0, "premise: another place");
    assert_marked(&mut t, newer.bottom_left(), "the newer text");
    show(&mut t, view(true, "alpha beta gamma delta"));
    assert_marked(&mut t, newer.bottom_left(), "the older one rebuilt");

    show(&mut t, view(false, WORDS));
    assert_marked(&mut t, older.bottom_left(), "the older text again");
    assert_reported(
        &reports,
        &[Some(older), Some(newer), Some(older)],
        "one report for each text",
    );
    t.finish();
}

/// An anchor given to one text twice marks the later place; taken from the mounted text it has no
/// place and its follower is hidden, and given back it has one again.
#[test]
fn an_anchor_is_given_to_a_mounted_text_and_taken_from_it() {
    let (word, other) = (TextAnchor::new(), TextAnchor::new());
    let reports = Reports::default();
    let view = |configure: &dyn Fn(Text) -> Text| {
        page(vec![
            TextAnchorObserver::new(&word, recording(&reports), SizedBox::shrink()).boxed(),
            over(mark(&word)),
            at(10.0, 20.0, configure(Text::new(WORDS))),
        ])
    };
    let twice = |text: Text| {
        text.anchor(&word, AnchoredText::Range(0..5))
            .anchor(&word, BETA)
    };
    let mut t = mount(view(&twice));
    let place = beta(&mut t);
    assert_marked(&mut t, place.bottom_left(), "given twice");

    show(&mut t, view(&|text| text.anchor(&other, BETA)));
    assert_eq!(marked(&mut t), None, "taken away");
    show(
        &mut t,
        view(&|text| text.anchor(&other, BETA).anchor(&word, BETA)),
    );
    assert_marked(&mut t, place.bottom_left(), "given back, beside another");
    show(
        &mut t,
        view(&|text| text.anchor(&word, BETA).anchor(&other, BETA)),
    );
    assert_marked(&mut t, place.bottom_left(), "in another order");
    assert_reported(
        &reports,
        &[Some(place), None, Some(place)],
        "another order is no change",
    );
    t.finish();
}

/// Anchors of one text that swap their places in one frame are each where they were told to be.
#[test]
fn anchors_keep_their_own_places_when_their_order_changes() {
    let (first, second) = (TextAnchor::new(), TextAnchor::new());
    let (of_first, of_second) = (Reports::default(), Reports::default());
    let view = |swapped: bool| {
        let text = Text::new(WORDS);
        let alpha = AnchoredText::Range(0..5);
        let text = if swapped {
            text.anchor(&second, alpha).anchor(&first, BETA)
        } else {
            text.anchor(&first, alpha).anchor(&second, BETA)
        };
        page(vec![
            TextAnchorObserver::new(&first, recording(&of_first), SizedBox::shrink()).boxed(),
            TextAnchorObserver::new(&second, recording(&of_second), SizedBox::shrink()).boxed(),
            at(10.0, 20.0, text),
        ])
    };
    let mut t = mount(view(false));
    let (alpha, beta) = (glyphs::<0, 5>(&mut t)[0][0], beta(&mut t));
    show(&mut t, view(true));
    assert_reported(&of_first, &[Some(alpha), Some(beta)], "the first");
    assert_reported(&of_second, &[Some(beta), Some(alpha)], "the second");
    t.finish();
}

/// A text replaced by another in one frame, with the anchor given to the new one, loses no frame:
/// the follower is drawn by the new text in it, and the observer hears the new place alone.
#[test]
fn a_replaced_text_leaves_its_anchor_no_frame_without_a_place() {
    let word = TextAnchor::new();
    let reports = Reports::default();
    let view = |replaced: bool| {
        let text = Text::new(WORDS).anchor(&word, BETA);
        let shown = if replaced {
            Padding::all(30.0).child(text).boxed()
        } else {
            text.boxed()
        };
        page(vec![
            TextAnchorObserver::new(&word, recording(&reports), SizedBox::shrink()).boxed(),
            over(mark(&word)),
            at(10.0, 20.0, shown),
        ])
    };
    let mut t = mount(view(false));
    let before = beta(&mut t);
    show(&mut t, view(true));
    let after = beta(&mut t);
    assert!(after.top() > before.top() + 20.0, "premise: another place");
    assert_marked(&mut t, after.bottom_left(), "the frame of the change");
    assert_reported(&reports, &[Some(before), Some(after)], "one report");
    t.finish();
}

/// A text held by a global key, and moved to another parent by it.
#[derive(Clone, StatefulView)]
struct KeyedText {
    #[view(key)]
    key: GlobalKey<KeyedTextState>,
    text: Text,
}

struct KeyedTextState;

impl StatefulView for KeyedText {
    type State = KeyedTextState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> KeyedTextState {
        KeyedTextState
    }
}

impl ViewState<KeyedText> for KeyedTextState {
    fn build(&self, view: &KeyedText, _ctx: &dyn BuildContext) -> impl IntoView {
        view.text.clone()
    }
}

/// As above for a text that moves to another parent with its state.
#[test]
fn a_reparented_text_leaves_its_anchor_no_frame_without_a_place() {
    let word = TextAnchor::new();
    let reports = Reports::default();
    let key = GlobalKey::<KeyedTextState>::new();
    let view = |second: bool| {
        let keyed_text = KeyedText {
            key: key.clone(),
            text: Text::new(WORDS).anchor(&word, BETA),
        };
        let slot = |held: bool| {
            Padding::all(5.0).child(if held {
                keyed_text.clone().boxed()
            } else {
                SizedBox::shrink().boxed()
            })
        };
        page(vec![
            TextAnchorObserver::new(&word, recording(&reports), SizedBox::shrink()).boxed(),
            over(mark(&word)),
            at(10.0, 20.0, slot(!second)),
            at(10.0, 120.0, slot(second)),
        ])
    };
    let mut t = mount(view(false));
    let before = beta(&mut t);
    show(&mut t, view(true));
    let after = beta(&mut t);
    assert!(after.top() > before.top() + 90.0, "premise: it moved");
    assert_marked(&mut t, after.bottom_left(), "the frame of the move");
    assert_reported(&reports, &[Some(before), Some(after)], "one report");
    t.finish();
}

/// A scroll and a new alignment above an anchored text move the follower in their own frame, turn
/// and scale it with the text, and build nothing for it: the scroll builds no element at all.
#[test]
fn a_follower_moves_with_its_text_and_builds_nothing() {
    let word = TextAnchor::new();
    let scroll = ScrollController::new();
    let text = Text::new(WORDS).anchor(&word, BETA);
    let view = |alignment: Alignment, scale: f64| {
        let sliver = |child: BoxedView| SliverToBoxAdapter::new().child(child).boxed();
        page(vec![
            CustomScrollView::new(vec![
                sliver(SizedBox::new(100.0, 100.0).boxed()),
                sliver(
                    Align::new(alignment)
                        .child(Transform::scale(scale, scale).child(text.clone()))
                        .boxed(),
                ),
                sliver(SizedBox::new(100.0, 2000.0).boxed()),
            ])
            .controller(scroll.clone())
            .boxed(),
            over(mark(&word)),
        ])
    };
    let mut t = mount(view(Alignment::TOP_LEFT, 1.0));
    let still = beta(&mut t);
    assert_marked(&mut t, still.bottom_left(), "at rest");

    scroll.jump_to(35.0).expect("not during a build");
    t.pump();
    let built = t.frame().report().build.elements_built;
    assert_eq!(built, 0, "a scroll builds nothing");
    let scrolled = beta(&mut t);
    assert!((still.top() - scrolled.top() - 35.0).abs() < 0.01);
    assert_marked(&mut t, scrolled.bottom_left(), "scrolled");

    show(&mut t, view(Alignment::TOP_RIGHT, 1.0));
    let aligned = beta(&mut t);
    assert!(aligned.left() > scrolled.left() + 100.0, "premise: aligned");
    assert_marked(&mut t, aligned.bottom_left(), "aligned");

    show(&mut t, view(Alignment::TOP_LEFT, 2.0));
    let scaled = beta(&mut t);
    assert!(scaled.width() > still.width() * 1.9, "premise: scaled");
    assert_marked(&mut t, scaled.bottom_left(), "scaled");
    let side = t.frame().draw_list().rects_of(MARK)[0].width();
    assert!((side - 2.0 * SIDE).abs() < 0.01, "the mark scales: {side}");
    t.finish();
}

/// A viewport of 200 at 100 from the top of the page, with the mark over it and an observer.
fn scrolled_page(
    viewport: impl IntoView,
    follower: TextFollower,
    word: &TextAnchor,
    reports: &Reports,
) -> Tester {
    mount(page(vec![
        at(0.0, 100.0, SizedBox::new(600.0, 200.0).child(viewport)),
        over(follower),
        TextAnchorObserver::new(word, recording(reports), SizedBox::shrink()).boxed(),
    ]))
}

/// A text scrolled out of the clip above it hides the follower, unless it escapes the clips, and
/// the observer still has the place, with a clip that shows nothing of it.
#[test]
fn a_text_behind_a_clip_hides_its_follower_and_keeps_its_place() {
    for escapes in [false, true] {
        let word = TextAnchor::new();
        let reports = Reports::default();
        let scroll = ScrollController::new();
        let follower = if escapes {
            mark(&word).escapes_clips()
        } else {
            mark(&word)
        };
        let viewport = SingleChildScrollView::new()
            .controller(scroll.clone())
            .child(
                Align::new(Alignment::TOP_LEFT)
                    .height_factor(100.0)
                    .child(Text::new(WORDS).anchor(&word, BETA)),
            );
        let mut t = scrolled_page(viewport, follower, &word, &reports);
        let shown = beta(&mut t);
        assert_marked(&mut t, shown.bottom_left(), "in view");
        scroll.jump_to(60.0).expect("not during a build");
        t.pump();
        assert_eq!(marked(&mut t).is_some(), escapes, "scrolled away");
        let away = shown.translate_offset(Offset::new(0.0, -60.0));
        assert_reported(&reports, &[Some(shown), Some(away)], "scrolled away");
        let clip = reports.borrow()[1].as_ref().map(|place| place.clip);
        assert!(clip.is_some_and(|clip| clip.top() >= 100.0), "{clip:?}");
        t.finish();
    }
}

/// A sliver out of its viewport is not painted, so a text in it has no place, for a follower that
/// escapes the clips too, until the sliver is in view again.
#[test]
fn a_text_in_a_sliver_out_of_view_has_no_place() {
    let word = TextAnchor::new();
    let reports = Reports::default();
    let scroll = ScrollController::new();
    let sliver = |child: BoxedView| SliverToBoxAdapter::new().child(child).boxed();
    let viewport = CustomScrollView::new(vec![
        sliver(
            Align::new(Alignment::TOP_LEFT)
                .child(Text::new(WORDS).anchor(&word, BETA))
                .boxed(),
        ),
        sliver(SizedBox::new(100.0, 2000.0).boxed()),
    ])
    .controller(scroll.clone());
    let mut t = scrolled_page(viewport, mark(&word).escapes_clips(), &word, &reports);
    let shown = beta(&mut t);
    for (offset, drawn) in [(60.0, false), (0.0, true)] {
        scroll.jump_to(offset).expect("not during a build");
        t.pump();
        assert_eq!(marked(&mut t).is_some(), drawn, "at {offset}");
    }
    assert_reported(&reports, &[Some(shown), None, Some(shown)], "out and back");
    t.finish();
}

/// A mark at an end of a place stands past the glyphs on the side the script of that end goes on
/// to, whichever script the text around it is in, and covers none of them; `offset` goes that way
/// too.
#[test]
fn a_mark_at_an_end_stands_past_the_glyphs_of_its_script() {
    const HEBREW: &str = "שלום עולם";
    // The first word of each text, and whether its script goes to the right.
    let rows = [
        (WORDS, TextDirection::Ltr, true),
        (WORDS, TextDirection::Rtl, true),
        (HEBREW, TextDirection::Ltr, false),
        (HEBREW, TextDirection::Rtl, false),
    ];
    for (words, direction, to_the_right) in rows {
        for (part, ends) in [(LeaderPart::End, true), (LeaderPart::Start, false)] {
            let word = TextAnchor::new();
            let first = words.find(' ').expect("two words");
            // At the end, the mark's near side stands 3 px on; at the start, its far side 3 px
            // back.
            let (leader, child, forward) = if ends {
                (
                    AlignmentDirectional::CENTER_END,
                    AlignmentDirectional::CENTER_START,
                    3.0,
                )
            } else {
                (
                    AlignmentDirectional::CENTER_START,
                    AlignmentDirectional::CENTER_END,
                    -3.0,
                )
            };
            let mut t = mount(
                Directionality::new(
                    direction,
                    page(vec![
                        at(
                            100.0,
                            20.0,
                            Text::new(words).anchor(&word, AnchoredText::Range(0..first)),
                        ),
                        over(
                            mark(&word)
                                .part(part)
                                .leader_point(leader)
                                .child_point(child)
                                .offset(forward, 0.0),
                        ),
                    ]),
                )
                .boxed(),
            );
            let glyphs = if words == WORDS {
                glyphs::<0, 5>(&mut t)
            } else {
                glyphs::<0, 8>(&mut t)
            }[0][0];
            let gap = 3.0 + SIDE / 2.0;
            let x = if ends == to_the_right {
                glyphs.right() + gap
            } else {
                glyphs.left() - gap
            };
            let what = format!("{words} in {direction:?} at {part:?}");
            assert_marked(&mut t, Point::new(x, glyphs.center().y), &what);
            t.finish();
        }
    }
}

/// On the whole place the start of a follower is that of the ambient direction, `offset` included.
#[test]
fn a_follower_of_the_whole_place_reads_the_ambient_direction() {
    for direction in [TextDirection::Ltr, TextDirection::Rtl] {
        let word = TextAnchor::new();
        let mut t = mount(
            Directionality::new(
                direction,
                page(vec![
                    at(100.0, 20.0, Text::new(WORDS).anchor(&word, BETA)),
                    over(mark(&word).offset(5.0, 2.0)),
                ]),
            )
            .boxed(),
        );
        let place = beta(&mut t);
        let x = match direction {
            TextDirection::Ltr => place.left() + 5.0,
            TextDirection::Rtl => place.right() - 5.0,
        };
        let expected = Point::new(x, place.bottom() + 2.0);
        assert_marked(&mut t, expected, &format!("{direction:?}"));
        t.finish();
    }
}

/// What an observer hears of a place: the standing one when it mounts after the text, `None` when
/// the lines that hold it are cut, the place of the anchor a rebuild names instead, a caret with no
/// box, and nothing in a frame that moves nothing.
#[test]
fn an_observer_hears_the_place_that_stands_and_each_change() {
    let (word, caret) = (TextAnchor::new(), TextAnchor::new());
    let reports = Reports::default();
    let lines = "alpha\nbeta";
    let view = |observed: Option<&TextAnchor>, most: u32| {
        let text = Text::new(lines)
            .max_lines(most)
            .anchor(&word, BETA)
            .anchor(&caret, AnchoredText::Caret(TextPosition::downstream(2)));
        let mut children = vec![at(10.0, 20.0, text)];
        children.extend(observed.map(|anchor| {
            TextAnchorObserver::new(anchor, recording(&reports), SizedBox::shrink()).boxed()
        }));
        page(children)
    };
    let mut t = mount(view(None, 2));
    t.pump();
    let place = beta(&mut t);
    show(&mut t, view(Some(&word), 2));
    assert_reported(&reports, &[Some(place)], "mounted after its text");
    t.settle();
    t.pump();
    show(&mut t, view(Some(&word), 2));
    assert_eq!(reports.borrow().len(), 1, "nothing moved");

    show(&mut t, view(Some(&word), 1));
    show(&mut t, view(Some(&word), 2));
    assert_reported(&reports, &[Some(place), None, Some(place)], "a cut line");

    show(&mut t, view(Some(&caret), 2));
    let told = reports.borrow().last().cloned().flatten();
    let told = told.expect("the caret is drawn");
    assert!(told.parts.fragments.is_empty(), "a caret has no box");
    assert_eq!(told.parts.start, told.parts.end);
    let before = glyphs::<0, 2>(&mut t)[0][0];
    let at = in_window(&told);
    assert!((at.center().x - before.right()).abs() < 1.0, "{at:?}");
    assert!((at.top() - before.top()).abs() < 0.01, "on its line");
    assert_eq!(reports.borrow().len(), 4);
    t.finish();
}

/// A range that breaks elsewhere inside one rectangle is another place: its boxes changed.
#[test]
fn an_observer_hears_of_other_boxes_in_the_same_rectangle() {
    let word = TextAnchor::new();
    let reports = Reports::default();
    // Lines 1 and 3 are the widest, and the break inside the range moves between two others.
    let view = |words: &'static str| {
        page(vec![
            at(
                10.0,
                20.0,
                Text::new(words).anchor(&word, AnchoredText::Range(0..words.len())),
            ),
            TextAnchorObserver::new(&word, recording(&reports), SizedBox::shrink()).boxed(),
        ])
    };
    let mut t = mount(view("mmmmmm\na\nmm"));
    show(&mut t, view("mmmmmm\naa\nm"));
    let reports = reports.borrow();
    let [Some(before), Some(after)] = reports.as_slice() else {
        panic!("two places: {reports:?}");
    };
    assert_eq!(before.bounds, after.bounds, "premise: one rectangle");
    assert_eq!(before.parts.fragments.len(), 3);
    assert_ne!(before.parts.fragments, after.parts.fragments);
    drop(reports);
    t.finish();
}

/// A view that indents its own text by what its callback wrote.
#[derive(Clone, StatefulView)]
struct Moved {
    word: TextAnchor,
    start: SharedSignal<f64>,
    /// How far each report moves the text on, up to `most`.
    step: f64,
    most: f64,
}

struct MovedState {
    left: Signal<f64>,
}

impl StatefulView for Moved {
    type State = MovedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> MovedState {
        MovedState {
            left: self.start.bind(ctx),
        }
    }
}

impl ViewState<Moved> for MovedState {
    fn build(&self, view: &Moved, ctx: &dyn BuildContext) -> impl IntoView {
        let (left, step, most) = (self.left, view.step, view.most);
        TextAnchorObserver::new(
            &view.word,
            move |ctx, _place| {
                left.update(ctx, |left| {
                    if *left < most {
                        *left += step;
                    }
                })
                .expect("written after the frame");
            },
            page(vec![at(
                self.left.get(ctx),
                20.0,
                Text::new(WORDS).anchor(&view.word, BETA),
            )]),
        )
    }
}

/// A callback that moves its own text until it is where it belongs settles there; one that moves it
/// on each time never does, and the report of that names the line that made the anchor.
#[test]
fn a_callback_that_never_settles_is_reported_with_its_anchor() {
    let start = SharedSignal::new(0.0);
    let mut t = Tester::mount(Moved {
        word: TextAnchor::new(),
        start: start.clone(),
        step: 10.0,
        most: 30.0,
    });
    t.settle();
    let settled = beta(&mut t);
    start.set(30.0);
    t.settle();
    assert!(near(settled, beta(&mut t)), "it settled at the last step");
    t.finish();

    let line = line!() + 1;
    let word = TextAnchor::new();
    let mut t = Tester::mount(Moved {
        word,
        start: SharedSignal::new(0.0),
        step: 0.01,
        most: f64::INFINITY,
    });
    let error = t.try_settle().expect_err("it moves in every frame");
    let report = error.to_string();
    assert!(
        report.contains(&format!("text_anchor.rs:{line}")),
        "the report names the anchor made at line {line}: {report}"
    );
    t.finish_unchecked("the application never settles on purpose");
}

/// Two observers of one anchor and one of another, the first of which panics: the frame raises the
/// panic once, the others hear in the next frame, which the lane asks for, and the next move is
/// told to all three.
#[test]
fn a_panicking_observer_leaves_the_others_reporting() {
    let (word, other) = (TextAnchor::new(), TextAnchor::new());
    let panics = Rc::new(Cell::new(false));
    let heard: [Reports; 3] = Default::default();
    let view = |left: f64| {
        let failing = {
            let (reports, panics) = (Rc::clone(&heard[0]), Rc::clone(&panics));
            move |_ctx: &mut EventContext<'_>, place: Option<TextAnchorGeometry>| {
                reports.borrow_mut().push(place);
                assert!(!panics.get(), "observer failure");
            }
        };
        page(vec![
            TextAnchorObserver::new(&word, failing, SizedBox::shrink()).boxed(),
            TextAnchorObserver::new(&word, recording(&heard[1]), SizedBox::shrink()).boxed(),
            TextAnchorObserver::new(&other, recording(&heard[2]), SizedBox::shrink()).boxed(),
            at(
                left,
                20.0,
                Text::new(WORDS)
                    .anchor(&word, BETA)
                    .anchor(&other, AnchoredText::Range(0..5)),
            ),
        ])
    };
    let counts = || heard.each_ref().map(|reports| reports.borrow().len());
    let mut t = mount(view(10.0));
    assert_eq!(counts(), [1, 1, 1]);

    panics.set(true);
    let raised = catch(|| show(&mut t, view(20.0))).expect_err("the panic leaves the frame");
    assert!(
        format!("{raised:?}").contains("observer failure"),
        "{raised:?}"
    );
    assert_eq!(counts(), [2, 1, 1], "the lane stops at the panic");
    panics.set(false);
    t.pump();
    assert_eq!(counts(), [2, 2, 2], "each heard once");
    t.pump();
    show(&mut t, view(30.0));
    t.pump();
    assert_eq!(counts(), [3, 3, 3], "the next move");
    t.finish_unchecked("a frame of the test raised a panic on purpose");
}

/// `text` under two observers of `word`: one that panics while `panics` is set, so that the
/// report of the other is put off to the next frame, and one that records.
fn beside_a_failing_observer(
    word: &TextAnchor,
    panics: &Rc<Cell<bool>>,
    reports: &Reports,
    text: BoxedView,
) -> BoxedView {
    let panics = Rc::clone(panics);
    let failing = move |_ctx: &mut EventContext<'_>, _place: Option<TextAnchorGeometry>| {
        assert!(!panics.get(), "observer failure");
    };
    page(vec![
        TextAnchorObserver::new(word, failing, SizedBox::shrink()).boxed(),
        TextAnchorObserver::new(word, recording(reports), SizedBox::shrink()).boxed(),
        text,
    ])
}

/// A report that another observer's panic put off runs in a frame that replaces the text: the
/// observer hears the new place, and not that the old text is gone.
#[test]
fn a_report_put_off_into_a_replacement_is_the_new_place_alone() {
    let word = TextAnchor::new();
    let (panics, reports) = (Rc::new(Cell::new(false)), Reports::default());
    let view = |left: f64, replaced: bool| {
        let text = Text::new(WORDS).anchor(&word, BETA);
        let text = if replaced {
            Padding::all(30.0).child(text).boxed()
        } else {
            text.boxed()
        };
        beside_a_failing_observer(&word, &panics, &reports, at(left, 20.0, text))
    };
    let mut t = mount(view(10.0, false));
    let before = beta(&mut t);

    panics.set(true);
    let _ = catch(|| show(&mut t, view(20.0, false))).expect_err("the panic leaves the frame");
    panics.set(false);
    assert_eq!(reports.borrow().len(), 1, "premise: the report is put off");
    show(&mut t, view(20.0, true));
    let after = beta(&mut t);
    assert_reported(&reports, &[Some(before), Some(after)], "the replacement");
    t.finish_unchecked("a frame of the test raised a panic on purpose");
}

/// A text that leaves the scene and comes back to the same place before its reports ran is told
/// again: whoever took down what stood by it hears that it is there.
#[test]
fn a_place_left_and_taken_again_before_its_report_is_told() {
    let word = TextAnchor::new();
    let (panics, reports) = (Rc::new(Cell::new(false)), Reports::default());
    let view = |offstage: bool| {
        let text = Text::new(WORDS).anchor(&word, BETA);
        let text = Offstage::new().offstage(offstage).child(text);
        beside_a_failing_observer(&word, &panics, &reports, at(10.0, 20.0, text))
    };
    let mut t = mount(view(false));
    let place = beta(&mut t);

    panics.set(true);
    let _ = catch(|| show(&mut t, view(true))).expect_err("the panic leaves the frame");
    panics.set(false);
    assert_eq!(reports.borrow().len(), 1, "premise: the report is put off");
    show(&mut t, view(false));
    assert_reported(&reports, &[Some(place), Some(place)], "it came back");
    t.finish_unchecked("a frame of the test raised a panic on purpose");
}

/// A rebuild that names another anchor is told where that one is, though it marks the same place;
/// a text replaced by an equal one in its place is no news.
#[test]
fn another_anchor_at_the_same_place_is_told() {
    let anchors = [TextAnchor::new(), TextAnchor::new()];
    let reports = Reports::default();
    let view = |observed: usize, wrapped: bool| {
        let text = Text::new(WORDS)
            .anchor(&anchors[0], BETA)
            .anchor(&anchors[1], BETA);
        let text = if wrapped {
            Padding::all(0.0).child(text).boxed()
        } else {
            text.boxed()
        };
        page(vec![
            TextAnchorObserver::new(&anchors[observed], recording(&reports), SizedBox::shrink())
                .boxed(),
            at(10.0, 20.0, text),
        ])
    };
    let mut t = mount(view(0, false));
    let place = beta(&mut t);
    show(&mut t, view(0, true));
    assert_reported(&reports, &[Some(place)], "an equal text");
    show(&mut t, view(1, true));
    assert_reported(&reports, &[Some(place), Some(place)], "the other anchor");
    t.pump();
    show(&mut t, view(1, true));
    assert_eq!(reports.borrow().len(), 2, "once");
    t.finish();
}

/// A rebuild that names another anchor and is undone before its report ran is no news.
#[test]
fn a_rename_undone_before_its_report_is_not_told() {
    let anchors = [TextAnchor::new(), TextAnchor::new()];
    let (panics, reports) = (Rc::new(Cell::new(false)), Reports::default());
    let view = |observed: usize, left: f64| {
        let text = Text::new(WORDS)
            .anchor(&anchors[0], BETA)
            .anchor(&anchors[1], BETA);
        beside_a_failing_observer(&anchors[observed], &panics, &reports, at(left, 20.0, text))
    };
    let mut t = mount(view(0, 10.0));
    let place = beta(&mut t);

    panics.set(true);
    let _ = catch(|| show(&mut t, view(1, 10.0))).expect_err("the panic leaves the frame");
    panics.set(false);
    assert_eq!(reports.borrow().len(), 1, "premise: the report is put off");
    show(&mut t, view(0, 10.0));
    assert_reported(&reports, &[Some(place)], "named again");
    t.finish_unchecked("a frame of the test raised a panic on purpose");
}

/// One anchor of a text that is swapped for another leaves the one beside it where it is.
#[test]
fn an_anchor_beside_one_that_stays_is_changed() {
    let [stays, word, other] = [(); 3].map(|()| TextAnchor::new());
    let view = |second: &TextAnchor| {
        let text = Text::new(WORDS).anchor(&stays, AnchoredText::Range(0..5));
        page(vec![
            over(mark(&other)),
            at(10.0, 20.0, text.anchor(second, BETA)),
        ])
    };
    let mut t = mount(view(&word));
    assert_eq!(marked(&mut t), None, "nothing has the other anchor");
    show(&mut t, view(&other));
    let place = beta(&mut t);
    assert_marked(&mut t, place.bottom_left(), "the second anchor");
    t.finish();
}

/// The callback of the latest build is told, an anchor without a place renamed to another without
/// one is no news, and neither is an equal text in the place of one that was gone for a while.
#[test]
fn an_observer_is_told_through_its_latest_callback_and_only_of_news() {
    let anchors = [TextAnchor::new(), TextAnchor::new()];
    let (earlier, latest) = (Reports::default(), Reports::default());
    let view = |observed: usize, reports: &Reports, text: Option<(bool, bool)>| {
        let mut children = vec![
            TextAnchorObserver::new(&anchors[observed], recording(reports), SizedBox::shrink())
                .boxed(),
        ];
        children.extend(text.map(|(offstage, wrapped)| {
            let text = Text::new(WORDS).anchor(&anchors[1], BETA);
            let text = if wrapped {
                Padding::all(0.0).child(text).boxed()
            } else {
                text.boxed()
            };
            at(10.0, 20.0, Offstage::new().offstage(offstage).child(text))
        }));
        page(children)
    };
    let mut t = mount(view(0, &earlier, None));
    show(&mut t, view(1, &latest, None));
    assert_reported(&latest, &[], "no place before and none now");

    show(&mut t, view(1, &latest, Some((false, false))));
    let place = beta(&mut t);
    show(&mut t, view(1, &latest, Some((true, false))));
    show(&mut t, view(1, &latest, Some((false, false))));
    let told = [Some(place), None, Some(place)];
    assert_reported(&latest, &told, "shown, hidden and shown");
    show(&mut t, view(1, &latest, Some((false, true))));
    assert_reported(&latest, &told, "an equal text");
    assert_reported(&earlier, &[], "the callback of the build before");
    t.finish();
}

/// A page with the mark of `word` over a focused field, which `anchored` gives its anchor each
/// time the controller tells of a change, as whoever anchors a word of a field does.
fn field(
    text: &str,
    word: &TextAnchor,
    anchored: impl Fn(EditableText, &TextEditingController) -> EditableText + 'static,
) -> (Tester, TextEditingController) {
    let controller = TextEditingController::with_text(text);
    let focus = FocusNode::with_debug_label("field");
    let editable = {
        let (controller, focus) = (controller.clone(), Rc::clone(&focus));
        AnimatedBuilder::new(Rc::new(controller.clone()), move || {
            let field = EditableText::new(controller.clone(), Rc::clone(&focus));
            anchored(field, &controller)
        })
    };
    let labelled = Semantics::new().label("Field").child(editable);
    let mut t = Tester::mount_in(
        WidgetsApp::new(page(vec![
            at(10.0, 20.0, SizedBox::width(200.0).child(labelled)),
            over(mark(word)),
        ])),
        TestWindow::new(WindowSpec::new(600, 400)),
    );
    let _ = focus.request_focus();
    t.settle();
    (t, controller)
}

/// Where the field draws what `read` reads of it, in the window.
fn in_field(t: &mut Tester, read: fn(&RenderEditable) -> Rect) -> Rect {
    let fields = t.frame().read_all::<RenderEditable, Rect>(read);
    let (geometry, rect) = &fields[0];
    geometry
        .to_window
        .expect("the field is placed")
        .transform_rect(rect)
}

/// The caret of a field, anchored from its controller, is where the field draws it while an input
/// method composes: what it composes counts as text.
#[test]
fn an_anchored_caret_stands_where_an_input_method_composes() {
    let word = TextAnchor::new();
    let anchor = word.clone();
    let (mut t, controller) = field("ab", &word, move |field, controller| {
        field.anchor(&anchor, AnchoredText::Caret(controller.caret_position()))
    });
    let caret = |t: &mut Tester| in_field(t, RenderEditable::caret_local_rect);
    let before = caret(&mut t);
    t.compose("ni", None);
    t.settle();
    assert!(controller.composing_range().is_some(), "premise: composing");
    let composing = caret(&mut t);
    assert!(composing.left() > before.left() + 5.0, "premise: it moved");
    let drawn = marked(&mut t).expect("the caret has a place");
    assert!(
        (drawn.x - composing.left()).abs() < 2.0 && (drawn.y - composing.bottom()).abs() < 0.01,
        "the mark is at {drawn:?}, the caret at {composing:?}"
    );
    t.finish();
}

/// A range in an obscured field is where the field draws the dots of its characters, though a
/// character and its dot take different numbers of bytes.
#[test]
fn a_range_in_an_obscured_field_stands_on_its_dots() {
    let word = TextAnchor::new();
    let anchor = word.clone();
    // Characters of two bytes, and dots of three: the third character is at 4..6, its dot at 6..9.
    let (mut t, _controller) = field("éàüñ", &word, move |field, _controller| {
        field
            .obscure_text(true)
            .anchor(&anchor, AnchoredText::Range(4..6))
    });
    let dot = in_field(&mut t, |field| {
        assert_eq!(field.plain_text().len(), 12, "premise: four dots");
        field.boxes_for_range(6..9)[0].rect
    });
    assert_marked(&mut t, dot.bottom_left(), "the third dot");
    t.finish();
}

/// A field of many lines that scrolls inside itself takes the follower of a word along, and hides
/// it with the line.
#[test]
fn a_scroll_inside_a_field_moves_the_follower_of_its_word() {
    let word = TextAnchor::new();
    let anchor = word.clone();
    let text = "aa\nbb\ncc\ndd\nee\nff\ngg\nhh\nii\njj";
    let (mut t, controller) = field(text, &word, move |field, _controller| {
        field
            .lines(FieldLines::many(4..=4))
            .anchor(&anchor, AnchoredText::Range(9..11))
    });
    controller.set_caret_byte_offset(0);
    t.settle();
    let dd = in_field(&mut t, |field| field.boxes_for_range(9..11)[0].rect);
    assert_marked(&mut t, dd.bottom_left(), "the fourth line");

    controller.set_caret_byte_offset(15);
    t.settle();
    let scrolled = in_field(&mut t, |field| field.boxes_for_range(9..11)[0].rect);
    assert!(scrolled.top() < dd.top() - 5.0, "premise: it scrolled");
    assert_marked(&mut t, scrolled.bottom_left(), "scrolled up");

    controller.set_caret_byte_offset(text.len());
    t.settle();
    assert_eq!(marked(&mut t), None, "above the field's edge");
    t.finish();
}

/// An anchor given to a `RawTextField` is in the field it decorates, and follows its view.
#[test]
fn a_raw_text_field_anchors_its_text() {
    let (word, other) = (TextAnchor::new(), TextAnchor::new());
    let controller = TextEditingController::with_text(WORDS);
    let view = |anchor: &TextAnchor| {
        let field = RawTextField::new(controller.clone()).anchor(anchor, BETA);
        let labelled = Semantics::new().label("Field").child(field);
        page(vec![
            at(10.0, 20.0, SizedBox::width(200.0).child(labelled)),
            over(mark(&word)),
        ])
    };
    let mut t = mount(view(&word));
    let beta = in_field(&mut t, |field| field.boxes_for_range(6..10)[0].rect);
    assert_marked(&mut t, beta.bottom_left(), "the word");
    show(&mut t, view(&other));
    assert_eq!(marked(&mut t), None, "given another anchor");
    show(&mut t, view(&word));
    assert_marked(&mut t, beta.bottom_left(), "given back");
    t.finish();
}
