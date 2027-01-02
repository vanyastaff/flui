//! The tiles of a map as one picture, and the matrix that lays it under a view.
//!
//! The picture is in the points of the level that is shown, counted from a tile near the middle,
//! so its numbers stay small however near the map is looked at. A pan and a zoom change the matrix
//! alone; the list of what is drawn is made again when other tiles are shown.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use rustc_hash::FxHashSet;

use flui_sdk::animation::{Animation, AnimationStatus, StatusObserver};
use flui_sdk::foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};
use flui_sdk::geometry::{Matrix4, Offset, Rect, Size};
use flui_sdk::painting::paint::{FilterQuality, Paint};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{
    Canvas, CustomPaintContext, CustomPainter, LineWidth, SemanticsRegion, WidthStops,
};
use flui_sdk::widgets::scene::SceneController;

use crate::camera::MapCamera;
use crate::cut::Shape;
use crate::geo::World;
use crate::grid::{self, Span, Tile, add_spans, by_level, cells_of, tiles_a_side};
use crate::loader::{Services, TileFormat, Viewer};
use crate::picture::{DrawnPicture, compose};
use crate::rules::{MapRules, Place};
use crate::shapes::Over;
use crate::source::{MapSource, TileSource};
use crate::style::{ByZoom, MapStyle};
use crate::tiles::{Content, KEEPS};
use crate::words::{Moment, Words};

/// It keeps this many times what it shows, within [`KEEPS`].
const SHOWN_TIMES: usize = 3;

/// What a tile of shapes is taken to hold before it is here: that of a town. One of a capital has
/// four times as much, one of the open country a tenth.
const SHAPES_A_TILE: usize = 1 << 20;

/// The numbers of a list are counted from a tile whose column and row are whole multiples of this.
const BLOCK: f64 = 64.0;

/// How far an opaque tile reaches over the two that are drawn after it, in points of its level.
/// What two tiles make of one edge differs by a rounding, and a pixel whose middle is between the
/// two would show what lies under the map.
const REACH: f64 = 1.0 / 64.0;

/// Which part of the world a view shows, and on what a display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    pub(crate) rules: MapRules,
    /// Pixels a point.
    pub(crate) ratio: f64,
    /// Nothing comes in slowly.
    pub(crate) is_still: bool,
}

/// What the clock of a [`Sheet`] has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// Nothing comes in.
    Rest,
    /// The next frame has to look again.
    Look,
    /// The same, told while a frame is painted: nothing may hear of it before that is done.
    LookAfterThis,
}

/// Where the numbers of a list are counted from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Base {
    level: u8,
    column: f64,
    row: f64,
}

impl Base {
    /// The one for a view that `camera` is in the middle of.
    fn of(camera: MapCamera, source: &TileSource) -> Self {
        let level = source.level_at(camera.zoom());
        let tiles = tiles_a_side(level);
        let World { x, y } = camera.world_centre();
        // Past the last level a tile is drawn larger by the zoom, and a block of them has as many
        // pixels all the same: a kept recording is good for a move of 2^23.
        let larger = camera.zoom().get() - source.ahead() - f64::from(level);
        let tiles_a_block = (BLOCK * (-larger.floor().max(0.0)).exp2()).max(1.0);
        let block = |at: f64| (at * tiles / tiles_a_block).floor() * tiles_a_block;
        Self {
            level,
            column: block(x),
            row: block(y),
        }
    }

    /// Where the numbers are counted from.
    fn corner(self) -> World {
        let tiles = tiles_a_side(self.level);
        World {
            x: self.column / tiles,
            y: self.row / tiles,
        }
    }
}

#[derive(Default)]
struct Lists {
    /// What the list is made for: the rows seen where the scene rests, those seen now, and those
    /// wanted above and around.
    spans: [Vec<Span>; 4],
    /// The same for the place the scene is at now.
    next_spans: [Vec<Span>; 4],
    /// The state of the tiles in which the list had all it can have.
    settled_at: Option<u64>,
    cells: Vec<grid::Cell>,
    around: Vec<grid::Cell>,
    wishes: Wishes,
    /// What is drawn, with where it is counted from.
    drawn_pictures: Vec<DrawnPicture>,
    base: Option<Base>,
    /// How many layers of the style are there ([`MapStyle::there_at`]).
    there: usize,
    next: Vec<DrawnPicture>,
}

/// The tiles that are wanted, each once, the most wanted first.
#[derive(Default)]
struct Wishes {
    tiles: Vec<Tile>,
    known: FxHashSet<Tile>,
}

impl Wishes {
    /// Wants nothing; the room is used again.
    fn clear(&mut self) {
        self.tiles.clear();
        self.known.clear();
    }

    fn add(&mut self, cells: &[grid::Cell]) {
        // A world that is seen twice has two cells of one tile.
        let known = &mut self.known;
        (self.tiles).extend(
            cells
                .iter()
                .map(|cell| cell.tile())
                .filter(|&it| known.insert(it)),
        );
    }
}

/// The tiles one view shows.
pub(crate) struct Sheet {
    scene: SceneController<Place>,
    loader: Viewer,
    look: Cell<Look>,
    /// How shapes are drawn; none for pictures.
    style: RefCell<Option<MapStyle>>,
    /// The style is another than that of the list, or the display is.
    restyled: Cell<bool>,
    lists: RefCell<Lists>,
    /// Another list is drawn.
    changed: Rc<ChangeNotifier>,
    /// The list drawn is not the one painted last.
    unpainted: Cell<bool>,
    pub(crate) words: Words,
    /// What the application draws over the ground.
    pub(crate) over: Over,
    /// A tile is coming in.
    coming: Cell<bool>,
    /// Hears whether a tile or a word is coming in, for which the next frame has to look again.
    comes_in: Box<dyn Fn(Next)>,
}

impl fmt::Debug for Sheet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sheet")
            .field("look", &self.look)
            .finish_non_exhaustive()
    }
}

impl Sheet {
    pub(crate) fn new(
        scene: SceneController<Place>,
        source: &MapSource,
        look: Look,
        services: &Services,
        comes_in: impl Fn(Next) + 'static,
    ) -> Rc<Self> {
        Rc::new_cyclic(|own: &Weak<Self>| {
            let own = own.clone();
            Self {
                scene,
                loader: services.depot.view(
                    source.tiles(),
                    format(source, look.ratio),
                    services,
                    move || {
                        if let Some(own) = own.upgrade() {
                            own.follow();
                        }
                    },
                ),
                look: Cell::new(look),
                style: RefCell::new(source.style().cloned()),
                restyled: Cell::new(false),
                lists: RefCell::default(),
                changed: Rc::new(ChangeNotifier::new()),
                unpainted: Cell::new(true),
                words: Words::new(),
                over: Over::default(),
                coming: Cell::new(false),
                comes_in: Box::new(comes_in),
            }
        })
    }

    /// Whether these are the tiles for `source` on a display of `ratio`.
    pub(crate) fn serves(&self, source: &MapSource, ratio: f64) -> bool {
        self.loader.source().has_the_tiles_of(source.tiles())
            && *self.loader.format() == format(source, ratio)
    }

    /// Other colours or widths for the same shapes. A [`Self::look`] follows.
    pub(crate) fn restyle(&self, style: Option<&MapStyle>) {
        if self.style.borrow().as_ref() != style {
            let old = self.style.replace(style.cloned());
            self.restyled.set(true);
            // What the words are written in is given as they are painted.
            let is_as_before =
                matches!((&old, style), (Some(old), Some(new)) if old.writes_as(new));
            self.words.restyle(is_as_before);
        }
    }

    /// The view has another size or another display. It is called as the view is built, so nobody
    /// is told: what is built is painted, where the list is another.
    pub(crate) fn look(&self, look: Look) {
        let old = self.look.replace(look);
        // The widths of lines are in pixels.
        if old.ratio != look.ratio && self.style.borrow().is_some() {
            self.restyled.set(true);
        }
        let _ = self.list();
        let _ = self.follow_with_shapes();
        self.follow_with_words();
    }

    /// The camera, a tile or the time went on.
    pub(crate) fn follow(&self) {
        if self.list() {
            self.changed.notify_listeners();
        }
        if self.follow_with_shapes() {
            self.over.changed.notify_listeners();
        }
        self.follow_with_words();
    }

    /// Whether the shapes of the application need another picture for the place the map is at.
    fn follow_with_shapes(&self) -> bool {
        /// How far past the view a stroke may begin, in points.
        const REACHES: f64 = 64.0;
        let look = self.look.get();
        let camera = self.camera(self.scene.place());
        let source = self.loader.source();
        let base = Base::of(camera, source);
        let view = look.rules.view;
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
        let across = corners.map(|(x, y)| {
            let at = Offset::new(x * view.width, y * view.height);
            camera.to_world(at, view).x
        });
        let past = REACHES / camera.zoom().side();
        let west = across.into_iter().fold(f64::INFINITY, f64::min) - past;
        let east = across.into_iter().fold(f64::NEG_INFINITY, f64::max) + past;
        let side = tiles_a_side(base.level) * source.side();
        (self.over).follow(base.corner(), side, [west, east], look.ratio)
    }

    /// Whether the style writes anything.
    pub(crate) fn has_words(&self) -> bool {
        (self.style.borrow().as_ref())
            .is_some_and(|style| style.drawn().any(|(layer, _)| layer.is_words()))
    }

    fn follow_with_words(&self) {
        let words = self.has_words() && self.words.follow(self.moment());
        let next = if self.coming.get() || words {
            Next::Look
        } else {
            Next::Rest
        };
        (self.comes_in)(next);
    }

    fn moment(&self) -> Moment {
        let look = self.look.get();
        Moment {
            camera: self.camera(self.scene.place()),
            view: look.rules.view,
            beside: self.beside(),
            ratio: look.ratio,
            tiles: self.loader.tiles().borrow().state(),
            now: self.loader.now(),
            is_still: look.is_still,
        }
    }

    fn camera(&self, place: Place) -> MapCamera {
        self.look.get().rules.camera(place)
    }

    /// Says which tiles are wanted, and lists what is shown. Whether that is another list.
    fn list(&self) -> bool {
        let look = self.look.get();
        let view = look.rules.view;
        let source = self.loader.source();
        let now = self.loader.now();
        let (camera, rest) = (
            self.camera(self.scene.place()),
            self.camera(self.scene.rests_at()),
        );
        let level = source.level_at(camera.zoom());
        let base = Some(Base::of(camera, source));
        let there = (self.style.borrow().as_ref()).map_or(0, |it| it.there_at(camera.zoom().get()));
        let is_as_before =
            |lists: &Lists| lists.base == base && lists.there == there && !self.restyled.get();
        let tile = camera.zoom().side() / tiles_a_side(level);
        let wider = Size::new(
            tile.mul_add(2.0, view.width),
            tile.mul_add(2.0, view.height),
        );

        let mut lists = self.lists.take();
        lists.next_spans.iter_mut().for_each(Vec::clear);
        let [at_rest, seen, above, around] = &mut lists.next_spans;
        if rest != camera {
            add_spans(rest, view, source.level_at(rest.zoom()), at_rest);
        }
        add_spans(camera, view, level, seen);
        // Held while it moves too: a zoom out and a flight go over levels that nobody has asked for yet, and
        // these are all there is to show of them.
        // Under what is seen through nothing stands in.
        let coarser =
            (!source.is_see_through()).then(|| source.levels_above(source.level_at(rest.zoom())));
        for coarser in coarser.into_iter().flatten() {
            add_spans(rest, view, coarser, above);
        }
        if !self.scene.is_moving() && !seen.is_empty() {
            add_spans(camera, wider, level, around);
        }
        if lists.settled_at == Some(self.loader.tiles().borrow().state())
            && is_as_before(&lists)
            && lists.next_spans == lists.spans
        {
            self.coming.set(false);
            // The same tiles, and all of them are here: most steps of a pan.
            self.lists.replace(lists);
            return false;
        }
        std::mem::swap(&mut lists.spans, &mut lists.next_spans);

        let [at_rest, seen, above, around] = &lists.spans;
        lists.wishes.clear();
        // First what is seen where it stops: the rest flies by.
        cells_of(at_rest, rest, view, &mut lists.around);
        lists.wishes.add(&lists.around);
        cells_of(seen, camera, view, &mut lists.cells);
        lists.wishes.add(&lists.cells);
        // What stands in for whatever comes next.
        for of_level in by_level(above) {
            cells_of(of_level, rest, view, &mut lists.around);
            lists.wishes.add(&lists.around);
        }
        let needed = lists.wishes.tiles.len();
        // And the neighbours, of which no more than there is room for beside those.
        cells_of(around, camera, wider, &mut lists.around);
        lists.wishes.add(&lists.around);
        lists
            .wishes
            .tiles
            .truncate((KEEPS / self.bytes_a_tile()).max(needed));
        self.loader.wish(lists.wishes.tiles.iter().copied());

        // An order that a pan leaves as it is, with what a tile reaches over drawn after it.
        lists
            .cells
            .sort_unstable_by_key(|cell| (cell.row, cell.column));
        let budget = self.budget(lists.cells.len());
        let coming = {
            let see_through = source.is_see_through();
            {
                let tiles = self.loader.tiles().borrow();
                compose(
                    &lists.cells,
                    see_through,
                    |cell| tiles.seen(cell.tile(), now),
                    &mut lists.next,
                );
            }
            let shown = || {
                lists
                    .next
                    .iter()
                    .map(|drawn_picture| drawn_picture.cell.tile())
            };
            // What is wished for stays: a tile sent away for it to come in would be asked for
            // again, and send another away, for as long as the map is looked at.
            let stays = shown().chain(lists.wishes.tiles.iter().copied());
            self.loader.look(stays, budget);
            let mut tiles = self.loader.tiles().borrow_mut();
            let coming = tiles.come_in(shown(), now);
            let has_all = !coming
                && (lists.wishes.tiles.iter()).all(|&tile| tiles.asks_at(tile, now).is_none());
            lists.settled_at = has_all.then(|| tiles.state());
            coming
        };
        let is_other = !is_as_before(&lists) || lists.next != lists.drawn_pictures;
        if is_other {
            self.unpainted.set(true);
            self.restyled.set(false);
            lists.base = base;
            lists.there = there;
            let Lists {
                drawn_pictures,
                next,
                ..
            } = &mut lists;
            std::mem::swap(drawn_pictures, next);
        }
        self.lists.replace(lists);
        self.coming.set(coming);
        is_other
    }

    /// How many bytes of pixels are kept by a view of `shown` tiles.
    fn budget(&self, shown: usize) -> usize {
        (self.bytes_a_tile() * shown * SHOWN_TIMES).min(KEEPS)
    }

    /// How many bytes a tile takes: a picture at most, and shapes as a rule.
    fn bytes_a_tile(&self) -> usize {
        match self.loader.format() {
            TileFormat::Pictures { dense } => {
                let pixels = usize::from(self.loader.source().pixels(*dense));
                pixels * pixels * 4
            }
            TileFormat::Shapes(_) => SHAPES_A_TILE.max(self.loader.tiles().borrow().usual()),
        }
    }

    fn matrix(&self) -> Matrix4 {
        self.laid().0
    }

    /// By how much the sheet lies beside its place, to be on the pixels of the display. What stands
    /// on the map moves by it too, or it would tremble over the streets as they are moved.
    pub(crate) fn beside(&self) -> Offset<f64> {
        self.laid().1
    }

    fn laid(&self) -> (Matrix4, Offset<f64>) {
        let look = self.look.get();
        let camera = self.camera(self.scene.place());
        let source = self.loader.source();
        let base = Base::of(camera, source);
        let tiles = tiles_a_side(base.level);
        let at = camera.to_view_as_is(base.corner(), look.rules.view);
        let scale = camera.zoom().side() / (tiles * source.side());
        // Tiles that are whole pixels wide and not turned lie on the pixels of the display, at rest
        // and in a pan, so that their words stay sharp. Others lie on them nowhere, and would only
        // jump.
        let wide = source.side() * scale * look.ratio;
        let on_pixels = camera.bearing() == 0.0 && (wide - wide.round()).abs() < 1e-6;
        let beside = if on_pixels {
            to_pixels(at, look.ratio) - at
        } else {
            Offset::ZERO
        };
        let at = at + beside;
        let matrix = Matrix4::translation(at.dx, at.dy, 0.0)
            * Matrix4::rotation_z(-camera.bearing().to_radians())
            * Matrix4::scaling(scale, scale, 1.0);
        (matrix, beside)
    }

    fn paint(&self, canvas: &mut Canvas) {
        self.unpainted.set(false);
        let lists = self.lists.borrow();
        let Some(base) = lists.base else { return };
        match &*self.style.borrow() {
            Some(style) => self.paint_shapes(canvas, base, &lists.drawn_pictures, style),
            None => self.paint_pictures(canvas, base, &lists.drawn_pictures),
        }
    }

    /// Paints the tiles of one level after those of the one it lies over: the ground of each, and
    /// then layer by layer over all of them.
    fn paint_shapes(
        &self,
        canvas: &mut Canvas,
        base: Base,
        drawn_pictures: &[DrawnPicture],
        style: &MapStyle,
    ) {
        let source = self.loader.source();
        let ratio = self.look.get().ratio;
        let zoom = self.camera(self.scene.place()).zoom().get();
        let tiles = self.loader.tiles().borrow();
        let ground = Paint::fill(style.ground()).with_anti_alias(false);
        for level in drawn_pictures.chunk_by(|a, b| a.cell.level == b.cell.level) {
            let deeper = i32::from(level[0].cell.level) - i32::from(base.level);
            // The size of a point of the tiles in points of the level that is shown.
            let unit = f64::from(-deeper).exp2();
            let shown = || {
                level.iter().filter_map(|drawn_picture| {
                    let Some(Content::Shapes(shapes)) = tiles.content(drawn_picture.cell.tile())
                    else {
                        return None;
                    };
                    Some((
                        corner_of(
                            drawn_picture.cell,
                            base,
                            source.side() * unit,
                            source.side(),
                        ),
                        shapes,
                    ))
                })
            };
            for (corner, _) in shown() {
                let side = source.side() * unit + REACH;
                canvas.draw_rect(Rect::from_ltwh(corner.dx, corner.dy, side, side), &ground);
            }
            // The zoom at which a tile of this level is as large as it is made for.
            let own_zoom = source.ahead() + f64::from(level[0].cell.level);
            for (layer, pick) in style
                .drawn()
                .filter(|(layer, _)| layer.is_at(zoom) && !layer.is_words())
            {
                let stroke = layer.stroke(line_width(layer.size(), own_zoom, ratio));
                let is_seen_through = !layer.color().is_opaque();
                let color = layer.color().with_alpha(u8::MAX);
                let mut is_open = false;
                for (corner, shapes) in shown() {
                    let shape = shapes.shape(pick);
                    if *shape == Shape::Nothing || layer.color().is_transparent() {
                        continue;
                    }
                    if is_seen_through && !is_open {
                        // Streets cross, and tiles meet: each place is coloured once.
                        canvas.save_layer_opacity(None, f64::from(layer.color().alpha_f32()));
                        is_open = true;
                    }
                    canvas.save();
                    canvas.translate(corner.dx, corner.dy);
                    canvas.scale(unit, unit);
                    match shape {
                        Shape::Nothing | Shape::Words(_) => {}
                        Shape::Areas(mesh) => canvas.draw_area_mesh(mesh, color),
                        Shape::Lines(mesh) => canvas.draw_line_mesh(mesh, stroke.clone(), color),
                    }
                    canvas.restore();
                }
                if is_open {
                    canvas.restore();
                }
            }
        }
    }

    fn paint_words(&self, ctx: &mut CustomPaintContext<'_>) {
        let style = self.style.borrow();
        let Some(style) = &*style else { return };
        let (lists, tiles) = (self.lists.borrow(), self.loader.tiles().borrow());
        let shown = lists.drawn_pictures.iter().filter_map(|drawn_picture| {
            match tiles.content(drawn_picture.cell.tile()) {
                Some(Content::Shapes(shapes)) => Some((drawn_picture.cell, shapes)),
                _ => None,
            }
        });
        let moment = self.moment();
        let again = self.words.paint(ctx, style, shown, moment);
        drop((lists, tiles));
        if again {
            (self.comes_in)(Next::LookAfterThis);
        }
    }

    fn paint_pictures(&self, canvas: &mut Canvas, base: Base, drawn_pictures: &[DrawnPicture]) {
        let source = self.loader.source();
        let reach = if source.is_see_through() { 0.0 } else { REACH };
        let tiles = self.loader.tiles().borrow();
        for drawn_picture in drawn_pictures {
            let Some(Content::Picture(image)) = tiles.content(drawn_picture.cell.tile()) else {
                continue;
            };
            let part = drawn_picture.part;
            // The size of a unit of the part, in points of the level that is shown and in pixels.
            let deeper = f64::from(drawn_picture.cell.level + part.deeper) - f64::from(base.level);
            let unit = source.side() * (-deeper).exp2();
            let parts = f64::from(part.deeper).exp2();
            let corner = corner_of(drawn_picture.cell, base, unit * parts, source.side());
            let across = |at: u32| f64::from(at).mul_add(unit, corner.dx);
            let down = |at: u32| f64::from(at).mul_add(unit, corner.dy);
            let to = Rect::from_ltrb(
                across(part.left),
                down(part.top),
                across(part.right) + reach,
                down(part.bottom) + reach,
            );
            let (wide, high) = (
                f64::from(image.width()) / parts,
                f64::from(image.height()) / parts,
            );
            let from = Rect::from_ltrb(
                f64::from(part.left) * wide,
                f64::from(part.top) * high,
                f64::from(part.right) * wide,
                f64::from(part.bottom) * high,
            );
            let paint = Paint::fill(Color::WHITE)
                .with_opacity(f64::from(drawn_picture.alpha))
                .with_anti_alias(false)
                .with_filter_quality(FilterQuality::Low);
            canvas.draw_image_region(image.clone(), from, to, Some(&paint));
        }
    }
}

/// Where the corner of `cell` lies, whose tiles are `own_side` wide, in points of the level of `base`,
/// whose tiles are `side`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a column is under 2^40: a view shows a few copies of 2^30"
)]
fn corner_of(cell: grid::Cell, base: Base, own_side: f64, side: f64) -> Offset<f64> {
    Offset::new(
        cell.column as f64 * own_side - base.column * side,
        f64::from(cell.row) * own_side - base.row * side,
    )
}

/// `width`, which goes by the zoom, by the scale at which a tile is drawn that has its own size at
/// `own_zoom`, on a display of `ratio`.
pub(crate) fn line_width(width: &ByZoom, own_zoom: f64, ratio: f64) -> LineWidth {
    let stops = (width.stops().iter())
        .map(|(zoom, width)| ((zoom - own_zoom).exp2() * ratio, width * ratio));
    WidthStops::try_new(stops).map_or(LineWidth::Physical(0.0), LineWidth::PhysicalByScale)
}

/// What the tiles of `source` are made into for a display of `ratio`.
fn format(source: &MapSource, ratio: f64) -> TileFormat {
    match source.style() {
        Some(style) => TileFormat::Shapes(std::sync::Arc::clone(style.picks())),
        None => TileFormat::Pictures {
            dense: source.tiles().is_dense_at(ratio),
        },
    }
}

/// The pixel of a display of `ratio` that `at` is nearest to.
pub(crate) fn to_pixels(at: Offset<f64>, ratio: f64) -> Offset<f64> {
    let near = |at: f64| (at * ratio).round() / ratio;
    Offset::new(near(at.dx), near(at.dy))
}

/// The matrix of a [`Sheet`], which follows its scene.
#[derive(Debug)]
pub(crate) struct SheetMatrix(pub(crate) Rc<Sheet>);

impl Listenable for SheetMatrix {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.0.scene.animation().listen(listener)
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.0.scene.animation().listen_with_recovery(relay)
    }
}

impl Animation<Matrix4> for SheetMatrix {
    fn value(&self) -> Matrix4 {
        self.0.matrix()
    }

    fn status(&self) -> AnimationStatus {
        self.0.scene.animation().status()
    }

    fn listen_status_with_recovery(&self, observer: StatusObserver) -> Subscription {
        self.0
            .scene
            .animation()
            .listen_status_with_recovery(observer)
    }

    fn is_animating(&self) -> bool {
        self.0.scene.is_moving()
    }
}

/// Where the words of a [`Sheet`] lie since they were painted, which follows its scene.
#[derive(Debug)]
pub(crate) struct WordsMatrix(pub(crate) Rc<Sheet>);

impl Listenable for WordsMatrix {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        // Painted anew they lie where the map is now, moved by nothing.
        let painted = self.0.words.changed.listen(Rc::clone(&listener));
        Subscription::joined(self.0.scene.animation().listen(listener), painted)
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        let painted = (self.0.words.changed).listen_with_recovery(Rc::clone(&relay));
        let moved = self.0.scene.animation().listen_with_recovery(relay);
        Subscription::joined(moved, painted)
    }
}

impl Animation<Matrix4> for WordsMatrix {
    fn value(&self) -> Matrix4 {
        let at = self.0.words.moved(&self.0.moment());
        Matrix4::translation(at.dx, at.dy, 0.0)
    }

    fn status(&self) -> AnimationStatus {
        self.0.scene.animation().status()
    }

    fn listen_status_with_recovery(&self, observer: StatusObserver) -> Subscription {
        (self.0.scene.animation()).listen_status_with_recovery(observer)
    }

    fn is_animating(&self) -> bool {
        self.0.scene.is_moving()
    }
}

/// Paints the words over a [`Sheet`].
#[derive(Debug)]
pub(crate) struct WordsPainter {
    pub(crate) sheet: Rc<Sheet>,
}

impl CustomPainter for WordsPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        self.sheet.paint_words(ctx);
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        let old: &dyn Any = old;
        (old.downcast_ref::<Self>()).is_none_or(|old| {
            !Rc::ptr_eq(&old.sheet, &self.sheet) || self.sheet.words.is_asked_for()
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.sheet.words.changed) as Rc<dyn Listenable>)
    }

    fn semantics_regions(&self, _size: Size<f64>) -> Vec<SemanticsRegion> {
        self.sheet.words.regions()
    }
}

/// Paints the list of a [`Sheet`].
#[derive(Debug)]
pub(crate) struct SheetPainter {
    pub(crate) sheet: Rc<Sheet>,
}

impl CustomPainter for SheetPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        self.sheet.paint(ctx.canvas());
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        let old: &dyn Any = old;
        old.downcast_ref::<Self>()
            .is_none_or(|old| !Rc::ptr_eq(&old.sheet, &self.sheet) || self.sheet.unpainted.get())
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.sheet.changed) as Rc<dyn Listenable>)
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::testing::heap::HeapCounts;
    use flui_scheduler::{OwnerFrame, SchedulerBuilder};
    use flui_sdk::painting::paint::Image;

    use std::time::Duration;

    use super::*;
    use crate::camera::{Zoom, ZoomRange};
    use crate::geo::GeoPoint;
    use crate::source::Attribution;

    fn look(view: Size<f64>) -> Look {
        Look {
            rules: MapRules {
                zooms: ZoomRange {
                    least: Zoom::new(0.0),
                    greatest: Zoom::new(19.0),
                },
                view,
            },
            ratio: 1.0,
            is_still: true,
        }
    }

    fn source() -> TileSource {
        TileSource::try_new(
            "https://tiles.example/{z}/{x}/{y}.png",
            Attribution::new("Example"),
        )
        .expect("the address of tiles")
    }

    fn sheet(scene: SceneController<Place>, look: Look) -> (Rc<Sheet>, OwnerFrame) {
        sheet_of(source(), scene, look)
    }

    fn sheet_of(
        source: TileSource,
        scene: SceneController<Place>,
        look: Look,
    ) -> (Rc<Sheet>, OwnerFrame) {
        let scheduler = SchedulerBuilder::new().build();
        let owner = OwnerFrame::try_new(&scheduler).expect("a fresh owner");
        let services = Services::without_http(owner.async_driver());
        (
            Sheet::new(scene, &source.into(), look, &services, |_| {}),
            owner,
        )
    }

    /// A list made while the view is built, of which nobody is told, is painted; the same list
    /// is not painted twice.
    ///
    /// Red-check: a painter that asks who it paints for alone leaves a tile half come in.
    ///
    /// ```diff
    /// src/sheet.rs
    /// -            .is_none_or(|old| !Rc::ptr_eq(&old.sheet, &self.sheet) || self.sheet.unpainted.get())
    /// +            .is_none_or(|old| !Rc::ptr_eq(&old.sheet, &self.sheet))
    /// ```
    #[test]
    fn a_list_made_by_a_build_is_painted() {
        let place = MapCamera::at(
            GeoPoint::try_new(0.0, 0.0).expect("a place"),
            Zoom::new(2.0),
        );
        let look = look(Size::new(512.0, 512.0));
        let (sheet, _owner) = sheet(SceneController::new(Place::At(place)), look);
        let painter = || SheetPainter {
            sheet: Rc::clone(&sheet),
        };
        sheet.look(look);
        sheet.paint(&mut Canvas::new());
        assert!(!painter().should_repaint(&painter()));
        let now = sheet.loader.now();
        let tile = sheet.lists.borrow().wishes.tiles[0];
        let picture = Image::from_rgba8(1, 1, vec![255; 4]);
        (sheet.loader.tiles().borrow_mut()).keep(tile, picture, now, now);
        sheet.look(look);
        assert!(painter().should_repaint(&painter()));
    }

    /// A view so large that its own tiles fill the memory still holds those that stand in for them, and one
    /// of a source that is seen through asks for none.
    ///
    /// Red-check: only what is seen is needed.
    ///
    /// ```diff
    /// src/sheet.rs
    /// -            .truncate((KEEPS / self.bytes_a_tile()).max(needed));
    /// +            .truncate((KEEPS / self.bytes_a_tile()).max(needed - 4));
    /// ```
    #[test]
    fn a_large_view_holds_what_stands_in() {
        let place = MapCamera::at(
            GeoPoint::try_new(0.0, 0.0).expect("a place"),
            Zoom::new(6.0),
        );
        // More tiles than there is room for.
        let large = look(Size::new(5120.0, 4096.0));
        let levels = |sheet: &Sheet| {
            let lists = sheet.lists.borrow();
            let levels = lists.wishes.tiles.iter().map(|tile| tile.level);
            levels.collect::<std::collections::BTreeSet<_>>()
        };
        for (source, expected) in [
            (source(), vec![0, 2, 4, 6]),
            (source().see_through(), vec![6]),
        ] {
            let (sheet, _owner) = sheet_of(source, SceneController::new(Place::At(place)), large);
            sheet.look(large);
            assert_eq!(levels(&sheet), expected.into_iter().collect());
        }
    }

    /// A window that goes to a display with other pixels keeps the tiles, unless their address
    /// gives others there.
    ///
    /// Red-check: every tile is one of a density.
    ///
    /// ```diff
    /// src/source.rs
    /// -        ratio > 1.0 || !(self.address.iter()).any(|piece| matches!(piece, Piece::Density))
    /// +        ratio > 1.0
    /// ```
    #[test]
    fn another_display_keeps_the_tiles_of_one_address() {
        let place = MapCamera::at(
            GeoPoint::try_new(0.0, 0.0).expect("a place"),
            Zoom::new(2.0),
        );
        let (sheet, _owner) = sheet(
            SceneController::new(Place::At(place)),
            look(Size::new(512.0, 512.0)),
        );
        let source = |address| TileSource::try_new(address, Attribution::new("Example"));
        let plain = source("https://tiles.example/{z}/{x}/{y}.png").expect("an address");
        let plain = plain.into();
        assert!(sheet.serves(&plain, 1.0) && sheet.serves(&plain, 2.0));
        let dense = source("https://tiles.example/{z}/{x}/{y}{r}.png").expect("an address");
        assert!(!dense.is_dense_at(1.0) && dense.is_dense_at(1.25));
    }

    /// Most steps of a pan show the tiles that the one before showed.
    ///
    /// Red-check: each step sorts and looks up all of them.
    ///
    /// ```diff
    /// src/sheet.rs
    /// -            && lists.next_spans == lists.spans
    /// +            && lists.next_spans[0].len() > lists.spans[0].len()
    /// ```
    ///
    /// Red-check: a tile that comes in stands still between two rows.
    ///
    /// ```diff
    /// src/sheet.rs
    /// -            let has_all = !coming
    /// +            let has_all = true
    /// ```
    #[test]
    fn a_step_over_the_same_tiles_lists_nothing() {
        let at = |longitude| {
            let place = GeoPoint::try_new(38.7, longitude).expect("a place");
            Place::At(MapCamera::at(place, Zoom::new(5.0)))
        };
        let scene = SceneController::new(at(-9.1));
        let (sheet, _owner) = sheet(scene.clone(), look(Size::new(512.0, 512.0)));
        let step = |longitude| {
            // Emptied by hand, and filled by whoever makes a list.
            sheet.lists.borrow_mut().wishes.clear();
            scene.set_place(at(longitude));
            sheet.follow();
            sheet.lists.borrow().wishes.tiles.clone()
        };
        let picture = Image::from_rgba8(1, 1, vec![255; 4]);
        let wished = step(-9.0);
        let now = sheet.loader.now();
        assert!(!step(-8.9).is_empty(), "nothing is here");
        for &tile in &wished {
            (sheet.loader.tiles().borrow_mut()).keep(tile, picture.clone(), now, now);
        }
        assert_eq!(step(-8.8), wished, "all of it came");
        assert_eq!(step(-8.7), []);
        let late = now + Duration::from_secs(1);
        (sheet.loader.tiles().borrow_mut()).keep(wished[0], picture, now, late);
        assert_eq!(step(-8.8), wished, "one is there anew, and comes in");
        assert_eq!(step(-8.7), wished, "frame by frame");
        assert_ne!(step(9.0).first(), None, "others are seen");
    }

    /// A window over a whole 4K display, all of it with tiles that are here.
    ///
    /// Red-check: a list made anew is asked of the heap at each step.
    ///
    /// ```diff
    /// src/sheet.rs
    ///          let [at_rest, seen, above, around] = &lists.spans;
    /// -        lists.wishes.clear();
    /// +        lists.wishes = Wishes::default();
    /// ```
    #[test]
    fn a_pan_over_what_is_here_asks_nothing_of_the_heap() {
        const VIEW: Size<f64> = Size::new(3840.0, 2160.0);
        const STEPS: u32 = 600;
        let at = |step: u32| {
            Place::At(MapCamera::at(
                GeoPoint::try_new(38.7, -9.1 + f64::from(step) * 1e-4).expect("a place"),
                Zoom::new(13.0),
            ))
        };
        let scene = SceneController::new(at(0));
        let (sheet, _owner) = sheet(scene.clone(), look(VIEW));
        let pan = || {
            for step in 0..STEPS {
                scene.set_place(at(step));
                sheet.follow();
            }
        };
        let picture = Image::from_rgba8(1, 1, vec![255; 4]);
        for step in 0..STEPS {
            scene.set_place(at(step));
            sheet.follow();
            let now = sheet.loader.now();
            let wishes = sheet.lists.borrow().wishes.tiles.clone();
            for tile in wishes {
                (sheet.loader.tiles().borrow_mut()).keep(tile, picture.clone(), now, now);
            }
        }
        pan();
        assert!(sheet.lists.borrow().drawn_pictures.len() >= 15 * 9);
        let (asked, ()) = HeapCounts::during(pan);
        assert_eq!((asked.allocations, asked.reallocations), (0, 0));
    }
}
