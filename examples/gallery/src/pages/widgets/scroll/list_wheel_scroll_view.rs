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

fn minutes(controller: &ListWheelController) -> ListWheelScrollView {
    ListWheelScrollView::builder(60, ITEM, minute)
        .controller(controller.clone())
        .semantic_label("Minutes")
}

fn hours(controller: &ListWheelController) -> ListWheelScrollView {
    ListWheelScrollView::builder(24, ITEM, minute)
        .controller(controller.clone())
        .semantic_label("Hours")
}

/// Keeps the controller of the wheel `picker` draws, opened on `item`, from one build to the next.
#[derive(Clone, StatefulView)]
struct Opened {
    item: usize,
    picker: fn(&ListWheelController) -> BoxedView,
}

struct OpenedState {
    controller: ListWheelController,
}

impl StatefulView for Opened {
    type State = OpenedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        OpenedState {
            controller: ListWheelController::with_initial_item(self.item),
        }
    }
}

impl ViewState<Opened> for OpenedState {
    fn build(&self, view: &Opened, _ctx: &dyn BuildContext) -> impl IntoView {
        (view.picker)(&self.controller)
    }
}

/// Names the item the wheel under it stands on.
#[derive(Clone, StatefulView)]
struct Selected;

struct SelectedState {
    controller: ListWheelController,
    minute: Signal<usize>,
}

impl StatefulView for Selected {
    type State = SelectedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SelectedState {
            controller: ListWheelController::with_initial_item(30),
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
            picker(
                minutes(&self.controller)
                    .on_selected_item_changed(move |ctx, index| minute.set(ctx, index)),
            ),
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

/// `wheel` on that cylinder, its other items faded.
fn leaning(wheel: ListWheelScrollView, off_axis: f64) -> ListWheelScrollView {
    let faded = WheelOpacity::try_new(0.45).expect("an opacity in range");
    wheel.shape(tight(off_axis)).off_center_opacity(faded)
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
            build: || {
                Opened {
                    item: 30,
                    picker: |controller| picker(leaning(minutes(controller), 0.0)),
                }
                .boxed()
            },
        },
        Story {
            name: "off_axis_fraction: the columns of a picker lean towards each other",
            build: || {
                Row::new((
                    Expanded::new(Opened {
                        item: 7,
                        picker: |controller| picker(leaning(hours(controller), -0.4)),
                    }),
                    Expanded::new(Opened {
                        item: 30,
                        picker: |controller| picker(leaning(minutes(controller), 0.4)),
                    }),
                ))
                .boxed()
            },
        },
        Story {
            name: "looping(true): the first item follows the last one",
            build: || {
                Opened {
                    item: 58,
                    picker: |controller| picker(minutes(controller).looping(true)),
                }
                .boxed()
            },
        },
        Story {
            name: "scroll_direction(Axis::Horizontal): the wheel lies on its side",
            build: || {
                Opened {
                    item: 30,
                    picker: |controller| {
                        SizedBox::height(64.0)
                            .child(
                                ColoredBox::new(swatch::GROUND)
                                    .child(minutes(controller).scroll_direction(Axis::Horizontal)),
                            )
                            .boxed()
                    },
                }
                .boxed()
            },
        },
    ],
};
