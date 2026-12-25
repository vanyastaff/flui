//! Trips: a travel planner on a phone.
//!
//! Material 3 in a teal scheme: filter chips, a `CarouselView` of landscapes painted by a
//! [`CustomPainter`] over gradients, the upcoming trips as `ListTile`s, and a `NavigationBar`.

use std::any::Any;

use flui::geometry::Point;
use flui::material::CarouselView;
use flui::painting::paint::{Paint, Path};
use flui::painting::styling::{BoxDecoration, Gradient, LinearGradient};
use flui::painting::typography::FontWeight;
use flui::prelude::*;
use flui::widgets::{AnimatedBuilder, CarouselItemScope, Opacity};

use crate::ScreenSize;
use crate::ink::{icon, label, surface};

/// The phone Trips is drawn on.
pub const SIZE: ScreenSize = ScreenSize {
    width: 390,
    height: 800,
};

const PRIMARY: Color = Color::rgb(0, 105, 106);
const PRIMARY_CONTAINER: Color = Color::rgb(156, 241, 240);
const ON_PRIMARY_CONTAINER: Color = Color::rgb(0, 32, 32);
const SECONDARY_CONTAINER: Color = Color::rgb(204, 232, 231);
const ON_SECONDARY_CONTAINER: Color = Color::rgb(5, 31, 31);
const SURFACE: Color = Color::rgb(244, 251, 250);
const SURFACE_CONTAINER: Color = Color::rgb(233, 239, 238);
const INK: Color = Color::rgb(22, 29, 29);
const MUTED: Color = Color::rgb(63, 73, 72);

/// The planner's first screen.
#[derive(Clone, Debug, Default, StatelessView)]
pub struct Trips;

impl StatelessView for Trips {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        MaterialApp::new(
            Scaffold::new()
                .background_color(SURFACE)
                .body(
                    Column::new((
                        Padding::only(20.0, 36.0, 20.0, 0.0).child(
                            Column::new((
                                label("Where next, Sam?", 14.0, MUTED, FontWeight::NORMAL),
                                label("Trips", 34.0, INK, FontWeight::BOLD),
                            ))
                            .cross_axis_alignment(CrossAxisAlignment::Start)
                            .spacing(2.0),
                        ),
                        Padding::only(16.0, 0.0, 16.0, 0.0).child(
                            Row::new((
                                FilterChip::new(Text::new("Mountains"))
                                    .selected(true)
                                    .on_selected(|_ctx, _selected| {}),
                                FilterChip::new(Text::new("Coast"))
                                    .on_selected(|_ctx, _selected| {}),
                                FilterChip::new(Text::new("Cities"))
                                    .on_selected(|_ctx, _selected| {}),
                            ))
                            .spacing(8.0),
                        ),
                        SizedBox::height(212.0).child(
                            CarouselView::builder(PLACES.len(), |_ctx, scope, index| {
                                place(scope, &PLACES[index]).boxed()
                            })
                            .padding(EdgeInsets::symmetric(0.0, 4.0)),
                        ),
                        Padding::only(20.0, 4.0, 20.0, 0.0).child(label(
                            "Upcoming",
                            18.0,
                            INK,
                            FontWeight::W600,
                        )),
                        upcoming(
                            0xE539,
                            Color::rgb(255, 224, 209),
                            "Lisbon",
                            "3 to 7 May",
                            "2 tickets",
                        ),
                        upcoming(
                            0xE53A,
                            PRIMARY_CONTAINER,
                            "Kyoto",
                            "12 to 20 October",
                            "Ryokan booked",
                        ),
                        upcoming(
                            0xE52F,
                            Color::rgb(226, 223, 255),
                            "Patagonia",
                            "4 to 18 January",
                            "Planning",
                        ),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .spacing(14.0),
                )
                .bottom_navigation_bar(
                    NavigationBar::new(vec![
                        NavigationDestination::new(icon(0xE87A, 24.0, INK), "Explore"),
                        NavigationDestination::new(icon(0xE866, 24.0, INK), "Saved"),
                        NavigationDestination::new(icon(0xF235, 24.0, INK), "Trips"),
                        NavigationDestination::new(icon(0xE7FD, 24.0, INK), "Profile"),
                    ])
                    .selected_index(0),
                ),
        )
        .theme(theme())
        .theme_mode(ThemeMode::Light)
    }
}

/// Material 3's light baseline in a teal scheme.
fn theme() -> ThemeData {
    let mut theme = ThemeData::light();
    let scheme = &mut theme.color_scheme;
    scheme.primary = PRIMARY;
    scheme.on_primary = Color::WHITE;
    scheme.primary_container = PRIMARY_CONTAINER;
    scheme.on_primary_container = ON_PRIMARY_CONTAINER;
    scheme.secondary_container = SECONDARY_CONTAINER;
    scheme.on_secondary_container = ON_SECONDARY_CONTAINER;
    scheme.surface = SURFACE;
    scheme.surface_container = SURFACE_CONTAINER;
    scheme.surface_tint = PRIMARY;
    theme
}

/// A place the carousel shows: its name, a line under it, and the colours of its landscape.
struct Place {
    name: &'static str,
    detail: &'static str,
    sky: [Color; 3],
    sun: Color,
    ridges: [Color; 2],
}

static PLACES: [Place; 3] = [
    Place {
        name: "Dolomites",
        detail: "6 days, 4 huts",
        sky: [
            Color::rgb(255, 179, 138),
            Color::rgb(255, 122, 89),
            Color::rgb(74, 63, 120),
        ],
        sun: Color::rgb(255, 227, 179),
        ridges: [Color::rgb(43, 37, 80), Color::rgb(27, 24, 56)],
    },
    Place {
        name: "Lofoten",
        detail: "Fjords by kayak",
        sky: [
            Color::rgb(143, 211, 255),
            Color::rgb(88, 166, 214),
            Color::rgb(44, 125, 160),
        ],
        sun: Color::rgb(255, 255, 255),
        ridges: [Color::rgb(30, 86, 110), Color::rgb(16, 52, 72)],
    },
    Place {
        name: "Atacama",
        detail: "Salt flats",
        sky: [
            Color::rgb(255, 214, 165),
            Color::rgb(230, 160, 120),
            Color::rgb(150, 90, 110),
        ],
        sun: Color::rgb(255, 245, 220),
        ridges: [Color::rgb(120, 70, 80), Color::rgb(80, 44, 60)],
    },
];

/// A carousel card: the place's sky, ridges painted over it, and its caption at the bottom.
fn place(scope: &CarouselItemScope, place: &'static Place) -> impl View + Clone {
    Container::new()
        .decoration(BoxDecoration::with_gradient(Gradient::Linear(
            LinearGradient::new(Alignment::TOP_CENTER, Alignment::BOTTOM_CENTER, place.sky),
        )))
        .child(
            CustomPaint::new()
                .painter(Landscape {
                    sun: place.sun,
                    ridges: place.ridges,
                })
                .child(Align::new(Alignment::BOTTOM_LEFT).child(caption(scope, place))),
        )
}

/// The narrowest shown part of a card that holds a whole caption, logical pixels.
const CAPTION_WHOLE: f64 = 128.0;
/// The shown width at which a narrowing card's caption is gone, logical pixels.
const CAPTION_GONE: f64 = 84.0;

/// The place's name and detail at the start of the part of the card the carousel shows. The
/// carousel masks a shrinking card without laying its content out again, so the caption follows
/// the mask, and fades before the card is too narrow for it. Assistive technology reads it at any
/// width.
fn caption(scope: &CarouselItemScope, place: &'static Place) -> impl View + Clone {
    let item = scope.clone();
    AnimatedBuilder::new(scope.listenable(), move || {
        let (start, opacity) = item.mask().map_or((0.0, 1.0), |mask| {
            let shown = (mask.width() - CAPTION_GONE) / (CAPTION_WHOLE - CAPTION_GONE);
            (mask.left(), shown.clamp(0.0, 1.0))
        });
        Padding::only(18.0 + start, 18.0, 18.0, 18.0).child(
            Opacity::new(opacity).always_include_semantics(true).child(
                Column::new((
                    label(place.name, 20.0, Color::WHITE, FontWeight::BOLD),
                    label(place.detail, 13.0, Color::WHITE, FontWeight::NORMAL),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .main_axis_size(MainAxisSize::Min)
                .spacing(2.0),
            ),
        )
    })
}

/// A trip in the list: a tinted tile with the trip's icon, its place, dates and a note.
fn upcoming(code: u32, tint: Color, name: &str, dates: &str, note: &str) -> impl View + Clone {
    Padding::only(8.0, 0.0, 8.0, 0.0).child(
        ListTile::new()
            .leading(
                Container::new()
                    .width(48.0)
                    .height(48.0)
                    .decoration(surface(tint, 14.0))
                    .child(Center::new().child(icon(code, 24.0, INK))),
            )
            .title(label(name, 16.0, INK, FontWeight::W600))
            .subtitle(label(dates, 14.0, MUTED, FontWeight::NORMAL))
            .trailing(label(note, 12.0, MUTED, FontWeight::NORMAL)),
    )
}

/// A sun and two ridges of mountains across the lower part of the card.
#[derive(Debug, PartialEq)]
struct Landscape {
    sun: Color,
    ridges: [Color; 2],
}

impl CustomPainter for Landscape {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let (w, h) = (size.width, size.height);
        let canvas = ctx.canvas();
        canvas.draw_circle(
            Point::new(w * 0.68, h * 0.33),
            h * 0.12,
            &Paint::fill(self.sun),
        );
        let ridge = |points: &[(f64, f64)]| {
            let mut path = Path::new();
            path.move_to(Point::new(0.0, h));
            for (x, y) in points {
                path.line_to(Point::new(w * x, h * y));
            }
            path.line_to(Point::new(w, h));
            path.close();
            path
        };
        canvas.draw_path(
            &ridge(&[
                (0.0, 0.72),
                (0.26, 0.46),
                (0.45, 0.63),
                (0.63, 0.40),
                (1.0, 0.72),
            ]),
            &Paint::fill(self.ridges[0]),
        );
        canvas.draw_path(
            &ridge(&[(0.0, 0.86), (0.32, 0.68), (0.58, 0.82), (1.0, 0.64)]),
            &Paint::fill(self.ridges[1]),
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}
