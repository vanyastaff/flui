use flui::prelude::*;
use flui::widgets::{ObservedVisibility, VisibilityThresholds};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(VisibilityObserver);

/// A report, in words.
fn reported(visibility: ObservedVisibility) -> String {
    format!("{:.0}% not clipped away", visibility.fraction * 100.0)
}

/// The observed row's margin, which the stories vary.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// The clip of the list itself.
    Clip,
    /// The clip grown by a row's height at the bottom, so the row reports before it shows.
    AheadByARow,
}

/// The seventh row of a list that scrolls, observed at quarters, with what its observer reported
/// last written above the list, in a line of its own height so the report never moves the list.
#[derive(Clone, StatefulView)]
struct Observed {
    reach: Reach,
}

struct Report {
    last: Signal<String>,
}

impl StatefulView for Observed {
    type State = Report;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Report {
            last: ctx.signal("nothing yet".to_owned()),
        }
    }
}

impl ViewState<Observed> for Report {
    fn build(&self, view: &Observed, ctx: &dyn BuildContext) -> impl IntoView {
        let last = self.last;
        let quarters = VisibilityThresholds::try_new(&[0.0, 0.25, 0.5, 0.75, 1.0])
            .expect("BUG: the quarters lie in 0.0..=1.0 and are fewer than MAX_LEN");
        let margin = match view.reach {
            Reach::Clip => EdgeInsets::ZERO,
            Reach::AheadByARow => EdgeInsets::new(0.0, 0.0, 32.0, 0.0),
        };
        let observed = VisibilityObserver::new(
            move |ctx, visibility| last.set(ctx, reported(visibility)),
            stage::tile(swatch::SUBJECT, 96.0, 32.0),
        )
        .thresholds(quarters)
        .margin(margin);
        let rows: Vec<BoxedView> = (0..12)
            .map(|row| {
                if row == 6 {
                    observed.clone().boxed()
                } else {
                    stage::tile(swatch::GROUND, 96.0, 32.0).boxed()
                }
            })
            .collect();
        Column::new((
            SizedBox::height(24.0).child(Text::new(format!("Reported: {}", last.get(ctx)))),
            SizedBox::height(160.0).child(
                SingleChildScrollView::new()
                    .child(Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Start)),
            ),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "visibility-observer",
    title: "VisibilityObserver",
    summary: "Reports how much of its child the clips above it leave, when that crosses one of its thresholds.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The seventh row of a list, below its edge: scroll it in, and each quarter it crosses is reported",
            build: || Observed { reach: Reach::Clip }.boxed(),
        },
        Story {
            name: "The same row with a margin of a row's height: it reports a row before it shows",
            build: || {
                Observed {
                    reach: Reach::AheadByARow,
                }
                .boxed()
            },
        },
    ],
};
