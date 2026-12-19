//! Home: a smart-home remote on an iPhone-style screen.
//!
//! The Cupertino catalog's page scaffold, navigation bar and filled button, grouped rows in the
//! iOS settings style, and a lit 3D speaker and lamp in a `Scene3dView` at the top.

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
const ORANGE: Color = Color::rgb(255, 149, 0);
const INDIGO: Color = Color::rgb(88, 86, 214);

/// The remote's living-room screen.
#[derive(Clone, Debug, Default, StatelessView)]
pub struct Home;

impl StatelessView for Home {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        CupertinoApp::new(
            CupertinoPageScaffold::new(
                Padding::only(16.0, 56.0, 16.0, 0.0).child(
                    Column::new((
                        label("Good evening", 34.0, INK, FontWeight::BOLD),
                        stage(),
                        now_playing(),
                        group(vec![
                            row(0xE0F0, ORANGE, "Ceiling lights", Trailing::Toggle(true)),
                            row(0xE32D, INDIGO, "Speaker", Trailing::Toggle(true)),
                            row(
                                0xF076,
                                Color::rgb(255, 59, 48),
                                "Thermostat",
                                Trailing::Value("21.5°"),
                            ),
                            row(0xE897, BLUE, "Front door", Trailing::Value("Locked")),
                            row(0xEA63, GREEN, "Garden lights", Trailing::Toggle(false)),
                        ]),
                        SizedBox::height(50.0).child(
                            CupertinoButton::filled(label(
                                "Play everywhere",
                                17.0,
                                Color::WHITE,
                                FontWeight::W600,
                            ))
                            .on_pressed(|_ctx| {}),
                        ),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(16.0),
                ),
            )
            .navigation_bar(
                CupertinoNavigationBar::new()
                    .middle(label("Living room", 17.0, INK, FontWeight::W600))
                    .trailing(label("Edit", 17.0, BLUE, FontWeight::NORMAL)),
            )
            .background_color(GROUPED),
        )
    }
}

/// The speaker and the lamp, lit warm from above the lamp, on a soft round ground.
fn stage() -> impl View + Clone {
    Container::new()
        .height(210.0)
        .decoration(
            BoxDecoration::with_gradient(Gradient::Radial(RadialGradient::new(
                Alignment::new(-0.2, -0.4),
                0.9,
                vec![Color::WHITE, Color::rgb(221, 227, 233)],
                None,
                flui::painting::paint::TileMode::Clamp,
                None,
                None,
            )))
            .set_border_radius(Some(BorderRadius::circular(18.0))),
        )
        .child(Scene3dView::new(scene()))
}

fn scene() -> Scene3d {
    let speaker = PbrMaterial::from_color(Color::rgb(58, 63, 69), 0.55);
    let grille = PbrMaterial::from_color(Color::rgb(92, 98, 106), 0.8);
    let shade =
        PbrMaterial::from_color(Color::rgb(250, 244, 232), 0.35).emissive([0.55, 0.42, 0.22]);
    let brass = PbrMaterial::from_color(Color::rgb(196, 160, 98), 0.3).metallic(0.9);
    Scene3d::new(Camera3d::perspective(
        [0.0, 0.7, 4.1],
        [0.0, 0.1, 0.0],
        std::f64::consts::FRAC_PI_4,
    ))
    // The speaker: a tall rounded body with two drivers on its face.
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(1.0, 48, 32),
        speaker,
        Matrix4::translation(-0.7, 0.05, 0.0) * Matrix4::scaling(0.62, 0.98, 0.62),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(1.0, 32, 16),
        grille.clone(),
        Matrix4::translation(-0.7, 0.38, 0.5) * Matrix4::scaling(0.24, 0.24, 0.12),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(1.0, 32, 16),
        grille,
        Matrix4::translation(-0.7, -0.22, 0.52) * Matrix4::scaling(0.32, 0.32, 0.14),
    ))
    // The lamp: a glowing shade on a brass stem and foot.
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(1.0, 48, 24),
        shade,
        Matrix4::translation(1.0, 0.55, 0.0) * Matrix4::scaling(0.5, 0.36, 0.5),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::cube(1.0),
        brass.clone(),
        Matrix4::translation(1.0, -0.25, 0.0) * Matrix4::scaling(0.06, 0.9, 0.06),
    ))
    .with_instance(MeshInstance3d::new(
        Mesh3d::uv_sphere(1.0, 32, 16),
        brass,
        Matrix4::translation(1.0, -0.72, 0.0) * Matrix4::scaling(0.34, 0.06, 0.34),
    ))
    .with_environment(EnvironmentLight3d::new(
        [0.62, 0.66, 0.72],
        [0.3, 0.28, 0.26],
        0.9,
    ))
    .punctual_light(PointLight3d::new([1.0, 0.6, 1.4], [1.0, 0.84, 0.62], 18.0))
    .punctual_light(PointLight3d::new([-2.5, 2.5, 3.0], [0.9, 0.95, 1.0], 30.0))
    .with_clear_color(Color::TRANSPARENT)
}

/// The track the speaker plays: cover, title, artist and a pause glyph.
fn now_playing() -> impl View + Clone {
    Container::new()
        .padding(EdgeInsets::all(12.0))
        .decoration(surface(ROW, 14.0))
        .child(
            Row::new((
                Container::new().width(48.0).height(48.0).decoration(
                    BoxDecoration::with_gradient(Gradient::Linear(LinearGradient::diagonal(vec![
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
                icon(0xE034, 30.0, INK),
            ))
            .spacing(12.0),
        )
}

/// What a grouped row shows at its end.
#[derive(Clone, Copy)]
enum Trailing {
    Toggle(bool),
    Value(&'static str),
}

/// A row of the grouped list: a tinted icon tile, its name, and a toggle or a value.
fn row(code: u32, tint: Color, name: &str, trailing: Trailing) -> BoxedView {
    let end = match trailing {
        Trailing::Toggle(on) => toggle(on).boxed(),
        Trailing::Value(value) => label(value, 17.0, SECONDARY, FontWeight::NORMAL).boxed(),
    };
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
        .boxed()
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
    Container::new()
        .width(51.0)
        .height(31.0)
        .padding(EdgeInsets::all(2.0))
        .decoration(surface(track, 15.5))
        .child(
            Align::new(alignment).child(
                Container::new()
                    .width(27.0)
                    .height(27.0)
                    .decoration(surface(Color::WHITE, 13.5)),
            ),
        )
}
