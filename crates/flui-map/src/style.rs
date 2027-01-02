//! What a map of shapes looks like: which shapes of a tile are drawn, how, and in what order.

use std::sync::Arc;

use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::painting::{LinePattern, LineStroke, LineWidth};
use flui_sdk::widgets::IconData;

use crate::mvt::Value;
use crate::palette::MapPalette;
use crate::places::MapPlace;

/// What a [`VectorSource`](crate::VectorSource) is drawn as: a ground, and layers over it, the first
/// one lowest.
///
/// Every layer lies over all tiles before the next one begins, so the edge of a street is under each
/// street it meets, in the next tile too. Another colour or width is drawn without a shape made
/// again. Other shapes, by a new source or rule or in another order, are cut anew: the map is its ground
/// until its tiles are read again, from the disk where the server lets them be kept.
///
/// ```
/// use flui_map::{MapLayer, MapStyle, ByZoom};
/// use flui_sdk::painting::styling::Color;
///
/// let style = MapStyle::new(Color::rgb(0xF4, 0xF2, 0xEC))
///     .layer(MapLayer::areas("water_polygons", Color::rgb(0xA8, 0xCB, 0xE6)))
///     .layer(
///         MapLayer::lines(
///             "streets",
///             ByZoom::new([(12.0, 0.5), (16.0, 6.0), (20.0, 60.0)]),
///             Color::WHITE,
///         )
///         .only("kind", ["primary", "secondary"])
///         .but_not("tunnel", [true]),
///     );
/// # let _ = style;
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct MapStyle {
    ground: Color,
    layers: Vec<MapLayer>,
    /// What is cut out of a tile, each once, and which of it each layer draws.
    picks: Arc<[Pick]>,
    drawn: Vec<usize>,
    /// What the names are asked for in first.
    language: Option<Arc<str>>,
}

impl MapStyle {
    /// Nothing but `ground`, which is opaque whatever its alpha: it hides the coarser tiles that stood in
    /// for those that are there.
    #[must_use]
    pub fn new(ground: Color) -> Self {
        Self {
            ground: ground.with_alpha(u8::MAX),
            layers: Vec::new(),
            picks: Arc::default(),
            drawn: Vec::new(),
            language: None,
        }
    }

    /// Lays `layer` over those there are.
    #[must_use]
    pub fn layer(self, layer: MapLayer) -> Self {
        self.layers([layer])
    }

    /// Lays `layers` over those there are, one after another.
    #[must_use]
    pub fn layers(mut self, layers: impl IntoIterator<Item = MapLayer>) -> Self {
        self.layers.extend(layers);
        self.pick();
        self
    }

    /// Writes the words in `language` where the tiles have them, as `"de"` or `"zh-Hant"`, and as the
    /// place itself writes them elsewhere and until told otherwise. The tiles are cut anew.
    #[must_use]
    pub fn language(mut self, language: impl Into<Arc<str>>) -> Self {
        self.language = Some(language.into());
        self.pick();
        self
    }

    fn pick(&mut self) {
        let mut picks: Vec<Pick> = Vec::new();
        self.drawn.clear();
        for layer in &self.layers {
            let mut wanted = layer.pick.clone();
            if let What::Words(words) = &mut wanted.what {
                words.language.clone_from(&self.language);
            }
            let same = picks.iter().position(|pick| *pick == wanted);
            self.drawn.push(same.unwrap_or_else(|| {
                picks.push(wanted);
                picks.len() - 1
            }));
        }
        self.picks = picks.into();
    }

    /// A map of streets, water, woods and buildings in the colours of `palette`, for tiles of the
    /// [Shortbread](https://shortbread-tiles.org/schema/1.0/) schema, which OpenStreetMap serves.
    #[must_use]
    pub fn streets(palette: &MapPalette) -> Self {
        crate::streets::style(palette, Vec::new())
    }

    /// The map of [`Self::streets`] with an icon over each place that `icon_of` has one for, and its name from
    /// a little closer on. The names of streets and of towns have room before them.
    ///
    /// The font of the icons is one the application has: `MapPlace::material_icon`, with the feature
    /// `material-icons`, brings its own.
    #[must_use]
    pub fn streets_and_places(
        palette: &MapPalette,
        icon_of: impl Fn(MapPlace) -> Option<IconData>,
    ) -> Self {
        crate::streets::style(palette, crate::places::layers(palette, icon_of))
    }

    pub(crate) const fn ground(&self) -> Color {
        self.ground
    }

    /// What has to be cut out of each tile.
    pub(crate) const fn picks(&self) -> &Arc<[Pick]> {
        &self.picks
    }

    /// The layers, the lowest first, each with which of [`Self::picks`] it draws.
    pub(crate) fn drawn(&self) -> impl Iterator<Item = (&MapLayer, usize)> {
        self.layers.iter().zip(self.drawn.iter().copied())
    }

    /// Direct `O(1)` lookup of layer `index` and its pick slot.
    pub(crate) fn drawn_at(&self, index: usize) -> Option<(&MapLayer, usize)> {
        Some((self.layers.get(index)?, *self.drawn.get(index)?))
    }

    /// How many of the layers are there at `zoom`: the same number is the same layers.
    pub(crate) fn there_at(&self, zoom: f64) -> usize {
        self.layers.iter().filter(|it| it.is_at(zoom)).count()
    }

    /// Whether `other` writes the same words the same way, but for their colours: the same layers of
    /// words at the same places among all layers.
    pub(crate) fn writes_as(&self, other: &Self) -> bool {
        let written = |style: &Self| -> Vec<_> {
            (style.drawn().enumerate())
                .filter(|(_, (layer, _))| layer.is_words())
                .map(|(at, (layer, _))| {
                    let reach = layer.halo_drawn().map(|(_, width)| (Color::BLACK, width));
                    let mut layer = layer.clone();
                    (layer.color, layer.lettering.halo) = (Color::BLACK, reach);
                    (at, layer)
                })
                .collect()
        };
        self.language == other.language && written(self) == written(other)
    }
}

/// One layer of a [`MapStyle`]: shapes of one layer of the tiles, in one colour.
#[derive(Debug, Clone, PartialEq)]
pub struct MapLayer {
    pick: Pick,
    color: Color,
    /// How wide the lines are, or how large the words.
    size: ByZoom,
    from: f64,
    lettering: Lettering,
    /// What is drawn along the lines in place of the whole of them.
    pattern: Option<LinePattern>,
}

impl MapLayer {
    /// Fills the areas of `source`, a layer of the tiles by the name their schema has for it.
    #[must_use]
    pub fn areas(source: impl Into<Arc<str>>, color: Color) -> Self {
        Self::of(What::Areas, source.into(), ByZoom::from(0.0), color)
    }

    /// Draws the lines of `source`, and the borders of its areas, as wide on the screen as `width`
    /// says. Ends and bends are round.
    #[must_use]
    pub fn lines(source: impl Into<Arc<str>>, width: impl Into<ByZoom>, color: Color) -> Self {
        Self::of(What::Lines, source.into(), width.into(), color)
    }

    /// Draws the lines by `pattern` in place of the whole of them: dashes for a border or a path, arrows for a
    /// street of one way, as high as the lines are wide. Another pattern cuts no tile anew. Of lines alone.
    ///
    /// ```
    /// use flui_map::MapLayer;
    /// use flui_sdk::painting::{LinePattern, styling::Color};
    ///
    /// let borders = MapLayer::lines("boundaries", 1.5, Color::BLACK)
    ///     .pattern(LinePattern::dashes(4.0, 2.0)?);
    /// let one_way = MapLayer::lines("streets", 5.0, Color::BLACK)
    ///     .pattern(LinePattern::arrows(20.0)?)
    ///     .only("oneway", [true]);
    /// # let _ = (borders, one_way);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn pattern(mut self, pattern: LinePattern) -> Self {
        self.pattern = Some(pattern);
        self
    }

    /// Writes the names of what is in `source`, `size` points large: over a place, or along a street. They
    /// stand upright however the map is turned, and one lies over no other: a layer goes before those
    /// under it, and in a layer those that are greatest ([`Self::greatest_first`]). A size below 6
    /// writes nothing.
    ///
    /// ```
    /// use flui_map::{ByZoom, MapLayer};
    /// use flui_sdk::painting::styling::Color;
    ///
    /// let towns = MapLayer::words("place_labels", ByZoom::new([(8.0, 11.0), (14.0, 18.0)]), Color::BLACK)
    ///     .halo(Color::WHITE, 1.5)
    ///     .only("kind", ["town"])
    ///     .greatest_first("population");
    /// # let _ = towns;
    /// ```
    #[must_use]
    pub fn words(source: impl Into<Arc<str>>, size: impl Into<ByZoom>, ink: Color) -> Self {
        let names = Naming {
            says: "name".into(),
            language: None,
            greatest: None,
            nameless: false,
        };
        Self::of(What::Words(names), source.into(), size.into(), ink)
    }

    fn of(what: What, source: Arc<str>, size: ByZoom, color: Color) -> Self {
        Self {
            pick: Pick {
                what,
                source,
                rules: Vec::new(),
            },
            color,
            size,
            from: 0.0,
            lettering: Lettering::default(),
            pattern: None,
        }
    }

    /// Lays the words over an edge of `color` that reaches `width` points past the letters, at most a
    /// third of their size, so that they are read on whatever they lie. Of words alone.
    #[must_use]
    pub const fn halo(mut self, color: Color, width: f64) -> Self {
        self.lettering.halo = Some((color, width));
        self
    }

    /// Stands `icon` over each place, `size` points large, and its name under it where there is room for
    /// both. A place without a name has its icon too, and words of a size below 6 leave the icons alone.
    /// They are in the colour of the words, over the same halo. A street has none. Of words alone.
    ///
    /// The icon is a letter of a font, which the application has among its own.
    ///
    /// ```
    /// use flui_map::{ByZoom, MapLayer};
    /// use flui_sdk::painting::styling::Color;
    /// use flui_sdk::widgets::IconData;
    ///
    /// let cup = IconData::new(0xE541).with_font_family("Material Icons");
    /// let cafes = MapLayer::words("pois", ByZoom::new([(17.0, 0.0), (17.5, 11.0)]), Color::BLACK)
    ///     .icon(cup, 16.0)
    ///     .only("amenity", ["cafe"])
    ///     .from_zoom(16.0);
    /// # let _ = cafes;
    /// ```
    #[must_use]
    pub fn icon(mut self, icon: IconData, size: impl Into<ByZoom>) -> Self {
        if let What::Words(words) = &mut self.pick.what {
            words.nameless = true;
            self.lettering.icon = Some((icon, size.into()));
        }
        self
    }

    /// Sets the words in `style`, but for its size and its colours, which are the layer's. Of words alone.
    #[must_use]
    pub fn set_in(mut self, style: TextStyle) -> Self {
        // Left in, a colour that is never drawn would make this another style.
        self.lettering.style = style.with_fill(None);
        self
    }

    /// Gives room first to the words that have the greatest number under `key`. Of words alone.
    #[must_use]
    pub fn greatest_first(mut self, key: impl Into<Arc<str>>) -> Self {
        if let What::Words(words) = &mut self.pick.what {
            words.greatest = Some(key.into());
        }
        self
    }

    /// Writes only the names of what is as large on the screen as a square of `points` a side, by its
    /// area under `key`, and gives room first to the largest. The area is in square metres of the map's
    /// projection, as `way_area` is in tiles made of OpenStreetMap. Of words alone.
    #[must_use]
    pub fn as_large_as(self, points: f64, key: impl Into<Arc<str>>) -> Self {
        let mut layer = self.greatest_first(key);
        if layer.is_words() {
            layer.lettering.least = points;
        }
        layer
    }

    /// Writes what is under `key` in place of the name: a house's number. Of words alone.
    #[must_use]
    pub fn saying(mut self, key: impl Into<Arc<str>>) -> Self {
        if let What::Words(words) = &mut self.pick.what {
            words.says = key.into();
        }
        self
    }

    /// Draws only shapes that have one of `values` under `key`. Each rule added holds beside the
    /// others.
    #[must_use]
    pub fn only<V: Into<MapValue>>(
        self,
        key: impl Into<Arc<str>>,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        self.rule(key.into(), values, true)
    }

    /// Leaves out shapes that have one of `values` under `key`. One that has nothing there stays.
    #[must_use]
    pub fn but_not<V: Into<MapValue>>(
        self,
        key: impl Into<Arc<str>>,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        self.rule(key.into(), values, false)
    }

    fn rule<V: Into<MapValue>>(
        mut self,
        key: Arc<str>,
        values: impl IntoIterator<Item = V>,
        has: bool,
    ) -> Self {
        let values = values.into_iter().map(Into::into).collect();
        self.pick.rules.push(Rule { key, values, has });
        self
    }

    /// Draws the layer from `zoom` on, and not further out.
    #[must_use]
    pub const fn from_zoom(mut self, zoom: f64) -> Self {
        self.from = zoom;
        self
    }

    pub(crate) fn is_at(&self, zoom: f64) -> bool {
        self.from <= zoom
    }

    pub(crate) const fn color(&self) -> Color {
        self.color
    }

    /// How wide its lines are, or how large its words, by the zoom.
    pub(crate) const fn size(&self) -> &ByZoom {
        &self.size
    }

    /// How the lines are drawn where they are as wide as `width`.
    pub(crate) fn stroke(&self, width: LineWidth) -> LineStroke {
        match self.pattern {
            Some(pattern) => width.patterned(pattern),
            None => width.into(),
        }
    }

    pub(crate) const fn is_words(&self) -> bool {
        matches!(self.pick.what, What::Words(_))
    }

    pub(crate) const fn text_style(&self) -> &TextStyle {
        &self.lettering.style
    }

    /// The least [`Naming::greatest`] a name has to have at `zoom`, if any.
    pub(crate) fn least_at(&self, zoom: f64) -> Option<f64> {
        /// The side of the world in the projection.
        const METRES: f64 = 40_075_016.685_578_49;
        let least = self.lettering.least;
        (least > 0.0).then(|| {
            // The world is 256 points a side at zoom 0.
            let points = 256.0 * zoom.exp2();
            let side = least * METRES / points;
            side * side
        })
    }

    /// What stands over a place, and how large.
    pub(crate) const fn icon_drawn(&self) -> Option<&(IconData, ByZoom)> {
        self.lettering.icon.as_ref()
    }

    pub(crate) const fn halo_drawn(&self) -> Option<(Color, f64)> {
        self.lettering.halo
    }
}

/// How wide the lines of a [`MapLayer`] are, or how large its words, in points of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct ByZoom(Vec<(f64, f64)>);

impl ByZoom {
    /// Sizes by the zoom of the camera, in any order: between two the size goes evenly from one to
    /// the other, and past the first and the last it stays. A size of zero is no line. What is not a
    /// number is left out.
    #[must_use]
    pub fn new(stops: impl IntoIterator<Item = (f64, f64)>) -> Self {
        let mut stops: Vec<_> = (stops.into_iter())
            .filter(|(zoom, width)| zoom.is_finite() && width.is_finite())
            .map(|(zoom, width)| (zoom, width.max(0.0)))
            .collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        stops.dedup_by_key(|stop| stop.0);
        Self(stops)
    }

    /// Wider by `more` at each stop that is a line: the edge of a street. From a stop of no width on it
    /// grows with the line, so there is no edge before there is a street.
    #[must_use]
    pub fn and(mut self, more: f64) -> Self {
        for (_, width) in &mut self.0 {
            if *width > 0.0 {
                *width = (*width + more).max(0.0);
            }
        }
        self
    }

    /// The size at `zoom`; none without a stop.
    pub(crate) fn at(&self, zoom: f64) -> f64 {
        let next = self.0.partition_point(|stop| stop.0 <= zoom);
        let (Some(before), after) = (self.0.get(next.saturating_sub(1)), self.0.get(next)) else {
            return 0.0;
        };
        match after {
            Some(after) if next > 0 => {
                let share = (zoom - before.0) / (after.0 - before.0);
                share.mul_add(after.1 - before.1, before.1)
            }
            _ => before.1,
        }
    }

    /// The stops, by rising zoom.
    pub(crate) fn stops(&self) -> &[(f64, f64)] {
        &self.0
    }
}

impl From<f64> for ByZoom {
    /// The same at every zoom.
    fn from(size: f64) -> Self {
        Self::new([(0.0, size)])
    }
}

/// What a shape of a tile says under a key, for the rules of a [`MapLayer`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MapValue {
    /// Words, as `"motorway"`.
    Text(Arc<str>),
    /// Any number.
    Number(f64),
    /// Yes or no.
    Flag(bool),
}

impl From<&str> for MapValue {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

impl From<f64> for MapValue {
    fn from(number: f64) -> Self {
        Self::Number(number)
    }
}

impl From<bool> for MapValue {
    fn from(flag: bool) -> Self {
        Self::Flag(flag)
    }
}

impl PartialEq<Value<'_>> for MapValue {
    fn eq(&self, other: &Value<'_>) -> bool {
        match (self, other) {
            (Self::Text(own), Value::Text(other)) => **own == **other,
            (Self::Number(own), Value::Number(other)) => own == other,
            (Self::Flag(own), Value::Flag(other)) => own == other,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum What {
    Areas,
    Lines,
    Words(Naming),
}

/// Which words of a shape are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Naming {
    /// The key they are under.
    says: Arc<str>,
    language: Option<Arc<str>>,
    /// The key of the number that says which go first.
    pub(crate) greatest: Option<Arc<str>>,
    /// What has no name is taken too: it has an icon.
    pub(crate) nameless: bool,
}

impl Naming {
    /// The keys the words may be under, the best first.
    pub(crate) fn keys(&self) -> impl Iterator<Item = String> {
        let own = (self.language.iter()).map(|language| format!("{}_{language}", self.says));
        own.chain(std::iter::once(self.says.to_string()))
    }
}

/// How words are set, whatever they say.
#[derive(Debug, Clone, Default, PartialEq)]
struct Lettering {
    style: TextStyle,
    halo: Option<(Color, f64)>,
    /// What stands over each place, and how large.
    icon: Option<(IconData, ByZoom)>,
    /// The side of the least square that is named, in points; none by zero.
    least: f64,
}

/// Which shapes are cut out of a tile into one mesh, or one list of words.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pick {
    pub(crate) what: What,
    /// The layer of the tile.
    pub(crate) source: Arc<str>,
    pub(crate) rules: Vec<Rule>,
}

/// What a shape has to say, or not to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Rule {
    pub(crate) key: Arc<str>,
    values: Vec<MapValue>,
    /// Whether it must have one of the values, or none.
    has: bool,
}

impl Rule {
    pub(crate) fn allows(&self, value: Option<Value<'_>>) -> bool {
        let is_one = value.is_some_and(|value| self.values.iter().any(|own| *own == value));
        is_one == self.has
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ground_hides_what_is_under_it() {
        assert_eq!(MapStyle::new(Color::RED.with_alpha(9)).ground(), Color::RED);
    }

    #[test]
    fn an_edge_grows_with_its_line() {
        let edge = ByZoom::new([(15.0, 1.0), (14.0, 0.0), (17.0, 5.0)]).and(1.5);
        assert_eq!(edge.stops(), [(14.0, 0.0), (15.0, 2.5), (17.0, 6.5)]);
    }
}
