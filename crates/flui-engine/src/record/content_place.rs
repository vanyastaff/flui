//! Draws the composites of layers, filters, path shadows and 3D scenes among the draws of the segments around
//! them (ADR-0429 §4).
//!
//! Such an item reads nothing of the attachment it is composited into, so what it makes, its content, can
//! be drawn before the pass that everything around it shares. What stands on both sides of it is one
//! segment then, with the quads of the content between.

use std::ops::Range;

use smallvec::SmallVec;

use super::{
    batches::SegmentPool,
    command_ir::{
        BackdropOp, DrawItem, DrawSegment, FilterOp, Onto, PathShadowOp, PendingOpacityLayer,
        PictureId, PicturePart, PlacedQuads, SealedSegment, SharedTarget, ShownContent, ShownQuads,
        ShownShadow,
    },
    filter_sheet::OpenSheet,
    layer_share::pixels_of,
    shadow_sheet::{self, SheetTile},
    spatial::SpatialOp,
    stage_geometry::ShadowTile,
};

/// Puts the layers, filters, path shadows and 3D scenes of `items` in the range `held` before the segment that draws their quads, and
/// answers where the range ends then. `tail` is the segment drawn after `items`, and `on` the
/// attachment. The contents are numbered from `next`.
///
/// The textures of the contents one segment draws are held until it does. They are as many texels as the
/// attachment has pixels at the most, or those of one content; of shadows the tiles are counted, whose
/// sheet may leave as many empty ([`lay_out`](super::sheet_layout::lay_out)). A target that several layers
/// draw in comes beside them where a later segment shows it again: those that waited for a layer when that
/// segment began, which `layer_share` bounds. So does a picture shown in parts until its last part, which
/// `FramePainter::most_held_texels` bounds.
/// The pictures of the 3D scenes prepared ahead of the walk are held beside them all.
pub(crate) fn place_contents(
    items: &mut Vec<DrawItem>,
    held: Range<usize>,
    tail: Option<&mut SealedSegment>,
    on: Onto,
    pool: &mut SegmentPool,
    next: &mut u32,
) -> usize {
    // Two segments side by side are one as well: a layer spliced into its parent ends in one.
    let mut follows_a_segment = false;
    let has_work = items[held.clone()].iter().any(|item| {
        let is_segment = matches!(item, DrawItem::Segment(_));
        let joins = std::mem::replace(&mut follows_a_segment, is_segment) && is_segment;
        joins
            || matches!(
                item,
                DrawItem::OpacityLayer(_)
                    | DrawItem::Filter(_)
                    | DrawItem::PathShadow(_)
                    | DrawItem::Spatial(_)
            )
    });
    let joins_the_tail = follows_a_segment && tail.is_some();
    if !(has_work || joins_the_tail) {
        return held.end;
    }
    let after = items.split_off(held.end);
    let mut part = std::mem::take(&mut pool.moved);
    part.extend(items.drain(held.start..));
    pool.shadow_tiles.clear();
    let mut order = Order {
        items,
        first: held.start,
        open: None,
        waiting: SmallVec::new(),
        texels: 0.0,
        targets: SmallVec::new(),
        sharers: SmallVec::new(),
        pictures: SmallVec::new(),
        on,
        pool,
        next,
        sheet: None,
        filters: None,
    };
    for (at, item) in (held.start..).zip(part.drain(..)) {
        match item {
            DrawItem::Segment(segment) => order.segment(segment),
            DrawItem::OpacityLayer(layer) => order.layer(at, layer),
            DrawItem::Filter(filter) => order.filter(filter),
            DrawItem::PicturePart(part) => order.picture_part(&part),
            DrawItem::PathShadow(shadow) => order.shadow(shadow),
            DrawItem::Backdrop(pane) => order.pane(pane),
            DrawItem::Spatial(op) => order.spatial(op),
        }
    }
    order.end(tail);
    pool.moved = part;
    let end = items.len();
    items.extend(after);
    end
}

/// [`place_contents`] with nothing joined: each content is drawn where it stands, in passes of its own, and shown by
/// a segment that holds its quads alone. The filters of a layer stay passes.
#[cfg(all(test, feature = "testing"))]
pub(crate) fn place_apart(
    items: &mut Vec<DrawItem>,
    held: Range<usize>,
    on: Onto,
    pool: &mut SegmentPool,
    next: &mut u32,
) -> usize {
    let after = items.split_off(held.end);
    let mut pictures = Vec::new();
    for mut item in items.split_off(held.start) {
        if let DrawItem::PicturePart(part) = &item {
            let of = pictures.iter().find(|(of, _)| *of == part.of);
            if let (Some(&(_, content)), Some(quads)) = (of, part.placed_quads(on)) {
                items.extend(shown_alone(content, quads, pool));
            }
            continue;
        }
        let quads = match &item {
            DrawItem::OpacityLayer(layer) => layer.placed_quads(on),
            DrawItem::Filter(filter) => filter.placed_quads(on),
            DrawItem::PathShadow(shadow) => shadow.placed_quads(on),
            DrawItem::Spatial(op) => op.placed_quads(on),
            DrawItem::Segment(_) | DrawItem::Backdrop(_) | DrawItem::PicturePart(_) => None,
        };
        let Some(quads) = quads else {
            items.push(item);
            continue;
        };
        let content = ShownContent(*next);
        *next += 1;
        match &mut item {
            DrawItem::OpacityLayer(layer) => layer.shown_as.push(content),
            DrawItem::Filter(filter) => {
                filter.shown_as = Some(content);
                pictures.extend(filter.picture.map(|picture| (picture, content)));
            }
            DrawItem::PathShadow(shadow) => {
                shadow.shown_as = Some(ShownShadow {
                    content,
                    sheet: content,
                    output: quads.first().map(|quad| quad.output),
                });
            }
            DrawItem::Spatial(op) => op.shown_as = Some(content),
            DrawItem::Segment(_) | DrawItem::Backdrop(_) | DrawItem::PicturePart(_) => {}
        }
        items.push(item);
        items.extend(shown_alone(content, quads, pool));
    }
    let end = items.len();
    items.extend(after);
    end
}

/// A segment that shows `quads` of `content` alone; `None` where there are none.
#[cfg(all(test, feature = "testing"))]
fn shown_alone(
    content: ShownContent,
    quads: PlacedQuads,
    pool: &mut SegmentPool,
) -> Option<DrawItem> {
    if quads.is_empty() {
        return None;
    }
    let mut segment = pool.successor(crate::record::budget::RecordingBudget::default_frame());
    let is_shown = segment.show_contents(&[ShownQuads { content, quads }], false);
    assert!(is_shown, "an empty segment has room for one content");
    Some(DrawItem::Segment(segment.seal_boxed()))
}

/// How many samples the draws of a segment ask of its pass. All of a pass has as many, and none of one
/// at four samples is told apart by depth (ADR-0454 §3), so what asks for one stays out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Samples {
    /// It holds the quads of contents alone.
    Any,
    One,
    Four,
}

impl Samples {
    fn of(segment: &mut SealedSegment) -> Self {
        if segment.draws_tessellated_edges() {
            Self::Four
        } else {
            Self::One
        }
    }

    /// What a pass of both opens at, where one may draw them.
    fn with(self, other: Self) -> Option<Self> {
        match (self, other) {
            (Self::Any, one) | (one, Self::Any) => Some(one),
            (one, two) => (one == two).then_some(one),
        }
    }
}

/// The target of a layer that shares it, which the quads of later ones show as well, or a picture that shows in
/// parts.
struct LayerTarget {
    content: ShownContent,
    texels: f64,
    /// Whether [`Order::texels`] has them.
    is_counted: bool,
}

struct Order<'a> {
    items: &'a mut Vec<DrawItem>,
    /// Where the range begins in `items`.
    first: usize,
    /// Where the last item is a segment that takes the draws that follow, how its pass opens.
    open: Option<Samples>,
    /// The contents whose quads the next segment draws first: a pane of glass stands before them.
    waiting: SmallVec<[ShownQuads; 1]>,
    /// How many texels the contents hold whose quads the open segment, or the next, draws.
    texels: f64,
    /// The targets several layers draw in.
    targets: SmallVec<[LayerTarget; 1]>,
    /// Where each layer that shares a target stood among the items, in their order, and which of the
    /// targets it is.
    sharers: SmallVec<[(usize, usize); 1]>,
    /// The pictures that later parts may show, and which of the targets each is.
    pictures: SmallVec<[(PictureId, usize); 1]>,
    on: Onto,
    pool: &'a mut SegmentPool,
    next: &'a mut u32,
    /// The content of the first path shadow among what the open segment, or the next, draws.
    sheet: Option<ShownContent>,
    /// The filters among them whose passes the next may share.
    filters: Option<OpenSheet>,
}

impl Order<'_> {
    fn segment(&mut self, mut segment: SealedSegment) {
        let samples = Samples::of(&mut segment);
        if !self.waiting.is_empty() {
            if segment.show_contents(&self.waiting, true) {
                self.waiting.clear();
            } else {
                self.settle();
                self.hold_none();
            }
        } else if let Some(both) = self.open.and_then(|open| open.with(samples))
            && let Some(DrawItem::Segment(open)) = self.items.last_mut()
            && open.append(&segment)
        {
            self.pool.recycle_draw_items([DrawItem::Segment(segment)]);
            self.open = Some(both);
            return;
        } else {
            self.hold_none();
        }
        self.items.push(DrawItem::Segment(segment));
        self.open = Some(samples);
    }

    /// Adds the layer that stood at `at`.
    fn layer(&mut self, at: usize, mut layer: PendingOpacityLayer) {
        if let Some(SharedTarget::Of(earlier)) = layer.shared {
            self.sharer(at, earlier, layer);
            return;
        }
        let held = pixels_of(layer.target()).cut_to(self.on.pixels);
        let Some(quads) = layer.placed_quads(Onto {
            pixels: held,
            ..self.on
        }) else {
            self.apart(DrawItem::OpacityLayer(layer));
            return;
        };
        let content = self.number();
        layer.shown_as.push(content);
        let is_shared = layer.shared.is_some();
        let is_counted = !quads.is_empty();
        self.content(DrawItem::OpacityLayer(layer), content, quads, held.area());
        if is_shared {
            self.sharers.push((at, self.targets.len()));
            self.targets.push(LayerTarget {
                content,
                texels: held.area(),
                is_counted,
            });
        }
    }

    /// Shows the layer that stood at `at` where it stands, from the target that holds its content: that of the
    /// one at `earlier`, or the target that one draws in.
    fn sharer(&mut self, at: usize, earlier: usize, layer: PendingOpacityLayer) {
        let target = self
            .sharers
            .binary_search_by_key(&earlier, |sharer| sharer.0)
            .map(|found| self.sharers[found].1)
            .expect("BUG: a target stands before the layers that draw in it");
        self.sharers.push((at, target));
        let quads = layer
            .placed_quads(self.on)
            .expect("BUG: a segment draws the quad of a layer that shares its target");
        self.pool
            .recycle_draw_items([DrawItem::OpacityLayer(layer)]);
        self.show_again(target, quads);
    }

    /// Shows a part of a picture that an earlier filter draws. One whose filter is refused has none, and the
    /// frame fails with it.
    fn picture_part(&mut self, part: &PicturePart) {
        let held = self.pictures.iter().find(|(of, _)| *of == part.of);
        let Some(&(_, target)) = held else {
            return;
        };
        match part.placed_quads(self.on) {
            Some(quads) => self.show_again(target, quads),
            // Replay reports the clip.
            None => self.apart(DrawItem::PicturePart(part.clone())),
        }
    }

    /// Shows `quads` of the content of `target`, which stands before.
    fn show_again(&mut self, target: usize, quads: PlacedQuads) {
        if quads.is_empty() {
            return;
        }
        let content = self.targets[target].content;
        let quads = ShownQuads { content, quads };
        let follows_a_pane = self.follows_a_pane();
        if !self.is_shown_by_the_open(&quads, 0.0) {
            self.wait(quads, follows_a_pane);
        }
        let target = &mut self.targets[target];
        if !std::mem::replace(&mut target.is_counted, true) {
            self.texels += target.texels;
        }
    }

    /// The filters whose pictures are held together share their passes: the
    /// first of them stands before all that show one.
    fn filter(&mut self, mut filter: Box<FilterOp>) {
        let Some(mut quads) = filter.placed_quads(self.on) else {
            self.apart(DrawItem::Filter(filter));
            return;
        };
        // A filter the quad applies would be asked of each part.
        if filter.picture.is_none() {
            filter.color_in_its_quad(&mut quads);
        }
        let content = self.number();
        filter.shown_as = Some(content);
        let area = |(width, height): (u32, u32)| f64::from(width) * f64::from(height);
        let texels = area(filter.makes().size());
        let held = filter.picture.map(|picture| {
            let target = LayerTarget {
                content,
                texels,
                is_counted: !quads.is_empty(),
            };
            (picture, target)
        });
        self.filtered(filter, content, quads, texels);
        if let Some((picture, target)) = held {
            self.pictures.push((picture, self.targets.len()));
            self.targets.push(target);
        }
    }

    /// Adds `filter`, which makes `content`, to the sheet of those before it or to one it begins.
    fn filtered(
        &mut self,
        mut filter: Box<FilterOp>,
        content: ShownContent,
        quads: PlacedQuads,
        texels: f64,
    ) {
        if quads.is_empty() || !filter.takes_a_sheet() {
            self.content(DrawItem::Filter(filter), content, quads, texels);
            return;
        }
        self.make_room(texels);
        let attachment = self.on.pixels.size();
        let joins = (self.filters.as_mut())
            .is_some_and(|open| open.join(&mut filter, self.items, attachment));
        let begun = (!joins).then(|| OpenSheet::begin(&mut filter, content));
        if begun.is_some() {
            self.filters = None;
        }
        let at = self.content(DrawItem::Filter(filter), content, quads, texels);
        if begun.is_some() {
            self.filters = begun;
        }
        if let Some(open) = &mut self.filters {
            open.placed(at, &self.items[at]);
        }
    }

    /// The shadows whose textures are held together share their passes: the first of them stands before
    /// all that show one.
    fn shadow(&mut self, mut shadow: PathShadowOp) {
        let Some(quads) = shadow.placed_quads(self.on) else {
            self.apart(DrawItem::PathShadow(shadow));
            return;
        };
        let output = quads.first().map(|quad| quad.output);
        let tile = output.and_then(|output| {
            ShadowTile::plan(
                shadow.device_bounds,
                shadow.blur,
                shadow.offset,
                output,
                u32::MAX,
            )
        });
        // One that looks as another of the sheet does shows its tile.
        let new = tile.filter(|tile| {
            let cast_by = |placed: &SheetTile| match &self.items[placed.item as usize] {
                DrawItem::PathShadow(op) => op,
                _ => panic!("BUG: a tile is of a path shadow"),
            };
            shadow_sheet::twin(&self.pool.shadow_tiles, (&shadow, tile), cast_by).is_none()
        });
        let texels = new.map_or(0.0, |tile| {
            f64::from(tile.extent.0) * f64::from(tile.extent.1)
        });
        self.make_room(texels);
        let content = self.number();
        let sheet = *self.sheet.get_or_insert(content);
        shadow.shown_as = Some(ShownShadow {
            content,
            sheet,
            output,
        });
        let at = self.content(DrawItem::PathShadow(shadow), content, quads, texels);
        if let Some(tile) = new {
            let placed = SheetTile::new(tile, at as u32);
            self.pool.shadow_tiles.push(placed);
        }
    }

    /// A 3D scene, or a group of cards, is drawn in passes of its own, and its picture is shown like a layer.
    /// One on whole pixels that shows none of them is not drawn, and what its surfaces failed to record goes unreported.
    fn spatial(&mut self, mut op: SpatialOp) {
        let Some(quads) = op.placed_quads(self.on) else {
            self.apart(DrawItem::Spatial(op));
            return;
        };
        if quads.is_empty() {
            self.pool.recycle_draw_items([DrawItem::Spatial(op)]);
            return;
        }
        let content = self.number();
        op.shown_as = Some(content);
        let (width, height) = op.viewport_px;
        let texels = f64::from(width) * f64::from(height);
        self.content(DrawItem::Spatial(op), content, quads, texels);
    }

    fn number(&mut self) -> ShownContent {
        let content = ShownContent(*self.next);
        *self.next += 1;
        content
    }

    /// Ends the segment that takes what follows where its contents and `texels` more are too many to
    /// hold.
    fn make_room(&mut self, texels: f64) {
        // What takes no texels is a tile that is held already.
        if texels > 0.0 && self.texels > 0.0 && self.texels + texels > self.on.pixels.area() {
            self.settle();
            self.open = None;
            self.hold_none();
        }
    }

    /// Nothing drawn so far is shown by what follows, but for what the layers of an earlier target show.
    fn hold_none(&mut self) {
        self.count_afresh(0.0);
        self.sheet = None;
        self.filters = None;
        self.pool.shadow_tiles.clear();
    }

    /// The next segment draws contents of so many `texels` so far.
    fn count_afresh(&mut self, texels: f64) {
        self.texels = texels;
        for target in &mut self.targets {
            target.is_counted = false;
        }
    }

    /// Adds `item`, which makes `content` of so many `texels`, before the segment that draws `quads`, and
    /// answers its place.
    fn content(
        &mut self,
        item: DrawItem,
        content: ShownContent,
        quads: PlacedQuads,
        texels: f64,
    ) -> usize {
        if quads.is_empty() {
            return self.unseen(item);
        }
        self.make_room(texels);
        let quads = ShownQuads { content, quads };
        let follows_a_pane = self.follows_a_pane();
        let is_shown = self.is_shown_by_the_open(&quads, texels);
        self.items.push(item);
        let at = self.items.len() - 1;
        if is_shown {
            self.items.swap(at - 1, at);
            return at - 1;
        }
        self.wait(quads, follows_a_pane);
        at
    }

    /// Whether the open segment draws `quads`, of a content of so many `texels`: there may be none, or no room in
    /// its table of clips. The next one draws them then.
    fn is_shown_by_the_open(&mut self, quads: &ShownQuads, texels: f64) -> bool {
        self.texels += texels;
        if self.open.is_some()
            && let Some(DrawItem::Segment(open)) = self.items[self.first..].last_mut()
        {
            if open.show_contents(std::slice::from_ref(quads), false) {
                return true;
            }
            self.open = None;
            // A sheet that goes on holds all its tiles until its last content is shown.
            if self.sheet.is_none() && self.filters.is_none() {
                self.count_afresh(texels);
            }
        }
        false
    }

    fn follows_a_pane(&self) -> bool {
        matches!(self.items[self.first..].last(), Some(DrawItem::Backdrop(_)))
    }

    /// Leaves `quads` to the next segment, which is a new one unless they follow a pane of glass: those wait for
    /// the segment that draws the pane.
    fn wait(&mut self, quads: ShownQuads, follows_a_pane: bool) {
        self.waiting.push(quads);
        if self.waiting.len() == 1 && !follows_a_pane {
            self.settle();
            self.open = Some(Samples::Any);
        }
    }

    /// Adds an item that shows nothing, but whose failure replay is to report, and answers its place.
    fn unseen(&mut self, item: DrawItem) -> usize {
        self.items.push(item);
        let at = self.items.len() - 1;
        if self.open.is_some() && at > self.first {
            self.items.swap(at - 1, at);
            return at - 1;
        }
        at
    }

    /// A pane takes the backdrop of the segment before it. The contents that wait go past one that reads
    /// what others captured and covers none of them.
    fn pane(&mut self, pane: BackdropOp) {
        let covers = |waiting: &ShownQuads| {
            let written = pane.written().map(pixels_of);
            (waiting.quads.iter())
                .any(|quad| written.is_some_and(|pane| pane.meets(pixels_of(quad.output))))
        };
        let shown = self.on.pixels.rect();
        let captures = |item: &DrawItem| {
            matches!(item, DrawItem::Backdrop(earlier)
                if pane.is_in_the_group_of(earlier) && shown.is_some_and(|shown| earlier.captures_in(shown)))
        };
        let is_led = pane.group.is_some() && self.items[self.first..].iter().rev().any(captures);
        if !is_led || self.waiting.iter().any(covers) {
            self.settle();
        }
        if self.waiting.is_empty() {
            self.hold_none();
        }
        self.items.push(DrawItem::Backdrop(pane));
        self.open = None;
    }

    /// Adds an item that draws in passes of its own.
    fn apart(&mut self, item: DrawItem) {
        self.settle();
        self.items.push(item);
        self.open = None;
        self.hold_none();
    }

    fn end(mut self, tail: Option<&mut SealedSegment>) {
        let Some(tail) = tail else {
            self.settle();
            return;
        };
        if !self.waiting.is_empty() {
            if !tail.show_contents(&self.waiting, true) {
                self.settle();
            }
        } else if self
            .open
            .is_some_and(|open| open.with(Samples::of(tail)).is_some())
            && let Some(DrawItem::Segment(open)) = self.items.last_mut()
            && open.append(tail)
        {
            std::mem::swap(open, tail);
            self.pool.recycle_draw_items(self.items.pop());
        }
    }

    /// Has a segment of their own draw the quads that wait.
    fn settle(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting).into_iter();
        let mut next = waiting.next();
        while let Some(first) = next {
            let mut segment = self.empty_segment();
            let is_shown = segment.show_contents(&[first], false);
            assert!(
                is_shown,
                "BUG: an empty segment has room for the shapes that cut one content"
            );
            next = waiting.find(|one| !segment.show_contents(std::slice::from_ref(one), false));
            self.items.push(DrawItem::Segment(segment.seal_boxed()));
        }
    }

    fn empty_segment(&mut self) -> Box<DrawSegment> {
        let budget = crate::record::budget::RecordingBudget::default_frame();
        self.pool.successor(budget)
    }
}
