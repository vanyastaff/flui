//! What the window shows of a text of a [`SelectionArea`](super::SelectionArea), and where
//! (ADR-0452 §6).
//!
//! Each answer is derived when it is asked for, from the paragraph of the text and from what is
//! around it in the render tree. A text in a widget among another's words is shown where every
//! paragraph around it shows the widget it is in, whether or not that paragraph is a text of the
//! area: a [`RichText`](crate::RichText) is none, and hides a widget like any other.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_objects::{RenderParagraph, SubtreeAnchor};
use flui_rendering::pipeline::PipelineOwner;

/// The laid-out paragraph of a registered text.
pub(super) struct LaidParagraph<'a> {
    id: RenderId,
    pub(super) paragraph: &'a RenderParagraph,
    /// From its coordinates to the render root's.
    pub(super) to_root: Matrix4,
    pub(super) size: Size,
}

impl<'a> LaidParagraph<'a> {
    /// The paragraph that publishes its id in `subtree` while it is mounted; `None` before its
    /// layout.
    pub(super) fn of(owner: &'a PipelineOwner, subtree: &SubtreeAnchor) -> Option<Self> {
        Self::at(owner, subtree.get()?)
    }

    fn at(owner: &'a PipelineOwner, id: RenderId) -> Option<Self> {
        let paragraph = paragraph_at(owner, id).filter(|own| own.painter().has_layout())?;
        Some(Self {
            id,
            paragraph,
            to_root: owner.transform_to(id, owner.root_id()?)?,
            size: owner.box_size(id)?,
        })
    }

    /// The box of the lines it shows, in the render root's space, whatever is around it.
    pub(super) fn lines(&self) -> Rect {
        let shown = self.paragraph.shown_bounds(self.size);
        self.to_root.transform_rect(&shown)
    }

    /// Where the text is shown in the render root's space, as far as the paragraphs around it show
    /// it; `None` where one of them clips all of it away.
    pub(super) fn shown_box(&self, owner: &'a PipelineOwner) -> Option<ShownBox> {
        let lines = self.lines();
        let mut rect = lines;
        let mut at = self.id;
        while let Some(around) = owner.render_tree().parent(at) {
            at = around;
            // Most of what is around a text is no paragraph, and is asked nothing more.
            if paragraph_at(owner, at).is_none() {
                continue;
            }
            let clip = Self::at(owner, at).and_then(|around| {
                let clip = around.paragraph.clip(around.size)?;
                Some(around.to_root.transform_rect(&clip))
            });
            if let Some(clip) = clip {
                rect = rect.intersect(&clip)?;
            }
        }
        // A box that only touches the clip is outside it.
        (!rect.is_empty() || lines.is_empty()).then_some(ShownBox {
            rect,
            is_cut: rect != lines,
        })
    }
}

/// Where a text is shown in the render root's space.
pub(super) struct ShownBox {
    pub(super) rect: Rect,
    /// Whether a paragraph around the text shows only this of its lines.
    is_cut: bool,
}

impl ShownBox {
    /// `at`, or the point of the box nearest to it where the text goes on past the box unseen.
    pub(super) fn nearest(&self, at: Offset<f64>) -> Offset<f64> {
        if !self.is_cut {
            return at;
        }
        // Short of the bottom, which is where the next line may start.
        let bottom = (self.rect.bottom() - 0.01).max(self.rect.top());
        Offset::new(
            at.dx.max(self.rect.left()).min(self.rect.right()),
            at.dy.max(self.rect.top()).min(bottom),
        )
    }
}

fn paragraph_at(owner: &PipelineOwner, id: RenderId) -> Option<&RenderParagraph> {
    owner
        .render_tree()
        .get(id)?
        .as_box()?
        .render_object()
        .downcast_ref::<RenderParagraph>()
}

/// What the content of a selection area shows of its texts.
pub(super) struct ShownContent<'a> {
    owner: &'a PipelineOwner,
    /// The render node of the area's content, once it is mounted.
    content: Option<RenderId>,
    /// Whether the content stands beneath something that leaves its subtree out of semantics, as an
    /// offstage page does. A dialog over the page does not hide it.
    is_excluded: bool,
}

impl<'a> ShownContent<'a> {
    /// The content that publishes its id in `area` while it is mounted.
    pub(super) fn of(owner: &'a PipelineOwner, area: &SubtreeAnchor) -> Self {
        let tree = owner.render_tree();
        let content = area.get().filter(|&id| tree.get(id).is_some());
        let around = std::iter::successors(content, |&at| tree.parent(at));
        let is_excluded = around
            .filter_map(|id| tree.get(id))
            .any(flui_rendering::storage::RenderNode::excludes_semantics_subtree);
        Self {
            owner,
            content,
            is_excluded,
        }
    }

    /// Whether the content shows the paragraph published in `subtree`: nothing between the two
    /// leaves its subtree out of semantics, and each shows the child the text is in, as a paragraph
    /// does not show a widget its ellipsis stands for. A text not in the render tree yet is shown:
    /// it reads after the laid-out ones.
    pub(super) fn shows(&self, subtree: &SubtreeAnchor) -> bool {
        let is_mounted = |id: &RenderId| self.owner.render_tree().get(*id).is_some();
        let (Some(content), Some(text)) = (self.content, subtree.get().filter(is_mounted)) else {
            return true;
        };
        !self.is_excluded && self.owner.presents_to_semantics(text, content)
    }
}

/// Where the laid-out text of the paragraph published in `subtree` ends: its last shown line's end,
/// which a line limit puts before the authored text's end. `None` before its layout.
pub(super) fn shown_end(owner: &PipelineOwner, subtree: &SubtreeAnchor) -> Option<usize> {
    let painter = paragraph_at(owner, subtree.get()?)?.painter();
    if !painter.has_layout() {
        return None;
    }
    painter
        .line_layouts()
        .iter()
        .map(|line| line.runs.last().map_or(line.start, |run| run.range().end))
        .max()
}
