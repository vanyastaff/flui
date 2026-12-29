use flui::geometry::Axis;
use flui::prelude::*;
use flui::rendering::objects::{
    WheelDiameterRatio, WheelMagnification, WheelOffAxisFraction, WheelOpacity, WheelShape,
    WheelSqueeze,
};
use flui::widgets::ListWheelController;

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(ListWheelScrollView);

/// The length of an item along the axis.
const ITEM: f64 = 32.0;

/// A wheel in the middle of a panel seven items high, over a band where its selected item stands.
fn picker(wheel: ListWheelScrollView) -> BoxedView {
    SizedBox::height(7.0 * ITEM)
        .child(ColoredBox::new(swatch::GROUND).child(Stack::new((
            Center::new().child(
                SizedBox::height(ITEM).child(
                    ColoredBox::new(swatch::SUBJECT.with_alpha(64)).child(SizedBox::expand()),
                ),
            ),
            Positioned::fill(wheel),
        ))))
        .boxed()
}

fn minute(index: usize) -> impl IntoView {
    Center::new().child(Text::new(format!("{index:02}")))
}

fn minutes() -> ListWheelScrollView {
    ListWheelScrollView::builder(60, ITEM, minute)
        .controller(ListWheelController::with_initial_item(30))
        .semantic_label("Minutes")
}

/// Names the item the wheel under it stands on.
#[derive(Clone, StatefulView)]
struct Selected;

struct SelectedState {
    minute: Signal<usize>,
}

impl StatefulView for Selected {
    type State = SelectedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SelectedState {
            minute: ctx.signal(30),
        }
    }
}

impl ViewState<Selected> for SelectedState {
    fn build(&self, _view: &Selected, ctx: &dyn BuildContext) -> impl IntoView {
        let minute = self.minute;
        Column::new((
            Text::new(format!("{} minutes", minute.get(ctx))),
            SizedBox::height(8.0),
            picker(minutes().on_selected_item_changed(move |ctx, index| minute.set(ctx, index))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}

/// The tighter cylinder of a date picker, its centre item enlarged, leaning to one side by
/// `off_axis` of the wheel's width.
fn tight(off_axis: f64) -> WheelShape {
    let mut shape = WheelShape::default();
    shape.diameter_ratio = WheelDiameterRatio::try_new(1.07).expect("a ratio in range");
    shape.squeeze = WheelSqueeze::try_new(1.45).expect("a squeeze in range");
    shape.magnification = WheelMagnification::try_new(1.2).expect("a scale in range");
    shape.off_axis_fraction = WheelOffAxisFraction::try_new(off_axis).expect("a share in range");
    shape
}

fn faded() -> WheelOpacity {
    WheelOpacity::try_new(0.45).expect("an opacity in range")
}

pub(super) const PAGE: Page = Page {
    slug: "list-wheel-scroll-view",
    title: "ListWheelScrollView",
    summary: "Turns items round a cylinder and rests on one, as a picker does.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A fling, a notch of the wheel and an arrow key each rest on an item",
            build: || Selected.boxed(),
        },
        Story {
            name: "shape(): a tighter cylinder, its centre magnified; off_center_opacity(): the rest faded",
            build: || picker(minutes().shape(tight(0.0)).off_center_opacity(faded())),
        },
        Story {
            name: "off_axis_fraction: the columns of a picker lean towards each other",
            build: || {
                let column = |wheel: ListWheelScrollView, off_axis| {
                    Expanded::new(picker(
                        wheel.shape(tight(off_axis)).off_center_opacity(faded()),
                    ))
                };
                Row::new((
                    column(
                        ListWheelScrollView::builder(24, ITEM, minute)
                            .controller(ListWheelController::with_initial_item(7))
                            .semantic_label("Hours"),
                        -0.4,
                    ),
                    column(minutes(), 0.4),
                ))
                .boxed()
            },
        },
        Story {
            name: "scroll_direction(Axis::Horizontal): the wheel lies on its side",
            build: || {
                SizedBox::height(64.0)
                    .child(
                        ColoredBox::new(swatch::GROUND)
                            .child(minutes().scroll_direction(Axis::Horizontal)),
                    )
                    .boxed()
            },
        },
    ],
};
