use std::any::Any;

use flui::foundation::ValueKey;
use flui::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui::map::{
    Attribution, GeoPoint, Map, MapCamera, MapClusters, MapGeometry, MapMarker, MapPalette,
    MapShape, MapSource, MapStyle, MapView, TileSource, VectorSource, Zoom,
};
use flui::material::{ButtonStyle, FilledButton, OutlinedButton, Theme};
use flui::painting::paint::Paint;
use flui::painting::{CustomPaintContext, CustomPainter, LinePattern};
use flui::platform::http::HttpUrl;
use flui::prelude::*;
use flui::widgets::{
    Alternative, ControlPlacement, ControlSpec, GestureAlternatives, GestureCommand, Messages,
    ZoomIntent,
};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(MatrixTransition, scene);

use scene::{
    AppliedStep, DoubleTap, SceneController, SceneGestures, SceneReading, SceneRules, SceneStep,
    SceneStretch,
};

/// The tiles of OpenStreetMap, whose terms ask for its words on the map and a client that names
/// itself: an application with users needs a server of its own.
fn words() -> Attribution {
    let terms = HttpUrl::try_new("https://www.openstreetmap.org/copyright").expect("an address");
    Attribution::new("© OpenStreetMap contributors").link(terms)
}

/// Its tiles as pictures.
fn pictures() -> TileSource {
    TileSource::try_new("https://tile.openstreetmap.org/{z}/{x}/{y}.png", words())
        .expect("the address of tiles")
}

/// Its tiles as shapes, which the map draws in the colours of the theme.
fn shapes(surface: Color, ink: Color) -> VectorSource {
    VectorSource::try_new(
        "https://vector.openstreetmap.org/shortbread_v1/{z}/{x}/{y}.mvt",
        words(),
        MapStyle::streets_and_places(&MapPalette::of(surface, ink), |place| {
            Some(place.material_icon())
        }),
    )
    .expect("the address of tiles")
}

/// Where the buttons send the map.
const TOWNS: [(&str, f64, f64); 3] = [
    ("Lisbon", 38.7139, -9.1394),
    ("Tbilisi", 41.6934, 44.8015),
    ("Wellington", -41.2889, 174.7772),
];

fn town(latitude: f64, longitude: f64) -> GeoPoint {
    GeoPoint::try_new(latitude, longitude).expect("a place")
}

fn over(latitude: f64, longitude: f64) -> MapCamera {
    MapCamera::at(town(latitude, longitude), Zoom::new(13.0))
}

/// A map, three buttons that send it over the earth, and a button on each of the towns that goes
/// closer.
#[derive(Clone, StatefulView)]
struct Towns;

struct TownsState {
    map: Map,
    /// Whether the map draws the shapes itself.
    draws: Signal<bool>,
    /// Where the words of the tiles lead, once they are pressed. An application opens it with the
    /// launcher of `flui::services::system`.
    terms: Signal<String>,
}

impl StatefulView for Towns {
    type State = TownsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let (_, latitude, longitude) = TOWNS[0];
        TownsState {
            map: Map::new(ctx, over(latitude, longitude)),
            draws: ctx.signal(true),
            terms: ctx.signal(String::new()),
        }
    }
}

impl ViewState<Towns> for TownsState {
    fn build(&self, _view: &Towns, ctx: &dyn BuildContext) -> impl IntoView {
        let camera = self.map.camera().get(ctx);
        let buttons = TOWNS.map(|(name, latitude, longitude)| {
            let map = self.map.clone();
            OutlinedButton::new(Text::new(name))
                .on_pressed(move |_| map.go_to(over(latitude, longitude)))
        });
        let markers = TOWNS.map(|(name, latitude, longitude)| {
            let (map, place) = (self.map.clone(), town(latitude, longitude));
            let closer = FilledButton::new(Text::new(name))
                .on_pressed(move |_| map.go_to(MapCamera::at(place, Zoom::new(16.0))));
            MapMarker::new(ValueKey::new(name), place, closer).anchor(Alignment::BOTTOM_CENTER)
        });
        let (terms, draws) = (self.terms, self.draws);
        let (source, other): (MapSource, _) = if draws.get(ctx) {
            let colors = Theme::of(ctx).color_scheme;
            let shapes = shapes(colors.surface, colors.on_surface);
            (shapes.into(), "Pictures of the server")
        } else {
            (pictures().into(), "Drawn by the map")
        };
        let other = OutlinedButton::new(Text::new(other))
            .on_pressed(move |ctx| draws.update(ctx, |draws| *draws = !*draws));
        let streets = MapView::new(&self.map, source)
            .label("The streets of a town")
            .on_link(move |ctx, link| terms.set(ctx, format!("Terms: {}", link.as_str())))
            .markers(markers);
        Column::new((
            Wrap::new(buttons.into_iter().chain([other]).collect::<Vec<_>>())
                .spacing(8.0)
                .run_spacing(8.0),
            SizedBox::height(320.0).child(streets),
            Text::new(format!(
                "{:.4}, {:.4} at zoom {:.1}",
                camera.centre().latitude(),
                camera.centre().longitude(),
                camera.zoom().get()
            )),
            Text::new(self.terms.get(ctx)),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Stretch)
        .spacing(8.0)
    }
}

/// `place` in words, which tell two groups of as many shops apart.
fn at(place: GeoPoint) -> String {
    let north = if place.latitude() < 0.0 {
        "south"
    } else {
        "north"
    };
    let east = if place.longitude() < 0.0 {
        "west"
    } else {
        "east"
    };
    let (latitude, longitude) = (place.latitude().abs(), place.longitude().abs());
    format!("{latitude:.4}° {north}, {longitude:.4}° {east}")
}

/// A courier's way and district, and the places of a town in groups that part as the map comes near.
#[derive(Clone, StatefulView)]
struct Delivery;

struct DeliveryState {
    map: Map,
    way: MapGeometry,
    district: MapGeometry,
    shops: MapClusters,
}

impl StatefulView for Delivery {
    type State = DeliveryState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let way = [
            (38.7079, -9.1366),
            (38.7139, -9.1394),
            (38.7169, -9.1427),
            (38.7253, -9.1500),
            (38.7285, -9.1520),
        ];
        let district = [
            (38.7060, -9.1480),
            (38.7060, -9.1290),
            (38.7180, -9.1260),
            (38.7310, -9.1450),
            (38.7300, -9.1590),
        ];
        let places = |of: [(f64, f64); 5]| of.map(|(north, east)| town(north, east));
        // Four hundred, thicker in the middle, and none so near another that no zoom parts them.
        let shops = (0..400_u32).map(|shop| {
            let (turn, far) = (f64::from(shop) * 2.4, f64::from(shop + 2) / 400.0);
            let (sin, cos) = turn.sin_cos();
            town(
                far.mul_add(0.017 * sin, 38.7180),
                far.mul_add(0.019 * cos, -9.1420),
            )
        });
        DeliveryState {
            map: Map::new(ctx, over(38.7180, -9.1420)),
            way: MapGeometry::line(places(way)).expect("five places"),
            district: MapGeometry::area(places(district)).expect("five places"),
            shops: MapClusters::new(shops, 56.0),
        }
    }
}

impl ViewState<Delivery> for DeliveryState {
    fn build(&self, _view: &Delivery, ctx: &dyn BuildContext) -> impl IntoView {
        let colors = Theme::of(ctx).color_scheme;
        let dashes = LinePattern::dashes(3.0, 2.0).expect("a dash and a gap");
        let map = self.map.clone();
        MapView::new(&self.map, shapes(colors.surface, colors.on_surface))
            .label("A courier's way through Lisbon")
            .shapes([
                MapShape::fill(&self.district, colors.primary.with_opacity(0.12)),
                MapShape::stroke(&self.district, 2.0, colors.primary).pattern(dashes),
                MapShape::stroke(&self.way, 9.0, colors.surface),
                MapShape::stroke(&self.way, 5.0, colors.primary),
            ])
            .clusters(&self.shops, move |shops| {
                let (map, bounds) = (map.clone(), shops.bounds());
                let (shown, words) = match shops.alone() {
                    Some(shop) => (String::from("•"), format!("Shop {shop}")),
                    None => (
                        shops.count().to_string(),
                        format!("{} shops, {}", shops.count(), at(shops.place())),
                    ),
                };
                // As large at any size of the text: the groups stand as far apart as this is wide.
                let count = FittedBox::new()
                    .fit(BoxFit::ScaleDown)
                    .child(Text::new(shown));
                let count = Semantics::new()
                    .label(words)
                    .exclude_semantics(true)
                    .child(Padding::all(4.0).child(count));
                FilledButton::new(count)
                    .style(ButtonStyle {
                        padding: Some(WidgetStateProperty::all(Some(EdgeInsets::ZERO))),
                        minimum_size: Some(WidgetStateProperty::all(Some(Size::ZERO))),
                        fixed_size: Some(WidgetStateProperty::all(Some(Size::new(40.0, 40.0)))),
                        ..ButtonStyle::default()
                    })
                    .on_pressed(move |_| map.show(bounds, EdgeInsets::all(48.0)))
            })
    }
}

const WIDE: f64 = 320.0;
const HIGH: f64 = 96.0;
/// How much wider than its view the chart gets.
const WIDEST: f64 = 8.0;

/// The rules of a chart that a gesture widens and moves sideways: its height stays.
#[derive(Debug, Clone, PartialEq)]
struct Sideways;

impl Sideways {
    /// The chart `scale` times as wide as its view, moved by `left`, within what there is of it.
    fn at(scale: f64, left: f64) -> Matrix4 {
        let scale = scale.clamp(1.0, WIDEST);
        let left = left.clamp(WIDE - WIDE * scale, 0.0);
        Matrix4::translation(left, 0.0, 0.0) * Matrix4::scaling(scale, 1.0, 1.0)
    }

    /// The width and the left side of the chart at `place`.
    fn parts(place: Matrix4) -> (f64, f64) {
        let (left, _) = place.transform_point(0.0, 0.0);
        let (right, _) = place.transform_point(WIDE, 0.0);
        ((right - left) / WIDE, left)
    }

    fn widened(from: Matrix4, focal: f64, by: f64, pan: f64) -> AppliedStep<Matrix4> {
        let (scale, left) = Self::parts(from);
        let to = (scale * by).clamp(1.0, WIDEST);
        AppliedStep {
            place: Self::at(to, focal - (focal - pan - left) * to / scale),
            pan: Offset::ZERO,
            log_scale: (to / scale).ln(),
        }
    }
}

impl SceneRules for Sideways {
    type Place = Matrix4;

    fn after(
        &self,
        from: Matrix4,
        step: SceneStep,
        _view: Size<f64>,
    ) -> Option<AppliedStep<Matrix4>> {
        let (scale, left) = Self::parts(from);
        Some(match step {
            SceneStep::Pan(by) => {
                let place = Self::at(scale, left + by.dx);
                AppliedStep {
                    place,
                    pan: Offset::new(Self::parts(place).1 - left, 0.0),
                    log_scale: 0.0,
                }
            }
            SceneStep::Pinch {
                focal,
                pan,
                log_scale,
                ..
            } => Self::widened(from, focal.dx, log_scale.exp(), pan.dx),
            SceneStep::Wheel { focal, log_scale } => {
                Self::widened(from, focal.dx, log_scale.exp(), 0.0)
            }
            SceneStep::Notch { focal, way } => {
                let by = match way {
                    ZoomIntent::In => 2.0,
                    ZoomIntent::Out => 0.5,
                };
                Self::widened(from, focal.dx, by, 0.0)
            }
            SceneStep::Reading { focal, value } => {
                Self::widened(from, focal.dx, value / scale, 0.0)
            }
        })
    }

    fn stretched(&self, place: Matrix4, stretch: SceneStretch) -> Option<Matrix4> {
        Some(Matrix4::translation(stretch.pan.dx, 0.0, 0.0) * place)
    }

    fn double_tap(&self, _place: Matrix4) -> DoubleTap {
        DoubleTap::FirstCommand
    }

    fn reading(&self, place: Matrix4) -> SceneReading {
        SceneReading {
            value: Self::parts(place).0,
            bounds: (1.0, WIDEST),
            step: 1.0,
        }
    }

    fn words(&self, value: f64, _messages: &Messages) -> String {
        format!("{value:.1} times as wide")
    }
}

/// Ninety-six bars.
#[derive(Debug)]
struct Bars;

impl CustomPainter for Bars {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let Size { width, height } = ctx.size();
        let paint = Paint::fill(swatch::SUBJECT);
        for bar in 0..96_u32 {
            let at = f64::from(bar);
            let high = height * (0.55 + 0.4 * (at * 0.35).sin() * (at * 0.11).cos());
            let place = Rect::from_origin_size(
                Point::new(at * width / 96.0, height - high),
                Size::new(width / 96.0 * 0.7, high),
            );
            ctx.canvas().draw_rect(place, &paint);
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>().is_none()
    }
}

/// The chart, over which a gesture moves a matrix and builds nothing.
#[derive(Clone, StatefulView)]
struct Chart;

struct ChartState(SceneController<Matrix4>);

impl StatefulView for Chart {
    type State = ChartState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ChartState(SceneController::new(Matrix4::IDENTITY))
    }
}

impl ViewState<Chart> for ChartState {
    fn build(&self, _view: &Chart, _ctx: &dyn BuildContext) -> impl IntoView {
        let nearer = GestureCommand::new("Widen", ZoomIntent::In);
        let further = GestureCommand::new("Narrow", ZoomIntent::Out);
        let controls = ControlSpec::new(nearer, Text::new("+"))
            .control(further, Text::new("−"))
            .placement(ControlPlacement::Leading);
        let bars =
            MatrixTransition::new(self.0.animation()).child(CustomPaint::new().painter(Bars));
        let chart = SceneGestures::new(
            "Chart",
            self.0.clone(),
            Sideways,
            GestureAlternatives::try_new(Alternative::VisibleControl(controls))
                .expect("two commands of two names"),
            SizedBox::new(WIDE, HIGH).child(ClipRect::new().child(bars)),
        );
        SizedBox::width(WIDE).child(Semantics::new().label("Sales by the week").child(chart))
    }
}

pub(super) const PAGE: Page = Page {
    slug: "map",
    title: "MapView",
    summary: "Shows the map the application holds, drawn from tiles; its gestures serve any scene with rules of its own.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A map that goes where it is sent, with a button on each town",
            build: || stage::left(Towns),
        },
        Story {
            name: "A route, a district and four hundred shops in groups",
            build: || SizedBox::height(320.0).child(Delivery).boxed(),
        },
        Story {
            name: "The same gestures over a chart that widens and stays as high",
            build: || stage::left(Chart),
        },
    ],
};
