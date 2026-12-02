use flui::geometry::{Point, Size};
use flui::painting::paint::Path;
use flui::prelude::*;
use flui::rendering::objects::ClipSourceToken;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(ClipPath);

/// A triangle with its base on the bottom edge of a box of `size` and its apex at the middle
/// of the top edge.
pub(in crate::pages::widgets) fn triangle(size: Size) -> Path {
    Path::polygon(&[
        Point::new(size.width / 2.0, 0.0),
        Point::new(size.width, size.height),
        Point::new(0.0, size.height),
    ])
}

/// A box of `size` with a curve cut into each corner, a quarter of its height deep.
fn ticket(size: Size) -> Path {
    let notch = size.height / 4.0;
    let mut path = Path::new();
    path.move_to(Point::new(notch, 0.0));
    path.line_to(Point::new(size.width - notch, 0.0));
    path.quadratic_bezier_to(
        Point::new(size.width - notch, notch),
        Point::new(size.width, notch),
    );
    path.line_to(Point::new(size.width, size.height - notch));
    path.quadratic_bezier_to(
        Point::new(size.width - notch, size.height - notch),
        Point::new(size.width - notch, size.height),
    );
    path.line_to(Point::new(notch, size.height));
    path.quadratic_bezier_to(
        Point::new(notch, size.height - notch),
        Point::new(0.0, size.height - notch),
    );
    path.line_to(Point::new(0.0, notch));
    path.quadratic_bezier_to(Point::new(notch, notch), Point::new(notch, 0.0));
    path.close();
    path
}

/// A clip whose state holds its source token, so that the clip each rebuild makes is the same
/// clip to its render object.
#[derive(Clone, StatefulView)]
struct KeptClip;

struct Kept {
    source: ClipSourceToken,
    rebuilds: Signal<u32>,
}

impl StatefulView for KeptClip {
    type State = Kept;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Kept {
            source: ClipSourceToken::fresh(),
            rebuilds: ctx.signal(0),
        }
    }
}

impl ViewState<KeptClip> for Kept {
    fn build(&self, _view: &KeptClip, ctx: &dyn BuildContext) -> impl IntoView {
        let rebuilds = self.rebuilds;
        let count = rebuilds.get(ctx);
        Column::new((
            FilledButton::new(Text::new(format!("Rebuilt {count} times")))
                .on_pressed(move |ctx| rebuilds.set(ctx, count + 1)),
            stage::window(
                ClipPath::with_source(self.source.clone(), triangle).child(stage::spilling()),
            ),
        ))
        .main_axis_size(MainAxisSize::Min)
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "clip-path",
    title: "ClipPath",
    summary: "Clips its child to a path made from the size of its box.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A child 144 by 96 in a box 96 by 64, clipped to a triangle of the box",
            build: || stage::window(ClipPath::new(triangle).child(stage::spilling())),
        },
        Story {
            name: "A path of lines and curves: the box with its corners cut in",
            build: || stage::window(ClipPath::new(ticket).child(stage::spilling())),
        },
        Story {
            name: "Each clip behavior of the triangle",
            build: || {
                stage::cases(176.0, &stage::CLIPS, |clip| {
                    stage::window(
                        ClipPath::new(triangle)
                            .clip_behavior(clip)
                            .child(stage::spilling()),
                    )
                })
            },
        },
        Story {
            name: "with_source: a rebuild makes a new closure and keeps the identity of the clip",
            build: || KeptClip.boxed(),
        },
    ],
};
