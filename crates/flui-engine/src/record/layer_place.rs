//! Draws the composite of a layer among the draws of the segments around it (ADR-0429 §4).
//!
//! A layer reads nothing of the attachment it is composited into, so its content can be drawn before the
//! pass that everything around it shares. What stands on both sides of it is one segment then, with
//! the quads of the layer between.

use std::ops::Range;

use super::{
    batches::{SegmentPool, reads_what_is_drawn},
    command_ir::{
        BackdropOp, DrawItem, DrawSegment, PendingOpacityLayer, SealedSegment, ShownLayer,
        ShownQuads,
    },
    ink::PixelBox,
    layer_share::pixels_of,
};

/// Puts the layers of `items` in the range `held` before the segment that draws their quads, and
/// answers where the range ends then. `tail` is the segment drawn after `items`, and `pixels` those the
/// attachment holds. The layers are numbered from `next`.
///
/// The textures of the layers one segment draws are held until it does. They are as many pixels as the
/// attachment at the most, or one layer's.
pub(crate) fn place_layers(
    items: &mut Vec<DrawItem>,
    held: Range<usize>,
    tail: Option<&mut SealedSegment>,
    pixels: PixelBox,
    pool: &mut SegmentPool,
    next: &mut u32,
) -> usize {
    let is_layer = |item: &DrawItem| matches!(item, DrawItem::OpacityLayer(_));
    if !items[held.clone()].iter().any(is_layer) {
        return held.end;
    }
    let after = items.split_off(held.end);
    let part = items.split_off(held.start);
    let mut order = Order {
        items,
        first: held.start,
        is_open: false,
        waiting: Vec::new(),
        texels: 0.0,
        attachment: pixels,
        pool,
        next,
    };
    for item in part {
        match item {
            DrawItem::Segment(segment) => order.segment(segment),
            DrawItem::OpacityLayer(layer) => order.layer(layer),
            DrawItem::Backdrop(pane) => order.pane(pane),
            other => order.apart(other),
        }
    }
    order.end(tail);
    let end = items.len();
    items.extend(after);
    end
}

struct Order<'a> {
    items: &'a mut Vec<DrawItem>,
    /// Where the range begins in `items`.
    first: usize,
    /// Whether the last item is a segment that takes the draws that follow.
    is_open: bool,
    /// The layers whose quads the next segment draws first: a pane of glass stands before them.
    waiting: Vec<ShownQuads>,
    /// How many pixels the layers hold whose quads the open segment, or the next, draws.
    texels: f64,
    attachment: PixelBox,
    pool: &'a mut SegmentPool,
    next: &'a mut u32,
}

impl Order<'_> {
    fn segment(&mut self, mut segment: SealedSegment) {
        if !self.waiting.is_empty() {
            if segment.show_layers(&self.waiting, true) {
                self.waiting.clear();
            } else {
                self.settle();
                self.texels = 0.0;
            }
        } else if self.is_open
            && let Some(DrawItem::Segment(open)) = self.items.last_mut()
            && open.append(&segment)
        {
            self.pool.recycle_draw_items([DrawItem::Segment(segment)]);
            return;
        } else {
            self.texels = 0.0;
        }
        self.items.push(DrawItem::Segment(segment));
        self.is_open = true;
    }

    fn layer(&mut self, mut layer: PendingOpacityLayer) {
        let held = pixels_of(layer.target()).cut_to(self.attachment);
        let Some(quads) = layer.placed_quads(held) else {
            self.apart(DrawItem::OpacityLayer(layer));
            return;
        };
        let texels = held.area();
        if self.texels > 0.0 && self.texels + texels > self.attachment.area() {
            self.settle();
            self.is_open = false;
            self.texels = 0.0;
        }
        self.texels += texels;
        let shown = ShownLayer(*self.next);
        *self.next += 1;
        layer.shown_as = Some(shown);
        let quads = ShownQuads {
            layer: shown,
            quads,
        };
        self.items.push(DrawItem::OpacityLayer(layer));
        let at = self.items.len() - 1;
        if self.is_open
            && let Some(DrawItem::Segment(open)) = self.items[self.first..at].last_mut()
        {
            if open.show_layers(std::slice::from_ref(&quads), false) {
                self.items.swap(at - 1, at);
                return;
            }
            self.is_open = false;
            self.texels = texels;
        }
        self.waiting.push(quads);
        let follows_a_pane = matches!(
            self.items[self.first..at].last(),
            Some(DrawItem::Backdrop(_))
        );
        if self.waiting.len() == 1 && !follows_a_pane {
            self.settle();
            self.is_open = true;
        }
    }

    /// A pane takes the backdrop of the segment before it. The layers that wait go past one that reads
    /// what others captured and covers none of them.
    fn pane(&mut self, pane: BackdropOp) {
        let covers = |waiting: &ShownQuads| {
            let written = pane.written().map(pixels_of);
            (waiting.quads.iter())
                .any(|quad| written.is_some_and(|pane| pane.meets(pixels_of(quad.output))))
        };
        if reads_what_is_drawn(&pane, &self.items[self.first..]) || self.waiting.iter().any(covers)
        {
            self.settle();
        }
        if self.waiting.is_empty() {
            self.texels = 0.0;
        }
        self.items.push(DrawItem::Backdrop(pane));
        self.is_open = false;
    }

    /// Adds an item that draws in passes of its own.
    fn apart(&mut self, item: DrawItem) {
        self.settle();
        self.items.push(item);
        self.is_open = false;
        self.texels = 0.0;
    }

    fn end(mut self, tail: Option<&mut SealedSegment>) {
        let Some(tail) = tail else {
            self.settle();
            return;
        };
        if !self.waiting.is_empty() {
            if !tail.show_layers(&self.waiting, true) {
                self.settle();
            }
        } else if self.is_open
            && let Some(DrawItem::Segment(open)) = self.items.last_mut()
            && open.append(tail)
        {
            std::mem::swap(open, tail);
            self.pool.recycle_draw_items(self.items.pop());
        }
    }

    /// Has a segment of their own draw the quads that wait.
    fn settle(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting).into_iter().peekable();
        while waiting.peek().is_some() {
            let mut segment = self.empty_segment();
            while let Some(one) =
                waiting.next_if(|one| segment.show_layers(std::slice::from_ref(one), false))
            {
                drop(one);
            }
            self.items.push(DrawItem::Segment(segment.seal_boxed()));
        }
    }

    fn empty_segment(&mut self) -> Box<DrawSegment> {
        let budget = crate::record::budget::RecordingBudget::default_frame();
        self.pool.successor(budget)
    }
}
