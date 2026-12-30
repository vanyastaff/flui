//! The keys that move an end of the selection in a `SelectionArea` on each platform, and in a
//! text that reads from the right.

use flui_foundation::TextDirection;
use flui_platform::TargetPlatform;
use flui_testing::scenario::{TestWindow, WindowSpec};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{Column, Directionality, Text};

use crate::selection_area_input::Scene;

/// What `chord` selects of `content` after a double click at `fraction` of its first text.
fn after(platform: TargetPlatform, content: BoxedView, fraction: f64, chord: &str) -> String {
    let window = TestWindow::new(WindowSpec::new(400, 300).platform(platform));
    let mut scene = Scene::in_window(content, window);
    let at = scene.at(0, fraction);
    scene.clicks(at, 2);
    scene.key(chord);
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
pub(crate) fn each_platform_has_its_keys_to_an_end_and_by_word() {
    use TargetPlatform::{Android, Linux, MacOS, Windows, iOS};

    let texts = || Column::new((Text::new("one two... three four"), Text::new("five six"))).boxed();
    let to_the_end = "two... three four\nfive six";
    let rows: [(&[TargetPlatform], &str, &str); 14] = [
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
/// -let direction = self.reads(&ordered[rank].entry);
/// +let direction = TextDirection::Ltr;
/// ```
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
