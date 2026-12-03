//! The upper blocks of the overview: the metric cards, the revenue chart and the filter card.

use std::rc::Rc;

use flui::prelude::*;

use crate::spec::{self, Status};
use crate::style::{self, BOLD, REGULAR, SEMIBOLD, WHITE, card, color, filled, pill, sized, text};
use crate::topbar::{Switch, primary_button};
use crate::{AppData, AppSignals};

/// Places `child` at (`x`, `y`) inside a stack.
fn at(x: f64, y: f64, child: impl IntoView) -> Positioned {
    Positioned::new(child).left(x).top(y)
}

/// The four metric cards, which show the live values while live is on.
#[derive(Clone, PartialEq, StatelessView)]
pub struct Kpis {
    pub live: Signal<bool>,
    pub tick: Signal<u64>,
}

impl StatelessView for Kpis {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // The startup values show again once live is off, whatever the timer reached.
        let tick = if self.live.get(ctx) {
            self.tick.get(ctx)
        } else {
            0
        };
        let mut cards: Vec<BoxedView> = Vec::with_capacity(2 * spec::KPI_COUNT);
        for (k, kpi) in spec::KPIS.iter().enumerate() {
            if k > 0 {
                cards.push(SizedBox::width(f64::from(spec::GAP)).boxed());
            }
            cards.push(Expanded::new(kpi_card(k, kpi, tick)).boxed());
        }
        SizedBox::height(f64::from(spec::KPI_HEIGHT))
            .child(Row::new(cards).cross_axis_alignment(CrossAxisAlignment::Stretch))
    }
}

/// Returns metric card `k` at live tick `tick`.
fn kpi_card(k: usize, kpi: &spec::Kpi, tick: u64) -> impl IntoView {
    let (bg, fg) = if kpi.up {
        (spec::UP_BG, spec::UP_TEXT)
    } else {
        (spec::DOWN_BG, spec::DOWN_TEXT)
    };
    let mut layers: Vec<BoxedView> = vec![
        at(20.0, 18.0, text(kpi.label, 13.0, spec::MUTED, REGULAR)).boxed(),
        at(
            20.0,
            40.0,
            text(spec::kpi_value(k, tick), 24.0, spec::TEXT, BOLD),
        )
        .boxed(),
        at(20.0, 78.0, pill(kpi.delta, 22.0, 8.0, bg, fg)).boxed(),
    ];
    let bars = spec::SPARK_BARS as f64;
    let span = (bars - 1.0) * f64::from(spec::SPARK_STEP) + f64::from(spec::SPARK_BAR_WIDTH);
    for (i, height) in kpi.spark.iter().enumerate() {
        let right =
            20.0 + span - i as f64 * f64::from(spec::SPARK_STEP) - f64::from(spec::SPARK_BAR_WIDTH);
        layers.push(
            Positioned::new(sized(
                f64::from(spec::SPARK_BAR_WIDTH),
                f64::from(*height),
                filled(spec::SPARK, 2.0),
            ))
            .right(right)
            .top(92.0 - f64::from(*height))
            .boxed(),
        );
    }
    Container::new()
        .decoration(card())
        .child(Stack::new(layers))
}

/// The revenue chart: the title, the segmented control and the bars of the selected series.
#[derive(Clone, PartialEq, StatelessView)]
pub struct Chart {
    pub segment: Signal<usize>,
    pub compare: Signal<bool>,
}

impl StatelessView for Chart {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let (segment, compare) = (self.segment.get(ctx), self.compare.get(ctx));
        let mut segments: Vec<BoxedView> = Vec::with_capacity(spec::SEGMENTS.len());
        for (i, label) in spec::SEGMENTS.iter().enumerate() {
            let selected = i == segment;
            let signal = self.segment;
            let decoration = if selected {
                filled(WHITE, 6.0).set_box_shadow(Some(vec![style::shadow(spec::SHADOW_SMALL)]))
            } else {
                flui::painting::styling::BoxDecoration::new()
            };
            segments.push(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |ctx| signal.set(ctx, i))
                    .child(
                        Container::new()
                            .width(f64::from(spec::SEGMENT_WIDTH))
                            .height(f64::from(spec::SEGMENT_HEIGHT))
                            .alignment(Alignment::CENTER)
                            .decoration(decoration)
                            .child(text(
                                *label,
                                13.0,
                                if selected { spec::TEXT } else { spec::MUTED },
                                SEMIBOLD,
                            )),
                    )
                    .boxed(),
            );
        }
        let control = Container::new()
            .padding(EdgeInsets::all(2.0))
            .decoration(filled(spec::SEGMENT_TRACK, 8.0))
            .child(Row::new(segments).main_axis_size(MainAxisSize::Min));
        let plot_height = f64::from(spec::PLOT_BOTTOM - spec::PLOT_TOP);
        let mut plot: Vec<BoxedView> = Vec::new();
        for y in spec::GRID_LINES {
            plot.push(
                Positioned::new(SizedBox::height(1.0).child(ColoredBox::new(color(spec::GRID))))
                    .left(0.0)
                    .right(0.0)
                    .top(f64::from(y - spec::PLOT_TOP))
                    .boxed(),
            );
        }
        let bar = |x: f64, width: f64, height: f64, rgb: u32| {
            Positioned::new(sized(
                width,
                height,
                filled(rgb, 0.0).set_border_radius(Some(style::top_radius(4.0))),
            ))
            .left(x)
            .top(plot_height - height)
            .boxed()
        };
        for i in 0..spec::CHART_BARS {
            let slot = i as f64 * f64::from(spec::CHART_SLOT);
            let height = f64::from(spec::bar_height(segment, i));
            if compare {
                let previous = f64::from(spec::previous_height(segment, i));
                plot.push(bar(slot + 3.0, 8.0, previous, spec::BAR_PREVIOUS));
                plot.push(bar(slot + 13.0, 8.0, height, spec::BAR));
            } else {
                plot.push(bar(slot + 4.0, 17.0, height, spec::BAR));
            }
        }
        let plot_width = f64::from(spec::CHART_SLOT) * spec::CHART_BARS as f64;
        Container::new().decoration(card()).child(Stack::new((
            at(
                20.0,
                20.0,
                text(spec::CHART_TITLE, 16.0, spec::TEXT, SEMIBOLD),
            ),
            Positioned::new(control).right(20.0).top(16.0),
            at(
                20.0,
                f64::from(spec::PLOT_TOP) - 216.0,
                SizedBox::new(plot_width, plot_height).child(Stack::new(plot)),
            ),
        )))
    }
}

/// The filter card: the status checkboxes, the compare switch and the buttons.
#[derive(Clone, StatelessView)]
pub struct Filters {
    pub signals: AppSignals,
    pub data: Rc<AppData>,
}

impl StatelessView for Filters {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let s = self.signals;
        let card_y = 216.0;
        let mut layers: Vec<BoxedView> = vec![
            at(
                20.0,
                20.0,
                text(spec::FILTERS_TITLE, 16.0, spec::TEXT, SEMIBOLD),
            )
            .boxed(),
        ];
        for (k, status) in Status::ALL.iter().enumerate() {
            let y = f64::from(spec::CHECK_TOP) + k as f64 * f64::from(spec::CHECK_STRIDE) - card_y;
            layers.push(
                at(
                    20.0,
                    y,
                    StatusCheckbox {
                        row: k,
                        label: status.label(),
                        shown: s.shown,
                    },
                )
                .boxed(),
            );
        }
        layers.push(
            at(
                20.0,
                f64::from(spec::COMPARE_Y) - card_y,
                SizedBox::height(28.0).child(Align::new(Alignment::CENTER_LEFT).child(text(
                    spec::COMPARE_LABEL,
                    14.0,
                    spec::TEXT,
                    REGULAR,
                ))),
            )
            .boxed(),
        );
        layers.push(
            at(
                f64::from(spec::SWITCH_X) - 920.0,
                f64::from(spec::SWITCH_Y) - card_y,
                Switch { on: s.compare },
            )
            .boxed(),
        );
        let controller = self.data.search_field.clone();
        let reset = GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |ctx| {
                let _ = s.shown.set(ctx, [true; 4]);
                let _ = s.compare.set(ctx, false);
                let _ = s.segment.set(ctx, 0);
                let _ = s.sorted.set(ctx, false);
                controller.clear();
                s.search.set(ctx, String::new())
            })
            .child(
                Container::new()
                    .width(f64::from(spec::BUTTON_WIDTH))
                    .height(f64::from(spec::CONTROL_HEIGHT))
                    .alignment(Alignment::CENTER)
                    .decoration(
                        filled(spec::SECONDARY_BG, 8.0)
                            .set_border(Some(style::border(spec::SECONDARY_BORDER))),
                    )
                    .child(text(spec::RESET_LABEL, 14.0, spec::TEXT, SEMIBOLD)),
            );
        let buttons_y = f64::from(spec::BUTTONS_Y) - card_y;
        layers.push(at(f64::from(spec::RESET_X) - 920.0, buttons_y, reset).boxed());
        layers.push(
            at(
                f64::from(spec::APPLY_X) - 920.0,
                buttons_y,
                GestureDetector::new()
                    .on_tap(|_ctx| {})
                    .child(primary_button(
                        spec::APPLY_LABEL,
                        f64::from(spec::BUTTON_WIDTH),
                    )),
            )
            .boxed(),
        );
        Container::new()
            .width(f64::from(spec::FILTERS_WIDTH))
            .decoration(card())
            .child(Stack::new(layers))
    }
}

/// One status checkbox and its label. `flui-widgets` has no checkbox outside the Material
/// catalog, so it is a box under a tap gesture.
#[derive(Clone, PartialEq, StatelessView)]
struct StatusCheckbox {
    row: usize,
    label: &'static str,
    shown: Signal<[bool; 4]>,
}

impl StatelessView for StatusCheckbox {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let (row, shown) = (self.row, self.shown);
        let checked = shown.get(ctx)[row];
        let size = f64::from(spec::CHECK_SIZE);
        let check = if checked {
            Container::new()
                .width(size)
                .height(size)
                .alignment(Alignment::CENTER)
                .decoration(filled(spec::PRIMARY, 4.0))
                .child(text("✓", 12.0, WHITE, BOLD))
        } else {
            Container::new()
                .width(size)
                .height(size)
                .decoration(filled(WHITE, 4.0).set_border(Some(style::border(spec::INPUT_BORDER))))
        };
        GestureDetector::new()
            .behavior(HitTestBehavior::Opaque)
            .on_tap(move |ctx| shown.update(ctx, |s| s[row] = !s[row]))
            .child(
                SizedBox::new(296.0, f64::from(spec::CHECK_STRIDE)).child(Row::new((
                    check,
                    SizedBox::width(f64::from(968.0 - spec::CHECK_X) - size),
                    text(self.label, 14.0, spec::TEXT, REGULAR),
                ))),
            )
    }
}
