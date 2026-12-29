//! What of the last frame had no room: the children past the edge of a box that is meant to hold
//! them, and the texts with no room and nothing to say so.
//!
//! Read from the committed layout and from what the last paint drew
//! ([`PipelineOwner::presented_nodes`]), with every motion track at rest, so what a frame leaves
//! out is not judged: a subtree the paint skips, a hidden follower, a group drawn at no opacity,
//! and a box of which neither the box nor a child of it has a visible part (a collapsed panel
//! under a clip, a row scrolled out of its list). What a box cuts itself is judged: a `Flex` whose
//! last button is clipped away lost it all the same. A text squeezed to no size is judged where it
//! paints past its box in a parent that shows; one that is clipped, or whose parent has no size
//! either, is how a screen closes a panel.
//!
//! The measure is the layout's own: a child's laid-out rect beside its parent's size, in the
//! parent's coordinates. A paint transform, a shadow and a glyph's overhang take no part in it.

use flui_foundation::geometry::{EdgeInsets, Rect, Size};
use flui_foundation::{CreationSite, RenderId, SlotSet};
use flui_layer::TrackTime;
use rustc_hash::FxHashMap;

use crate::pipeline::{PipelineOwner, PresentedNode};
use crate::storage::RenderNode;
use crate::traits::{ContentFit, UnfitPart, UnfitText};

/// How far past an edge, in logical pixels, content may stand and still count as inside.
///
/// Sums of laid-out sizes are off by the rounding of `f32` text widths; a fifth of the smallest
/// device pixel a platform draws (at a ratio of 4) is far above that, and nobody sees it.
const INSIDE: f64 = 0.05;

/// What [`PipelineOwner::audit_content_fit`] read.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct ContentFitReading {
    /// What had no room, in paint order.
    pub misfits: Vec<Misfit>,
    /// How many boxes the last paint drew changed since and await their layout: what they show
    /// next is not judged.
    pub awaiting_layout: usize,
}

/// One box whose content had no room.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Misfit {
    /// The box's type name, without its module path.
    pub kind: &'static str,
    /// Where the application made the box, when the build keeps it.
    pub made_at: CreationSite,
    /// The size the box was laid out at.
    pub size: Size,
    /// The render object whose semantics node names the misfit: for children, the first one past
    /// an edge or below it, for a text the box itself; either way the nearest one above when that
    /// has none. `None` while semantics is off.
    pub element: Option<RenderId>,
    /// What had no room.
    pub content: MisfitContent,
}

/// What of a box had no room.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a reader says each case in words, so a new one has to stop its build"
)]
pub enum MisfitContent {
    /// Children stand past its edges.
    #[non_exhaustive]
    Children {
        /// How far past each edge the furthest child stands, in logical pixels; 0 where none does.
        past: EdgeInsets,
        /// How many children stand past an edge.
        count: usize,
        /// The slot of the first of them.
        first: usize,
    },
    /// A text has no room and nothing says so.
    Text(UnfitText),
}

impl PipelineOwner {
    /// What of the last frame had no room for its content, in paint order (module docs); `None`
    /// where no painted frame stands: the window has shown none yet, or all of it awaits its layout.
    ///
    /// Reads the committed layout and the last paint; changes nothing.
    ///
    /// # Panics
    ///
    /// When a render object does as it is asked how it paints or how its content fits.
    #[must_use]
    pub fn audit_content_fit(&self) -> Option<ContentFitReading> {
        let shown = self.presented_nodes(TrackTime::REST);
        if shown.is_empty() {
            return None;
        }
        let mut reading = ContentFitReading::default();
        let shown_of: FxHashMap<RenderId, &PresentedNode> = shown
            .iter()
            .map(|presented| (presented.id, presented))
            .collect();
        let mut with_nodes: Option<SlotSet<RenderId>> = None;
        for presented in &shown {
            let Some(node) = self.render_tree().get(presented.id) else {
                continue;
            };
            if presented.opacity <= 0.0 {
                continue;
            }
            reading.awaiting_layout += node
                .children()
                .iter()
                .enumerate()
                .filter_map(|(slot, &child)| Some((slot, self.render_tree().get(child)?)))
                .filter(|&(slot, child)| {
                    child.needs_layout()
                        && child.was_placed_by(presented.id, node.layout_generation())
                        && self.last_paint_drew_slot(presented.id, slot)
                })
                .count();
            let Some((size, fit)) = fit_of(node).filter(|_| presented.opacity > 0.0) else {
                continue;
            };
            let is_seen = |text: &PresentedNode, rest| {
                text.visible.is_some()
                    || (rest == UnfitPart::PaintedPast
                        && text.rect.is_empty()
                        && text
                            .parent
                            .and_then(|parent| shown_of.get(&parent))
                            .is_some_and(|parent| parent.visible.is_some()))
            };
            let children = || {
                node.children()
                    .iter()
                    .filter_map(|child| shown_of.get(child).copied())
            };
            let (content, named) = match fit {
                ContentFit::Unjudged => continue,
                ContentFit::AwaitsLayout => {
                    reading.awaiting_layout += 1;
                    continue;
                }
                ContentFit::Text(text) if !is_seen(presented, text.rest) => continue,
                ContentFit::Text(text) => (MisfitContent::Text(text), presented.id),
                ContentFit::HoldsChildren => {
                    let Some((content, first)) = self.children_past(size, children()) else {
                        continue;
                    };
                    if presented.visible.is_none() && children().all(|c| c.visible.is_none()) {
                        continue;
                    }
                    (content, first)
                }
            };
            let with_nodes = with_nodes.get_or_insert_with(|| self.nodes_with_semantics());
            reading.misfits.push(Misfit {
                kind: presented.name,
                made_at: node.creation_site(),
                size,
                element: self
                    .first_element_under(named, with_nodes)
                    .or_else(|| self.element_of(named, with_nodes)),
                content,
            });
        }
        Some(reading)
    }

    /// Which of `children`, in slot order and laid out in a box of `size`, stand past its edges, and
    /// the first of them.
    fn children_past<'a>(
        &self,
        size: Size,
        children: impl Iterator<Item = &'a PresentedNode>,
    ) -> Option<(MisfitContent, RenderId)> {
        let mut past = EdgeInsets::default();
        let mut count = 0;
        let mut first: Option<(usize, RenderId)> = None;
        for child in children {
            let Some(rect) = self.render_tree().get(child.id).and_then(laid_out_rect) else {
                continue;
            };
            let over = EdgeInsets {
                top: -rect.top(),
                right: rect.right() - size.width,
                bottom: rect.bottom() - size.height,
                left: -rect.left(),
            };
            if [over.top, over.right, over.bottom, over.left]
                .iter()
                .all(|&over| over <= INSIDE)
            {
                continue;
            }
            past = EdgeInsets {
                top: past.top.max(over.top),
                right: past.right.max(over.right),
                bottom: past.bottom.max(over.bottom),
                left: past.left.max(over.left),
            };
            count += 1;
            first = first.or(Some((child.slot, child.id)));
        }
        let inside_is_none = |over: &f64| if *over <= INSIDE { 0.0 } else { *over };
        first.map(|(slot, id)| {
            let content = MisfitContent::Children {
                past: past.map(inside_is_none),
                count,
                first: slot,
            };
            (content, id)
        })
    }

    /// `id`, or the first render object below it in tree order, that contributes a semantics node.
    fn first_element_under(
        &self,
        id: RenderId,
        with_nodes: &SlotSet<RenderId>,
    ) -> Option<RenderId> {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if with_nodes.contains(id) {
                return Some(id);
            }
            if let Some(node) = self.render_tree().get(id) {
                pending.extend(node.children().iter().rev());
            }
        }
        None
    }
}

/// What the box `node` answers of its content at the size it took; `None` for a sliver and for a
/// box whose size stands in for one its layout could not give.
fn fit_of(node: &RenderNode) -> Option<(Size, ContentFit)> {
    let entry = node.as_box().filter(|_| !node.geometry_degraded())?;
    let size = entry.state().geometry()?;
    Some((size, entry.render_object().content_fit(size)))
}

/// Where `node`'s parent laid it out, in the parent's coordinates; `None` for one that takes no
/// room or stands nowhere finite.
fn laid_out_rect(node: &RenderNode) -> Option<Rect> {
    let size = node
        .laid_out_size()
        .filter(|size| size.width > 0.0 && size.height > 0.0)?;
    let offset = node.offset();
    let rect = Rect::from_ltwh(offset.dx, offset.dy, size.width, size.height);
    [rect.left(), rect.top(), rect.right(), rect.bottom()]
        .iter()
        .all(|edge| edge.is_finite())
        .then_some(rect)
}
