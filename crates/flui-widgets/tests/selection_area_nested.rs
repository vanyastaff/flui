//! A text inside a widget that stands among the words of another text, under a
//! `SelectionArea`: it is selected, highlighted, copied and stepped through at its place in the
//! sentence (ADR-0452 §6).

use std::ops::Range;

use flui_foundation::geometry::EdgeInsets;
use flui_objects::MainAxisSize;
use flui_painting::typography::TextOverflow;
use flui_testing::scenario::{Headless, Target};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, LifecycleContext, ViewExt};
use flui_widgets::{Column, InlineContentBuilder, Padding, RichText, Row, SizedBox, Text};

use crate::selection_area_input::{Scene, shifted};

/// What a paragraph's plain text holds where a widget stands.
const CHARACTER: usize = '\u{fffc}'.len_utf8();

const NAME: &str = "Ada";
const BEFORE: &str = "Hello, ";
const AFTER: &str = ", look";
/// The plain text of [`greeting`], with a widget's character for the name.
const GREETING: Range<usize> = 0..BEFORE.len() + CHARACTER + AFTER.len();

/// "Hello, Ada, look", the name a `Text` of its own in `chip`.
fn greeting(chip: impl FnOnce(Text) -> BoxedView) -> Text {
    Text::rich(
        InlineContentBuilder::new()
            .text(BEFORE)
            .widget(chip(Text::new(NAME)))
            .text(AFTER)
            .build(),
    )
}

/// The name with nothing around it.
fn bare(name: Text) -> BoxedView {
    name.boxed()
}

/// `text` at its own size, not stretched over the window.
fn alone(text: impl View) -> BoxedView {
    Column::new(vec![text.boxed()]).boxed()
}

/// Drags over everything the paragraphs with `first` and `last` show.
fn drag_across<S>(scene: &mut Scene<S>, first: &str, last: &str)
where
    Headless<S>: Target,
{
    let (first, last) = (scene.index_of(first), scene.index_of(last));
    let (from, to) = (scene.at(first, 0.0), scene.at(last, 1.0));
    scene.drag(shifted(from, -2.0), shifted(to, 2.0));
}

/// A chip's text lies inside a selection whose ends are on either side of it in its paragraph,
/// and the paragraph alone paints the highlight. An end inside the chip's text gives each text
/// its own part.
#[test]
fn a_text_in_a_chip_is_selected_inside_its_paragraph() {
    let mut scene = Scene::over(alone(greeting(bare)));
    let (host, name) = (scene.index_of("Hello"), scene.index_of(NAME));

    drag_across(&mut scene, "Hello", "Hello");
    assert_eq!(scene.selected().as_deref(), Some("Hello, Ada, look"));
    assert_eq!(scene.painted(host), Some(GREETING));
    assert_eq!(scene.painted(name), None, "the chip is tinted once");

    let (from, to) = (scene.at(host, 0.0), scene.at(name, 1.0));
    scene.drag(shifted(from, -2.0), shifted(to, -1.0));
    assert_eq!(scene.selected().as_deref(), Some("Hello, Ada"));
    assert_eq!(scene.painted(host), Some(0..BEFORE.len()));
    assert_eq!(scene.painted(name), Some(0..NAME.len()));

    let (from, to) = (scene.at(name, 0.0), scene.at(host, 1.0));
    scene.drag(shifted(from, 1.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("Ada, look"));
    assert_eq!(
        scene.painted(host),
        Some(BEFORE.len() + CHARACTER..GREETING.end)
    );
    assert_eq!(scene.painted(name), Some(0..NAME.len()));
    scene.t.finish();
}

/// A selection over two paragraphs copies a chip's text in its sentence, with the one line break
/// between the paragraphs, whether or not the window collects semantics.
#[test]
fn a_text_in_a_chip_is_copied_in_its_place_across_two_paragraphs() {
    fn copies<S>(mut scene: Scene<S>)
    where
        Headless<S>: Target,
    {
        drag_across(&mut scene, "Hello", "Second");
        assert_eq!(
            scene.selected().as_deref(),
            Some("Hello, Ada, look\nSecond")
        );
        let (name, second) = (scene.index_of(NAME), scene.index_of("Second"));
        let (from, to) = (scene.at(name, 0.0), scene.at(second, 1.0));
        scene.drag(shifted(from, 1.0), shifted(to, 2.0));
        assert_eq!(scene.selected().as_deref(), Some("Ada, look\nSecond"));
        scene.t.finish();
    }
    let content = || Column::new((greeting(bare), Text::new("Second"))).boxed();
    copies(Scene::over(content()));
    copies(Scene::without_semantics(content()));
}

/// A press on a chip's text finds that text; one on the space around it finds the paragraph
/// beside the chip.
#[test]
fn a_pointer_over_a_chips_text_hits_that_text() {
    let padded = |name: Text| Padding::new(EdgeInsets::all(20.0)).child(name).boxed();
    let mut scene = Scene::over(alone(greeting(padded)));
    let (host, name) = (scene.index_of("Hello"), scene.index_of(NAME));

    let at = scene.at(name, 0.5);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some(NAME));
    assert_eq!(scene.painted(name), Some(0..NAME.len()));
    assert_eq!(scene.painted(host), None);

    let (from, to) = (scene.at(name, 0.0), scene.at(host, 1.0));
    scene.drag(shifted(from, -15.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("Ada, look"));
    assert_eq!(
        scene.painted(host),
        Some(BEFORE.len()..GREETING.end),
        "the drag began in the paragraph, before the chip"
    );
    assert_eq!(scene.painted(name), None);

    let from = scene.at(name, 1.0);
    scene.drag(shifted(from, 15.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some(AFTER));
    scene.t.finish();
}

/// The keys go into a chip's text and out of it, by character and by word, both ways, and over a
/// chip with no text in one step.
#[test]
fn the_keys_step_through_a_text_in_a_chip() {
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("a ")
            .widget(Text::new("bc"))
            .text(" d")
            .widget(SizedBox::new(10.0, 10.0))
            .text("e")
            .build(),
    )));
    // The part of the paragraph and of the chip's text a selection shows.
    type Parts = (Option<Range<usize>>, Option<Range<usize>>);
    let (host, chip) = (scene.index_of("a "), scene.index_of("bc"));
    let walk = |scene: &mut Scene, chord: &str, steps: &[Parts]| {
        for (step, parts) in steps.iter().enumerate() {
            scene.key(chord);
            let painted = (scene.painted(host), scene.painted(chip));
            assert_eq!(painted, *parts, "{chord}, step {step}");
        }
    };
    let start = scene.at(host, 0.0);
    scene.clicks(shifted(start, 2.0), 2);

    // The double click selects "a".
    // "a ", the chip's three bytes, " d", the box's three bytes, "e".
    let characters: [Parts; 10] = [
        (Some(0..1), None),
        (Some(0..2), None),
        // Into the chip, before its first letter.
        (Some(0..2), None),
        (Some(0..2), Some(0..1)),
        (Some(0..2), Some(0..2)),
        // Out of it: the paragraph highlights the whole of the chip.
        (Some(0..5), None),
        (Some(0..6), None),
        (Some(0..7), None),
        (Some(0..10), None),
        (Some(0..11), None),
    ];
    walk(&mut scene, "Shift+ArrowRight", &characters[1..]);
    assert_eq!(scene.selected().as_deref(), Some("a bc de"));
    let back: Vec<Parts> = characters.iter().rev().skip(1).cloned().collect();
    walk(&mut scene, "Shift+ArrowLeft", &back);

    scene.clicks(shifted(start, 2.0), 2);
    let words: [Parts; 6] = [
        (Some(0..2), None),
        (Some(0..2), None),
        (Some(0..2), Some(0..2)),
        (Some(0..5), None),
        (Some(0..6), None),
        (Some(0..7), None),
    ];
    walk(&mut scene, "Control+Shift+ArrowRight", &words);
    let back: [Parts; 5] = [
        (Some(0..6), None),
        (Some(0..5), None),
        (Some(0..2), Some(0..2)),
        (Some(0..2), None),
        (Some(0..2), None),
    ];
    walk(&mut scene, "Control+Shift+ArrowLeft", &back);
    scene.t.finish();
}

/// A `Text` that keeps its state, its render object and its place in the area as its chip moves.
#[derive(Clone, StatefulView)]
struct Name {
    #[view(key)]
    key: GlobalKey<NameState>,
}

struct NameState;

impl StatefulView for Name {
    type State = NameState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> NameState {
        NameState
    }
}

impl ViewState<Name> for NameState {
    fn build(&self, _view: &Name, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(NAME)
    }
}

/// A chip put in before another moves the other's text on: the order follows the widgets as
/// built last, though the text in the chip that moved joined the area first.
#[test]
fn a_chip_inserted_before_another_moves_its_texts_place() {
    let key = GlobalKey::new();
    let ada = || Name { key: key.clone() };
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("To ")
            .widget(ada())
            .text(".")
            .build(),
    )));
    drag_across(&mut scene, "To", "To");
    assert_eq!(scene.selected().as_deref(), Some("To Ada."));

    scene.replace(alone(Text::rich(
        InlineContentBuilder::new()
            .text("To ")
            .widget(Text::new("Bob"))
            .text(" and ")
            .widget(ada())
            .text(".")
            .build(),
    )));
    drag_across(&mut scene, "To", "To");
    assert_eq!(scene.selected().as_deref(), Some("To Bob and Ada."));
    scene.t.finish();
}

/// Two texts in one chip are apart by a space in the copy, which has no line break in a sentence.
#[test]
fn two_texts_in_one_chip_are_copied_with_a_space() {
    let pair =
        Row::new((Text::new("Ada"), Text::new("Lovelace"))).main_axis_size(MainAxisSize::Min);
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("By ")
            .widget(pair)
            .text(".")
            .build(),
    )));
    drag_across(&mut scene, "By", "By");
    assert_eq!(scene.selected().as_deref(), Some("By Ada Lovelace."));
    scene.t.finish();
}

/// A `RichText` joins no area, so a `Text` in one of its chips is a text of the area's own.
#[test]
fn a_text_in_a_chip_of_a_rich_text_is_a_text_of_its_own() {
    let rich = RichText::new(
        InlineContentBuilder::new()
            .text(BEFORE)
            .widget(Text::new(NAME))
            .text(AFTER)
            .build(),
    );
    let mut scene = Scene::over(Column::new((Text::new("First"), rich)).boxed());
    drag_across(&mut scene, "First", NAME);
    assert_eq!(scene.selected().as_deref(), Some("First\nAda"));
    scene.t.finish();
}

/// The text of a chip an ellipsis hides is not copied, whether or not the window collects
/// semantics, and is again once there is room for it.
#[test]
fn a_text_in_a_chip_an_ellipsis_hides_is_not_copied() {
    let content = |width: f64| {
        let text = Text::rich(
            InlineContentBuilder::new()
                .text("A sentence that takes some room ")
                .widget(Text::new(NAME))
                .build(),
        )
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
        alone(SizedBox::new(width, 40.0).child(text))
    };
    fn copied<S>(mut scene: Scene<S>) -> Option<String>
    where
        Headless<S>: Target,
    {
        drag_across(&mut scene, "sentence", "sentence");
        let copied = scene.selected();
        scene.t.finish();
        copied
    }
    let wide = "A sentence that takes some room Ada";
    assert_eq!(copied(Scene::over(content(380.0))).as_deref(), Some(wide));
    assert_eq!(
        copied(Scene::without_semantics(content(380.0))).as_deref(),
        Some(wide)
    );
    for copied in [
        copied(Scene::over(content(100.0))),
        copied(Scene::without_semantics(content(100.0))),
    ] {
        let copied = copied.expect("the shown part is selected");
        assert!(
            copied.starts_with("A sent") && !copied.contains(NAME),
            "{copied:?}"
        );
    }
}

/// A widget with no text is one position of the text around it: a step crosses it whole.
#[test]
fn a_selection_crosses_an_inline_widget_as_one_position() {
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("a b")
            .widget(SizedBox::new(20.0, 10.0))
            .text("cd")
            .build(),
    )));
    let start = scene.at(0, 0.0);
    scene.clicks(shifted(start, 2.0), 2);
    for end in [2, 3, 3 + CHARACTER, 4 + CHARACTER] {
        scene.key("Shift+ArrowRight");
        assert_eq!(scene.painted(0), Some(0..end));
    }
    for end in [3 + CHARACTER, 3] {
        scene.key("Shift+ArrowLeft");
        assert_eq!(scene.painted(0), Some(0..end));
    }
    scene.t.finish();
}

/// What a selection copies leaves a widget's character out and keeps an object replacement
/// character the application wrote.
#[test]
fn text_copied_across_an_inline_widget_leaves_it_out() {
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("a\u{fffc}b")
            .widget(SizedBox::new(20.0, 10.0))
            .text("c")
            .build(),
    )));
    drag_across(&mut scene, "a", "a");
    assert_eq!(scene.selected().as_deref(), Some("a\u{fffc}bc"));
    scene.key("Control+c");
    assert_eq!(
        scene.t.platform().clipboard().text().as_deref(),
        Some("a\u{fffc}bc")
    );
    scene.t.finish();
}
