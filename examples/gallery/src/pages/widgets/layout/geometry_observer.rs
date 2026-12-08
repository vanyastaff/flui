use flui::prelude::*;
use flui::widgets::ObservedGeometry;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(GeometryObserver);

/// A report, in words.
fn reported(geometry: ObservedGeometry) -> String {
    let corner = geometry.origin.map_or_else(
        || "no corner in the window".to_owned(),
        |origin| format!("its corner at {:.0}, {:.0}", origin.x, origin.y),
    );
    format!(
        "{:.0} by {:.0}, {corner}",
        geometry.size.width, geometry.size.height
    )
}

/// The observed box: where it is, the stories vary.
#[derive(Clone, Copy, PartialEq)]
enum Placement {
    /// The fourth row of a list that scrolls.
    ScrolledRow,
    /// A box under a transform that scales it by 1.5.
    Scaled,
}

/// An observed box, with what its observer reported last written above it, in a line of its
/// own height so the report never moves what it reports.
#[derive(Clone, StatefulView)]
struct Observed {
    placement: Placement,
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
        let observed = GeometryObserver::new(
            move |ctx, geometry| last.set(ctx, reported(geometry)),
            stage::tile(swatch::SUBJECT, 96.0, 32.0),
        );
        let shown =
            match view.placement {
                Placement::ScrolledRow => {
                    let rows: Vec<BoxedView> = (0..12)
                        .map(|row| {
                            if row == 3 {
                                observed.clone().boxed()
                            } else {
                                stage::tile(swatch::GROUND, 96.0, 32.0).boxed()
                            }
                        })
                        .collect();
                    SizedBox::height(160.0)
                        .child(SingleChildScrollView::new().child(
                            Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Start),
                        ))
                        .boxed()
                }
                Placement::Scaled => stage::ground(
                    96.0,
                    Center::new().child(
                        Transform::scale(1.5, 1.5)
                            .alignment(Alignment::CENTER)
                            .child(observed),
                    ),
                ),
            };
        Column::new((
            SizedBox::height(24.0).child(Text::new(format!("Reported: {}", last.get(ctx)))),
            shown,
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "geometry-observer",
    title: "GeometryObserver",
    summary: "Reports its child's size and its corner in the window after a frame that changed either.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "The fourth row of a list: scroll it, and the corner the row reports moves",
            build: || {
                Observed {
                    placement: Placement::ScrolledRow,
                }
                .boxed()
            },
        },
        Story {
            name: "A box scaled by 1.5 reports its laid-out size, 96 by 32, and the corner the scale moved",
            build: || {
                Observed {
                    placement: Placement::Scaled,
                }
                .boxed()
            },
        },
    ],
};
