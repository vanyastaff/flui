use std::f64::consts::{FRAC_PI_2, FRAC_PI_3, PI};
use std::time::Duration;

use flui::geometry::Matrix4;
use flui::prelude::*;
use flui::rendering::TransformMotion;
use flui::widgets::Animated;

use crate::page::{Page, Story};
use crate::pages::{motion, stage, swatch};

shows!(Space3d);

const FACES: [Color; 6] = [
    Color::rgb(26, 102, 230),
    Color::rgb(230, 126, 34),
    Color::rgb(39, 148, 96),
    Color::rgb(176, 58, 118),
    Color::rgb(94, 80, 190),
    Color::rgb(60, 64, 72),
];

/// A live button with a number on a color.
fn face(index: usize, width: f64, height: f64) -> impl IntoView {
    let button = RawButton::new(Text::new((index + 1).to_string())).on_pressed(|_ctx| {});
    SizedBox::new(width, height)
        .child(ColoredBox::new(FACES[index]).child(Center::new().child(button)))
}

/// The six faces of a cube of `edge`: each steps out of the middle and turns.
fn cube(edge: f64) -> Space3d {
    let sides = (0..4_u8).map(|n| Matrix4::rotation_y(f64::from(n) * FRAC_PI_2));
    let ends = [FRAC_PI_2, -FRAC_PI_2].map(Matrix4::rotation_x);
    let planes = sides.chain(ends).enumerate().map(|(index, turn)| {
        let out = Matrix4::translation(0.0, 0.0, edge / 2.0);
        Plane3d::new(face(index, edge, edge)).pose(turn * out)
    });
    Space3d::new(planes).perspective(600.0)
}

/// `count` cards that stand around a ring.
fn ring(count: u8) -> Space3d {
    let step = 2.0 * PI / f64::from(count);
    let planes = (0..count).map(|n| {
        let out = Matrix4::translation(0.0, 0.0, 120.0);
        Plane3d::new(face(usize::from(n), 88.0, 120.0))
            .pose(Matrix4::rotation_y(f64::from(n) * step) * out)
    });
    Space3d::new(planes).perspective(700.0)
}

/// A card with two sides, of which one shows.
fn card() -> Space3d {
    let front = Plane3d::new(stage::marked(200.0, 120.0)).hidden_from_behind();
    let back = Plane3d::new(stage::tile(swatch::OTHER, 200.0, 120.0))
        .pose(Matrix4::rotation_y(PI))
        .hidden_from_behind();
    Space3d::new([front, back]).perspective(800.0)
}

/// Three sheets through each other, each turned a third of a circle from the next.
fn star() -> Space3d {
    let planes = (0..3_u8).map(|n| {
        Plane3d::new(face(usize::from(n), 180.0, 100.0))
            .pose(Matrix4::rotation_y(f64::from(n) * FRAC_PI_3))
    });
    Space3d::new(planes).perspective(700.0)
}

/// `space` turned about Y by `step` at each press, and tipped a little.
fn turned_by(presses: u64, step: f64, tip: f64, space: fn() -> Space3d) -> BoxedView {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a count of presses is far below 2^53"
    )]
    let target = presses as f64 * step;
    let turning = Animated::new(target, move |angle: &f64| {
        let pose = Matrix4::rotation_x(tip) * Matrix4::rotation_y(*angle);
        space()
            .pose(pose)
            .motion(TransformMotion::when((angle - target).abs() > 1e-9))
    });
    stage::ground(
        240.0,
        Center::new().child(turning.duration(Duration::from_millis(700))),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "space-3d",
    title: "Space3d",
    summary: "Stands live widgets in one 3D space under one camera; the nearer plane covers the farther and is hit first, and two that cross each show in part.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A cube of six live buttons turns by a face at each press",
            build: || {
                motion::on_press(|presses| turned_by(presses, FRAC_PI_2, -0.45, || cube(110.0)))
            },
        },
        Story {
            name: "Six cards around a ring",
            build: || motion::on_press(|presses| turned_by(presses, FRAC_PI_3, -0.25, || ring(6))),
        },
        Story {
            name: "A card with two sides: the one turned away is neither drawn nor hit",
            build: || motion::on_press(|presses| turned_by(presses, PI, 0.0, card)),
        },
        Story {
            name: "Three sheets through each other: each shows, and is pressed, where it is nearest",
            build: || motion::on_press(|presses| turned_by(presses, FRAC_PI_3, -0.35, star)),
        },
        Story {
            name: "The cube at rest, half a face turned",
            build: || {
                let pose = Matrix4::rotation_x(-0.45) * Matrix4::rotation_y(0.6);
                stage::ground(240.0, Center::new().child(cube(110.0).pose(pose)))
            },
        },
    ],
};
