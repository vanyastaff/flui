//! The keys that move an end of the selection in a `SelectionArea` on each platform, and in a
//! text that reads from the right.

use flui_foundation::TextDirection;
use flui_platform::TargetPlatform;
use flui_testing::scenario::{TestWindow, WindowSpec};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{Column, Directionality, SizedBox, Text};

use crate::selection_area_input::Scene;

/// What is selected of `content` after a double click at `fraction` of its first text and `chords`, apart by a space.
fn after(platform: TargetPlatform, content: BoxedView, fraction: f64, chords: &str) -> String {
    let window = TestWindow::new(WindowSpec::new(400, 300).platform(platform));
    let mut scene = Scene::in_window(content, window);
    let at = scene.at(0, fraction);
    scene.clicks(at, 2);
    for chord in chords.split_whitespace() {
        scene.key(chord);
    }
    let selected = scene.selected().unwrap_or_default();
    scene.t.finish();
    selected
}

/// The chords that go to an end of the line or of all the texts, and by word, are those of the
/// platform. On macOS and iOS one that goes to an end keeps all that was selected.
///
/// Red-check: go from the end that moved last on macOS and iOS too.
/// ```diff
/// src/text/selection_area/input.rs
/// -(anchor, moving) = (fixed, side);
/// +let _ = (fixed, side);
/// ```
#[test]
pub(crate) fn each_platform_has_its_keys_to_an_end_and_by_word() {
    use TargetPlatform::{Android, Linux, MacOS, Windows, iOS};

    let texts = || Column::new((Text::new("one two... three four"), Text::new("five six"))).boxed();
    let to_the_end = "two... three four\nfive six";
    let rows: [(&[TargetPlatform], &str, &str); 16] = [
        (&[Linux, Windows, Android], "Control+Shift+End", to_the_end),
        (&[Linux, Windows, Android], "Control+Shift+Home", "one "),
        (&[Linux, Windows, Android], "Shift+End", "two... three four"),
        (&[Linux, Windows, Android], "Shift+Home", "one "),
        (&[Linux, Windows, Android], "Alt+Shift+ArrowRight", "two"),
        (&[MacOS, iOS], "Meta+Shift+ArrowDown", to_the_end),
        (&[MacOS, iOS], "Meta+Shift+ArrowUp", "one two"),
        (&[MacOS, iOS], "Shift+End", to_the_end),
        (&[MacOS, iOS], "Shift+Home", "one two"),
        (&[MacOS, iOS], "Meta+Shift+ArrowRight", "two... three four"),
        (&[MacOS, iOS], "Meta+Shift+ArrowLeft", "one two"),
        (&[MacOS, iOS], "Alt+Shift+ArrowRight", "two... three"),
        (
            &[MacOS, iOS],
            "Alt+Shift+ArrowRight Alt+Shift+ArrowLeft",
            "two... ",
        ),
        (
            &[MacOS, iOS],
            "Alt+Shift+ArrowRight Alt+Shift+ArrowLeft Alt+Shift+ArrowLeft",
            "",
        ),
        (&[MacOS, iOS], "Control+Shift+End", "two"),
        (&[MacOS, iOS], "Shift+ArrowRight", "two."),
    ];
    for (platforms, chord, selected) in rows {
        for &platform in platforms {
            assert_eq!(
                after(platform, texts(), 0.28, chord),
                selected,
                "{chord} on {platform:?}"
            );
        }
    }
}

/// Left and Right name sides of the line: in a text that reads from the right, Left goes on in
/// it.
///
/// Red-check: take Right for the way on in every text.
/// ```diff
/// src/text/selection_area/input.rs
/// -(memory.sides).unwrap_or_else(|| self.sides_direction(&ordered, selection.anchor()));
/// +(memory.sides).unwrap_or(TextDirection::Ltr);
/// ```
#[test]
pub(crate) fn an_arrow_goes_to_its_side_of_a_text_that_reads_from_the_right() {
    let text = || {
        Directionality::new(
            TextDirection::Rtl,
            Column::new((Text::new("אחת שתיים שלוש"),)),
        )
        .boxed()
    };
    for (platform, chord, selected) in [
        (TargetPlatform::Linux, "Shift+ArrowLeft", "שתיים "),
        (TargetPlatform::Linux, "Shift+ArrowRight", "שתיי"),
        (TargetPlatform::Linux, "Control+Shift+ArrowRight", ""),
        (TargetPlatform::MacOS, "Alt+Shift+ArrowLeft", "שתיים שלוש"),
        (TargetPlatform::MacOS, "Meta+Shift+ArrowLeft", "שתיים שלוש"),
        (TargetPlatform::MacOS, "Meta+Shift+ArrowRight", "אחת שתיים"),
    ] {
        assert_eq!(
            after(platform, text(), 0.5, chord),
            selected,
            "{chord} on {platform:?}"
        );
    }
}

/// Shift with an arrow goes on from a text into one of the other direction and through it.
///
/// Red-check: turn at each text to its own sides.
/// ```diff
/// src/text/selection_area/input.rs
/// -(memory.sides).unwrap_or_else(|| self.sides_direction(&ordered, selection.anchor()));
/// +(memory.sides.filter(|_| false))
/// +.unwrap_or_else(|| self.sides_direction(&ordered, selection.focus()));
/// ```
#[test]
pub(crate) fn an_arrow_goes_through_a_text_of_the_other_direction() {
    let texts = || {
        Column::new((
            Text::new("one").boxed(),
            Directionality::new(TextDirection::Rtl, Text::new("אחת")).boxed(),
            Text::new("two").boxed(),
        ))
        .boxed()
    };
    for (chords, selected) in [
        ("Shift+ArrowRight ".repeat(3), "one\nאח"),
        ("Shift+ArrowRight ".repeat(6), "one\nאחת\nt"),
        (
            "Shift+ArrowRight ".repeat(3) + "Shift+ArrowLeft Shift+ArrowLeft Shift+ArrowLeft",
            "one",
        ),
    ] {
        assert_eq!(
            after(TargetPlatform::Linux, texts(), 0.5, &chords),
            selected
        );
    }
}

/// On macOS and iOS the end a key took to its side is the one that moves next, unless it was
/// there already.
///
/// Red-check: move the other end next though the key found it in its place.
/// ```diff
/// src/text/selection_area/input.rs
/// -if moving != last_moved && focus == *moving {
/// +if false {
/// ```
#[test]
pub(crate) fn the_end_a_key_moved_to_its_side_moves_next() {
    let text = || Column::new((Text::new("one two three"),)).boxed();
    for (fraction, chords, selected) in [
        (0.4, "Meta+Shift+ArrowLeft Shift+ArrowRight", "ne two"),
        (0.1, "Meta+Shift+ArrowLeft Shift+ArrowRight", "one "),
    ] {
        let after = after(TargetPlatform::MacOS, text(), fraction, chords);
        assert_eq!(after, selected, "{chords}");
    }
}

/// On macOS and iOS the end of a selection at a soft wrap is on the line before it, also while
/// the other end moves: a key to the end of its line leaves it.
///
/// Red-check: take the end for one at the start of the next line.
/// ```diff
/// src/text/selection_area/input.rs
/// -upstream: forward,
/// +upstream: false,
/// ```
#[test]
pub(crate) fn an_end_at_a_wrap_stays_on_its_line() {
    let words = "one two three four five six seven eight nine";
    let text = || Column::new((SizedBox::width(120.0).child(Text::new(words)),)).boxed();
    let line = after(
        TargetPlatform::MacOS,
        text(),
        0.5,
        "Meta+Shift+ArrowRight Meta+Shift+ArrowLeft",
    );
    assert!(line.len() < words.len(), "the text wraps: {line:?}");
    let chords = "Meta+Shift+ArrowRight Meta+Shift+ArrowLeft Meta+Shift+ArrowRight";
    assert_eq!(after(TargetPlatform::MacOS, text(), 0.5, chords), line);
}

/// Left and Right keep their way for as long as the selection is extended: a key that keeps all of
/// it leaves the text it began in at the end that moves.
///
/// Red-check: take the way of the text the kept end is in at each key.
/// ```diff
/// src/text/selection_area/input.rs
/// -next_memory.sides = Some(direction);
/// ```
#[test]
pub(crate) fn an_arrow_keeps_its_way_when_the_ends_change_places() {
    let texts = || {
        Column::new((
            Text::new("one two").boxed(),
            Directionality::new(TextDirection::Rtl, Text::new("אחת")).boxed(),
        ))
        .boxed()
    };
    let into_the_second = "Shift+ArrowRight ".repeat(3) + "Meta+Shift+ArrowLeft";
    for (then, selected) in [
        ("", "one two\nאח"),
        (" Shift+ArrowRight", "ne two\nאח"),
        (" Shift+ArrowRight Shift+ArrowLeft", "one two\nאח"),
    ] {
        let chords = format!("{into_the_second}{then}");
        let after = after(TargetPlatform::MacOS, texts(), 0.8, &chords);
        assert_eq!(after, selected, "{chords}");
    }
}

/// A paragraph of one direction is selected its own way in an application of the other, as in a
/// field.
///
/// Red-check: go by the direction the paragraph is laid out in.
/// ```diff
/// src/text/selection_area/input.rs
/// -Some(paragraph.painter().reading_direction(at))
/// +let _ = at;
/// +paragraph.painter().text_direction()
/// ```
#[test]
pub(crate) fn an_arrow_follows_the_words_of_a_paragraph() {
    let text = || {
        Directionality::new(TextDirection::Rtl, Column::new((Text::new("one two six"),))).boxed()
    };
    for (chord, selected) in [("Shift+ArrowLeft", "tw"), ("Shift+ArrowRight", "two ")] {
        assert_eq!(
            after(TargetPlatform::Linux, text(), 0.5, chord),
            selected,
            "{chord}"
        );
    }
}
