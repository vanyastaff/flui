//! [`TextFollower`]: a widget that stands by a place in a text.

use flui_foundation::geometry::Offset;
use flui_foundation::{CreationSite, TextDirection};
use flui_layer::{LeaderClip, LeaderPart};
use flui_objects::RenderFollowerLayer;
use flui_painting::AlignmentDirectional;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use super::TextAnchor;
use crate::Directionality;

/// Paints its child by the place a [`TextAnchor`] names, wherever a scroll, a transform or a new
/// line break takes that place.
///
/// It belongs in an [`Overlay`](crate::Overlay) over the text, or beside the text in a
/// [`Stack`](crate::Stack), as a [`Positioned`](crate::Positioned) at the origin: it is laid out
/// there as its child, and what it paints lies where the text is. It moves when the frame is
/// composed, in the frame that moves the text, and nothing is built or laid out for it. The child
/// turns and scales with the text.
///
/// By default its top start corner is at the bottom start corner of the whole place, under the
/// word. While the anchor has no place it is hidden and takes no pointer, and so it is while a clip
/// over the text hides the point it hangs from, unless it [`escapes_clips`](Self::escapes_clips).
///
/// A menu that has to stay on the screen is not a follower, which has no other side to go to: it is
/// a popup, placed by the rectangle a [`TextAnchorObserver`](super::TextAnchorObserver) reports.
///
/// The counterpart of Flutter's `CompositedTransformFollower`, whose leader is a widget an
/// application lays out, and so not a word of a text.
///
/// ```rust
/// use flui_painting::AlignmentDirectional;
/// use flui_widgets::prelude::*;
/// use flui_widgets::{LeaderPart, TextAnchor, TextFollower};
///
/// // A comment marker 4 px past the end of the word, on the side the script goes on to.
/// let word = TextAnchor::new();
/// let _marker = TextFollower::new(&word, SizedBox::new(8.0, 8.0))
///     .part(LeaderPart::End)
///     .leader_point(AlignmentDirectional::CENTER_END)
///     .child_point(AlignmentDirectional::CENTER_START)
///     .offset(4.0, 0.0);
/// ```
#[derive(Clone, Debug)]
pub struct TextFollower {
    anchor: TextAnchor,
    part: LeaderPart,
    leader_point: AlignmentDirectional,
    child_point: AlignmentDirectional,
    /// Towards the end of the line, and down.
    offset: Offset,
    clip: LeaderClip,
    child: Child,
    site: CreationSite,
}

impl TextFollower {
    /// `child` under the place `anchor` names.
    #[must_use]
    #[track_caller]
    pub fn new(anchor: &TextAnchor, child: impl IntoView) -> Self {
        Self {
            anchor: anchor.clone(),
            part: LeaderPart::Whole,
            leader_point: AlignmentDirectional::BOTTOM_START,
            child_point: AlignmentDirectional::TOP_START,
            offset: Offset::ZERO,
            clip: LeaderClip::Hide,
            child: Child::some(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The part of the place the child stands by: the smallest rectangle over all of it (the
    /// default), or the caret at one of its ends, which is on the line where the place starts or
    /// ends though it takes several.
    #[must_use]
    pub fn part(mut self, part: LeaderPart) -> Self {
        self.part = part;
        self
    }

    /// The point of that part the child hangs from, the bottom start by default. At an end of the
    /// place its start and end are those of the script the end stands in, and on the whole place
    /// those of the ambient [`Directionality`](crate::Directionality).
    #[must_use]
    pub fn leader_point(mut self, point: AlignmentDirectional) -> Self {
        self.leader_point = point;
        self
    }

    /// The point of the child that is put there, in the same direction. By default its top start.
    #[must_use]
    pub fn child_point(mut self, point: AlignmentDirectional) -> Self {
        self.child_point = point;
        self
    }

    /// Moves the child by `forward` logical pixels the way the script goes, as
    /// [`leader_point`](Self::leader_point) reads it, and by `down`, in the space of the text.
    #[must_use]
    pub fn offset(mut self, forward: f64, down: f64) -> Self {
        self.offset = Offset::new(forward, down);
        self
    }

    /// Shows the child also while a clip over the text, such as the viewport it is scrolled out of,
    /// hides the point the child hangs from.
    #[must_use]
    pub fn escapes_clips(mut self) -> Self {
        self.clip = LeaderClip::Escape;
        self
    }
}

impl ConfiguredView for TextFollower {
    type Protocol = BoxProtocol;
    type Render = RenderFollowerLayer;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderFollowerLayer>,
    ) -> RenderFollowerLayer {
        // At an end the layer mirrors what is stated for left-to-right text, by the direction of
        // that end.
        let direction = match self.part {
            LeaderPart::Whole => Directionality::of_render_object(ctx),
            _ => TextDirection::Ltr,
        };
        let forward = if direction.is_ltr() {
            self.offset.dx
        } else {
            -self.offset.dx
        };
        RenderFollowerLayer::of_claims(self.anchor.claims.clone())
            .with_show_when_unlinked(false)
            .with_leader_part(self.part)
            .with_leader_anchor(self.leader_point.resolve(direction))
            .with_follower_anchor(self.child_point.resolve(direction))
            .with_offset(Offset::new(forward, self.offset.dy))
            .with_leader_clip(self.clip)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(TextFollower, site = site);
