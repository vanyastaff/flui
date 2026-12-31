//! A page of 1 000 wrapped paragraphs in a window that is dragged wider: of plain English, of
//! Chinese, whose lines end between any two ideographs, and of English with a link in each. The
//! last two ask the heap for about what the first does, since a paragraph out of view is neither broken by Parley
//! nor placed at a width.

use std::num::NonZeroU32;

use flui::painting::typography::{TextDecoration, TextSpan, TextStyle};
use flui::widgets::{Column, SingleChildScrollView, Text};
use flui_testing::heap::HeapCounts;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::{baselines, measured};

const PARAGRAPHS: usize = 1_000;
const HEIGHT: u32 = 800;
const FROM: u32 = 360;
const TO: u32 = 480;
const FRAMES: NonZeroU32 = NonZeroU32::new(60).expect("BUG: 60 is not zero");

/// What the drag costs a page of the paragraphs `text` makes, held as `scenario`.
fn drag(scenario: &str, text: impl Fn(usize) -> TextSpan) -> HeapCounts {
    let paragraphs = (0..PARAGRAPHS).map(|index| Text::rich(text(index)));
    let page = SingleChildScrollView::new().child(Column::new(paragraphs.collect::<Vec<Text>>()));
    let mut t = Tester::mount_unobserved(page, TestWindow::new(WindowSpec::new(FROM, HEIGHT)));
    t.settle();
    // A paragraph finds where its lines may end at the second width that moves them.
    t.resize(
        FROM + 40,
        HEIGHT,
        NonZeroU32::new(4).expect("BUG: 4 is not zero"),
    );
    t.settle();
    let window = measured(&mut t, scenario, |t| {
        t.resize(TO, HEIGHT, FRAMES);
        t.settle();
    });
    let report = window.report().expect("the window has a host").clone();
    let _held = baselines().hold_measured(scenario, &report.counters(), &window.cost());
    assert_eq!(
        report.probes.paragraphs_shaped, 0,
        "{scenario}: no width shapes"
    );
    t.finish();
    window.cost().heap()
}

#[test]
fn perf_a_page_dragged_wider_allocates_as_plain_words_do() {
    let words = |index: usize| {
        format!(
            "Paragraph {index} has enough plain words in it to take several lines of a narrow page, "
        ) + "and the lines it has move as the window is dragged from one width to another."
    };
    let plain = drag("resized_words", |index| TextSpan::new(words(index)));
    let ideographs = drag("resized_ideographs", |index| {
        let sentence = "\u{8fd9}\u{662f}\u{4e00}\u{6bb5}\u{5f88}\u{957f}\u{7684}\u{6587}\u{5b57}\u{ff0c}\u{7a97}\u{53e3}\u{53d8}\u{5bbd}\u{65f6}\u{5b83}\u{4f1a}\u{91cd}\u{65b0}\u{6362}\u{884c}\u{3002}";
        TextSpan::new(format!("{index}") + &sentence.repeat(3))
    });
    let links = drag("resized_links", |index| {
        let link = TextStyle::new().with_decoration(TextDecoration::UNDERLINE);
        TextSpan::new("See ")
            .with_child(TextSpan::styled("the page it is told on", link))
            .with_child(TextSpan::new(words(index)))
    });
    for (name, cost) in [("ideographs", ideographs), ("links", links)] {
        // The few in view are placed. One allocation for each paragraph and frame would be 60 000.
        assert!(
            cost.allocations < plain.allocations + 2 * PARAGRAPHS as u64,
            "{name}: {cost:?}, where plain words take {plain:?}"
        );
    }
}
