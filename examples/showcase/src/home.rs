//! Home: a smart-home remote on an iPhone-style screen.
//!
//! The Cupertino catalog's page scaffold, navigation bar and filled button, grouped rows in the
//! iOS settings style, and a lit 3D speaker and lamp in a `Scene3dView` at the top. The rows
//! work: the ceiling lights dim the scene, and the speaker pauses the track.

use std::rc::Rc;
use std::time::Duration;

use flui::cupertino::{
    CupertinoApp, CupertinoButton, CupertinoNavigationBar, CupertinoPageScaffold,
};
use flui::geometry::Matrix4;
use flui::painting::scene3d::{
    Camera3d, EnvironmentLight3d, Mesh3d, MeshInstance3d, PbrMaterial, PointLight3d, Scene3d,
};
use flui::painting::styling::{
    BorderRadius, BorderRadiusExt, BoxDecoration, Gradient, LinearGradient, RadialGradient,
};
use flui::painting::typography::FontWeight;
use flui::prelude::*;
use flui::rendering::HitTestBehavior;
use flui::semantics::Toggled;
use flui::widgets::{
    Actions, ActivateIntent, Animated, AnimatedAlign, AnimatedContainer, ButtonActivateIntent,
    CallbackAction, ExcludeSemantics, Focus, FocusRing, GestureDetector, MotionBuilder, Semantics,
};

use crate::ScreenSize;
use crate::ink::{icon, label, surface};

/// The phone Home is drawn on.
pub const SIZE: ScreenSize = ScreenSize {
    width: 390,
    height: 800,
};

const GROUPED: Color = Color::rgb(242, 242, 247);
const ROW: Color = Color::WHITE;
const SEPARATOR: Color = Color::rgb(229, 229, 234);
const INK: Color = Color::rgb(0, 0, 0);
const SECONDARY: Color = Color::rgb(142, 142, 147);
const GREEN: Color = Color::rgb(52, 199, 89);
const OFF: Color = Color::rgb(233, 233, 234);
const BLUE: Color = Color::rgb(0, 122, 255);
const RED: Color = Color::rgb(255, 59, 48);
const ORANGE: Color = Color::rgb(255, 149, 0);
const INDIGO: Color = Color::rgb(88, 86, 214);

/// How long the room takes to dim, and to light up again.
const DIMMING: Duration = Duration::from_millis(450);

/// The remote's living-room screen.
#[derive(Clone, Debug, Default, StatefulView)]
pub struct Home;

/// What the rows switch.
#[derive(Debug)]
pub struct HomeState {
    lights: Signal<bool>,
    speaker: Signal<bool>,
    garden: Signal<bool>,
    room: Rc<Room>,
}

impl StatefulView for Home {
    type State = HomeState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HomeState {
        HomeState {
            lights: ctx.signal(true),
            speaker: ctx.signal(true),
            garden: ctx.signal(false),
            room: Rc::new(Room::new()),
        }
    }
}

impl ViewState<Home> for HomeState {
    fn build(&self, _view: &Home, ctx: &dyn BuildContext) -> impl IntoView {
        let playing = self.speaker.get(ctx);
        CupertinoApp::new(
            CupertinoPageScaffold::new(
                Padding::only(16.0, 56.0, 16.0, 0.0).child(
                    Column::new((
                        label("Good evening", 34.0, INK, FontWeight::BOLD),
                        stage(Rc::clone(&self.room), self.lights.get(ctx)),
                        now_playing(playing),
                        group(vec![
                            switch_row(0xE0F0, ORANGE, "Ceiling lights", self.lights, ctx),
                            switch_row(0xE32D, INDIGO, "Speaker", self.speaker, ctx),
                            value_row(0xF076, RED, "Thermostat", "21.5°"),
                            value_row(0xE897, BLUE, "Front door", "Locked"),
                            switch_row(0xEA63, GREEN, "Garden lights", self.garden, ctx),
                        ]),
                        SizedBox::height(50.0).child(
                            CupertinoButton::filled(label(
                                "Play everywhere",
                                17.0,
                                Color::WHITE,
                                FontWeight::W600,
                            ))
                            // The padding of a large button leaves 18 px of these 50, less than the line
                            // of the label.
                            .padding(EdgeInsets::symmetric(14.0, 20.0))
                            .on_pressed({
                                let speaker = self.speaker;
                                move |ctx| speaker.set(ctx, true)
                            }),
                        ),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(16.0),
                ),
            )
            .navigation_bar(
                CupertinoNavigationBar::new()
                    .middle(label("Living room", 17.0, INK, FontWeight::W600))
                    .trailing(Padding::only(0.0, 0.0, 12.0, 0.0).child(label(
                        "Edit",
                        17.0,
                        BLUE,
                        FontWeight::NORMAL,
                    ))),
            )
            .background_color(GROUPED),
        )
    }
}

/// The speaker and the lamp on a soft round ground, dimmed to dusk as the ceiling lights go out.
fn stage(room: Rc<Room>, lights: bool) -> impl View + Clone {
    Animated::new(if lights { 1.0 } else { 0.0 }, move |glow: &f64| {
        let glow = glow.clamp(0.0, 1.0);
        Container::new()
            .height(210.0)
            .decoration(
                BoxDecoration::with_gradient(Gradient::Radial(RadialGradient::new(
                    Alignment::new(-0.2, -0.4),
                    0.9,
                    [
                        Color::lerp(Color::rgb(66, 74, 96), Color::WHITE, glow),
                        Color::lerp(Color::rgb(24, 27, 38), Color::rgb(221, 227, 233), glow),
                    ],
                )))
                .set_border_radius(Some(BorderRadius::circular(18.0))),
            )
            .child(Scene3dView::new(room.scene(glow)))
    })
    .duration(DIMMING)
}

/// The speaker's body: an ellipsoid, by its center and its half sizes.
const BODY_CENTER: [f64; 3] = [-0.7, 0.05, 0.0];
const BODY_RADII: [f64; 3] = [0.62, 0.98, 0.62];

/// The meshes of the room, made once: a frame of the dimming changes the light, not the shapes.
#[derive(Debug)]
struct Room {
    body: Mesh3d,
    driver: Mesh3d,
    stem: Mesh3d,
}

impl Room {
    fn new() -> Self {
        Self {
            body: Mesh3d::uv_sphere(1.0, 48, 32),
            driver: Mesh3d::uv_sphere(1.0, 32, 16),
            stem: Mesh3d::cube(1.0),
        }
    }

    /// The room under its lamp, off at a `glow` of 0 and lit at 1.
    fn scene(&self, glow: f64) -> Scene3d {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a share of 1, which the scene takes as `f32`"
        )]
        let lit = glow as f32;
        let speaker = PbrMaterial::from_color(Color::rgb(58, 63, 69), 0.55);
        let grille = PbrMaterial::from_color(Color::rgb(92, 98, 106), 0.8);
        let shade = PbrMaterial::from_color(Color::rgb(250, 244, 232), 0.35).emissive([
            0.55 * lit,
            0.42 * lit,
            0.22 * lit,
        ]);
        let brass = PbrMaterial::from_color(Color::rgb(196, 160, 98), 0.3).metallic(0.9);
        let ambient = 0.25 + 0.65 * lit;
        let at = |mesh: &Mesh3d, material: &PbrMaterial, place: [f64; 3], size: [f64; 3]| {
            MeshInstance3d::new(
                mesh.clone(),
                material.clone(),
                Matrix4::translation(place[0], place[1], place[2])
                    * Matrix4::scaling(size[0], size[1], size[2]),
            )
        };
        // A driver sits in the speaker's face and is turned as the face is at its height.
        let driver = |y: f64, radius: f64| {
            let rise = (y - BODY_CENTER[1]) / BODY_RADII[1];
            let forward = (1.0 - rise * rise).sqrt();
            let tilt = (rise / BODY_RADII[1]).atan2(forward / BODY_RADII[2]);
            MeshInstance3d::new(
                self.driver.clone(),
                grille.clone(),
                Matrix4::translation(BODY_CENTER[0], y, forward * BODY_RADII[2] - 0.03)
                    * Matrix4::rotation_x(-tilt)
                    * Matrix4::scaling(radius, radius, 0.12),
            )
        };
        Scene3d::new(Camera3d::perspective(
            [0.0, 0.7, 4.1],
            [0.0, 0.1, 0.0],
            std::f64::consts::FRAC_PI_4,
        ))
        // The speaker: a tall rounded body with two drivers on its face.
        .with_instance(at(&self.body, &speaker, BODY_CENTER, BODY_RADII))
        .with_instance(driver(0.38, 0.24))
        .with_instance(driver(-0.22, 0.32))
        // The lamp: a glowing shade on a brass stem and foot.
        .with_instance(at(&self.body, &shade, [1.0, 0.55, 0.0], [0.5, 0.36, 0.5]))
        .with_instance(at(&self.stem, &brass, [1.0, -0.25, 0.0], [0.06, 0.9, 0.06]))
        .with_instance(at(
            &self.driver,
            &brass,
            [1.0, -0.72, 0.0],
            [0.34, 0.06, 0.34],
        ))
        .with_environment(EnvironmentLight3d::new(
            [0.62, 0.66, 0.72],
            [0.3, 0.28, 0.26],
            ambient,
        ))
        .punctual_light(PointLight3d::new(
            [1.0, 0.6, 1.4],
            [1.0, 0.84, 0.62],
            18.0 * lit,
        ))
        .punctual_light(PointLight3d::new(
            [-2.5, 2.5, 3.0],
            [0.9, 0.95, 1.0],
            6.0 + 24.0 * lit,
        ))
        .with_clear_color(Color::TRANSPARENT)
    }
}

/// The track the speaker plays: cover, title, artist, and a glyph that pauses or resumes it.
fn now_playing(playing: bool) -> impl View + Clone {
    Container::new()
        .padding(EdgeInsets::all(12.0))
        .decoration(surface(ROW, 14.0))
        .child(
            Row::new((
                Container::new().width(48.0).height(48.0).decoration(
                    BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::diagonal([
                        Color::rgb(255, 94, 98),
                        Color::rgb(255, 153, 102),
                        Color::rgb(88, 86, 214),
                    ])))
                    .set_border_radius(Some(BorderRadius::circular(10.0))),
                ),
                Expanded::new(
                    Column::new((
                        label("Night Drive", 16.0, INK, FontWeight::W600),
                        label("Aurora Lane", 14.0, SECONDARY, FontWeight::NORMAL),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Start)
                    .spacing(2.0),
                ),
                icon(if playing { 0xE034 } else { 0xE037 }, 30.0, INK),
            ))
            .spacing(12.0),
        )
}

/// A row that switches `on`, wherever it is tapped, and is announced with its state.
fn switch_row(
    code: u32,
    tint: Color,
    name: &str,
    on: Signal<bool>,
    ctx: &dyn BuildContext,
) -> BoxedView {
    let shown = on.get(ctx);
    Semantics::new()
        .checkbox(Toggled::from_bool(shown))
        .label(name)
        .child(
            Actions::new(Focus::new(FocusRing::new(
                GestureDetector::new()
                    .behavior(HitTestBehavior::Opaque)
                    .on_tap(move |ctx| on.update(ctx, |on| *on = !*on))
                    .child(ExcludeSemantics::new().child(row(code, tint, name, toggle(shown)))),
            )))
            .action(CallbackAction::new(move |ctx, _: &ActivateIntent| {
                let _gone = on.update(ctx, |on| *on = !*on);
            }))
            .action(CallbackAction::new(move |ctx, _: &ButtonActivateIntent| {
                let _gone = on.update(ctx, |on| *on = !*on);
            })),
        )
        .boxed()
}

/// A row that shows `value`.
fn value_row(code: u32, tint: Color, name: &str, value: &str) -> BoxedView {
    row(
        code,
        tint,
        name,
        label(value, 17.0, SECONDARY, FontWeight::NORMAL),
    )
    .boxed()
}

/// A row of the grouped list: a tinted icon tile, its name, and `end`.
fn row(code: u32, tint: Color, name: &str, end: impl View + Clone) -> impl View + Clone {
    Container::new()
        .height(52.0)
        .padding(EdgeInsets::symmetric(0.0, 14.0))
        .child(
            Row::new((
                Container::new()
                    .width(30.0)
                    .height(30.0)
                    .decoration(surface(tint, 7.0))
                    .child(Center::new().child(icon(code, 19.0, Color::WHITE))),
                Expanded::new(label(name, 17.0, INK, FontWeight::NORMAL)),
                end,
            ))
            .spacing(14.0),
        )
}

/// Rows on one rounded white group, a hairline between each two.
fn group(rows: Vec<BoxedView>) -> impl View + Clone {
    let count = rows.len();
    let mut children = Vec::with_capacity(count * 2);
    for (i, row) in rows.into_iter().enumerate() {
        children.push(row);
        if i + 1 < count {
            children.push(
                Padding::only(58.0, 0.0, 0.0, 0.0)
                    .child(Container::new().height(0.5).color(SEPARATOR))
                    .boxed(),
            );
        }
    }
    Container::new()
        .decoration(surface(ROW, 14.0))
        .child(Column::new(children).cross_axis_alignment(CrossAxisAlignment::Stretch))
}

/// An iOS-style on/off track, drawn: the Cupertino catalog has no switch yet.
fn toggle(on: bool) -> impl View + Clone {
    let (track, alignment) = if on {
        (GREEN, Alignment::CENTER_RIGHT)
    } else {
        (OFF, Alignment::CENTER_LEFT)
    };
    ClipRRect::circular(15.5).child(
        AnimatedContainer::new()
            .width(51.0)
            .height(31.0)
            .padding(EdgeInsets::all(2.0))
            .color(track)
            .child(
                AnimatedAlign::new(alignment).child(
                    Container::new()
                        .width(27.0)
                        .height(27.0)
                        .decoration(surface(Color::WHITE, 13.5)),
                ),
            ),
    )
}
