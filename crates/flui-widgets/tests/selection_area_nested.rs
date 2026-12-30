//! A text inside a widget that stands among the words of another text, under a
//! `SelectionArea`: it is selected, highlighted, copied and stepped through at its place in the
//! sentence (ADR-0452 §6).

use std::ops::Range;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::EdgeInsets;
use flui_objects::{CrossAxisAlignment, MainAxisSize};
use flui_painting::typography::{TextOverflow, TextSpan, TextWrap};
use flui_protocol::audit::AuditRule;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role as WireRole;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{Headless, Target, find};
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, LifecycleContext, ViewExt};
use flui_widgets::{
    Column, Directionality, IndexedStack, InlineContentBuilder, Padding, RichText, Row, SizedBox,
    Text,
};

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

/// A selection that begins in a chip's text of the other direction goes by the text around it.
///
/// Red-check: go by the chip's own direction.
/// ```diff
/// src/text/selection_area/input.rs
/// -let (outer, byte) = ordered.outermost(rank, anchor.byte());
/// +let (outer, byte) = (rank, anchor.byte());
/// ```
#[test]
fn an_arrow_from_a_chip_goes_to_a_side_of_the_text_around_it() {
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("a ")
            .widget(Directionality::new(TextDirection::Rtl, Text::new("אב")))
            .text(" d")
            .build(),
    )));
    let chip = scene.index_of("אב");
    let at = scene.at(chip, 0.5);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("אב"));
    for _ in 0..2 {
        scene.key("Shift+ArrowRight");
    }
    assert_eq!(scene.selected().as_deref(), Some("אב "));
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

/// What the copy chord puts on the clipboard.
fn copied<S>(scene: &mut Scene<S>) -> Option<String>
where
    Headless<S>: Target,
{
    scene.key("Control+c");
    scene.t.platform().clipboard().text()
}

/// "`before`, Ada, `after`" above "Second".
fn around_ada(before: &str, after: &str) -> BoxedView {
    let greeting = Text::rich(
        InlineContentBuilder::new()
            .text(before)
            .widget(Text::new(NAME))
            .text(after)
            .build(),
    );
    Column::new((greeting, Text::new("Second"))).boxed()
}

/// The paragraph around a chip that holds an end of the selection highlights what a copy holds,
/// from the chip's place on, whatever its words become.
#[test]
fn a_selection_from_a_chip_follows_an_edit_of_the_text_around_it() {
    let mut scene = Scene::over(around_ada(BEFORE, AFTER));
    let (host, name) = (scene.index_of("Hello"), scene.index_of(NAME));
    let (from, second) = (scene.at(name, 0.0), scene.index_of("Second"));
    let to = scene.at(second, 1.0);
    scene.drag(shifted(from, 1.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("Ada, look\nSecond"));
    let rewordings = [
        ("Hi, ", ", look"),
        ("Good morning, ", ", look at this"),
        ("", "!"),
    ];
    for (before, after) in rewordings {
        scene.replace_in_one_frame(around_ada(before, after));
        let past = before.len() + CHARACTER;
        assert_eq!(scene.painted(host), Some(past..past + after.len()));
        assert_eq!(scene.painted(name), Some(0..NAME.len()));
        assert_eq!(copied(&mut scene), Some(format!("Ada{after}\nSecond")));
    }

    // The other way: up to an end in the chip.
    scene.replace(around_ada(BEFORE, AFTER));
    let (from, to) = (scene.at(host, 0.0), scene.at(name, 0.33));
    scene.drag(shifted(from, -2.0), to);
    assert_eq!(scene.selected().as_deref(), Some("Hello, A"));
    for before in ["Hi, ", "Good morning, "] {
        scene.replace_in_one_frame(around_ada(before, AFTER));
        assert_eq!(scene.painted(host), Some(0..before.len()));
        assert_eq!(copied(&mut scene), Some(format!("{before}A")));
    }
    scene.t.finish();
}

/// An end of the selection stays at its byte of a text whose words change. Where the chip that
/// holds the other end comes to the other side of it, the highlight follows after the frame.
#[test]
fn an_end_in_a_text_whose_chip_passes_it_selects_the_other_way() {
    let mut scene = Scene::over(around_ada("To ", " and more"));
    let (host, name) = (scene.index_of("To "), scene.index_of(NAME));
    let (from, to) = (scene.at(name, 0.33), scene.at(host, 1.0));
    scene.drag(from, shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("da and more"));
    let end = "To ".len() + CHARACTER + " and more".len();
    let before = "To someone who is called ";
    scene.replace(around_ada(before, ""));
    assert_eq!(scene.painted(host), Some(end..before.len()));
    assert_eq!(scene.painted(name), Some(0..1));
    assert_eq!(copied(&mut scene), Some(format!("{}A", &before[end..])));
    scene.t.finish();
}

/// A chip put in before the one that holds the selection's end moves the host's highlight on with
/// that one, in the frame that puts it in.
#[test]
fn a_selection_from_a_chip_follows_a_chip_inserted_before_it() {
    let key = GlobalKey::new();
    let ada = || Name { key: key.clone() };
    let content = |text| Column::new((Text::rich(text), Text::new("Second"))).boxed();
    let one = InlineContentBuilder::new()
        .text("To ")
        .widget(ada())
        .text(".")
        .build();
    let mut scene = Scene::over(content(one));
    let (host, name) = (scene.index_of("To"), scene.index_of(NAME));
    let (from, second) = (scene.at(name, 0.0), scene.index_of("Second"));
    let to = scene.at(second, 1.0);
    scene.drag(shifted(from, 1.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("Ada.\nSecond"));

    let two = InlineContentBuilder::new()
        .text("To ")
        .widget(Text::new("Bob"))
        .text(" and ")
        .widget(ada())
        .text(".")
        .build();
    let past = "To ".len() + CHARACTER + " and ".len() + CHARACTER;
    scene.replace_in_one_frame(content(two));
    assert_eq!(scene.painted(host), Some(past..past + 1));
    assert_eq!(copied(&mut scene).as_deref(), Some("Ada.\nSecond"));
    scene.t.finish();
}

/// A text that joins the texts a selection covers is highlighted as it is copied.
#[test]
fn a_text_that_joins_a_selection_is_highlighted() {
    let chip = |texts: &[&'static str]| {
        let texts: Vec<BoxedView> = texts.iter().map(|text| Text::new(*text).boxed()).collect();
        let row = Row::new(texts).main_axis_size(MainAxisSize::Min);
        alone(Text::rich(
            InlineContentBuilder::new()
                .widget(row)
                .text(" wrote")
                .build(),
        ))
    };
    let mut scene = Scene::over(chip(&["Ada"]));
    let (host, name) = (scene.index_of("wrote"), scene.index_of("Ada"));
    let (from, to) = (scene.at(name, 0.33), scene.at(host, 1.0));
    scene.drag(from, shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("da wrote"));
    scene.replace(chip(&["Ada", "Lovelace"]));
    assert_eq!(copied(&mut scene).as_deref(), Some("da Lovelace wrote"));
    let joined = scene.index_of("Lovelace");
    assert_eq!(scene.painted(joined), Some(0.."Lovelace".len()));
    scene.t.finish();
}

/// A chip that leaves while its text holds an end of the selection hands the end to the paragraph
/// around it, at the chip's place there; one that holds the whole selection clears it.
#[test]
fn a_chip_that_leaves_hands_its_end_to_the_text_around_it() {
    let without = || {
        let greeting = Text::rich(InlineContentBuilder::new().text("Hello, , look").build());
        Column::new((greeting, Text::new("Second"))).boxed()
    };
    let mut scene = Scene::over(around_ada(BEFORE, AFTER));
    let (host, name) = (scene.index_of("Hello"), scene.index_of(NAME));
    let (from, to) = (scene.at(name, 0.33), scene.at(host, 1.0));
    scene.drag(from, shifted(to, 2.0));
    scene.replace(without());
    assert_eq!(scene.selected().as_deref(), Some(AFTER));
    assert_eq!(
        scene.painted(host),
        Some(BEFORE.len().."Hello, , look".len())
    );

    scene.replace(around_ada(BEFORE, AFTER));
    let (from, to) = (scene.at(host, 0.0), scene.at(name, 0.33));
    scene.drag(shifted(from, -2.0), to);
    scene.replace(without());
    assert_eq!(scene.selected().as_deref(), Some(BEFORE));

    scene.replace(around_ada(BEFORE, AFTER));
    let at = scene.at(name, 0.5);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some(NAME));
    scene.replace(without());
    assert_eq!(scene.selected(), None);
    assert_eq!(scene.painted(host), None);
    scene.t.finish();
}

/// One line of "To Ada and some more words", `width` wide, with an ellipsis for what does not fit.
fn cut_at(width: f64) -> BoxedView {
    let text = Text::rich(
        InlineContentBuilder::new()
            .text("To some of them and ")
            .widget(Text::new(NAME))
            .text(" too")
            .build(),
    )
    .max_lines(1)
    .overflow(TextOverflow::Ellipsis);
    alone(SizedBox::new(width, 40.0).child(text))
}

/// An end of the selection in a chip that an ellipsis comes to hide stands at the chip's place: the
/// rest is still selected, a key moves the end on from there, and the end is where it was once
/// there is room for the chip.
#[test]
fn an_end_in_a_chip_an_ellipsis_hides_stands_at_its_place() {
    fn stands<S>(mut scene: Scene<S>)
    where
        Headless<S>: Target,
    {
        let (host, name) = (scene.index_of("some"), scene.index_of(NAME));
        let before = "To some of them and ";
        let (from, to) = (scene.at(host, 0.0), scene.at(name, 0.33));
        scene.drag(shifted(from, -2.0), to);
        assert_eq!(copied(&mut scene), Some(format!("{before}A")));

        scene.replace(cut_at(90.0));
        assert_eq!(
            copied(&mut scene).as_deref(),
            Some(before),
            "the chip is hidden"
        );
        assert_eq!(scene.painted(host), Some(0..before.len()));

        scene.replace(cut_at(380.0));
        assert_eq!(copied(&mut scene), Some(format!("{before}A")));
        assert_eq!(scene.painted(host), Some(0..before.len()));
        assert_eq!(scene.painted(name), Some(0..1));

        scene.replace(cut_at(90.0));
        scene.key("Shift+ArrowLeft");
        scene.key("Shift+ArrowLeft");
        assert_eq!(copied(&mut scene).as_deref(), Some(before.trim_end()));
        assert_eq!(scene.painted(host), Some(0..before.len() - 1));
        scene.t.finish();
    }
    stands(Scene::over(cut_at(380.0)));
    stands(Scene::without_semantics(cut_at(380.0)));
}

/// A chip that holds the whole selection leaves nothing to copy while an ellipsis hides it, and the
/// next step of a key selects from its place.
#[test]
fn a_selection_inside_a_hidden_chip_holds_nothing() {
    let mut scene = Scene::over(cut_at(380.0));
    let (host, name) = (scene.index_of("some"), scene.index_of(NAME));
    let at = scene.at(name, 0.5);
    scene.clicks(at, 2);
    assert_eq!(copied(&mut scene).as_deref(), Some(NAME));
    scene.replace(cut_at(90.0));
    scene.t.platform().clipboard().set_text("before");
    assert_eq!(
        copied(&mut scene).as_deref(),
        Some("before"),
        "nothing copied"
    );
    assert_eq!(scene.painted(host), None);
    scene.key("Shift+ArrowRight");
    scene.key("Shift+ArrowRight");
    assert_eq!(copied(&mut scene).as_deref(), Some(" "));
    scene.t.finish();
}

/// A chip on a line the paragraph's box clips is under no pointer: a press below the box finds the
/// text that is there, whether the paragraph is a text of the area or a [`RichText`].
#[test]
fn a_pointer_over_a_clipped_chip_hits_what_is_seen_there() {
    fn hits_below<S>(name: &str, mut scene: Scene<S>)
    where
        Headless<S>: Target,
    {
        let (chip, below) = (scene.index_of(NAME), scene.index_of("What"));
        let over = scene.at(chip, 0.5);
        let under = scene.paragraphs()[below].rect;
        assert!(
            over.y > under.top() && over.y < under.bottom(),
            "{name}: the chip lies over the text below: {over:?}, {under:?}"
        );
        scene.clicks(over, 2);
        assert_eq!(scene.painted(chip), None, "{name}");
        let word = scene.painted(below).expect("a word below is selected");
        let word = &"What stands below it"[word];
        assert_eq!(scene.selected().as_deref(), Some(word), "{name}");
        scene
            .t
            .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
        scene.t.finish();
    }
    // The box ends above the chip's line, and in the middle of it.
    let content = |is_text: bool, height: f64| {
        let content = InlineContentBuilder::new()
            .text("One line and ")
            .widget(Text::new(NAME))
            .build();
        let host = if is_text {
            Text::rich(content).overflow(TextOverflow::Clip).boxed()
        } else {
            RichText::new(content).overflow(TextOverflow::Clip).boxed()
        };
        let host = SizedBox::new(90.0, height).child(host);
        Column::new((host, Text::new("What stands below it")))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .boxed()
    };
    for (is_text, height) in [(true, 16.0), (true, 25.0), (false, 16.0), (false, 25.0)] {
        let name = format!("text {is_text}, {height} high");
        hits_below(
            &format!("{name}, observed"),
            Scene::over(content(is_text, height)),
        );
        hits_below(
            &format!("{name}, unobserved"),
            Scene::without_semantics(content(is_text, height)),
        );
    }
}

/// The text of a chip that a `RichText` hides is left out of a selection and found by no pointer,
/// wherever the `RichText` stands: in the area, or in a chip of a text of it.
#[test]
fn a_text_in_a_chip_a_rich_text_hides_is_not_selected() {
    let rich = |width: f64| {
        let text = RichText::new(
            InlineContentBuilder::new()
                .text("A sentence that takes some room ")
                .widget(Text::new(NAME))
                .build(),
        )
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
        SizedBox::new(width, 20.0).child(text).boxed()
    };
    let in_the_area = |width: f64| Column::new((Text::new("First"), rich(width))).boxed();
    let in_a_chip = |width: f64| {
        let chip = InlineContentBuilder::new()
            .text("First")
            .widget(rich(width))
            .build();
        alone(Text::rich(chip))
    };
    fn check<S>(name: &str, mut scene: Scene<S>, all: &str, hidden: bool)
    where
        Headless<S>: Target,
    {
        let chip = scene.index_of(NAME);
        let at = scene.at(chip, 0.5);
        scene.clicks(at, 2);
        let found = (!hidden).then_some(0..NAME.len());
        assert_eq!(scene.painted(chip), found, "{name}");
        scene.key("Control+a");
        assert_eq!(copied(&mut scene).as_deref(), Some(all), "{name}");
        scene.t.finish();
    }
    for (name, content, all) in [
        (
            "in the area",
            &in_the_area as &dyn Fn(f64) -> BoxedView,
            "First\nAda",
        ),
        ("in a chip", &in_a_chip, "FirstAda"),
    ] {
        for (width, all, hidden) in [(100.0, "First", true), (600.0, all, false)] {
            let observed = format!("{name}, {width} wide, observed");
            check(&observed, Scene::over(content(width)), all, hidden);
            let unobserved = format!("{name}, {width} wide, unobserved");
            check(
                &unobserved,
                Scene::without_semantics(content(width)),
                all,
                hidden,
            );
        }
    }
}

/// Every text is selected whole, a chip's in its place.
#[test]
fn select_all_takes_a_text_in_a_chip_in_its_place() {
    let mut scene = Scene::over(Column::new((greeting(bare), Text::new("Second"))).boxed());
    let (host, name) = (scene.index_of("Hello"), scene.index_of(NAME));
    let at = scene.at(host, 0.1);
    scene.clicks(at, 1);
    scene.key("Control+a");
    assert_eq!(
        copied(&mut scene).as_deref(),
        Some("Hello, Ada, look\nSecond")
    );
    assert_eq!(scene.painted(host), Some(GREETING));
    assert_eq!(scene.painted(name), None);
    scene.t.finish();
}

/// Home, End and the line steps take an end in a chip's text from the chip's place in the line of
/// the paragraph around it.
#[test]
fn the_line_keys_take_an_end_in_a_chip_from_its_place_in_the_line() {
    let content = || {
        Column::new((Text::new("Above"), greeting(bare), Text::new("Below")))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .boxed()
    };
    for (chord, expected) in [
        ("Shift+Home", "Hello, A"),
        ("Shift+End", "da, look"),
        ("Shift+ArrowUp", "\nHello, A"),
        ("Shift+ArrowDown", "da, look\nBelow"),
    ] {
        let mut scene = Scene::over(content());
        let name = scene.index_of(NAME);
        let from = scene.at(name, 0.33);
        let to = scene.at(name, 0.66);
        scene.drag(from, to);
        assert_eq!(scene.selected().as_deref(), Some("d"), "{chord}");
        scene.key(chord);
        assert_eq!(scene.selected().as_deref(), Some(expected), "{chord}");
        scene.t.finish();
    }
}

/// A text in a chip of a text in a chip is selected, copied and stepped to in its place.
#[test]
fn a_text_two_chips_deep_is_selected_in_its_place() {
    let inner = || {
        Text::rich(
            InlineContentBuilder::new()
                .text("b")
                .widget(Text::new("c"))
                .text("d")
                .build(),
        )
    };
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("a")
            .widget(inner())
            .text("e")
            .build(),
    )));
    let (outer, middle, deep) = (
        scene.index_of("a"),
        scene.index_of("b"),
        scene.index_of("c"),
    );
    drag_across(&mut scene, "a", "a");
    assert_eq!(scene.selected().as_deref(), Some("abcde"));
    assert_eq!(scene.painted(outer), Some(0..2 + CHARACTER));
    assert_eq!((scene.painted(middle), scene.painted(deep)), (None, None));

    let (from, to) = (scene.at(deep, 0.0), scene.at(outer, 1.0));
    scene.drag(shifted(from, 1.0), shifted(to, 2.0));
    assert_eq!(scene.selected().as_deref(), Some("cde"));
    assert_eq!(scene.painted(outer), Some(1 + CHARACTER..2 + CHARACTER));
    assert_eq!(scene.painted(middle), Some(1 + CHARACTER..2 + CHARACTER));
    assert_eq!(scene.painted(deep), Some(0..1));

    // From the last letter back, one position at a time: into each text and out of it.
    let at = scene.at(outer, 0.95);
    let end = scene.at(outer, 1.0);
    scene.drag(shifted(end, 2.0), at);
    let mut heard = Vec::new();
    for _ in 0..9 {
        scene.key("Shift+ArrowLeft");
        heard.push(scene.selected().unwrap_or_default());
    }
    heard.dedup();
    assert_eq!(heard, ["e", "de", "cde", "bcde", "abcde"]);
    scene.t.finish();
}

/// The keys go from one text in a chip to the next one there, and back.
#[test]
fn the_keys_step_between_two_texts_in_one_chip() {
    let pair = Row::new((Text::new("ab"), Text::new("cd"))).main_axis_size(MainAxisSize::Min);
    let mut scene = Scene::over(alone(Text::rich(
        InlineContentBuilder::new()
            .text("x")
            .widget(pair)
            .text("y")
            .build(),
    )));
    let (host, first, second) = (
        scene.index_of("x"),
        scene.index_of("ab"),
        scene.index_of("cd"),
    );
    let at = scene.at(first, 0.25);
    scene.clicks(at, 2);
    assert_eq!(scene.selected().as_deref(), Some("ab"));
    let mut walk = |chord: &str| {
        scene.key(chord);
        (
            scene.painted(first),
            scene.painted(second),
            scene.painted(host),
        )
    };
    assert_eq!(
        walk("Shift+ArrowRight"),
        (Some(0..2), None, None),
        "to the next text"
    );
    assert_eq!(walk("Shift+ArrowRight"), (Some(0..2), Some(0..1), None));
    assert_eq!(walk("Shift+ArrowRight"), (Some(0..2), Some(0..2), None));
    let past = 1 + CHARACTER;
    assert_eq!(
        walk("Shift+ArrowRight"),
        (Some(0..2), Some(0..2), None),
        "out of the chip"
    );
    assert_eq!(
        walk("Shift+ArrowRight"),
        (Some(0..2), Some(0..2), Some(past..past + 1))
    );
    for expected in [
        (Some(0..2), Some(0..2), None),
        (Some(0..2), Some(0..2), None),
    ] {
        assert_eq!(walk("Shift+ArrowLeft"), expected);
    }
    assert_eq!(walk("Shift+ArrowLeft"), (Some(0..2), Some(0..1), None));
    assert_eq!(walk("Shift+ArrowLeft"), (Some(0..2), None, None));
    assert_eq!(
        walk("Shift+ArrowLeft"),
        (Some(0..2), None, None),
        "into the first text"
    );
    assert_eq!(walk("Shift+ArrowLeft"), (Some(0..1), None, None));
    scene.t.finish();
}

/// Two pages of a stack beneath a heading, one shown.
fn tabs(shown: usize, first: &[&'static str], second: &[&'static str]) -> BoxedView {
    let page = |texts: &[&'static str]| {
        let texts: Vec<BoxedView> = texts.iter().map(|text| Text::new(*text).boxed()).collect();
        Column::new(texts).cross_axis_alignment(CrossAxisAlignment::Start)
    };
    let pages = IndexedStack::new((page(first), page(second))).index(Some(shown));
    Column::new((Text::new("Heading"), pages))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .boxed()
}

/// A text of the page a stack does not show holds an end of the selection there: the texts keep the
/// parts they highlight though others join the area meanwhile, so the page is back with its
/// selection, and a text that then leaves hands its end to what stays highlighted.
#[test]
fn a_selection_on_a_page_that_is_not_shown_stands_as_texts_join() {
    fn stands<S>(over: impl Fn(BoxedView) -> Scene<S>)
    where
        Headless<S>: Target,
    {
        let first = ["Alpha one", "Beta"];
        let mut scene = over(tabs(0, &first, &["Other"]));
        let alpha = scene.index_of("Alpha");
        let at = scene.at(alpha, 0.1);
        scene.clicks(at, 2);
        assert_eq!(copied(&mut scene).as_deref(), Some("Alpha"));
        scene.replace(tabs(1, &first, &["Other"]));
        scene.replace(tabs(1, &first, &["Other", "joins"]));
        scene.replace(tabs(0, &first, &["Other", "joins"]));
        assert_eq!(scene.painted(alpha), Some(0.."Alpha".len()));
        assert_eq!(copied(&mut scene).as_deref(), Some("Alpha"));

        scene.key("Control+a");
        assert_eq!(
            scene.selected().as_deref(),
            Some("Heading\nAlpha one\nBeta")
        );
        scene.replace(tabs(1, &first, &["Other", "joins"]));
        scene.replace(tabs(1, &first, &["Other", "joins", "too"]));
        scene.replace(tabs(1, &[], &["Other", "joins", "too"]));
        assert_eq!(scene.selected().as_deref(), Some("Heading"));
        let heading = scene.index_of("Heading");
        assert_eq!(scene.painted(heading), Some(0.."Heading".len()));
        scene.t.finish();
    }
    stands(Scene::over);
    stands(Scene::without_semantics);
}

/// A chip on a line that a line limit cuts lies in the part its paragraph covers, so it is tinted
/// by the paragraph alone once there is room for it.
#[test]
fn a_chip_past_a_line_limit_is_tinted_once_when_there_is_room_for_it() {
    let content = |width: f64| {
        let text = Text::rich(
            InlineContentBuilder::new()
                .text("To some of them and ")
                .widget(Text::new(NAME))
                .text(" too")
                .build(),
        )
        .max_lines(1);
        let text = SizedBox::new(width, 40.0).child(text);
        Column::new((text, Text::new("Second"))).boxed()
    };
    let mut scene = Scene::over(content(90.0));
    let (host, name) = (scene.index_of("some"), scene.index_of(NAME));
    let at = scene.at(host, 0.1);
    scene.clicks(at, 1);
    scene.key("Control+a");
    let cut = copied(&mut scene).expect("the shown line is selected");
    assert!(!cut.contains(NAME), "the chip is on a cut line: {cut:?}");

    scene.replace(content(380.0));
    let all = "To some of them and Ada too\nSecond";
    assert_eq!(copied(&mut scene).as_deref(), Some(all));
    let whole = "To some of them and ".len() + CHARACTER + " too".len();
    assert_eq!(scene.painted(host), Some(0..whole));
    assert_eq!(scene.painted(name), None, "the chip is tinted once");
    scene.t.finish();
}

/// A text with no words that lies in a selection is in it all the same: it is highlighted, as it is
/// copied, in the frame that gives it some.
#[test]
fn an_empty_text_in_a_selection_is_highlighted_once_it_has_words() {
    let content = |state: &'static str| {
        let texts = (Text::new("First"), Text::new(state), Text::new("Third"));
        Column::new(texts).boxed()
    };
    let mut scene = Scene::over(content(""));
    let at = scene.at(0, 0.5);
    scene.clicks(at, 1);
    scene.key("Control+a");
    assert_eq!(copied(&mut scene).as_deref(), Some("First\n\nThird"));
    scene.replace_in_one_frame(content("Saved"));
    let state = scene.index_of("Saved");
    assert_eq!(scene.painted(state), Some(0.."Saved".len()));
    assert_eq!(copied(&mut scene).as_deref(), Some("First\nSaved\nThird"));
    scene.t.finish();

    // The second text of a chip whose first one holds an end.
    let content = |last: &'static str| {
        let chip = Row::new((Text::new(NAME), Text::new(last))).main_axis_size(MainAxisSize::Min);
        let text = InlineContentBuilder::new()
            .widget(chip)
            .text(" wrote")
            .build();
        alone(Text::rich(text))
    };
    let mut scene = Scene::over(content(""));
    let (host, name) = (scene.index_of("wrote"), scene.index_of(NAME));
    let (from, to) = (scene.at(name, 0.33), scene.at(host, 1.0));
    scene.drag(from, shifted(to, 2.0));
    assert_eq!(copied(&mut scene).as_deref(), Some("da wrote"));
    scene.replace_in_one_frame(content("Lovelace"));
    let last = scene.index_of("Lovelace");
    assert_eq!(scene.painted(last), Some(0.."Lovelace".len()));
    assert_eq!(copied(&mut scene).as_deref(), Some("da Lovelace wrote"));
    scene.t.finish();
}

/// A touch down at `from` for `hold`, let go at `to`.
fn touch(scene: &mut Scene, from: LogicalPoint, hold: u64, to: LogicalPoint) {
    let finger = Pointer::touch(from)
        .down()
        .hold(Duration::from_millis(hold))
        .move_to(to, Duration::from_millis(192))
        .up();
    scene.t.perform(&Gesture::new().pointer(finger).build());
    scene.settle();
}

/// The end of the selection in a chip an ellipsis comes to hide is at the chip's place, and so is
/// its handle; it is back in the chip once there is room for it.
#[test]
fn the_handle_of_an_end_in_a_chip_an_ellipsis_hides_stands_at_its_place() {
    fn leaders(scene: &mut Scene) -> usize {
        let frame = scene.t.frame();
        let layers = frame.layers();
        layers.kinds().filter(|kind| *kind == "Leader").count()
    }
    let mut scene = Scene::over(cut_at(380.0));
    let (host, name) = (scene.index_of("some"), scene.index_of(NAME));
    let chip = scene.paragraphs()[name].rect;
    let left = scene.at(name, 0.0);
    // The middle of the handle of an end on the line, `dx` from `at` along it.
    let handle = |at: LogicalPoint, dx: f64| LogicalPoint::new(at.x + dx, chip.bottom() + 11.0);
    // On "and", whose handle is a space short of the chip.
    let word = shifted(left, -12.0);
    touch(&mut scene, word, 800, word);
    assert_eq!(scene.selected().as_deref(), Some("and"));
    let inside = scene.at(name, 0.66);
    touch(&mut scene, handle(left, -4.0), 16, handle(inside, 0.0));
    assert_eq!(scene.selected().as_deref(), Some("and Ad"));
    assert_eq!(leaders(&mut scene), 2);

    scene.replace(cut_at(90.0));
    assert_eq!(leaders(&mut scene), 2, "both ends stand in the paragraph");

    scene.replace(cut_at(380.0));
    assert_eq!(leaders(&mut scene), 2);
    let after = scene.at(host, 1.0);
    touch(&mut scene, handle(inside, 0.0), 16, handle(after, 4.0));
    assert_eq!(scene.selected().as_deref(), Some("and Ada too"));
    scene.t.finish();
}

/// The toolbar stands over what is seen of a selection in a chip that the paragraph around it cuts.
#[test]
fn a_toolbar_stands_over_the_shown_part_of_a_chip_the_paragraph_clips() {
    let text = Text::rich(
        InlineContentBuilder::new()
            .text("To ")
            .widget(Text::new("alphabetagammadeltaepsilonzetaeta").wrap(TextWrap::NoWrap))
            .build(),
    )
    .wrap(TextWrap::NoWrap)
    .overflow(TextOverflow::Clip);
    let row = Row::new((
        SizedBox::new(150.0, 20.0),
        SizedBox::new(100.0, 20.0).child(text),
    ))
    .main_axis_size(MainAxisSize::Min);
    let area = Column::new((SizedBox::new(400.0, 80.0), row))
        .cross_axis_alignment(CrossAxisAlignment::Start);
    let mut scene = Scene::over(area.boxed());
    let chip = scene.index_of("alpha");
    let left = scene.at(chip, 0.0);
    let word = shifted(left, 10.0);
    touch(&mut scene, word, 800, word);
    assert!(scene.painted(chip).is_some(), "the word is selected");
    let toolbar = scene.t.rect(&find::role(WireRole::Toolbar)).center().x;
    let shown = f64::midpoint(left.x, 250.0);
    assert!(
        (toolbar - shown).abs() < 1.0,
        "over {shown}, not at {toolbar}"
    );
    scene
        .t
        .expect_finding(AuditRule::TextCut, "the text is cut on purpose");
    scene.t.expect_finding(
        AuditRule::ContentOverflow,
        "the text of the chip is wider than its box",
    );
    scene.t.finish();
}

/// `chips`, each behind one of `words`, in a text whose own words are read as nothing while it is
/// `silenced`.
fn words_around(words: &[&str], chips: &[&'static str], silenced: bool) -> Text {
    let mut content = InlineContentBuilder::new();
    for (at, &word) in words.iter().enumerate() {
        let word = TextSpan::new(word);
        content.span(if silenced {
            word.with_semantics_label("")
        } else {
            word
        });
        if let Some(&chip) = chips.get(at) {
            content.widget(Text::new(chip));
        }
    }
    Text::rich(content.build())
}

/// "a", `middle` in a chip, "f".
fn between_letters(middle: Text) -> BoxedView {
    let mut content = InlineContentBuilder::new();
    alone(Text::rich(
        content.text("a").widget(middle).text("f").build(),
    ))
}

/// What the area says is selected after each of `steps` presses of `chord`.
fn heard_after<S>(scene: &mut Scene<S>, chord: &str, steps: usize) -> Vec<String>
where
    Headless<S>: Target,
{
    let press = |_| {
        scene.key(chord);
        scene.selected().unwrap_or_default()
    };
    (0..steps).map(press).collect()
}

/// A text whose words are silenced is no place for an end of the selection: the keys go from the
/// texts in its chips to one another and to the text around it, and never over them. A copy has them
/// apart, as two texts in one chip are.
#[test]
fn the_keys_step_past_a_silenced_text_into_the_texts_in_its_chips() {
    fn steps<S>(mut scene: Scene<S>)
    where
        Headless<S>: Target,
    {
        let outer = scene.index_of("a");
        let start = scene.at(outer, 0.0);

        scene.clicks(shifted(start, 2.0), 2);
        assert_eq!(scene.selected().as_deref(), Some("a"));
        let characters = [
            "a", "ab", "abc", "abc", "abc d", "abc de", "abc de", "abc def",
        ];
        assert_eq!(heard_after(&mut scene, "Shift+ArrowRight", 8), characters);
        let back = ["abc de", "abc de", "abc d", "abc", "abc", "ab", "a", "a"];
        assert_eq!(heard_after(&mut scene, "Shift+ArrowLeft", 8), back);

        let words = ["a", "abc", "abc", "abc de", "abc de", "abc def"];
        assert_eq!(
            heard_after(&mut scene, "Control+Shift+ArrowRight", 6),
            words
        );
        let back = ["abc de", "abc de", "abc", "abc", "a", "a"];
        assert_eq!(heard_after(&mut scene, "Control+Shift+ArrowLeft", 6), back);
        scene.t.finish();
    }
    let middle = || words_around(&["xx", "xx", "xx"], &["bc", "de"], true);
    let content = || between_letters(middle());
    steps(Scene::over(content()));
    steps(Scene::without_semantics(content()));
}

/// The line keys take an end in a text in a silenced one's chip from its place in the line of the
/// text the area presents around both, and a copy has what the silenced text's chips hold.
#[test]
fn the_line_keys_take_an_end_under_a_silenced_text_from_the_line_around_it() {
    fn steps<S>(mut scene: Scene<S>)
    where
        Headless<S>: Target,
    {
        let (first, second) = (scene.index_of("bc"), scene.index_of("de"));
        let (from, to) = (scene.at(first, 0.0), scene.at(second, 1.0));
        let mut hears = |chord: &str| {
            scene.drag(shifted(from, 1.0), shifted(to, -1.0));
            assert_eq!(scene.selected().as_deref(), Some("bc de"), "{chord}");
            scene.key(chord);
            scene.selected().unwrap_or_default()
        };
        assert_eq!(hears("Shift+End"), "bc def");
        assert_eq!(hears("Shift+Home"), "a");
        let below = hears("Shift+ArrowDown");
        assert!(below.starts_with("bc def\nB"), "{below:?}");
        let above = hears("Shift+ArrowUp");
        assert!(above.ends_with("\na"), "{above:?}");
        scene.t.finish();
    }
    let middle = || words_around(&["xx", "xx", "xx"], &["bc", "de"], true);
    let content = || {
        Column::new((
            Text::new("Above"),
            between_letters(middle()),
            Text::new("Below"),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .boxed()
    };
    steps(Scene::over(content()));
    steps(Scene::without_semantics(content()));
}

/// An end in a text that is silenced after it was put there goes on to what the area presents next
/// to it: a text in one of its chips on that side, and with none there the text around it.
#[test]
fn an_end_in_a_text_that_is_silenced_goes_on_to_the_next_text_there() {
    fn steps<S>(mut scene: Scene<S>, content: impl Fn(bool) -> BoxedView)
    where
        Headless<S>: Target,
    {
        let outer = scene.index_of("a");
        let start = scene.at(outer, 0.0);
        let mut hears = |presses: usize, chord: &str| {
            scene.replace(content(false));
            scene.clicks(shifted(start, 2.0), 2);
            let spoken = heard_after(&mut scene, "Shift+ArrowRight", presses);
            scene.replace(content(true));
            (spoken.last().cloned(), heard_after(&mut scene, chord, 2))
        };
        let spoken = |text: &str| Some(text.to_owned());
        // The first step goes into the text, and the third past both sides of its first letter.
        let after = |steps: [&str; 2]| steps.map(str::to_owned).to_vec();
        assert_eq!(
            hears(2, "Shift+ArrowRight"),
            (spoken("ax"), after(["a", "ab"])),
            "to the chip after the end"
        );
        assert_eq!(
            hears(2, "Shift+ArrowLeft"),
            (spoken("ax"), after(["a", ""])),
            "to the text around it"
        );
        assert_eq!(
            hears(8, "Shift+ArrowLeft"),
            (spoken("axybcz"), after(["abc", "ab"])),
            "to the chip before the end"
        );
        assert_eq!(
            hears(8, "Shift+ArrowRight"),
            (spoken("axybcz"), after(["abc", "abcf"])),
            "to the text around it"
        );
        scene.t.finish();
    }
    let content = |silenced| between_letters(words_around(&["xy", "zw"], &["bc"], silenced));
    steps(Scene::over(content(false)), content);
    steps(Scene::without_semantics(content(false)), content);
}

/// A text of the area's own whose words are silenced is left out of a selection across it, and its
/// chips' texts are read where it stands, whether or not the window collects semantics.
#[test]
fn a_silenced_text_of_the_areas_own_leaves_the_texts_in_its_chips() {
    fn copies<S>(mut scene: Scene<S>, expected: &str)
    where
        Headless<S>: Target,
    {
        drag_across(&mut scene, "Above", "Below");
        assert_eq!(scene.selected().as_deref(), Some(expected));
        scene.t.finish();
    }
    for (chips, expected) in [(&[][..], "Above\nBelow"), (&["bc"], "Above\nbc\nBelow")] {
        let content = || {
            let silenced = words_around(&["xx", "xx"], chips, true);
            Column::new((Text::new("Above"), silenced, Text::new("Below"))).boxed()
        };
        copies(Scene::over(content()), expected);
        copies(Scene::without_semantics(content()), expected);
    }
}
