//! The README's hero: Pulse in a desktop window, Trips and Home on two phones, over a teal
//! gradient with the line that says what FLUI is.
//!
//! Each screen is laid out at its own size and scaled into its frame by a `FittedBox`, so the
//! hero draws the same screens the other goldens hold, not copies of them. They work inside their
//! frames, and a dot marks each contact: `tests/film.rs` taps and swipes them for the README.

use flui::geometry::Offset;
use flui::interaction::{PointerEvent, PointerEventExt};
use flui::painting::styling::{
    BorderRadius, BorderRadiusExt, BoxDecoration, BoxShadow, Gradient, LinearGradient,
};
use flui::painting::typography::FontWeight;
use flui::prelude::*;
use flui::view::EventContext;
use flui::widgets::{AnimatedOpacity, IgnorePointer, Listener};

use crate::ink::{label, surface};
use crate::{ScreenSize, home, pulse, trips};

/// The hero's canvas, 16 by 9.
pub const SIZE: ScreenSize = ScreenSize {
    width: 1280,
    height: 720,
};

/// The hero picture.
#[derive(Clone, Debug, Default, StatefulView)]
pub struct Hero;

/// The contact the hero marks.
#[derive(Debug)]
pub struct HeroState {
    contact: Signal<Contact>,
}

/// Where the last contact is or was, and whether it still touches.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Contact {
    at: Offset<f64>,
    down: bool,
}

impl StatefulView for Hero {
    type State = HeroState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> HeroState {
        HeroState {
            contact: ctx.signal(Contact::default()),
        }
    }
}

impl ViewState<Hero> for HeroState {
    fn build(&self, _view: &Hero, _ctx: &dyn BuildContext) -> impl IntoView {
        let contact = self.contact;
        let track = move |ctx: &mut EventContext<'_>, event: &PointerEvent| {
            event
                .position()
                .map_or(Ok(()), |at| contact.set(ctx, Contact { at, down: true }))
        };
        let lift =
            move |ctx: &mut EventContext<'_>| contact.update(ctx, |contact| contact.down = false);
        let scene = Container::new()
            .decoration(BoxDecoration::with_gradient(Gradient::Linear(
                LinearGradient::new(
                    Alignment::TOP_LEFT,
                    Alignment::BOTTOM_RIGHT,
                    [
                        Color::rgb(11, 61, 60),
                        Color::rgb(14, 124, 123),
                        Color::rgb(127, 209, 199),
                    ],
                ),
            )))
            .child(Stack::new(vec![
                Positioned::new(caption()).left(48.0).top(48.0).boxed(),
                Positioned::new(window(pulse::Pulse.boxed(), pulse::SIZE, 640.0))
                    .left(48.0)
                    .top(188.0)
                    .boxed(),
                Positioned::new(phone(trips::Trips.boxed(), trips::SIZE, 248.0))
                    .left(716.0)
                    .top(180.0)
                    .boxed(),
                Positioned::new(phone(home::Home.boxed(), home::SIZE, 248.0))
                    .left(988.0)
                    .top(112.0)
                    .boxed(),
            ]));
        Stack::new(vec![
            Positioned::fill(
                Listener::new()
                    .on_pointer_down(move |ctx, dispatch| track(ctx, dispatch.local))
                    .on_pointer_move(move |ctx, dispatch| track(ctx, dispatch.local))
                    .on_pointer_up(move |ctx, _dispatch| lift(ctx))
                    .on_pointer_cancel(move |ctx, _dispatch| lift(ctx))
                    .child(scene),
            )
            .boxed(),
            Positioned::fill(IgnorePointer::new().child(Touch { contact })).boxed(),
        ])
    }
}

/// The side of the dot over a contact, logical pixels.
const TOUCH: f64 = 34.0;

/// A dot over the contact, fading once it lifts. A view of its own, so a contact that moves
/// rebuilds the dot and not the screens.
#[derive(Clone, Debug, StatelessView)]
struct Touch {
    contact: Signal<Contact>,
}

impl StatelessView for Touch {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Contact { at, down } = self.contact.get(ctx);
        Stack::new(vec![
            Positioned::new(AnimatedOpacity::new(if down { 1.0 } else { 0.0 }).child(
                Container::new().width(TOUCH).height(TOUCH).decoration(
                    surface(Color::rgba(255, 255, 255, 120), TOUCH / 2.0).set_box_shadow(Some(
                        vec![BoxShadow::new(
                            Color::rgba(0, 0, 0, 110),
                            Offset::new(0.0, 1.0),
                            6.0,
                            0.0,
                        )],
                    )),
                ),
            ))
            .left(at.dx - TOUCH / 2.0)
            .top(at.dy - TOUCH / 2.0)
            .boxed(),
        ])
    }
}

/// The line over the frames.
fn caption() -> impl View + Clone {
    Column::new((
        label(
            "One codebase. Every screen.",
            50.0,
            Color::WHITE,
            FontWeight::BOLD,
        ),
        label(
            "Desktop and phone, Material and Cupertino, drawn by FLUI on the GPU",
            20.0,
            Color::rgba(255, 255, 255, 225),
            FontWeight::NORMAL,
        ),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .main_axis_size(MainAxisSize::Min)
    .spacing(8.0)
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
