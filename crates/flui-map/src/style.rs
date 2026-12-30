//! What a map of shapes looks like: which shapes of a tile are drawn, how, and in what order.

use std::sync::Arc;

use flui_sdk::painting::styling::Color;

use crate::mvt::Value;
use crate::palette::MapPalette;

/// What a [`VectorSource`](crate::VectorSource) is drawn as: a ground, and layers over it, the first
/// one lowest.
///
/// Every layer lies over all tiles before the next one begins, so the edge of a street is under each
/// street it meets, in the next tile too. Another colour or width is drawn without a shape made
/// again. Other shapes, by a new source or rule or in another order, are cut anew: the map is its ground
/// until its tiles are read again, from the disk where the server lets them be kept.
///
/// ```
/// use flui_map::{MapLayer, MapStyle, MapWidth};
/// use flui_sdk::painting::styling::Color;
///
/// let style = MapStyle::new(Color::rgb(0xF4, 0xF2, 0xEC))
///     .layer(MapLayer::areas("water_polygons", Color::rgb(0xA8, 0xCB, 0xE6)))
///     .layer(
///         MapLayer::lines(
///             "streets",
///             MapWidth::by_zoom([(12.0, 0.5), (16.0, 6.0), (20.0, 60.0)]),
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
        let mut picks = self.picks.to_vec();
        for layer in layers {
            let same = picks.iter().position(|pick| *pick == layer.pick);
            self.drawn.push(same.unwrap_or_else(|| {
                picks.push(layer.pick.clone());
                picks.len() - 1
            }));
            self.layers.push(layer);
        }
        self.picks = picks.into();
        self
    }

    /// A map of streets, water, woods and buildings in the colours of `palette`, for tiles of the
    /// [Shortbread](https://shortbread-tiles.org/schema/1.0/) schema, which OpenStreetMap serves.
    #[must_use]
    pub fn streets(palette: &MapPalette) -> Self {
        crate::streets::style(palette)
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

    /// How many of the layers are there at `zoom`: the same number is the same layers.
    pub(crate) fn there_at(&self, zoom: f64) -> usize {
        self.layers.iter().filter(|it| it.is_at(zoom)).count()
    }
}

/// One layer of a [`MapStyle`]: shapes of one layer of the tiles, in one colour.
#[derive(Debug, Clone, PartialEq)]
pub struct MapLayer {
    pick: Pick,
    color: Color,
    /// Of lines alone.
    width: MapWidth,
    from: f64,
}

impl MapLayer {
    /// Fills the areas of `source`, a layer of the tiles by the name their schema has for it.
    #[must_use]
    pub fn areas(source: impl Into<Arc<str>>, color: Color) -> Self {
        Self::of(What::Areas, source.into(), MapWidth::from(0.0), color)
    }

    /// Draws the lines of `source`, and the borders of its areas, as wide on the screen as `width`
    /// says. Ends and bends are round.
    #[must_use]
    pub fn lines(source: impl Into<Arc<str>>, width: impl Into<MapWidth>, color: Color) -> Self {
        Self::of(What::Lines, source.into(), width.into(), color)
    }

    const fn of(what: What, source: Arc<str>, width: MapWidth, color: Color) -> Self {
        Self {
            pick: Pick {
                what,
                source,
                rules: Vec::new(),
            },
            color,
            width,
            from: 0.0,
        }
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

    pub(crate) const fn width(&self) -> &MapWidth {
        &self.width
    }
}

/// How wide the lines of a [`MapLayer`] are, in points of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct MapWidth(Vec<(f64, f64)>);

impl MapWidth {
    /// Widths by the zoom of the camera, in any order: between two the width goes evenly from one to
    /// the other, and past the first and the last it stays. A width of zero is no line. What is not a
    /// number is left out.
    #[must_use]
    pub fn by_zoom(stops: impl IntoIterator<Item = (f64, f64)>) -> Self {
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

    /// The stops, by rising zoom.
    pub(crate) fn stops(&self) -> &[(f64, f64)] {
        &self.0
    }
}

impl From<f64> for MapWidth {
    /// One width at every zoom.
    fn from(width: f64) -> Self {
        Self::by_zoom([(0.0, width)])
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Areas,
    Lines,
}

/// Which shapes are cut out of a tile into one mesh.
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
        let edge = MapWidth::by_zoom([(15.0, 1.0), (14.0, 0.0), (17.0, 5.0)]).and(1.5);
        assert_eq!(edge.stops(), [(14.0, 0.0), (15.0, 2.5), (17.0, 6.5)]);
    }
}
