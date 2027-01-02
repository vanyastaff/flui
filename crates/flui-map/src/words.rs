//! The words of a map of shapes: which are shown, and where.
//!
//! The ground is drawn tile by tile, and words are not: a name may cross the edge of a tile, and which of
//! two has room is told by all that is seen. So they are placed over the whole view, the greatest first,
//! and lie in a picture of their own over the ground, in points of the view, upright. A pan moves that
//! picture. A zoom and a turn draw it anew with the same words, and now and then the words are placed
//! anew (ADR-0628).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use flui_sdk::foundation::{
    ChangeNotifier, TextDirection, TextScaleProfile, TextSize, TextSizeRequest,
};
use flui_sdk::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_sdk::painting::typography::{TextAlign, TextSpan, TextStyle};
use flui_sdk::painting::{
    Canvas, CustomPaintContext, SemanticsRegion, SemanticsRegionKey, ShapedParagraph,
    TextConstraints, TextPainter, TextSizing, TextSizingKind,
};
use flui_sdk::scheduler::Instant;
use flui_sdk::semantics::SemanticsConfiguration;

use crate::camera::MapCamera;
use crate::cut::{CutTile, SIDE, Shape};
use crate::geo::World;
use crate::grid::{Cell as TileCell, tiles_a_side};
use crate::names::Name;
use crate::room::Room;
use crate::sheet::to_pixels;
use crate::style::{MapLayer, MapStyle};

/// How far past the view words are placed, so that a pan shows some.
const PAST: f64 = 128.0;
/// How long the words stay where they are while the map goes on.
const EVERY: Duration = Duration::from_millis(200);
/// How long a word comes in or goes for.
const FADES: Duration = Duration::from_millis(150);
/// The most words that are shaped for one frame.
const SHAPED_A_FRAME: usize = 24;
/// How many shaped words are kept beside those shown.
const KEPT: usize = 2048;
/// The least size of words, in points.
const LEAST: f64 = 6.0;
/// The next name of a street stands this far from the last at least.
const APART: f64 = 320.0;
/// Two places of one name that are nearer are one, said by two tiles.
const ONE_PLACE: f64 = 48.0;
/// The most places for words, and points of streets, that are looked at for one view.
const CANDIDATES: usize = 8192;
const POINTS: usize = 1 << 17;
/// How often a street is halved to find places for its name, at most.
const HALVED: u32 = 6;
/// The most a street may turn under a word: at one corner, and in all, as cosines of 40 degrees and as
/// degrees.
const CORNER: f64 = 0.766;
const BENDS: f64 = 75.0;
/// A place's name is broken into lines about this many times its size long.
const LINE: f64 = 9.0;
/// The most a person's large text makes of the words: past that a view has room for a few alone.
const GROWS: f64 = 2.0;
/// The size of the words a source asks for, in points.
pub(crate) const CREDIT: f64 = 11.0;
/// How many names are said to who has the map read.
const SAID: usize = 64;

/// How a view stands as its words are looked at.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moment {
    pub(crate) camera: MapCamera,
    pub(crate) view: Size<f64>,
    /// By how much the ground lies beside its place ([`crate::sheet::Sheet::beside`]).
    pub(crate) beside: Offset<f64>,
    pub(crate) ratio: f64,
    /// The state of the tiles.
    pub(crate) tiles: u64,
    pub(crate) now: Instant,
    pub(crate) is_still: bool,
}

impl Moment {
    fn view_of(&self, place: World) -> Offset<f64> {
        self.camera.to_view_as_is(place, self.view) + self.beside
    }

    /// Whether the map is only moved from here to `other`.
    fn is_moved_to(&self, other: &Self) -> bool {
        self.camera.zoom() == other.camera.zoom()
            && self.camera.bearing() == other.camera.bearing()
            && self.view == other.view
            && self.ratio == other.ratio
    }

    /// By how much a pan from here to `other` moved what is shown.
    fn moved(&self, other: &Self) -> Offset<f64> {
        let centre = self.camera.world_centre();
        other.camera.to_view(centre, other.view) + other.beside - self.view_of(centre)
    }
}

/// The words of one view.
pub(crate) struct Words {
    state: RefCell<State>,
    /// Another picture of the words is wanted.
    pub(crate) changed: Rc<ChangeNotifier>,
    /// Since when the map waits for the next paint. One nobody asked for comes from a font, a language or a size of
    /// text that is another, and the words are shaped anew.
    asked: Cell<Option<Instant>>,
    /// How large the text of the interface is.
    sizing: RefCell<TextSizing>,
}

#[derive(Default)]
struct State {
    /// For when the picture is drawn.
    drawn: Option<Moment>,
    /// When the words were placed last.
    placed: Option<Moment>,
    /// They have to be placed anew.
    is_due: bool,
    /// The colours are others.
    is_recoloured: bool,
    /// Some were left to shape for the next frame.
    is_unfinished: bool,
    placed_words: Vec<PlacedWord>,
    shaped_words: ShapedWords,
    room: Room,
    /// How many times as large as the style says the words are.
    grown: f64,
    /// The points of streets in the view, and how far along each is.
    points: Vec<(Offset<f64>, f64)>,
}

/// What of a place or a street is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// Its name, upright.
    Name,
    /// Its name along it.
    Along,
    /// Its icon.
    Icon,
}

/// A word in the picture.
struct PlacedWord {
    /// The same as long as it is there.
    id: u64,
    layer: usize,
    part: Part,
    says: Arc<str>,
    /// What it stands over, in the copy of the world it is in.
    anchor: World,
    /// Where its paragraph lies from there, as the map was turned by `bearing`.
    at: Offset<f64>,
    /// The box of its letters from there.
    letters: Rect<f64>,
    text: Arc<ShapedParagraph>,
    halo: Option<Arc<ShapedParagraph>>,
    /// The way the map was turned as it was laid along a street; `None` for one that stands upright.
    bearing: Option<f64>,
    /// Since when it comes in, or goes.
    comes: Option<Instant>,
    goes: Option<Instant>,
}

impl PlacedWord {
    /// How much of it is seen.
    fn seen(&self, now: Instant) -> f32 {
        let share = |since: Instant| {
            (now.saturating_duration_since(since).as_secs_f32() / FADES.as_secs_f32()).min(1.0)
        };
        self.comes.map_or(1.0, share) * (1.0 - self.goes.map_or(0.0, share))
    }

    fn fades(&self, now: Instant) -> bool {
        (self.comes.or(self.goes)).is_some_and(|it| now.saturating_duration_since(it) < FADES)
    }
}

impl Words {
    pub(crate) fn new() -> Self {
        Self {
            state: RefCell::default(),
            changed: Rc::new(ChangeNotifier::new()),
            asked: Cell::new(None),
            sizing: RefCell::new(TextSizing::fixed()),
        }
    }

    /// The style is another: what was shaped and placed holds if it `writes_as_before`, in other colours.
    pub(crate) fn restyle(&self, writes_as_before: bool) {
        let mut state = self.state.borrow_mut();
        state.is_recoloured = true;
        if !writes_as_before {
            let drawn = state.drawn;
            let old = std::mem::replace(
                &mut *state,
                State {
                    drawn,
                    ..State::default()
                },
            );
            drop(state);
            drop(old);
        }
    }

    /// The map stands as `moment` says. Asks for another picture where one is needed, and answers whether
    /// the next frame has to look again.
    pub(crate) fn follow(&self, moment: Moment) -> bool {
        let mut state = self.state.borrow_mut();
        let has_to_wait = |placed: &Moment| {
            moment.now.saturating_duration_since(placed.now) < EVERY && !state.is_unfinished
        };
        let is_stale = state.is_unfinished
            || state.placed.is_none_or(|placed| {
                let moved = placed.moved(&moment);
                placed.tiles != moment.tiles
                    || !placed.is_moved_to(&moment)
                    || moved.dx.abs().max(moved.dy.abs()) > PAST / 2.0
            });
        let is_due = is_stale && !state.placed.is_some_and(|placed| has_to_wait(&placed));
        // Until it is painted as it stays: `paint` clears both.
        let fades = (state.placed_words.iter()).any(|it| it.comes.is_some() || it.goes.is_some());
        let is_other = is_due
            || fades
            || std::mem::take(&mut state.is_recoloured)
            || !state.drawn.is_some_and(|it| it.is_moved_to(&moment));
        if is_other {
            state.draw_at(moment);
            state.is_due |= is_due;
        }
        drop(state);
        // One that is not painted, as in a page that is not shown, asks for no more frames.
        let waits = (self.asked.get())
            .is_some_and(|since| moment.now.saturating_duration_since(since) >= EVERY);
        if is_other {
            self.asked.set(self.asked.get().or(Some(moment.now)));
            self.changed.notify_listeners();
        }
        !waits && (is_stale || fades)
    }

    /// What the picture says, for who has it read: what is in the view first, and of that the more important
    /// first, each at the place where it stands. A street that is written several times is said once, and a place
    /// whose icon alone had room is said too.
    pub(crate) fn regions(&self) -> Vec<SemanticsRegion> {
        let state = self.state.borrow();
        let Some(moment) = &state.drawn else {
            return Vec::new();
        };
        let mut things = Vec::new();
        let mut placed_words = (state.placed_words.iter())
            .filter(|placed_word| placed_word.goes.is_none() && !placed_word.says.is_empty())
            .peekable();
        while let Some(first) = placed_words.next() {
            let mut place = first.letters;
            // The name of an icon comes right after it.
            if first.part == Part::Icon
                && let Some(name) = placed_words.next_if(|next| next.is_name_of(first))
            {
                place = place.union(&name.letters);
            }
            let anchor = moment.view_of(first.anchor);
            let mut to_view = Matrix4::translation(anchor.dx, anchor.dy, 0.0);
            if let Some(bearing) = first.bearing {
                let turned = (bearing - moment.camera.bearing()).to_radians();
                to_view *= Matrix4::rotation_z(turned);
            }
            let view = Rect::from_origin_size(Point::ZERO, moment.view);
            let is_out = !to_view.transform_rect(&place).overlaps(&view);
            things.push((is_out, first, place, to_view));
        }
        // A pan of some points asks for no other list, so what is a little past the view is in it too.
        things.sort_by_key(|(is_out, ..)| *is_out);
        let mut streets = FxHashSet::default();
        (things.into_iter())
            .filter(|(_, first, ..)| first.part != Part::Along || streets.insert(&first.says))
            .take(SAID)
            .map(|(_, first, place, to_view)| {
                let mut config = SemanticsConfiguration::new();
                config.set_label(&*first.says);
                let key = SemanticsRegionKey(first.id);
                let mut region = SemanticsRegion::new(key, place, config);
                region.transform = to_view;
                region
            })
            .collect()
    }

    /// The words are as large as `sizing` makes the text of the interface, up to [`GROWS`].
    pub(crate) fn size_by(&self, sizing: TextSizing) {
        if *self.sizing.borrow() == sizing {
            return;
        }
        let old = self.sizing.replace(sizing);
        drop(old);
        // All are placed anew, and those that are there stay until they are.
        let mut state = self.state.borrow_mut();
        state.placed = None;
    }

    /// Whether a picture is asked for that is not painted yet.
    pub(crate) const fn is_asked_for(&self) -> bool {
        self.asked.get().is_some()
    }

    /// By how much the picture lies beside where it was drawn, with the map as `moment` says.
    pub(crate) fn moved(&self, moment: &Moment) -> Offset<f64> {
        let state = self.state.borrow();
        let moved = state.drawn.filter(|drawn| drawn.is_moved_to(moment));
        moved.map_or(Offset::ZERO, |drawn| {
            to_pixels(drawn.moved(moment), moment.ratio)
        })
    }

    /// Paints the words of `tiles`, placing them first where that is due. Whether the next frame has to
    /// look again.
    pub(crate) fn paint<'t>(
        &self,
        ctx: &mut CustomPaintContext<'_>,
        style: &MapStyle,
        tiles: impl Iterator<Item = (TileCell, &'t CutTile)>,
        now: Moment,
    ) -> bool {
        let mut state = self.state.borrow_mut();
        let state = &mut *state;
        if self.asked.take().is_none() {
            // They are placed in the next picture, for which the map is asked where it stands.
            state.shaped_words = ShapedWords::default();
            state.placed = None;
        }
        let moment = Moment {
            now: now.now,
            ..*state.drawn.get_or_insert(now)
        };
        let grown = grown(&self.sizing.borrow());
        // The system may have answered since.
        let is_as_large = std::mem::replace(&mut state.grown, grown) == grown;
        if std::mem::take(&mut state.is_due) || !is_as_large {
            state.place(ctx, style, tiles, moment);
        }
        let canvas = ctx.canvas();
        for placed_word in &state.placed_words {
            let seen = placed_word.seen(moment.now);
            if let Some((layer, _)) = style.drawn().nth(placed_word.layer)
                && seen > 0.0
            {
                placed_word.paint(canvas, layer, seen, &moment);
            }
        }
        state.placed_words.retain_mut(|placed_word| {
            let is_done = !placed_word.fades(moment.now);
            if is_done {
                placed_word.comes = None;
            }
            placed_word.goes.is_none() || !is_done
        });
        state.placed.is_none()
            || state.is_unfinished
            || (state.placed_words.iter()).any(|it| it.comes.is_some() || it.goes.is_some())
    }
}

impl PlacedWord {
    fn paint(&self, canvas: &mut Canvas, layer: &MapLayer, seen: f32, moment: &Moment) {
        let anchor = moment.view_of(self.anchor);
        let at = if let Some(bearing) = self.bearing {
            canvas.save();
            canvas.translate(anchor.dx, anchor.dy);
            canvas.rotate((bearing - moment.camera.bearing()).to_radians());
            self.at
        } else {
            to_pixels(anchor + self.at, moment.ratio)
        };
        if let (Some(halo), Some((color, _))) = (&self.halo, layer.halo_drawn()) {
            canvas.draw_paragraph(
                halo,
                at,
                color.with_opacity(f64::from(color.alpha_f32() * seen)),
            );
        }
        let ink = layer.color();
        canvas.draw_paragraph(
            &self.text,
            at,
            ink.with_opacity(f64::from(ink.alpha_f32() * seen)),
        );
        if self.bearing.is_some() {
            canvas.restore();
        }
    }
}

impl PlacedWord {
    /// Whether it is the name under `icon`.
    fn is_name_of(&self, icon: &Self) -> bool {
        self.part == Part::Name
            && self.layer == icon.layer
            && self.says == icon.says
            && self.anchor == icon.anchor
    }
}

/// A name that may be shown, and where.
struct Candidate<'t> {
    layer: usize,
    name: &'t Name,
    /// It is there already.
    is_shown: bool,
    /// The level of its tile.
    level: u8,
    /// How often its street was halved for this place.
    halved: u32,
    at: Place,
}

#[derive(Clone)]
enum Place {
    Over(Offset<f64>),
    /// `far` along the street that these of [`State::points`] are.
    Along {
        points: std::ops::Range<usize>,
        far: f64,
    },
}

/// What stands where it is placed.
struct Standing {
    /// The place it is of, or the middle of a word along a street.
    middle: Offset<f64>,
    at: Offset<f64>,
    /// The box of its letters from its middle.
    letters: Rect<f64>,
    text: Arc<ShapedParagraph>,
    halo: Option<Arc<ShapedParagraph>>,
    part: Part,
}

impl State {
    /// The next picture is for `moment`. A camera that went round the world is in another copy of it, and
    /// takes the words along.
    fn draw_at(&mut self, moment: Moment) {
        if let Some(drawn) = self.drawn {
            let round = (drawn.camera.world_centre().x - moment.camera.world_centre().x).round();
            if round != 0.0 {
                for placed_word in &mut self.placed_words {
                    placed_word.anchor.x -= round;
                }
            }
        }
        self.drawn = Some(moment);
    }

    fn place<'t>(
        &mut self,
        ctx: &mut CustomPaintContext<'_>,
        style: &MapStyle,
        tiles: impl Iterator<Item = (TileCell, &'t CutTile)>,
        moment: Moment,
    ) {
        let zoom = moment.camera.zoom().get();
        let mut candidates = self.candidates(style, tiles, &moment);
        candidates.sort_by(|a, b| {
            (b.layer.cmp(&a.layer))
                .then_with(|| b.name.rank.total_cmp(&a.name.rank))
                .then_with(|| b.is_shown.cmp(&a.is_shown))
                .then_with(|| a.halved.cmp(&b.halved))
                .then_with(|| a.name.says.cmp(&b.name.says))
        });
        self.room.clear(Rect::from_ltrb(
            -PAST,
            -PAST,
            moment.view.width + PAST,
            moment.view.height + PAST,
        ));
        self.shaped_words.passes += 1;
        self.placed = Some(moment);
        self.is_unfinished = false;
        let mut left = SHAPED_A_FRAME;
        let mut standing: Vec<(usize, &Name, Standing)> = Vec::new();
        // Where names stand: of streets by what they say, for the parts of one may be of two layers, and
        // of places by their layer too, with the level of the tile that says so.
        let mut streets: FxHashMap<&str, SmallVec<[Offset<f64>; 2]>> = FxHashMap::default();
        type Places = SmallVec<[(Offset<f64>, u8); 2]>;
        let mut places: FxHashMap<(usize, &str), Places> = FxHashMap::default();
        for candidate in &candidates {
            let Candidate {
                layer, name, level, ..
            } = *candidate;
            let along = matches!(candidate.at, Place::Along { .. });
            let is_there = match &candidate.at {
                Place::Along { points, far } => {
                    let middle = way(&self.points[points.clone()], *far);
                    (streets.get(&*name.says).into_iter().flatten())
                        .any(|other| (*other - middle).distance() < APART)
                }
                // In one level a place is in one tile, and two of one name are two.
                Place::Over(at) => {
                    self.room.is_taken(*at)
                        || (places.get(&(layer, &*name.says)).into_iter().flatten()).any(
                            |(other, of)| *of != level && (*other - *at).distance() < ONE_PLACE,
                        )
                }
            };
            if is_there {
                continue;
            }
            let Some((drawn, _)) = style.drawn_at(layer) else {
                continue;
            };
            let part = if along { Part::Along } else { Part::Name };
            let mut shape = |part, says: &Arc<str>| {
                (self.shaped_words).word(
                    ctx,
                    (layer, part),
                    drawn,
                    (zoom, self.grown),
                    says,
                    &mut left,
                )
            };
            let icon = (drawn.icon_drawn().filter(|_| !along))
                .and_then(|(icon, _)| icon.code_point_string());
            let icon = icon.map_or(Ok(None), |icon| shape(Part::Icon, &icon.into()));
            let (Ok(word), Ok(icon)) = (shape(part, &name.says), icon) else {
                self.is_unfinished = true;
                break;
            };
            let stands: SmallVec<[Standing; 2]> = match (&candidate.at, word, icon) {
                (Place::Over(at), word, Some(icon)) => icon.with_name(word, *at, &mut self.room),
                (Place::Over(at), Some(word), None) => {
                    let (takes, stands) = word.over(*at, None);
                    (self.room.take(&[takes]).then_some(stands))
                        .into_iter()
                        .collect()
                }
                (Place::Along { points, far }, Some(word), _) => {
                    let line = &self.points[points.clone()];
                    word.along(line, *far, &mut self.room).into_iter().collect()
                }
                _ => continue,
            };
            if let Some(first) = stands.first() {
                if along {
                    streets.entry(&name.says).or_default().push(first.middle);
                } else {
                    let there = places.entry((layer, &name.says)).or_default();
                    there.push((first.middle, level));
                }
            }
            standing.extend(stands.into_iter().map(|stands| (layer, name, stands)));
        }
        let has_some = self
            .placed_words
            .iter()
            .any(|placed_word| placed_word.goes.is_none());
        if self.is_unfinished && has_some {
            // Those there are stay until all of the next are known.
            return;
        }
        if !self.is_unfinished {
            self.shaped_words.tidy();
        }
        self.show(standing, &moment);
    }

    /// Shows `standing` in place of what was shown: what was there already stays, the others come in, and
    /// those that are not among them go.
    fn show(&mut self, standing: Vec<(usize, &Name, Standing)>, moment: &Moment) {
        let mut old = std::mem::take(&mut self.placed_words);
        old.retain(|placed_word| placed_word.goes.is_none() || placed_word.fades(moment.now));
        let begins = (!moment.is_still).then_some(moment.now);
        for (layer, name, stands) in standing {
            let away = |placed_word: &PlacedWord| {
                (moment.view_of(placed_word.anchor) - stands.middle).distance()
            };
            let was = (old.iter().enumerate())
                .filter(|(_, placed_word)| {
                    placed_word.goes.is_none()
                        && (placed_word.layer, placed_word.part) == (layer, stands.part)
                        && placed_word.says == name.says
                })
                .map(|(at, placed_word)| (at, away(placed_word)))
                .filter(|(_, away)| *away < ONE_PLACE)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let was = was.map(|(was, _)| old.swap_remove(was));
            let (id, comes) = was.map_or_else(|| (next_id(), begins), |was| (was.id, was.comes));
            let anchor = moment
                .camera
                .to_world(stands.middle - moment.beside, moment.view);
            self.placed_words.push(PlacedWord {
                id,
                layer,
                part: stands.part,
                says: Arc::clone(&name.says),
                anchor,
                at: stands.at,
                letters: stands.letters,
                text: stands.text,
                halo: stands.halo,
                bearing: (stands.part == Part::Along).then_some(moment.camera.bearing()),
                comes,
                goes: None,
            });
        }
        if moment.is_still {
            return;
        }
        for mut placed_word in old {
            if placed_word.goes.is_none() {
                placed_word.comes = None;
                placed_word.goes = Some(moment.now);
            }
            self.placed_words.push(placed_word);
        }
    }

    /// The names of `tiles` that the layers of `style` write, where they may stand in the view.
    fn candidates<'t>(
        &mut self,
        style: &MapStyle,
        tiles: impl Iterator<Item = (TileCell, &'t CutTile)>,
        moment: &Moment,
    ) -> Vec<Candidate<'t>> {
        let zoom = moment.camera.zoom().get();
        let layers: Vec<_> = (style.drawn().enumerate())
            .filter(|(_, (layer, _))| layer.is_words() && layer.is_at(zoom))
            .filter(|(_, (layer, _))| {
                is_large(layer, Part::Name, zoom) || is_large(layer, Part::Icon, zoom)
            })
            .map(|(at, (layer, pick))| {
                (
                    at,
                    pick,
                    layer.least_at(zoom),
                    size_of(layer, Part::Along, zoom, self.grown),
                )
            })
            .collect();
        let area = Rect::from_origin_size(Point::ZERO, moment.view).inflate(PAST, PAST);
        let mut shown_at: FxHashMap<(usize, &str), SmallVec<[Offset<f64>; 2]>> =
            FxHashMap::default();
        for placed_word in &self.placed_words {
            if placed_word.goes.is_none() {
                shown_at
                    .entry((placed_word.layer, &placed_word.says))
                    .or_default()
                    .push(moment.view_of(placed_word.anchor));
            }
        }
        self.points.clear();
        let mut candidates = Vec::new();
        let tiles: SmallVec<[_; 16]> = tiles.collect();
        for &(layer, pick, least, size) in layers.iter().rev() {
            for &(cell, tile) in &tiles {
                let to_view = TileToView::new(cell, moment);
                let Shape::Words(names) = tile.shape(pick) else {
                    continue;
                };
                let is_named = |name: &&Name| least.is_none_or(|least| name.rank >= least);
                for name in names.iter().filter(is_named) {
                    if candidates.len() >= CANDIDATES || self.points.len() >= POINTS {
                        return candidates;
                    }
                    let existing = shown_at
                        .get(&(layer, &*name.says))
                        .map_or(&[][..], SmallVec::as_slice);
                    if let [point] = *name.points {
                        let at = to_view.map(point);
                        if area.contains(Point::from(at)) {
                            let is_shown = existing
                                .iter()
                                .any(|&shown| (shown - at).distance() < ONE_PLACE);
                            candidates.push(Candidate {
                                layer,
                                level: cell.level,
                                name,
                                is_shown,
                                halved: 0,
                                at: Place::Over(at),
                            });
                        }
                    } else {
                        let from = (layer, cell.level);
                        Self::along(
                            &mut self.points,
                            from,
                            name,
                            size,
                            &to_view,
                            area,
                            existing,
                            &mut candidates,
                        );
                    }
                }
            }
        }
        candidates
    }

    /// Where the name of a street may stand: in its middle, in the middle of each half, and so on, and
    /// where it stands already. Those are places on the street, so they are the same ones on the next
    /// level and after a pan.
    #[expect(clippy::too_many_arguments, reason = "one step of `candidates`")]
    fn along<'t>(
        points_buf: &mut Vec<(Offset<f64>, f64)>,
        (layer, level): (usize, u8),
        name: &'t Name,
        size: f64,
        to_view: &TileToView,
        area: Rect<f64>,
        shown_positions: &[Offset<f64>],
        candidates: &mut Vec<Candidate<'t>>,
    ) {
        // A letter is a third of its height wide at least: a street much shorter has no room.
        let letters = name.says.chars().count() as f64;
        if f64::from(name.length) * to_view.across.distance() < letters * size / 3.0 {
            return;
        }
        let begins = points_buf.len();
        let corners = name.corners().map(|at| to_view.map(at));
        let [first, ..] = corners;
        let bounds = corners
            .iter()
            .fold(Rect::from_ltwh(first.dx, first.dy, 0.0, 0.0), |all, at| {
                all.union(&Rect::from_ltwh(at.dx, at.dy, 0.0, 0.0))
            });
        let is_seen = bounds.left() <= area.right()
            && bounds.right() >= area.left()
            && bounds.top() <= area.bottom()
            && bounds.bottom() >= area.top();
        if !is_seen {
            return;
        }
        let mut far = 0.0;
        let mut last = to_view.map(name.points[0]);
        for &point in &name.points {
            let at = to_view.map(point);
            far += (at - last).distance();
            points_buf.push((at, far));
            last = at;
        }
        let points = begins..points_buf.len();
        let line = &points_buf[points.clone()];
        let mut add = |far: f64, is_shown: bool, halved: u32| {
            candidates.push(Candidate {
                layer,
                level,
                name,
                is_shown,
                halved,
                at: Place::Along {
                    points: points.clone(),
                    far,
                },
            });
        };
        for &shown in shown_positions {
            let (near, away) = nearest(line, shown);
            if away < size {
                add(near, true, 0);
            }
        }
        for halved in 1..=HALVED {
            let parts = f64::from(1_u32 << halved);
            if halved > 1 && far / parts * 2.0 < APART {
                break;
            }
            for part in (1..1_u32 << halved).step_by(2) {
                let far = far * f64::from(part) / parts;
                if area.contains(Point::from(way(line, far))) {
                    add(far, false, halved);
                }
            }
        }
    }
}

/// A number no word had before, in any map: a reader's cursor stands on a word by its number, and a map that gets
/// another style or source goes on in the same place of the interface.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// How many times as large as it was written `sizing` makes text, for the words of a map, all in one measure.
fn grown(sizing: &TextSizing) -> f64 {
    let grown = match sizing.kind() {
        TextSizingKind::Linear(grown) => grown,
        TextSizingKind::Exact => {
            // A system that answers each size by itself has answered this one where a text of it was laid out, as the
            // words of the source are.
            let asked = TextSize::try_new(CREDIT).map(|size| TextSizeRequest {
                size,
                profile: TextScaleProfile::Body,
            });
            (asked.ok().and_then(|asked| sizing.resolve(asked).ok()))
                .map_or(1.0, |answer| answer.value() / CREDIT)
        }
        _ => 1.0,
    };
    grown.min(GROWS)
}

/// How large `part` of what `layer` writes is at `zoom`: in half points, so that a zoom shapes it now and
/// then. It is `grown` as the text of the person is.
fn size_of(layer: &MapLayer, part: Part, zoom: f64, grown: f64) -> f64 {
    let size = match part {
        Part::Name | Part::Along => Some(layer.size()),
        Part::Icon => layer.icon_drawn().map(|(_, size)| size),
    };
    (size.map_or(0.0, |size| size.at(zoom)) * grown * 2.0).round() / 2.0
}

/// Whether `part` is there at all.
fn is_large(layer: &MapLayer, part: Part, zoom: f64) -> bool {
    // Large text brings no more words.
    size_of(layer, part, zoom, 1.0) >= LEAST
}

/// Where the points of a tile are in a view.
struct TileToView {
    corner: Offset<f64>,
    across: Offset<f64>,
    down: Offset<f64>,
}

impl TileToView {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a column is under 2^40: a view shows a few copies of 2^30"
    )]
    fn new(cell: TileCell, moment: &Moment) -> Self {
        let tiles = tiles_a_side(cell.level);
        let at = |x: f64, y: f64| {
            moment.view_of(World {
                x: (cell.column as f64 + x) / tiles,
                y: (f64::from(cell.row) + y) / tiles,
            })
        };
        let corner = at(0.0, 0.0);
        let side = f64::from(SIDE);
        Self {
            corner,
            across: (at(1.0, 0.0) - corner) / side,
            down: (at(0.0, 1.0) - corner) / side,
        }
    }

    fn map(&self, [x, y]: [f32; 2]) -> Offset<f64> {
        self.corner + self.across * f64::from(x) + self.down * f64::from(y)
    }
}

/// The place `far` along `line`.
fn way(line: &[(Offset<f64>, f64)], far: f64) -> Offset<f64> {
    let next = (line.partition_point(|(_, at)| *at < far)).clamp(1, line.len() - 1);
    let ((from, begins), (to, ends)) = (line[next - 1], line[next]);
    if ends > begins {
        from.lerp(to, ((far - begins) / (ends - begins)).clamp(0.0, 1.0))
    } else {
        from
    }
}

/// How far along `line` the place nearest to `at` is, and how far away from it.
fn nearest(line: &[(Offset<f64>, f64)], at: Offset<f64>) -> (f64, f64) {
    let mut best = (0.0, f64::INFINITY);
    for pair in line.windows(2) {
        let ((from, begins), (to, ends)) = (pair[0], pair[1]);
        let on = to - from;
        let length = on.dot(on);
        let share = if length > 0.0 {
            ((at - from).dot(on) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let away = (from + on * share - at).distance();
        if away < best.1 {
            best = (share.mul_add(ends - begins, begins), away);
        }
    }
    best
}

/// Words as they were shaped, by the layer, the size and the part they are.
#[derive(Default)]
struct ShapedWords {
    words: FxHashMap<(usize, u64, Part), FxHashMap<Arc<str>, CachedWord>>,
    count: usize,
    passes: u64,
}

/// A word has to be shaped, and none is left for this frame.
struct NotYet;

struct CachedWord {
    /// `None` for words without a letter to show.
    word: Option<Word>,
    /// The last time the words were placed with it.
    used: u64,
}

/// The clone is the same word.
#[derive(Clone)]
struct Word {
    part: Part,
    text: Arc<ShapedParagraph>,
    /// How far it reaches, and what it is under the upright word.
    halo: Option<(f64, Arc<ShapedParagraph>)>,
    /// Where the letters stand in it.
    letters: Rect<f64>,
    size: f64,
}

impl ShapedWords {
    /// The word `says`, `None` where there is no letter to show.
    fn word(
        &mut self,
        ctx: &mut CustomPaintContext<'_>,
        (at, part): (usize, Part),
        layer: &MapLayer,
        (zoom, grown): (f64, f64),
        says: &Arc<str>,
        left: &mut usize,
    ) -> Result<Option<Word>, NotYet> {
        if says.is_empty() || !is_large(layer, part, zoom) {
            return Ok(None);
        }
        let size = size_of(layer, part, zoom, grown);
        let words = self.words.entry((at, size.to_bits(), part)).or_default();
        if !words.contains_key(says) {
            *left = left.checked_sub(1).ok_or(NotYet)?;
            self.count += 1;
            let word = Word::shape(ctx, layer, (size, grown), part, says);
            words.insert(Arc::clone(says), CachedWord { word, used: 0 });
        }
        let cached_word = words.get_mut(says).ok_or(NotYet)?;
        cached_word.used = self.passes;
        Ok(cached_word.word.clone())
    }

    /// Lets go of those the last pass did not look at, once there are many.
    fn tidy(&mut self) {
        if self.count <= KEPT {
            return;
        }
        let last = self.passes;
        self.words.retain(|_, words| {
            words.retain(|_, cached_word| cached_word.used == last);
            !words.is_empty()
        });
        self.count = self.words.values().map(FxHashMap::len).sum();
    }
}

impl Word {
    fn shape(
        ctx: &mut CustomPaintContext<'_>,
        layer: &MapLayer,
        (size, grown): (f64, f64),
        part: Part,
        says: &str,
    ) -> Option<Self> {
        let style = match layer.icon_drawn() {
            Some((icon, _)) if part == Part::Icon => TextStyle::new()
                .with_font_family_or_inherit(icon.font_family.clone())
                .with_font_family_fallback(icon.font_family_fallback.clone())
                .with_height(1.0),
            _ => layer.text_style().clone(),
        };
        let spacing = style.letter_spacing().map(|spacing| spacing * grown);
        let style = (style.with_font_size(size).with_fill(None)).with_letter_spacing(spacing);
        let mut painter = TextPainter::new()
            .with_text(TextSpan::styled(says, style))
            .with_text_align(TextAlign::Center)
            .with_text_direction(TextDirection::Ltr)
            // The size has the setting of the person in it.
            .with_text_sizing(Some(TextSizing::fixed()));
        let wide = if part == Part::Name {
            size * LINE
        } else {
            f64::INFINITY
        };
        let mut text = ctx.text().ok()?;
        let laid = text
            .measurement()
            .layout(&mut painter, TextConstraints::of_width(0.0, wide));
        if let Err(why) = laid {
            tracing::debug!(%why, says, "a word of a map has no shape");
            return None;
        }
        let text = painter.shaped();
        let letters = text.letters()?;
        let all = (part == Part::Icon).then(|| Rect::from_origin_size(Point::ZERO, text.size()));
        // A face that does not say how high a capital is has its letters about the middle.
        let letters = all.or(letters.rect()).unwrap_or_else(|| {
            let high = text.size().height;
            Rect::from_ltrb(letters.left, high * 0.2, letters.right, high * 0.8)
        });
        let halo =
            (layer.halo_drawn()).and_then(|(_, width)| Some((width, Arc::new(text.halo(width)?))));
        Some(Self {
            part,
            text,
            halo,
            letters,
            size,
        })
    }

    /// The word with its letters around `place`, or their top `below` it, and what it takes.
    fn over(&self, place: Offset<f64>, below: Option<f64>) -> (Rect<f64>, Standing) {
        let down = below.map_or(0.0, |below| below + self.letters.height() / 2.0);
        let at = Offset::new(0.0, down) - Offset::from(self.letters.center());
        let takes = self.letters.translate_offset(place + at);
        let stands = Standing {
            middle: place,
            at,
            letters: self.letters.translate_offset(at),
            text: Arc::clone(&self.text),
            halo: self.halo.as_ref().map(|(_, halo)| Arc::clone(halo)),
            part: self.part,
        };
        let (across, up) = match self.part {
            Part::Icon => (self.size / 8.0, self.size / 8.0),
            Part::Name | Part::Along => (self.size / 3.0, self.size / 4.0),
        };
        (takes.inflate(across, up), stands)
    }

    /// This icon over `place` where there is room, and `name` under it where there is room for that too.
    fn with_name(
        &self,
        name: Option<Self>,
        place: Offset<f64>,
        room: &mut Room,
    ) -> SmallVec<[Standing; 2]> {
        let mut stand = SmallVec::new();
        let (takes, stands) = self.over(place, None);
        if room.has(&[takes]) {
            stand.push(stands);
            // It is asked for before the icon takes its room, which is within the margin of the name.
            let below = self.letters.height() / 2.0 + self.size / 8.0;
            let name = name.map(|name| name.over(place, Some(below)));
            stand.extend(name.and_then(|(takes, stands)| room.take(&[takes]).then_some(stands)));
            room.fill(&[takes]);
        }
        stand
    }

    /// The word along `line` with its middle about `far` along it.
    fn along(&self, line: &[(Offset<f64>, f64)], far: f64, room: &mut Room) -> Option<Standing> {
        let wide = self.letters.width();
        let length = line.last()?.1;
        // A little line is left at both ends, for what a rounding takes.
        let spare = 1.0;
        let half = wide / 2.0 + spare;
        // A whole word aside it is clear of one that crosses the street there.
        [0.0, -1.0, 1.0, -2.0, 2.0].into_iter().find_map(|halves| {
            let aside = halves * half;
            let (from, to) = (far + aside - half, far + aside + half);
            if from < 0.0 || to > length {
                return None;
            }
            self.between(line, from, to, room)
        })
    }

    fn between(
        &self,
        line: &[(Offset<f64>, f64)],
        from: f64,
        to: f64,
        room: &mut Room,
    ) -> Option<Standing> {
        let middle = way(line, f64::midpoint(from, to));
        let mut under: SmallVec<[Point<f64>; 16]> = SmallVec::new();
        under.push(Point::from(way(line, from) - middle));
        let within = |at: f64| line.partition_point(|(_, far)| *far <= at);
        let inner =
            &line[within(from)..line.partition_point(|(_, far)| *far < to).max(within(from))];
        under.extend(inner.iter().map(|(at, _)| Point::from(*at - middle)));
        under.push(Point::from(way(line, to) - middle));
        if bends(&under) {
            return None;
        }
        if under[under.len() - 1].x < under[0].x {
            under.reverse();
        }
        // Squares along it: near enough to the letters at any slant.
        let high = self.size * 1.3;
        let steps = ((to - from) / high).ceil().max(1.0);
        let takes: SmallVec<[Rect<f64>; 16]> = (0..=steps as usize)
            .map(|step| {
                let at = way(line, from + (to - from) * step as f64 / steps);
                Rect::from_ltwh(at.dx - high / 2.0, at.dy - high / 2.0, high, high)
            })
            .collect();
        if !room.has(&takes) {
            return None;
        }
        let height = self.letters.center().y;
        let start = 1.0 - self.letters.left();
        let (text, at) = self.text.along(&under, start, height)?;
        room.fill(&takes);
        let halo = (self.halo.as_ref()).and_then(|(width, _)| text.halo(*width));
        Some(Standing {
            middle,
            at,
            letters: box_of(&under).inflate(high / 2.0, high / 2.0),
            text: Arc::new(text),
            halo: halo.map(Arc::new),
            part: Part::Along,
        })
    }
}

/// The box of the corners of `line`.
fn box_of(line: &[Point<f64>]) -> Rect<f64> {
    let first = line.first().copied().unwrap_or(Point::ZERO);
    let corner = |at: Point<f64>| Rect::from_points(at, at);
    (line.iter()).fold(corner(first), |all, &at| all.union(&corner(at)))
}

/// Whether `line` bends more than a word can be read along.
fn bends(line: &[Point<f64>]) -> bool {
    let mut all = 0.0;
    let mut last: Option<Offset<f64>> = None;
    for pair in line.windows(2) {
        let on = Offset::from(pair[1]) - Offset::from(pair[0]);
        let length = on.distance();
        if length < 1e-6 {
            continue;
        }
        let on = on / length;
        if let Some(last) = last {
            let straight = last.dot(on).clamp(-1.0, 1.0);
            all += straight.acos().to_degrees();
            if straight < CORNER || all > BENDS {
                return true;
            }
        }
        last = Some(on);
    }
    false
}
