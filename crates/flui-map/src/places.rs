//! The places of a town that have an icon: stops, shops, cafes.

use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{FontWeight, TextStyle};
use flui_sdk::widgets::IconData;

use crate::palette::MapPalette;
use crate::style::{ByZoom, MapLayer};

/// A kind of place that [`MapStyle::streets_and_places`](crate::MapStyle::streets_and_places) stands an icon
/// over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MapPlace {
    /// An airport.
    Airport,
    /// A station of the railway or the underground.
    RailStation,
    /// Where ships leave.
    Ferry,
    /// A station of buses.
    BusStation,
    /// A stop of the tram.
    TramStop,
    /// A stop of the bus.
    BusStop,
    /// A hospital or a clinic.
    Hospital,
    /// A museum or a gallery.
    Museum,
    /// A castle, a monument, a zoo.
    Sight,
    /// Where one sees far.
    Viewpoint,
    /// A university or a college.
    University,
    /// A school.
    School,
    /// A theatre or a house of the arts.
    Theatre,
    /// A cinema.
    Cinema,
    /// A library.
    Library,
    /// A stadium or a hall for sports.
    Sports,
    /// A church, a mosque, a temple.
    Worship,
    /// Where one sleeps.
    Hotel,
    /// A restaurant.
    Restaurant,
    /// A cafe.
    Cafe,
    /// Food in the hand.
    FastFood,
    /// A bar or a pub.
    Bar,
    /// A supermarket or a shop for food.
    Groceries,
    /// Any other shop.
    Shop,
    /// A pharmacy.
    Pharmacy,
    /// A bank.
    Bank,
    /// A machine that gives money.
    CashMachine,
    /// A post office.
    PostOffice,
    /// The police.
    Police,
    /// The fire brigade.
    FireStation,
    /// Toilets for all.
    Toilets,
}

/// The kinds with their rule in the tiles, a layer and a key of it with values, and from which zoom on they
/// are there. The first ones have room first.
type Row = (
    MapPlace,
    &'static str,
    &'static str,
    &'static [&'static str],
    f64,
);

#[rustfmt::skip]
const PLACES: [Row; 31] = [
    (MapPlace::Airport, "public_transport", "kind", &["aerodrome"], 11.0),
    (MapPlace::RailStation, "public_transport", "kind", &["station", "halt"], 13.0),
    (MapPlace::Ferry, "public_transport", "kind", &["ferry_terminal"], 13.0),
    (MapPlace::BusStation, "public_transport", "kind", &["bus_station"], 14.5),
    (MapPlace::Hospital, "pois", "amenity", &["hospital", "clinic"], 15.0),
    (MapPlace::Museum, "pois", "tourism", &["museum", "gallery"], 15.0),
    (MapPlace::Sight, "pois", "historic", &["castle", "fort", "monument", "ruins", "archaeological_site"], 15.0),
    (MapPlace::Sight, "pois", "tourism", &["attraction", "theme_park", "zoo"], 15.0),
    (MapPlace::Viewpoint, "pois", "tourism", &["viewpoint"], 15.5),
    (MapPlace::University, "pois", "amenity", &["university", "college"], 15.0),
    (MapPlace::Sports, "pois", "leisure", &["stadium", "sports_centre", "ice_rink", "swimming_pool", "water_park"], 16.0),
    (MapPlace::Theatre, "pois", "amenity", &["theatre", "arts_centre"], 16.0),
    (MapPlace::Cinema, "pois", "amenity", &["cinema"], 16.0),
    (MapPlace::Library, "pois", "amenity", &["library"], 16.0),
    (MapPlace::TramStop, "public_transport", "kind", &["tram_stop"], 15.5),
    (MapPlace::School, "pois", "amenity", &["school"], 16.0),
    (MapPlace::Police, "pois", "amenity", &["police"], 16.0),
    (MapPlace::FireStation, "pois", "amenity", &["fire_station"], 16.0),
    (MapPlace::PostOffice, "pois", "amenity", &["post_office"], 16.0),
    (MapPlace::Worship, "pois", "amenity", &["place_of_worship"], 16.0),
    (MapPlace::BusStop, "public_transport", "kind", &["bus_stop"], 16.5),
    (MapPlace::Pharmacy, "pois", "amenity", &["pharmacy"], 16.5),
    (MapPlace::Hotel, "pois", "tourism", &["hotel", "hostel", "guest_house", "motel", "bed_and_breakfast"], 16.5),
    (MapPlace::Groceries, "pois", "shop", &["supermarket", "convenience", "greengrocer", "bakery", "butcher"], 16.5),
    (MapPlace::Restaurant, "pois", "amenity", &["restaurant", "food_court"], 16.5),
    (MapPlace::Cafe, "pois", "amenity", &["cafe"], 16.5),
    (MapPlace::Bank, "pois", "amenity", &["bank"], 17.0),
    (MapPlace::FastFood, "pois", "amenity", &["fast_food"], 17.0),
    (MapPlace::Bar, "pois", "amenity", &["bar", "pub", "biergarten", "nightclub"], 17.0),
    (MapPlace::Toilets, "pois", "amenity", &["toilets"], 17.5),
    (MapPlace::CashMachine, "pois", "amenity", &["atm"], 18.0),
];

/// What `shop` may be beside a shop for food.
const SHOPS: [&str; 33] = [
    "alcohol",
    "beauty",
    "beverages",
    "bicycle",
    "books",
    "chemist",
    "car",
    "clothes",
    "computer",
    "department_store",
    "dry_cleaning",
    "doityourself",
    "florist",
    "furniture",
    "garden_centre",
    "general",
    "gift",
    "hairdresser",
    "hardware",
    "jewelry",
    "kiosk",
    "laundry",
    "mall",
    "mobile_phone",
    "newsagent",
    "optician",
    "outdoor",
    "shoes",
    "sports",
    "stationery",
    "toys",
    "travel_agency",
    "video",
];

#[cfg(feature = "material-icons")]
impl MapPlace {
    /// The icon of this kind in the font "Material Icons", which the feature `material-icons` puts into the
    /// application.
    ///
    /// ```
    /// use flui_map::{MapPalette, MapPlace, MapStyle};
    /// use flui_sdk::painting::styling::Color;
    ///
    /// let palette = MapPalette::of(Color::WHITE, Color::BLACK);
    /// let style = MapStyle::streets_and_places(&palette, |place| match place {
    ///     MapPlace::Bar | MapPlace::CashMachine => None,
    ///     place => Some(place.material_icon()),
    /// });
    /// # let _ = style;
    /// ```
    #[must_use]
    pub fn material_icon(self) -> IconData {
        let code = match self {
            Self::Airport => 0xE53D,
            Self::RailStation => 0xE570,
            Self::Ferry => 0xE532,
            Self::BusStation | Self::BusStop => 0xE530,
            Self::TramStop => 0xE571,
            Self::Hospital => 0xE548,
            Self::Museum => 0xEA36,
            Self::Sight => 0xEAB1,
            Self::Viewpoint => 0xE412,
            Self::University | Self::School => 0xE80C,
            Self::Theatre => 0xEA66,
            Self::Cinema => 0xE54D,
            Self::Library => 0xE54B,
            Self::Sports => 0xE52F,
            Self::Worship => 0xEAAE,
            Self::Hotel => 0xE53A,
            Self::Restaurant => 0xE56C,
            Self::Cafe => 0xE541,
            Self::FastFood => 0xE57A,
            Self::Bar => 0xE540,
            Self::Groceries => 0xE547,
            Self::Shop => 0xE54C,
            Self::Pharmacy => 0xE550,
            Self::Bank => 0xE84F,
            Self::CashMachine => 0xE53E,
            Self::PostOffice => 0xE554,
            Self::Police => 0xE32A,
            Self::FireStation => 0xEF55,
            Self::Toilets => 0xE63D,
        };
        IconData::new(code).with_font_family("Material Icons")
    }
}

/// A layer for each kind that `icon_of` has an icon for, the first ones uppermost.
pub(crate) fn layers(
    p: &MapPalette,
    icon_of: impl Fn(MapPlace) -> Option<IconData>,
) -> Vec<MapLayer> {
    let shops: Row = (MapPlace::Shop, "pois", "shop", &SHOPS, 17.5);
    let layer = |(place, source, key, values, from): Row| {
        let icon = icon_of(place)?;
        let halo: Color = p.halo.with_opacity(0.9);
        // The icons are there first, and have their names a little closer.
        let named = f64::max(from + 0.5, 14.0);
        let names = ByZoom::new([(named, 0.0), (named + 0.01, 9.5), (19.0, 11.5)]);
        let layer = MapLayer::words(source, names, p.places)
            .icon(
                icon,
                ByZoom::new([(12.0, 13.0), (16.0, 14.0), (19.0, 20.0)]),
            )
            .halo(halo, 1.5)
            .set_in(TextStyle::new().with_font_weight(FontWeight::W500))
            .only(key, values.iter().copied())
            .from_zoom(from);
        Some(layer)
    };
    (std::iter::once(shops).chain(PLACES.into_iter().rev()))
        .filter_map(layer)
        .collect()
}
