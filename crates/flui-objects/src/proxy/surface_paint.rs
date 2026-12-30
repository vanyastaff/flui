//! What a surface paints beside its outline: the fill, the side, the shadow's colour and the
//! elevation, as one source of repaints.

use std::rc::Rc;

use flui_foundation::{Listenable, Subscription};
use flui_painting::PaintValue;
use flui_painting::styling::{BorderSide, Color};
use flui_rendering::layout::Source;
use flui_rendering::{RenderUpdateImpact, pipeline::LocalRenderInvalidationHandle};

/// The elevation painted for a requested one: a negative one and one that is not finite cast no
/// shadow.
pub(super) fn shadow_elevation(elevation: f64) -> f64 {
    if elevation.is_finite() && elevation > 0.0 {
        elevation
    } else {
        0.0
    }
}

/// The four painted values of a surface, each fixed or read at paint from a source.
///
/// Values read from one source are listened to once, since a source tells of a change of any of its
/// fields. Two of these are the same source when each value paints alike.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SurfacePaint {
    color: PaintValue<Color>,
    shadow_color: PaintValue<Color>,
    /// Fixed, it is as [`shadow_elevation`] paints it, so two requests that paint alike are equal.
    elevation: PaintValue<f64>,
    side: PaintValue<BorderSide>,
}

impl SurfacePaint {
    pub(super) const fn new(color: PaintValue<Color>) -> Self {
        Self {
            color,
            shadow_color: PaintValue::Fixed(Color::BLACK),
            elevation: PaintValue::Fixed(0.0),
            side: PaintValue::Fixed(BorderSide::NONE),
        }
    }

    pub(super) fn with_color(mut self, color: PaintValue<Color>) -> Self {
        self.color = color;
        self
    }

    pub(super) fn with_shadow_color(mut self, shadow_color: PaintValue<Color>) -> Self {
        self.shadow_color = shadow_color;
        self
    }

    pub(super) fn with_elevation(mut self, elevation: PaintValue<f64>) -> Self {
        self.elevation = match elevation {
            PaintValue::Fixed(value) => PaintValue::Fixed(shadow_elevation(value)),
            live @ PaintValue::Live(_) => live,
        };
        self
    }

    pub(super) fn with_side(mut self, side: PaintValue<BorderSide>) -> Self {
        self.side = side;
        self
    }

    pub(super) fn side(&self) -> BorderSide {
        self.side.get()
    }

    pub(super) fn color(&self) -> Color {
        self.color.get()
    }

    pub(super) fn shadow_color(&self) -> Color {
        self.shadow_color.get()
    }

    pub(super) fn elevation(&self) -> f64 {
        shadow_elevation(self.elevation.get())
    }
}

impl Source for SurfacePaint {
    fn is_same(&self, other: &Self) -> bool {
        self == other
    }

    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        let listen = |source: &Rc<dyn Listenable>| {
            let node = node.clone();
            source.listen(Rc::new(move || {
                // A node that left the tree refuses the mark, and shows nothing.
                let _ = node.request_update(impact);
            }))
        };
        let sources = [
            self.color.listenable(),
            self.shadow_color.listenable(),
            self.elevation.listenable(),
            self.side.listenable(),
        ];
        sources
            .iter()
            .enumerate()
            .filter_map(|(slot, source)| Some((slot, source.as_ref()?)))
            .filter(|(slot, source)| {
                !sources[..*slot]
                    .iter()
                    .flatten()
                    .any(|earlier| Rc::ptr_eq(earlier, source))
            })
            .map(|(_, source)| listen(source))
            .reduce(Subscription::joined)
            .unwrap_or_else(Subscription::inert)
    }
}
