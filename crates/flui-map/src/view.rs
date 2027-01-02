//! The widget that shows a map.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_sdk::animation::{
    Animation as _, AnimationController, AnimationRegistry, DrivenController,
};
use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::geometry::{Offset, Point, RRect, Rect, Size};
use flui_sdk::painting::paint::Paint;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{TextLink, TextSpan, TextStyle};
use flui_sdk::painting::{CustomPaintContext, CustomPainter, TextSizing};
use flui_sdk::rendering::objects::StackFit;
use flui_sdk::scheduler::PostFrameHandle;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::{AnimationRegistryScope, MediaQuery};
use flui_sdk::view::handler::{RefCallback, ValueCallback, ref_callback, value_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::scene::{SceneGestures, SceneInput};
use flui_sdk::widgets::{
    Alternative, ClipRect, ColoredBox, ControlPlacement, ControlSpec, CustomPaint,
    GestureAlternatives, GestureCommand, GestureDetector, LayoutBuilder, MatrixTransition, Padding,
    Positioned, RepaintBoundary, Semantics, SizedBox, Stack, Text, WheelScaleGate, ZoomIntent,
};

use crate::clusters::{BuildCluster, ClusterPins, MapCluster, MapClusters};
use crate::geo::{GeoPoint, World};
use crate::loader::Services;
use crate::map::{Map, MoveContext};
use crate::markers::{MapMarker, pins};
use crate::rules::MapRules;
use crate::shapes::{MapGeometry, MapShape, OverPainter};
use crate::sheet::{Look, Next, Sheet, SheetMatrix, SheetPainter, WordsMatrix, WordsPainter};
use crate::source::MapSource;
use crate::words::CREDIT;

/// How often at least the list is made while a tile comes in: at each frame of a run this long,
/// which begins anew as long as one does.
const RUN: Duration = Duration::from_millis(200);

/// A tap on the map.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct MapTap {
    /// The place under it.
    pub place: GeoPoint,
    /// Where it is in the view, from the top left.
    pub at: Offset<f64>,
    world: World,
    /// How wide the world is, in points.
    side: f64,
}

impl MapTap {
    /// Whether the tap is on `geometry`: inside one of its areas, or up to `within` points of the screen from a
    /// line, a border or a dot. A finger wants some 20 points.
    #[must_use]
    pub fn is_on(&self, geometry: &MapGeometry, within: f64) -> bool {
        geometry.is_at(self.world, within / self.side)
    }

    /// Which line or dot of `geometry` is nearest to the tap, up to `within` points of the screen away, by the
    /// order they were given in. Lines without a place are not counted.
    #[must_use]
    pub fn nearest_of(&self, geometry: &MapGeometry, within: f64) -> Option<usize> {
        geometry.nearest(self.world, within / self.side)
    }
}

/// Shows a [`Map`] with the tiles of a [`MapSource`]: pictures of a [`TileSource`](crate::TileSource),
/// or shapes of a [`VectorSource`](crate::VectorSource) in the colours of a style.
///
/// It fills the room it is given. A finger pans it and two bring it nearer; a wheel, a double tap,
/// the keys, the two controls in its corner and assistive technology zoom it. The words of the
/// source are in its lower corner.
///
/// A map of shapes says the names that are written on it to who has it read, and one of pictures says nothing, as do
/// the [shapes](MapView::shapes) of the application. What is on a map that matters, a list beside it
/// has to say as well.
#[derive(Clone, StatefulView)]
pub struct MapView {
    map: Map,
    source: MapSource,
    label: Rc<str>,
    alternatives: Option<GestureAlternatives>,
    input: SceneInput,
    background: Option<Color>,
    has_words: bool,
    markers: Rc<[MapMarker]>,
    shapes: Rc<[MapShape]>,
    clusters: Option<(MapClusters, BuildCluster)>,
    on_tap: Option<ValueCallback<MapTap>>,
    on_link: Option<RefCallback<TextLink>>,
}

impl fmt::Debug for MapView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapView")
            .field("map", &self.map)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl MapView {
    /// Shows `map` with the tiles of `source`.
    #[must_use]
    pub fn new(map: &Map, source: impl Into<MapSource>) -> Self {
        Self {
            map: map.clone(),
            source: source.into(),
            label: "Map".into(),
            alternatives: None,
            input: SceneInput::default(),
            background: None,
            has_words: true,
            markers: Rc::default(),
            shapes: Rc::default(),
            clusters: None,
            on_tap: None,
            on_link: None,
        }
    }

    /// What assistive technology calls the map: "Shops near you". "Map" until told otherwise.
    #[must_use]
    pub fn label(mut self, label: impl Into<Rc<str>>) -> Self {
        self.label = label.into();
        self
    }

    /// The ways to zoom with one finger, in place of the two controls in the corner. The first
    /// command is what a double tap does; [`ZoomIntent`] and
    /// [`PanIntent`](flui_sdk::widgets::PanIntent) are answered by the map.
    #[must_use]
    pub fn alternatives(mut self, alternatives: GestureAlternatives) -> Self {
        self.alternatives = Some(alternatives);
        self
    }

    /// Stands `markers` at their places, a later one over an earlier. They are in this map's node
    /// for assistive technology, and the focus on one that is out of sight brings the map to it.
    #[must_use]
    pub fn markers(mut self, markers: impl IntoIterator<Item = MapMarker>) -> Self {
        self.markers = markers.into_iter().collect();
        self
    }

    /// Draws `shapes` over the ground, a later one over an earlier, and under the names of streets and places.
    /// Other colours and widths for the same geometry cost a paint, and send nothing of it to the GPU. They say
    /// nothing to assistive technology.
    #[must_use]
    pub fn shapes(mut self, shapes: impl IntoIterator<Item = MapShape>) -> Self {
        self.shapes = shapes.into_iter().collect();
        self
    }

    /// Stands what `build` makes over each group of `clusters` that is in view, or near it. A tap on one is
    /// the widget's own: it may [show](Map::show) the [bounds](MapCluster::bounds) of the group, or a list of its
    /// [places](MapCluster::places) where no zoom of the source parts them.
    #[must_use]
    pub fn clusters<V: IntoView>(
        mut self,
        clusters: &MapClusters,
        build: impl Fn(&MapCluster) -> V + 'static,
    ) -> Self {
        let build: BuildCluster = Rc::new(move |cluster| build(cluster).into_view().boxed());
        self.clusters = Some((clusters.clone(), build));
        self
    }

    /// Lets two fingers turn the map. Without it the north stays up, as it does until told
    /// otherwise: the words of a picture turn with it.
    #[must_use]
    pub fn rotation_enabled(mut self, enabled: bool) -> Self {
        self.input = self.input.rotation_enabled(enabled);
        self
    }

    /// Which wheel zooms. Any does, until told otherwise; with [`WheelScaleGate::CtrlWheel`] the
    /// others pan the map, and one in a page that scrolls does not stop it.
    #[must_use]
    pub fn wheel_scale_gate(mut self, gate: WheelScaleGate) -> Self {
        self.input = self.input.wheel_scale_gate(gate);
        self
    }

    /// The colour where no tile is yet: a light grey, or the ground of a style, until told otherwise.
    #[must_use]
    pub fn background(mut self, background: Color) -> Self {
        self.background = Some(background);
        self
    }

    /// Leaves the words of the source to the application, which shows them itself: every public
    /// source asks for that.
    #[must_use]
    pub fn attribution_elsewhere(mut self) -> Self {
        self.has_words = false;
        self
    }

    /// Hears a tap on the map. It is told once it can be no double tap.
    #[must_use]
    #[track_caller]
    pub fn on_tap<R: EventOutcome>(
        mut self,
        tapped: impl Fn(&mut EventContext<'_>, MapTap) -> R + 'static,
    ) -> Self {
        self.on_tap = Some(value_callback(tapped));
        self
    }

    /// Opens the address the words of the source lead to, when they are pressed. Without it they
    /// are words alone.
    #[must_use]
    #[track_caller]
    pub fn on_link<R: EventOutcome>(
        mut self,
        open: impl Fn(&mut EventContext<'_>, &TextLink) -> R + 'static,
    ) -> Self {
        self.on_link = Some(ref_callback(open));
        self
    }
}

/// What a [`MapView`] keeps: its tiles, and the clock of those that come in.
pub struct MapViewState {
    services: Option<Services>,
    sheet: Rc<RefCell<Option<VisibleTiles>>>,
    comes_in: DrivenController,
    clock: Option<AnimationRegistry>,
    post_frame: Option<PostFrameHandle>,
}

/// The tiles of a view, which follow its map.
struct VisibleTiles {
    sheet: Rc<Sheet>,
    map: Map,
    _follows: [Subscription; 2],
}

impl fmt::Debug for MapViewState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapViewState").finish_non_exhaustive()
    }
}

impl StatefulView for MapView {
    type State = MapViewState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        if let (true, None, Some(address)) = (
            self.has_words,
            &self.on_link,
            self.source.tiles().attribution().address(),
        ) {
            tracing::warn!(
                %address,
                "the words of a map's tiles lead to an address nobody opens: give `MapView::on_link`"
            );
        }
        MapViewState {
            services: None,
            sheet: Rc::default(),
            comes_in: AnimationController::builder(RUN)
                .debug_label("MapView.tiles")
                .build_on(None),
            clock: None,
            post_frame: None,
        }
    }
}

impl ViewState<MapView> for MapViewState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.services = Services::of(ctx);
        self.did_change_dependencies(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.post_frame = ctx.post_frame_handle();
        let clock = AnimationRegistryScope::maybe_of(ctx);
        if !AnimationRegistryScope::same_registry(self.clock.as_ref(), clock.as_ref()) {
            self.clock = clock;
            if let Err(error) = self.comes_in.rebind(self.clock.as_ref()) {
                tracing::error!(%error, "the tiles of a map lost their frame registry");
            }
        }
    }

    fn dispose(&mut self) {
        drop(self.sheet.take());
        self.comes_in.dispose();
    }

    fn build(&self, view: &MapView, ctx: &dyn BuildContext) -> impl IntoView {
        let ratio = MediaQuery::device_pixel_ratio_of(ctx)
            .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
            .unwrap_or(1.0);
        let is_still = MediaQuery::motion_of(ctx)
            .is_some_and(|motion| motion == flui_sdk::animation::MotionPolicy::Reduce);
        let map_sizer = MapSizer {
            view: view.clone(),
            services: self.services.clone(),
            sheet: Rc::clone(&self.sheet),
            clock: self.comes_in.controller().clone(),
            post_frame: self.post_frame.clone(),
            ratio,
            is_still,
            sizing: MediaQuery::text_sizing_of(ctx).unwrap_or_else(TextSizing::fixed),
        };
        let map = LayoutBuilder::new(move |_, constraints| map_sizer.build(constraints.biggest()));
        // The words are a node beside the map's, which is one control of one value.
        let mut parts = vec![Semantics::new().label(&*view.label).child(map).boxed()];
        if view.has_words {
            let words = Positioned::directional(words(view));
            parts.push(words.bottom(0.0).end(0.0).boxed());
        }
        Stack::new(parts).fit(StackFit::Expand)
    }
}

/// Builds the map once the size of its view is known.
struct MapSizer {
    view: MapView,
    services: Option<Services>,
    sheet: Rc<RefCell<Option<VisibleTiles>>>,
    clock: AnimationController,
    post_frame: Option<PostFrameHandle>,
    ratio: f64,
    is_still: bool,
    sizing: TextSizing,
}

impl MapSizer {
    fn build(&self, size: Size<f64>) -> BoxedView {
        let view = &self.view;
        let map = &view.map;
        if !size.is_finite() {
            tracing::error!(?size, "a map has no size of its own and is given none");
            return SizedBox::shrink().boxed();
        }
        let rules = MapRules {
            zooms: view.source.tiles().zooms(),
            view: size,
        };
        let seen = MoveContext {
            rules,
            is_still: self.is_still,
        };
        if map.seen(seen)
            && let Some(post_frame) = &self.post_frame
        {
            let map = map.clone();
            // Refused where the window goes: nobody is there to be told.
            let _ = post_frame.schedule(move |_| map.tell());
        }
        let look = Look {
            rules,
            ratio: self.ratio,
            is_still: self.is_still,
        };
        let sheet = self.sheet(look);
        let picture = sheet.clone().map(|sheet| {
            let words = sheet.has_words().then(|| {
                let sheet = Rc::clone(&sheet);
                MatrixTransition::new(Rc::new(WordsMatrix(Rc::clone(&sheet))))
                    // What moves them does not paint them.
                    .child(
                        RepaintBoundary::new()
                            .child(CustomPaint::new().painter(WordsPainter { sheet })),
                    )
                    .boxed()
            });
            let over = (!sheet.over.is_empty()).then(|| {
                let sheet = Rc::clone(&sheet);
                MatrixTransition::new(Rc::new(SheetMatrix(Rc::clone(&sheet))))
                    .child(CustomPaint::new().painter(OverPainter { sheet }))
                    .boxed()
            });
            let ground = MatrixTransition::new(Rc::new(SheetMatrix(Rc::clone(&sheet))))
                .child(CustomPaint::new().painter(SheetPainter { sheet }));
            [Some(ground.boxed()), over, words]
        });
        let picture: Vec<_> = picture.into_iter().flatten().flatten().collect();
        let style = view.source.style();
        let background = (view.background)
            .or_else(|| Some(style?.ground()))
            .unwrap_or(Color::rgb(0xE8, 0xE8, 0xE4));
        let ground = ColoredBox::new(background)
            .child(ClipRect::new().child(Stack::new(picture).fit(StackFit::Expand)));
        let scene = match view.on_tap.clone() {
            None => ground.boxed(),
            Some(on_tap) => {
                let scene = map.scene().clone();
                GestureDetector::new()
                    .on_tap_up(move |ctx, tap| {
                        let at = tap.local_position;
                        let camera = rules.camera(scene.place());
                        let place = camera.to_world(at, size);
                        on_tap(
                            ctx,
                            MapTap {
                                place: GeoPoint::from(place),
                                at,
                                world: place,
                                side: camera.zoom().side(),
                            },
                        );
                    })
                    .child(ground)
                    .boxed()
            }
        };
        let alternatives = view.alternatives.clone().unwrap_or_else(controls);
        // Without a marker too: the first one that comes disturbs no gesture under way.
        let pins = pins(&view.markers, map.scene().clone(), sheet.clone(), look);
        let clusters = view.clusters.as_ref().map(|(clusters, build)| ClusterPins {
            clusters: clusters.clone(),
            build: Rc::clone(build),
            scene: map.scene().clone(),
            sheet,
            look,
        });
        // In a place of its own also where there are none: the markers over them keep theirs.
        let clusters = clusters.map_or_else(|| SizedBox::shrink().boxed(), ViewExt::boxed);
        let over = [clusters, pins];
        SceneGestures::new("MapView", map.scene().clone(), rules, alternatives, scene)
            .input(view.input)
            .over(Stack::new(over).fit(StackFit::Expand))
            .boxed()
    }

    /// The tiles for `look`: those there are, or others where the source, the map or the density
    /// of the display is another.
    fn sheet(&self, look: Look) -> Option<Rc<Sheet>> {
        let services = self.services.as_ref()?;
        let view = &self.view;
        if let Some(visible_tiles) = &*self.sheet.borrow()
            && visible_tiles.map.is(&view.map)
            && visible_tiles.sheet.serves(&view.source, look.ratio)
        {
            visible_tiles.sheet.restyle(view.source.style());
            visible_tiles.sheet.over.draw(&view.shapes);
            visible_tiles.sheet.words.size_by(self.sizing.clone());
            visible_tiles.sheet.look(look);
            return Some(Rc::clone(&visible_tiles.sheet));
        }
        let (clock, post_frame) = (self.clock.clone(), self.post_frame.clone());
        let sheet = Sheet::new(
            view.map.scene().clone(),
            &view.source,
            look,
            services,
            move |next| {
                if next == Next::Rest
                    || clock.is_animating()
                    || (next == Next::Look && clock.forward_from(0.0).is_ok())
                {
                    return;
                }
                // A clock is not started while the view is built.
                let clock = clock.clone();
                if let Some(post_frame) = &post_frame {
                    // Refused where the window goes, with all that comes in.
                    let _ = post_frame.schedule(move |_| {
                        let _ = clock.forward_from(0.0);
                    });
                }
            },
        );
        let follow = |source: &dyn Listenable| {
            let own = Rc::downgrade(&sheet);
            source.listen(Rc::new(move || {
                if let Some(sheet) = own.upgrade() {
                    sheet.follow();
                }
            }))
        };
        let follows = [follow(&*view.map.scene().animation()), follow(&self.clock)];
        sheet.over.draw(&view.shapes);
        sheet.words.size_by(self.sizing.clone());
        sheet.look(look);
        let old = self.sheet.replace(Some(VisibleTiles {
            sheet: Rc::clone(&sheet),
            map: view.map.clone(),
            _follows: follows,
        }));
        drop(old);
        Some(sheet)
    }
}

/// The two controls of a map that was given none.
fn controls() -> GestureAlternatives {
    let control = |label, way| (GestureCommand::new(label, way), Control(way));
    let (nearer, further) = (
        control("Zoom in", ZoomIntent::In),
        control("Zoom out", ZoomIntent::Out),
    );
    GestureAlternatives::try_new(Alternative::VisibleControl(
        ControlSpec::new(nearer.0, nearer.1)
            .control(further.0, further.1)
            .placement(ControlPlacement::Over),
    ))
    .expect("BUG: two commands of two names")
}

/// A plus or a minus on a plate.
#[derive(Debug, Clone, Copy, StatelessView)]
struct Control(ZoomIntent);

impl StatelessView for Control {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        CustomPaint::new()
            .size(Size::new(32.0, 32.0))
            .painter(*self)
    }
}

impl CustomPainter for Control {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let plate = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
        let ink = Paint::stroke(Color::rgb(0x20, 0x20, 0x20), 2.0);
        let canvas = ctx.canvas();
        canvas.draw_rrect(
            RRect::from_rect_circular(plate, 6.0),
            &Paint::fill(Color::rgba(0xFF, 0xFF, 0xFF, 0xF0)),
        );
        canvas.draw_line(Point::new(9.0, 16.0), Point::new(23.0, 16.0), &ink);
        if self.0 == ZoomIntent::In {
            canvas.draw_line(Point::new(16.0, 9.0), Point::new(16.0, 23.0), &ink);
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        let old: &dyn std::any::Any = old;
        old.downcast_ref::<Self>().is_none_or(|old| old.0 != self.0)
    }
}

/// The words the source asks to be shown.
fn words(view: &MapView) -> BoxedView {
    let attribution = view.source.tiles().attribution();
    let style = TextStyle::default()
        .with_font_size(CREDIT)
        .with_color(Color::rgb(0x20, 0x20, 0x20));
    let span = TextSpan::new(attribution.words()).with_style(style);
    let text = match (attribution.address(), view.on_link.clone()) {
        (Some(address), Some(open)) => Text::rich(span.with_link(address.as_str()))
            .on_link(move |ctx, link| open(ctx, link))
            .boxed(),
        _ => Text::rich(span).boxed(),
    };
    ColoredBox::new(Color::rgba(0xFF, 0xFF, 0xFF, 0xCC))
        .child(Padding::symmetric(2.0, 6.0).child(text))
        .boxed()
}
