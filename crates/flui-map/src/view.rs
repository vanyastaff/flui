//! The widget that shows a map.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_sdk::animation::{Animation as _, AnimationController, DrivenController, Vsync};
use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::geometry::{Offset, Point, RRect, Rect, Size};
use flui_sdk::painting::paint::Paint;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{TextLink, TextSpan, TextStyle};
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::rendering::objects::StackFit;
use flui_sdk::scheduler::PostFrameHandle;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::{MediaQuery, VsyncScope};
use flui_sdk::view::handler::{RefCallback, ValueCallback, ref_callback, value_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::scene::{SceneGestures, SceneInput};
use flui_sdk::widgets::{
    Alternative, ClipRect, ColoredBox, ControlPlacement, ControlSpec, CustomPaint,
    GestureAlternatives, GestureCommand, GestureDetector, LayoutBuilder, MatrixTransition, Padding,
    Positioned, RepaintBoundary, Semantics, SizedBox, Stack, Text, WheelScaleGate, ZoomIntent,
};

use crate::geo::GeoPoint;
use crate::loader::Services;
use crate::map::{Map, Seen};
use crate::markers::{MapMarker, pins};
use crate::rules::MapRules;
use crate::sheet::{Look, Next, Sheet, SheetMatrix, SheetPainter, WordsMatrix, WordsPainter};
use crate::source::MapSource;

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
}

/// Shows a [`Map`] with the tiles of a [`MapSource`]: pictures of a [`TileSource`](crate::TileSource),
/// or shapes of a [`VectorSource`](crate::VectorSource) in the colours of a style.
///
/// It fills the room it is given. A finger pans it and two bring it nearer; a wheel, a double tap,
/// the keys, the two controls in its corner and assistive technology zoom it. The words of the
/// source are in its lower corner.
///
/// A map says nothing to one who does not see it. What is on it that matters, a list beside it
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
    sheet: Rc<RefCell<Option<Shown>>>,
    comes_in: DrivenController,
    clock: Option<Vsync>,
    post_frame: Option<PostFrameHandle>,
}

/// The tiles of a view, which follow its map.
struct Shown {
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
        let clock = VsyncScope::maybe_of(ctx);
        if !VsyncScope::same_registry(self.clock.as_ref(), clock.as_ref()) {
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
        let laid = Laid {
            view: view.clone(),
            services: self.services.clone(),
            sheet: Rc::clone(&self.sheet),
            clock: self.comes_in.controller().clone(),
            post_frame: self.post_frame.clone(),
            ratio,
            is_still,
        };
        let map = LayoutBuilder::new(move |_, constraints| laid.build(constraints.biggest()));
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
struct Laid {
    view: MapView,
    services: Option<Services>,
    sheet: Rc<RefCell<Option<Shown>>>,
    clock: AnimationController,
    post_frame: Option<PostFrameHandle>,
    ratio: f64,
    is_still: bool,
}

impl Laid {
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
        let seen = Seen {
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
            let ground = MatrixTransition::new(Rc::new(SheetMatrix(Rc::clone(&sheet))))
                .child(CustomPaint::new().painter(SheetPainter { sheet }));
            [Some(ground.boxed()), words]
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
                        let place = rules.camera(scene.place()).to_world(at, size);
                        on_tap(
                            ctx,
                            MapTap {
                                place: GeoPoint::from(place),
                                at,
                            },
                        );
                    })
                    .child(ground)
                    .boxed()
            }
        };
        let alternatives = view.alternatives.clone().unwrap_or_else(controls);
        // Without a marker too: the first one that comes disturbs no gesture under way.
        let pins = pins(&view.markers, map.scene().clone(), sheet, look);
        SceneGestures::new("MapView", map.scene().clone(), rules, alternatives, scene)
            .input(view.input)
            .over(pins)
            .boxed()
    }

    /// The tiles for `look`: those there are, or others where the source, the map or the density
    /// of the display is another.
    fn sheet(&self, look: Look) -> Option<Rc<Sheet>> {
        let services = self.services.as_ref()?;
        let view = &self.view;
        if let Some(shown) = &*self.sheet.borrow()
            && shown.map.is(&view.map)
            && shown.sheet.serves(&view.source, look.ratio)
        {
            shown.sheet.restyle(view.source.style());
            shown.sheet.look(look);
            return Some(Rc::clone(&shown.sheet));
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
        sheet.look(look);
        let old = self.sheet.replace(Some(Shown {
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
        .with_font_size(11.0)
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
