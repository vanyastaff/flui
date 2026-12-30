//! Planes of a `Space3d` that cross show, pixel by pixel, the one that is nearer there (ADR-0591 §2).
//!
//! What a pixel has to be comes from the poses alone: the planes under its middle, blended from the
//! farthest. A pixel beside an edge or beside the line where two of them meet may be a mix.

use std::f64::consts::TAU;

use flui::geometry::Matrix4;
use flui::prelude::*;
use flui::testing::frame::Seam;
use flui::testing::golden::{self, Screenshot};
use flui::testing::scenario::{TestWindow, Tester, WindowSpec};

const SIDE: u32 = 240;
const GROUND: Color = Color::rgb(236, 239, 244);

#[derive(Clone, Copy, Debug)]
struct Sheet {
    pose: Matrix4,
    width: f64,
    height: f64,
    color: Color,
}

impl Sheet {
    const fn new(pose: Matrix4, (width, height): (f64, f64), color: Color) -> Self {
        Self {
            pose,
            width,
            height,
            color,
        }
    }

    /// How near it is at a place of the window, and how far inside its box that is, below nothing past
    /// it.
    fn at(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let seen = Matrix4::camera_at(500.0) * self.pose;
        let middle = f64::from(SIDE) / 2.0;
        let on = |x: f64, y: f64| {
            let inverse = seen.flattened().try_inverse()?;
            inverse.unproject_to_plane(x - middle, y - middle)
        };
        let (own_x, own_y) = on(x, y)?;
        let inside = |x: f64, y: f64| (self.width / 2.0 - x.abs()).min(self.height / 2.0 - y.abs());
        // In pixels of the window, by the longest way one of them goes on the sheet.
        let step = [(1.0, 0.0), (0.0, 1.0)].map(|(dx, dy)| {
            let (next_x, next_y) = on(x + dx, y + dy).unwrap_or((f64::INFINITY, 0.0));
            (next_x - own_x).hypot(next_y - own_y)
        });
        let nearness = seen.transform_point3([own_x, own_y, 0.0])[2];
        Some((nearness, inside(own_x, own_y) / step[0].max(step[1])))
    }
}

/// What a pixel shows, or `None` beside an edge or a crossing.
fn expected(sheets: &[Sheet], x: f64, y: f64) -> Option<[f64; 3]> {
    let mut under = Vec::new();
    for sheet in sheets {
        let Some((nearness, inside)) = sheet.at(x, y) else {
            continue;
        };
        if inside.abs() < 1.5 {
            return None;
        }
        if inside > 0.0 {
            under.push((nearness, sheet));
        }
    }
    under.sort_by(|a, b| a.0.total_cmp(&b.0));
    let order_at = |x: f64, y: f64| {
        let mut order: Vec<_> = (0..under.len()).collect();
        let near: Vec<_> = under
            .iter()
            .map(|(_, sheet)| sheet.at(x, y).map_or(0.0, |at| at.0))
            .collect();
        order.sort_by(|&a, &b| near[a].total_cmp(&near[b]));
        order
    };
    let around = [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)];
    let order = order_at(x, y);
    if around
        .iter()
        .any(|(dx, dy)| order_at(x + dx, y + dy) != order)
    {
        return None;
    }
    let channels = |color: Color| {
        let [red, green, blue, _] = color.to_rgba8();
        [red, green, blue].map(f64::from)
    };
    Some(under.iter().fold(channels(GROUND), |below, (_, sheet)| {
        let share = f64::from(sheet.color.to_rgba8()[3]) / 255.0;
        let own = channels(sheet.color);
        [0, 1, 2].map(|n| below[n] + (own[n] - below[n]) * share)
    }))
}

fn page(sheets: &[Sheet]) -> impl IntoView {
    let planes = sheets.iter().map(|sheet| {
        let ground = ColoredBox::new(sheet.color);
        Plane3d::new(SizedBox::new(sheet.width, sheet.height).child(ground)).pose(sheet.pose)
    });
    let space = Space3d::new(planes).perspective(500.0);
    ColoredBox::new(GROUND).child(Center::new().child(space))
}

fn picture(sheets: &[Sheet]) -> Option<Screenshot> {
    let goldens = golden::goldens!();
    let Some(renderer) = goldens.renderer() else {
        assert!(
            std::env::var_os("FLUI_REQUIRE_GOLDENS").is_none(),
            "the run requires a renderer"
        );
        eprintln!("skipping: no usable GPU");
        return None;
    };
    let page = page(sheets);
    let window = TestWindow::new(WindowSpec::new(SIDE, SIDE));
    let mut t = Tester::mount_in(page, window);
    let picture = t.settle().screenshot(renderer);
    Some(picture)
}

fn assert_shows_the_nearest(sheets: &[Sheet]) {
    let Some(picture) = picture(sheets) else {
        return;
    };
    let mut wrong = Vec::new();
    let mut compared = 0;
    for y in 0..SIDE {
        for x in 0..SIDE {
            let Some(expected) = expected(sheets, f64::from(x) + 0.5, f64::from(y) + 0.5) else {
                continue;
            };
            compared += 1;
            let at = ((y * SIDE + x) * 4) as usize;
            let shown = [0, 1, 2].map(|n| f64::from(picture.rgba()[at + n]));
            if (0..3).any(|n| (shown[n] - expected[n]).abs() > 2.5) {
                wrong.push((x, y, shown, expected));
            }
        }
    }
    assert!(compared > SIDE * SIDE / 2, "{compared}");
    let some = &wrong[..wrong.len().min(8)];
    assert!(wrong.is_empty(), "{} of {compared}: {some:?}", wrong.len());
}

const COLORS: [Color; 3] = [
    Color::rgb(200, 60, 40),
    Color::rgb(26, 102, 230),
    Color::rgb(39, 148, 96),
];

/// Two pages through each other, tipped so that neither the cut nor an edge is upright. The first is
/// wider than the second is tall, so the cut goes on past the second.
fn crossing(alpha: u8) -> [Sheet; 2] {
    let tip = Matrix4::rotation_x(-0.4) * Matrix4::rotation_z(0.2);
    let pose = |turn: f64| tip * Matrix4::rotation_y(turn);
    [
        Sheet::new(pose(0.7), (170.0, 150.0), COLORS[0].with_alpha(alpha)),
        Sheet::new(pose(-0.6), (180.0, 70.0), COLORS[1].with_alpha(alpha)),
    ]
}

#[test]
fn two_planes_that_cross_show_the_nearer_one() {
    assert_shows_the_nearest(&crossing(255));
}

/// A part drawn twice would be darker, and one left out lighter.
#[test]
fn two_panes_that_cross_are_each_seen_once() {
    assert_shows_the_nearest(&crossing(128));
}

#[test]
fn three_woven_bars_lie_over_and_under_each_other() {
    let bar = Matrix4::translation(0.0, 40.0, 0.0) * Matrix4::rotation_y(0.2);
    for alpha in [255, 128] {
        let bars = [0, 1, 2].map(|n: u8| {
            let turned = Matrix4::rotation_z(f64::from(n) * TAU / 3.0 + 0.1) * bar;
            let color = COLORS[usize::from(n)].with_alpha(alpha);
            Sheet::new(turned, (190.0, 30.0), color)
        });
        assert_shows_the_nearest(&bars);
    }
}

/// Each frame of the window is held to the same scene drawn whole: what the parts of a plane were and
/// what they are is drawn again, and nothing beside is lost.
#[test]
fn a_window_whose_planes_come_to_cross_and_part_again_keeps_no_old_part() {
    let renderer = match golden::window_renderer() {
        Ok(renderer) => renderer,
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GOLDENS").is_none(),
                "the run requires a renderer: {error}"
            );
            eprintln!("skipping: no usable GPU ({error})");
            return;
        }
    };
    let turned = |angle: f64, apart: f64| {
        let [mut first, second] = crossing(128);
        first.pose =
            Matrix4::translation(0.0, 0.0, apart) * first.pose * Matrix4::rotation_y(angle);
        [first, second]
    };
    let window = TestWindow::new(WindowSpec::new(SIDE, SIDE)).drawn_by(renderer);
    let mut t = Tester::mount_in(page(&turned(0.0, 0.0)), window);
    let mut last = t.frame().capture();
    for (angle, apart) in [(0.05, 0.0), (0.05, 400.0), (0.05, 0.0), (0.1, -20.0)] {
        t.replace_root(page(&turned(angle, apart)));
        drop(t.settle());
        let next = t.frame().capture();
        assert_ne!(
            next.record(Seam::Pixels),
            last.record(Seam::Pixels),
            "{angle} {apart}"
        );
        assert_eq!(t.recompute().held.last(), Some(&Seam::Pixels));
        last = next;
    }
}
