//! A column of labels, each cut to its width, in a window that is dragged wider: 300 file paths
//! on one line each, about 40 of them in view, over a second of widths that hold none whole.

use std::num::NonZeroU32;

use flui::painting::typography::{TextOverflow, TextWrap};
use flui::rendering::objects::RenderParagraph;
use flui::widgets::{Column, SingleChildScrollView, Text};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

use super::{UnobservedTester, baselines, measured};

const LABELS: usize = 300;
const HEIGHT: u32 = 800;
const FROM: u32 = 160;
const TO: u32 = 320;
const FRAMES: NonZeroU32 = NonZeroU32::new(60).expect("BUG: 60 is not zero");

/// The labels, settled in the narrow window.
fn column() -> UnobservedTester {
    let label = |index: usize| {
        let path = format!("projects/{index}/assembled/drawings/section {index} of the hull.pdf");
        Text::new(path)
            .wrap(TextWrap::NoWrap)
            .overflow(TextOverflow::MiddleEllipsis)
    };
    let labels = (0..LABELS).map(label).collect::<Vec<Text>>();
    let page = SingleChildScrollView::new().child(Column::new(labels));
    let window = TestWindow::new(WindowSpec::new(FROM, HEIGHT));
    let mut t = Tester::mount_unobserved(page, window);
    t.settle();
    t
}

/// How many labels leave some of their text out.
fn cut(t: &mut UnobservedTester) -> usize {
    let labels = t
        .frame()
        .read_all::<RenderParagraph, bool>(|label| label.painter().hidden_text().next().is_some());
    assert_eq!(labels.len(), LABELS);
    labels.into_iter().filter(|(_, cut)| *cut).count()
}

#[test]
fn perf_a_column_of_cut_labels_is_dragged_wider() {
    let mut t = column();
    assert_eq!(cut(&mut t), LABELS, "every label is cut before the drag");
    let window = measured(&mut t, "cut_labels", |t| {
        t.resize(TO, HEIGHT, FRAMES);
        t.settle();
    });
    assert_eq!(cut(&mut t), LABELS, "every label is cut after it");
    let report = window.report().expect("the window has a host").clone();
    let _held = baselines().hold_measured("cut_labels", &report.counters(), &window.cost());
    assert!(
        report.pipeline.nodes_laid_out >= (LABELS as u64) * u64::from(FRAMES.get()),
        "each frame of the drag lays every label out"
    );
    assert_eq!(
        report.probes.paragraphs_shaped, 0,
        "no width shapes a label"
    );
    t.finish();
}
