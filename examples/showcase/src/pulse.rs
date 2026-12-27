//! Pulse: a fitness dashboard on a dark desktop window.
//!
//! Material 3's dark theme, a rail of icons, stat tiles, activity rings and a week of steps painted
//! by [`CustomPainter`]s, and the week's workouts in a `DataTable`. The switch at the top moves
//! between two weeks, and the figures and the painters run from one to the other.

use std::any::Any;
use std::time::Duration;

use flui::geometry::{Point, Rect};
use flui::material::{DataCell, DataColumn, DataRow, DataTable};
use flui::painting::paint::{Paint, StrokeCap};
use flui::painting::typography::FontWeight;
use flui::prelude::*;
use flui::widgets::{Animated, AnimatedAlign, MotionBuilder};

use crate::ScreenSize;
use crate::ink::{icon, label, surface};

/// The window Pulse is drawn in.
pub const SIZE: ScreenSize = ScreenSize {
    width: 880,
    height: 640,
};

const GROUND: Color = Color::rgb(18, 20, 22);
const SIDEBAR: Color = Color::rgb(22, 25, 28);
const TILE: Color = Color::rgb(30, 35, 39);
const TRACK: Color = Color::rgb(42, 49, 54);
const TEAL: Color = Color::rgb(47, 211, 181);
const AMBER: Color = Color::rgb(245, 165, 36);
const CORAL: Color = Color::rgb(255, 107, 107);
const SELECTED: Color = Color::rgb(14, 124, 123);
const INK: Color = Color::rgb(230, 237, 243);
const MUTED: Color = Color::rgb(139, 148, 158);

/// How long the dashboard takes from one week to the other.
const TURN: Duration = Duration::from_millis(700);

const MOVE_GOAL: f64 = 800.0;
const EXERCISE_GOAL: f64 = 60.0;
const STAND_GOAL: f64 = 12.0;
const STEP_GOAL: f64 = 12_000.0;

/// The figures of one week, or of a moment between two.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Week {
    heart_rate: f64,
    /// Minutes slept a night.
    sleep: f64,
    energy: f64,
    /// Kilocalories moved, minutes exercised and hours stood.
    rings: [f64; 3],
    /// Steps on each day, Monday first.
    steps: [f64; 7],
}

/// This week, on its Sunday morning: today has no steps yet.
const THIS_WEEK: Week = Week {
    heart_rate: 62.0,
    sleep: 460.0,
    energy: 2_140.0,
    rings: [624.0, 34.0, 11.0],
    steps: [6_120.0, 9_480.0, 7_350.0, 11_920.0, 8_640.0, 4_700.0, 0.0],
};

const LAST_WEEK: Week = Week {
    heart_rate: 66.0,
    sleep: 415.0,
    energy: 2_390.0,
    rings: [744.0, 52.0, 8.0],
    steps: [
        9_300.0, 5_240.0, 10_410.0, 6_880.0, 7_920.0, 11_560.0, 8_150.0,
    ],
};

impl Week {
    /// The figures `share` of the way from this week to the last one.
    fn between(share: f64) -> Self {
        let at = |this: f64, last: f64| this + (last - this) * share;
        Self {
            heart_rate: at(THIS_WEEK.heart_rate, LAST_WEEK.heart_rate),
            sleep: at(THIS_WEEK.sleep, LAST_WEEK.sleep),
            energy: at(THIS_WEEK.energy, LAST_WEEK.energy),
            rings: std::array::from_fn(|i| at(THIS_WEEK.rings[i], LAST_WEEK.rings[i])),
            steps: std::array::from_fn(|i| at(THIS_WEEK.steps[i], LAST_WEEK.steps[i])),
        }
    }
}

/// The dashboard.
#[derive(Clone, Debug, Default, StatefulView)]
pub struct Pulse;

/// Which week the dashboard shows.
#[derive(Debug)]
pub struct PulseState {
    last_week: Signal<bool>,
}

impl StatefulView for Pulse {
    type State = PulseState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PulseState {
        PulseState {
            last_week: ctx.signal(false),
        }
    }
}

impl ViewState<Pulse> for PulseState {
    fn build(&self, _view: &Pulse, ctx: &dyn BuildContext) -> impl IntoView {
        let last_week = self.last_week.get(ctx);
        let figures = Animated::new(if last_week { 1.0 } else { 0.0 }, |share: &f64| {
            let week = Week::between(*share);
            Column::new((
                stats(week),
                SizedBox::height(212.0)
                    .child(Row::new((rings(week), Expanded::new(steps(week)))).spacing(16.0)),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .main_axis_size(MainAxisSize::Min)
            .spacing(20.0)
        })
        .duration(TURN);
        MaterialApp::new(
            Container::new().color(GROUND).child(
                Row::new((
                    rail(),
                    Expanded::new(
                        Padding::all(24.0).child(
                            Column::new((
                                header(self.last_week, last_week),
                                figures,
                                Expanded::new(workouts(last_week)),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::Stretch)
                            .spacing(20.0),
                        ),
                    ),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
            ),
        )
        .theme(ThemeData::dark())
        .theme_mode(ThemeMode::Dark)
    }
}

/// The places of the application, the first one open.
fn rail() -> impl View + Clone {
    let item = |code: u32, selected: bool| {
        let (ground, ink) = if selected {
            (SELECTED, Color::WHITE)
        } else {
            (SIDEBAR, MUTED)
        };
        Container::new()
            .width(48.0)
            .height(40.0)
            .decoration(surface(ground, 20.0))
            .child(Center::new().child(icon(code, 22.0, ink)))
    };
    Container::new().width(76.0).color(SIDEBAR).child(
        Padding::only(14.0, 26.0, 14.0, 20.0).child(
            Column::new((
                Padding::only(0.0, 0.0, 0.0, 20.0).child(icon(0xE87D, 30.0, TEAL)),
                item(0xE871, true),
                item(0xE566, false),
                item(0xEF44, false),
                item(0xEAA2, false),
                Spacer::new(),
                item(0xE8B8, false),
            ))
            .spacing(10.0),
        ),
    )
}

fn header(switch: Signal<bool>, last_week: bool) -> impl View + Clone {
    Row::new((
        Expanded::new(
            Column::new((
                label("Good morning, Alex", 26.0, INK, FontWeight::BOLD),
                label("Sunday, 13 December", 14.0, MUTED, FontWeight::NORMAL),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(4.0),
        ),
        week_switch(switch, last_week),
    ))
}

/// Two labels on one pill, a lighter plate under the week that shows.
fn week_switch(switch: Signal<bool>, last_week: bool) -> impl View + Clone {
    let choice = |name: &str, last: bool| {
        let ink = if last == last_week { INK } else { MUTED };
        Expanded::new(
            RawButton::new(SizedBox::height(36.0).child(Center::new().child(label(
                name,
                13.0,
                ink,
                FontWeight::W500,
            ))))
            .on_pressed(move |ctx| switch.set(ctx, last)),
        )
    };
    let plate = if last_week {
        Alignment::CENTER_RIGHT
    } else {
        Alignment::CENTER_LEFT
    };
    Container::new()
        .width(208.0)
        .height(36.0)
        .decoration(surface(TILE, 18.0))
        .child(Stack::new(vec![
            Positioned::fill(
                AnimatedAlign::new(plate).child(
                    Container::new()
                        .width(104.0)
                        .height(36.0)
                        .decoration(surface(SELECTED, 18.0)),
                ),
            )
            .boxed(),
            Positioned::fill(Row::new((
                choice("This week", false),
                choice("Last week", true),
            )))
            .boxed(),
        ]))
}

fn stats(week: Week) -> impl View + Clone {
    let stat = |code: u32, tint: Color, name: &str, value: String, unit: &str| {
        Expanded::new(
            Container::new()
                .padding(EdgeInsets::all(14.0))
                .decoration(surface(TILE, 16.0))
                .child(
                    Row::new((
                        Container::new()
                            .width(44.0)
                            .height(44.0)
                            .decoration(surface(tint.with_alpha(46), 22.0))
                            .child(Center::new().child(icon(code, 22.0, tint))),
                        Column::new((
                            label(name, 13.0, MUTED, FontWeight::NORMAL),
                            Row::new((
                                label(value, 24.0, INK, FontWeight::BOLD),
                                label(unit, 13.0, MUTED, FontWeight::NORMAL),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::End)
                            .spacing(6.0),
                        ))
                        .cross_axis_alignment(CrossAxisAlignment::Start)
                        .spacing(2.0),
                    ))
                    .spacing(12.0),
                ),
        )
    };
    let minutes = week.sleep.round();
    let sleep = format!("{} h {:02}", (minutes / 60.0).floor(), minutes % 60.0);
    Row::new((
        stat(
            0xE87D,
            CORAL,
            "Resting heart rate",
            group_thousands(week.heart_rate),
            "bpm",
        ),
        stat(0xEF44, Color::rgb(140, 156, 255), "Sleep", sleep, "min"),
        stat(
            0xEF55,
            AMBER,
            "Active energy",
            group_thousands(week.energy),
            "kcal",
        ),
    ))
    .spacing(16.0)
}

fn rings(week: Week) -> impl View + Clone {
    let [moved, exercised, stood] = week.rings;
    let of = |value: f64, goal: f64, unit: &str| format!("{value:.0} / {goal:.0}{unit}");
    Container::new()
        .width(300.0)
        .padding(EdgeInsets::all(18.0))
        .decoration(surface(TILE, 16.0))
        .child(
            Row::new((
                SizedBox::square(150.0).child(CustomPaint::new().painter(Rings {
                    progress: [
                        moved / MOVE_GOAL,
                        exercised / EXERCISE_GOAL,
                        stood / STAND_GOAL,
                    ],
                })),
                Column::new((
                    legend(TEAL, "Move", &of(moved, MOVE_GOAL, "")),
                    legend(AMBER, "Exercise", &of(exercised, EXERCISE_GOAL, " min")),
                    legend(CORAL, "Stand", &of(stood, STAND_GOAL, " h")),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .main_axis_alignment(MainAxisAlignment::Center)
                .spacing(14.0),
            ))
            .spacing(18.0),
        )
}

fn legend(tint: Color, name: &str, value: &str) -> impl View + Clone {
    Column::new((
        label(name, 12.0, MUTED, FontWeight::NORMAL),
        label(value, 14.0, tint, FontWeight::W600),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .spacing(2.0)
}

fn steps(week: Week) -> impl View + Clone {
    let total: f64 = week.steps.iter().sum();
    Container::new()
        .padding(EdgeInsets::all(18.0))
        .decoration(surface(TILE, 16.0))
        .child(
            Column::new((
                Row::new((
                    Expanded::new(label("Steps", 13.0, MUTED, FontWeight::NORMAL)),
                    label("Goal 12 000", 12.0, MUTED, FontWeight::NORMAL),
                )),
                label(group_thousands(total), 28.0, INK, FontWeight::BOLD),
                Expanded::new(CustomPaint::new().painter(Bars { steps: week.steps })),
                Row::new(
                    ["M", "T", "W", "T", "F", "S", "S"]
                        .into_iter()
                        .map(|day| {
                            Expanded::new(Center::new().child(label(
                                day,
                                11.0,
                                MUTED,
                                FontWeight::NORMAL,
                            )))
                        })
                        .collect::<Vec<_>>(),
                ),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .spacing(6.0),
        )
}

fn workouts(last_week: bool) -> impl View + Clone {
    let row = |name: &str, kind: &str, distance: &str, pace: &str, heart: &str| {
        DataRow::new(vec![
            DataCell::new(label(name, 14.0, INK, FontWeight::W500)),
            DataCell::new(label(kind, 14.0, MUTED, FontWeight::NORMAL)),
            DataCell::new(label(distance, 14.0, INK, FontWeight::NORMAL)),
            DataCell::new(label(pace, 14.0, INK, FontWeight::NORMAL)),
            DataCell::new(label(heart, 14.0, INK, FontWeight::NORMAL)),
        ])
    };
    let rows = if last_week {
        vec![
            row("Long run", "Run", "14.6 km", "5:34 /km", "144 bpm"),
            row("Pool laps", "Swim", "1.8 km", "2:05 /100 m", "132 bpm"),
            row("Coast ride", "Cycling", "41.0 km", "26.3 km/h", "142 bpm"),
        ]
    } else {
        vec![
            row("Morning run", "Run", "8.2 km", "5:12 /km", "148 bpm"),
            row("Intervals", "Run", "6.0 km", "4:48 /km", "161 bpm"),
            row("Hill ride", "Cycling", "32.5 km", "24.1 km/h", "139 bpm"),
        ]
    };
    let column = |name: &str, numeric: bool| {
        DataColumn::new(label(name, 12.0, MUTED, FontWeight::W500)).numeric(numeric)
    };
    Container::new()
        .padding(EdgeInsets::symmetric(8.0, 8.0))
        .decoration(surface(TILE, 16.0))
        .child(
            DataTable::new(
                vec![
                    column("Workout", false),
                    column("Type", false),
                    column("Distance", true),
                    column("Pace", true),
                    column("Heart rate", true),
                ],
                rows,
            )
            .heading_row_height(40.0)
            .data_row_min_height(44.0)
            .data_row_max_height(44.0)
            .divider_thickness(1.0),
        )
}

/// `n` with a space between each group of three digits.
fn group_thousands(n: f64) -> String {
    // The step counts are whole and far below `u64::MAX`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a sum of whole, non-negative step counts"
    )]
    let digits = (n.round() as u64).to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped
}

/// Three concentric activity rings, each filled to its share of a turn from twelve o'clock.
#[derive(Debug, PartialEq)]
struct Rings {
    progress: [f64; 3],
}

impl CustomPainter for Rings {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let center = Point::new(size.width / 2.0, size.height / 2.0);
        let width = 14.0;
        let canvas = ctx.canvas();
        for (ring, (share, tint)) in self.progress.iter().zip([TEAL, AMBER, CORAL]).enumerate() {
            let radius =
                size.width.min(size.height) / 2.0 - width / 2.0 - f64::from(ring as u8) * 18.0;
            let bounds = Rect::from_ltwh(
                center.x - radius,
                center.y - radius,
                radius * 2.0,
                radius * 2.0,
            );
            canvas.draw_circle(center, radius, &Paint::stroke(tint.with_alpha(48), width));
            canvas.draw_arc(
                bounds,
                -std::f64::consts::FRAC_PI_2,
                std::f64::consts::TAU * share,
                false,
                &Paint::stroke(tint, width).with_stroke_cap(StrokeCap::Round),
            );
        }
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

/// One rounded bar per day, scaled to the step goal; the best day is amber, a day with no steps
/// yet shows its empty track.
#[derive(Debug, PartialEq)]
struct Bars {
    steps: [f64; 7],
}

impl CustomPainter for Bars {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let slot = size.width / 7.0;
        let width = (slot * 0.42).min(22.0);
        let best = self.steps.iter().copied().fold(0.0, f64::max);
        let canvas = ctx.canvas();
        for (day, steps) in self.steps.iter().enumerate() {
            let x = slot * (f64::from(day as u8) + 0.5);
            let top = width / 2.0;
            let bottom = size.height - width / 2.0;
            let track = Paint::stroke(TRACK, width).with_stroke_cap(StrokeCap::Round);
            canvas.draw_line(Point::new(x, top), Point::new(x, bottom), &track);
            if *steps > 0.0 {
                let share = (steps / STEP_GOAL).min(1.0);
                let tint = if *steps == best { AMBER } else { TEAL };
                let paint = Paint::stroke(tint, width).with_stroke_cap(StrokeCap::Round);
                canvas.draw_line(
                    Point::new(x, bottom - (bottom - top) * share),
                    Point::new(x, bottom),
                    &paint,
                );
            }
        }
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}
