//! Widgets that stand at places of a map.

use std::any::Any;
use std::fmt;
use std::rc::Rc;

use flui_sdk::foundation::{Listenable, ViewKey};
use flui_sdk::geometry::{Matrix4, Offset, Size};
use flui_sdk::painting::Alignment;
use flui_sdk::rendering::{BoxConstraints, FlowDelegate, FlowPaintingContext};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::scene::SceneController;
use flui_sdk::widgets::{Flow, RepaintBoundary, Semantics};

use crate::geo::{GeoPoint, World};
use crate::rules::Place;
use crate::sheet::{Look, Sheet, to_pixels};

/// A widget that stands at a place of a map: a pin, a price, a photograph.
///
/// It is laid out once, at its own size, and neither grows nor turns with the map.
#[derive(Clone, StatelessView)]
pub struct MapMarker {
    #[view(key)]
    key: Rc<dyn ViewKey>,
    place: GeoPoint,
    anchor: Alignment,
    child: BoxedView,
}

impl MapMarker {
    /// `child` with its middle at `place`. The key says which marker it is among those of the map,
    /// so that one that is taken away hands its state to no other.
    pub fn new(key: impl ViewKey, place: GeoPoint, child: impl IntoView) -> Self {
        Self {
            key: Rc::new(key),
            place,
            anchor: Alignment::CENTER,
            child: child.into_view().boxed(),
        }
    }

    /// The point of the child that is at the place: the middle of the bottom for a pin.
    #[must_use]
    pub fn anchor(mut self, anchor: Alignment) -> Self {
        self.anchor = anchor;
        self
    }
}

impl fmt::Debug for MapMarker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapMarker")
            .field("place", &self.place)
            .field("anchor", &self.anchor)
            .finish_non_exhaustive()
    }
}

impl StatelessView for MapMarker {
    /// A layer of its own: a move of the map moves it and draws nothing of it again. A node of its
    /// own too, or the words of all markers would be one name for the whole map.
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let node = Semantics::new().container(true).child(self.child.clone());
        RepaintBoundary::new().child(node)
    }
}

/// `markers` over the tiles of `sheet`, on a map that `scene` moves as `look` says.
pub(crate) fn pins(
    markers: &[MapMarker],
    scene: SceneController<Place>,
    sheet: Option<Rc<Sheet>>,
    look: Look,
) -> BoxedView {
    let at = markers.iter().map(|it| (World::from(it.place), it.anchor));
    let pins = Pins {
        scene,
        sheet,
        look,
        at: at.collect(),
    };
    let shown = markers.iter().map(|marker| marker.clone().boxed());
    Flow::new(pins, shown.collect::<Vec<_>>()).boxed()
}

/// Lays the markers where their places are shown.
#[derive(Debug)]
struct Pins {
    scene: SceneController<Place>,
    /// `None` where nothing can be loaded: the markers stand over the ground alone.
    sheet: Option<Rc<Sheet>>,
    look: Look,
    at: Vec<(World, Alignment)>,
}

impl FlowDelegate for Pins {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, _of_the_map: BoxConstraints) -> BoxConstraints {
        BoxConstraints::loose(Size::INFINITY)
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        let Look { rules, ratio, .. } = self.look;
        let camera = rules.camera(self.scene.place());
        let beside = self
            .sheet
            .as_ref()
            .map_or(Offset::ZERO, |sheet| sheet.beside());
        for (index, &(place, anchor)) in self.at.iter().enumerate() {
            let at = camera.to_view(place, rules.view) + beside;
            let corner = to_pixels(at - anchor.along_size(context.child_size(index)), ratio);
            context.paint_child(index, Matrix4::translation(corner.dx, corner.dy, 0.0));
        }
    }

    fn should_relayout(&self, _old: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, old: &dyn FlowDelegate) -> bool {
        (old as &dyn Any).downcast_ref::<Self>().is_none_or(|old| {
            !old.scene.ptr_eq(&self.scene)
                || old.look != self.look
                || old.sheet.as_ref().map(Rc::as_ptr) != self.sheet.as_ref().map(Rc::as_ptr)
                || old.at != self.at
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        // A map without markers has nothing to paint here as it moves.
        (!self.at.is_empty()).then(|| self.scene.listenable())
    }
}
