//! Pulse: a fitness dashboard on a dark desktop window.
//!
//! Material 3's dark theme, a side bar, stat tiles, activity rings and a week of steps painted by
//! [`CustomPainter`]s, and the week's workouts in a `DataTable`.

use std::any::Any;

use flui::geometry::{Point, Rect};
use flui::material::{DataCell, DataColumn, DataRow, DataTable};
use flui::painting::paint::{Paint, StrokeCap};
use flui::painting::typography::FontWeight;
use flui::prelude::*;

use crate::ScreenSize;
use crate::ink::{icon, label, surface};

/// The window Pulse is drawn in.
pub const SIZE: ScreenSize = ScreenSize {
    width: 1040,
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

/// Steps on each day of the week, Monday first; the last is today, so far.
const STEPS: [f64; 7] = [6_120.0, 9_480.0, 7_350.0, 11_920.0, 8_640.0, 4_700.0, 0.0];
const STEP_GOAL: f64 = 12_000.0;

/// The dashboard.
#[derive(Clone, Debug, Default, StatelessView)]
pub struct Pulse;

impl StatelessView for Pulse {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        MaterialApp::new(
            Container::new().color(GROUND).child(
                Row::new((
                    side_bar(),
                    Expanded::new(
                        Padding::all(28.0).child(
                            Column::new((
                                header(),
                                stats(),
                                SizedBox::height(212.0).child(
                                    Row::new((rings(), Expanded::new(week()))).spacing(16.0),
                                ),
                                Expanded::new(workouts()),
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

fn side_bar() -> impl View + Clone {
    let item = |code: u32, name: &str, selected: bool| {
        let (ground, ink) = if selected {
            (SELECTED, Color::WHITE)
        } else {
            (SIDEBAR, MUTED)
        };
        Container::new()
            .height(40.0)
            .padding(EdgeInsets::symmetric(0.0, 14.0))
            .decoration(surface(ground, 20.0))
            .child(
                Row::new((
                    icon(code, 20.0, ink),
                    label(name, 14.0, ink, FontWeight::W500),
                ))
                .spacing(12.0),
            )
    };
    Container::new().width(208.0).color(SIDEBAR).child(
        Padding::all(20.0).child(
            Column::new((
                Padding::only(6.0, 4.0, 0.0, 24.0).child(
                    Row::new((
                        icon(0xE87D, 26.0, TEAL),
                        label("Pulse", 22.0, INK, FontWeight::BOLD),
                    ))
                    .spacing(10.0),
                ),
                item(0xE871, "Overview", true),
                item(0xE566, "Workouts", false),
                item(0xEF44, "Sleep", false),
                item(0xEAA2, "Heart", false),
                Spacer::new(),
                item(0xE8B8, "Settings", false),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .spacing(6.0),
        ),
    )
}

fn header() -> impl View + Clone {
    Row::new((
        Expanded::new(
            Column::new((
                label("Good morning, Alex", 26.0, INK, FontWeight::BOLD),
                label("Sunday, 13 December", 14.0, MUTED, FontWeight::NORMAL),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(4.0),
        ),
        Container::new()
            .padding(EdgeInsets::symmetric(8.0, 16.0))
            .decoration(surface(TILE, 18.0))
            .child(label("This week", 13.0, INK, FontWeight::W500)),
    ))
}

fn stats() -> impl View + Clone {
    let stat = |code: u32, tint: Color, name: &str, value: &str, unit: &str| {
        Expanded::new(
            Container::new()
                .padding(EdgeInsets::all(16.0))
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
                    .spacing(14.0),
                ),
        )
    };
    Row::new((
        stat(0xE87D, CORAL, "Resting heart rate", "62", "bpm"),
        stat(0xEF44, Color::rgb(140, 156, 255), "Sleep", "7 h 40", "min"),
        stat(0xEF55, AMBER, "Active energy", "2 140", "kcal"),
    ))
    .spacing(16.0)
}

fn rings() -> impl View + Clone {
    Container::new()
        .width(300.0)
        .padding(EdgeInsets::all(18.0))
        .decoration(surface(TILE, 16.0))
        .child(
            Row::new((
                SizedBox::square(150.0).child(CustomPaint::new().painter(Rings {
                    progress: [0.78, 0.56, 0.92],
                })),
                Column::new((
                    legend(TEAL, "Move", "624 / 800"),
                    legend(AMBER, "Exercise", "34 / 60 min"),
                    legend(CORAL, "Stand", "11 / 12 h"),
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

fn week() -> impl View + Clone {
    let total: f64 = STEPS.iter().sum();
    Container::new()
        .padding(EdgeInsets::all(18.0))
        .decoration(surface(TILE, 16.0))
        .child(
            Column::new((
                Row::new((
                    Expanded::new(label("Steps this week", 13.0, MUTED, FontWeight::NORMAL)),
                    label("Goal 12 000", 12.0, MUTED, FontWeight::NORMAL),
                )),
                label(group_thousands(total), 28.0, INK, FontWeight::BOLD),
                Expanded::new(CustomPaint::new().painter(Bars { steps: STEPS })),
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

fn workouts() -> impl View + Clone {
    let row = |name: &str, kind: &str, distance: &str, pace: &str, heart: &str| {
        DataRow::new(vec![
            DataCell::new(label(name, 14.0, INK, FontWeight::W500)),
            DataCell::new(label(kind, 14.0, MUTED, FontWeight::NORMAL)),
            DataCell::new(label(distance, 14.0, INK, FontWeight::NORMAL)),
            DataCell::new(label(pace, 14.0, INK, FontWeight::NORMAL)),
            DataCell::new(label(heart, 14.0, INK, FontWeight::NORMAL)),
        ])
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
                    column("Avg heart rate", true),
                ],
                vec![
                    row("Morning run", "Run", "8.2 km", "5:12 /km", "148 bpm"),
                    row("Intervals", "Run", "6.0 km", "4:48 /km", "161 bpm"),
                    row("Hill ride", "Cycling", "32.5 km", "24.1 km/h", "139 bpm"),
                ],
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
