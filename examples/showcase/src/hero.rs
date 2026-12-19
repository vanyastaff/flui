//! The README's hero: Pulse in a desktop window, Trips and Home on two phones, over a teal
//! gradient with the line that says what FLUI is.
//!
//! Each screen is laid out at its own size and scaled into its frame by a `FittedBox`, so the
//! hero draws the same screens the other goldens hold, not copies of them.

use flui::geometry::Offset;
use flui::painting::styling::{
    BorderRadius, BorderRadiusExt, BoxDecoration, BoxShadow, Gradient, LinearGradient,
};
use flui::painting::typography::FontWeight;
use flui::prelude::*;

use crate::ink::{label, surface};
use crate::{ScreenSize, home, pulse, trips};

/// The hero's canvas, 16 by 9.
pub const SIZE: ScreenSize = ScreenSize {
    width: 1280,
    height: 720,
};

/// The hero picture.
#[derive(Clone, Debug, Default, StatelessView)]
pub struct Hero;

impl StatelessView for Hero {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Container::new()
            .decoration(BoxDecoration::with_gradient(Gradient::Linear(
                LinearGradient::new(
                    Alignment::TOP_LEFT,
                    Alignment::BOTTOM_RIGHT,
                    vec![
                        Color::rgb(11, 61, 60),
                        Color::rgb(14, 124, 123),
                        Color::rgb(127, 209, 199),
                    ],
                    Some(vec![0.0, 0.5, 1.0]),
                    flui::painting::paint::TileMode::Clamp,
                ),
            )))
            .child(Stack::new(vec![
                Positioned::new(window(pulse::Pulse.boxed(), pulse::SIZE, 720.0))
                    .left(56.0)
                    .top(56.0)
                    .boxed(),
                Positioned::new(caption()).left(56.0).bottom(52.0).boxed(),
                Positioned::new(phone(trips::Trips.boxed(), trips::SIZE, 270.0))
                    .left(712.0)
                    .top(128.0)
                    .boxed(),
                Positioned::new(phone(home::Home.boxed(), home::SIZE, 250.0))
                    .left(990.0)
                    .top(72.0)
                    .boxed(),
            ]))
    }
}

/// The line under the window.
fn caption() -> impl View + Clone {
    Column::new((
        label(
            "One codebase. Every screen.",
            36.0,
            Color::WHITE,
            FontWeight::BOLD,
        ),
        label(
            "Desktop, phone and tablet, drawn by FLUI on the GPU",
            17.0,
            Color::rgba(255, 255, 255, 220),
            FontWeight::NORMAL,
        ),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .main_axis_size(MainAxisSize::Min)
    .spacing(6.0)
}

/// The soft shadow under every frame.
fn lifted() -> Vec<BoxShadow> {
    vec![BoxShadow::new(
        Color::rgba(0, 0, 0, 90),
        Offset::new(0.0, 24.0),
        48.0,
        0.0,
    )]
}

/// `screen`, laid out at `size` and scaled to `width`, under a desktop title bar.
fn window(screen: BoxedView, size: ScreenSize, width: f64) -> impl View + Clone {
    let bar = 32.0;
    let height = width * f64::from(size.height) / f64::from(size.width);
    let light = |color: Color| {
        Container::new()
            .width(12.0)
            .height(12.0)
            .decoration(surface(color, 6.0))
    };
    Container::new()
        .width(width)
        .height(height + bar)
        .decoration(
            BoxDecoration::with_color(Color::rgb(28, 31, 34))
                .set_border_radius(Some(BorderRadius::circular(12.0)))
                .set_box_shadow(Some(lifted())),
        )
        .child(
            ClipRRect::circular(12.0).child(
                Column::new((
                    Container::new()
                        .height(bar)
                        .padding(EdgeInsets::symmetric(0.0, 14.0))
                        .child(
                            Row::new((
                                light(Color::rgb(255, 95, 87)),
                                light(Color::rgb(254, 188, 46)),
                                light(Color::rgb(40, 200, 64)),
                            ))
                            .spacing(8.0),
                        ),
                    scaled(screen, size, width, height),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
            ),
        )
}

/// `screen`, laid out at `size` and scaled to `width`, inside a phone's bezel.
fn phone(screen: BoxedView, size: ScreenSize, width: f64) -> impl View + Clone {
    let bezel = 8.0;
    let inner = width - 2.0 * bezel;
    let height = inner * f64::from(size.height) / f64::from(size.width);
    Container::new()
        .width(width)
        .height(height + 2.0 * bezel)
        .padding(EdgeInsets::all(bezel))
        .decoration(
            BoxDecoration::with_color(Color::rgb(15, 17, 18))
                .set_border_radius(Some(BorderRadius::circular(40.0)))
                .set_box_shadow(Some(lifted())),
        )
        .child(ClipRRect::circular(32.0).child(scaled(screen, size, inner, height)))
}

/// `screen` laid out at `size`, then drawn at `width` by `height`.
fn scaled(screen: BoxedView, size: ScreenSize, width: f64, height: f64) -> impl View + Clone {
    SizedBox::new(width, height).child(
        FittedBox::new()
            .child(SizedBox::new(f64::from(size.width), f64::from(size.height)).child(screen)),
    )
}
