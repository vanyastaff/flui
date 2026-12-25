//! What a heading costs a frame while its gradient moves (ADR-0509).

use flui_painting::Alignment;
use flui_painting::styling::{Color, LinearGradient};
use flui_painting::typography::TextStyle;
use flui_testing::scenario::{TestWindow, Tester};
use flui_testing::widgets::SharedSignal;
use flui_widgets::prelude::*;
use flui_widgets::{Column, Expanded, RepaintBoundary, SingleChildScrollView, SizedBox, Text};

use super::baseline;

/// The rows under the heading, each a paragraph of its own.
const ROWS: usize = 500;

/// The frames the window measures, the gradient in another place in each.
const FRAMES: usize = 8;

/// The allocations a frame may make: the heading's view and its gradient's colours, the
/// gradient laid over the text, and the frame around them. None is a glyph's.
const ALLOCATIONS_PER_FRAME: u64 = 10;

/// A heading whose gradient begins at `begin`, from -1 at its left to 1 at its right.
#[derive(Clone, StatefulView)]
struct Heading {
    begin: SharedSignal<f64>,
}

struct HeadingState {
    begin: Signal<f64>,
}

impl StatefulView for Heading {
    type State = HeadingState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HeadingState {
            begin: self.begin.bind(ctx),
        }
    }
}

impl ViewState<Heading> for HeadingState {
    fn build(&self, _view: &Heading, ctx: &dyn BuildContext) -> impl IntoView {
        let gradient = LinearGradient::new(
            Alignment::new(self.begin.get(ctx), 0.0),
            Alignment::CENTER_RIGHT,
            [Color::RED, Color::BLUE],
        );
        let style = TextStyle::new()
            .with_font_size(32.0)
            .with_gradient(gradient);
        Text::new("A heading in a gradient").style(style)
    }
}

/// A heading's gradient that moves every frame over a page of rows shapes no text, lays
/// out no node, paints the heading alone and asks the heap for no glyph again.
#[test]
fn perf_a_moving_gradient_repaints_its_heading_alone() {
    let begin = SharedSignal::new(-1.0);
    let rows: Vec<_> = (0..ROWS)
        .map(|row| Text::new(format!("Row {row}")).boxed())
        .collect();
    let heading = Heading {
        begin: begin.clone(),
    };
    let page = Column::new(vec![
        SizedBox::height(60.0)
            .child(RepaintBoundary::new().child(heading))
            .boxed(),
        Expanded::new(
            SingleChildScrollView::new().child(RepaintBoundary::new().child(Column::new(rows))),
        )
        .boxed(),
    ]);
    let mut t = Tester::mount_unobserved(page, TestWindow::default());
    let place = |frame: usize| frame as f64 / FRAMES as f64 - 1.0;
    for frame in 0..3 {
        begin.set(place(FRAMES + frame));
        t.pump();
    }
    let measured = t.measure(|t| {
        for frame in 0..FRAMES {
            begin.set(place(frame));
            t.pump();
        }
    });
    t.finish();
    let work = measured
        .report()
        .expect("the tester's window has a host at both ends")
        .clone();
    let cost = measured.cost();
    let _held =
        baseline::baselines().hold_measured("moving_gradient_heading", &work.counters(), &cost);
    let frames = FRAMES as u64;
    assert_eq!(
        work.pipeline.frames_produced, frames,
        "each is drawn: {work:#?}"
    );
    assert_eq!(work.pipeline.nodes_laid_out, 0, "{work:#?}");
    assert_eq!(work.probes.paragraphs_shaped, 0, "{work:#?}");
    assert!(
        work.pipeline.nodes_painted <= 2 * frames,
        "only the heading paints: {work:#?}"
    );
    let allocations = cost.heap().allocations;
    assert!(
        allocations <= ALLOCATIONS_PER_FRAME * frames,
        "{allocations} allocations in {frames} frames"
    );
}
