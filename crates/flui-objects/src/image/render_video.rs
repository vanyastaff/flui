//! [`RenderVideo`]: the picture of a video, which the system shows (ADR-0604 §6).

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Axis, Offset, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::paint::Clip;
use flui_painting::{Alignment, BoxFit};
use flui_rendering::layout::{
    BoxLayout, Hit, Hooks, KidsOf, LayoutContext, Limit, One, Render, RenderConfig, Room,
    SubtreeAnchor,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderResult, RenderUpdateImpact};

/// A render object that gives the picture of a video its place, over a child that stands in for it.
///
/// The box has the size of the picture, brought into its constraints with its proportion kept, and
/// 16 by 9 of the room's width while nobody knows that size. The child fills it. While there is a
/// view to [show](Self::showing) the frame leaves a hole of the picture's own proportion in the
/// box, where [`fit`](Self::new) and the alignment put it, and the child is painted under the hole
/// alone: a frame that cannot show the view shows the child there, and beside the picture there is
/// what lies behind the box.
///
/// The view is a picture and nothing else. A press goes to what lies over it and around it, and a
/// screen reader finds nothing in it: the box is hit as one, and the child speaks for itself only
/// while it is [what the user sees](Self::seen).
#[derive(Debug, RenderConfig)]
pub struct RenderVideo {
    #[affects(by = shown_change)]
    shown: Option<NativeViewId>,
    #[affects(semantics)]
    is_seen: bool,
    #[affects(layout)]
    picture: Option<Size>,
    #[affects(paint)]
    fit: BoxFit,
    #[affects(paint)]
    alignment: Alignment,
    #[affects(none)]
    stands: SubtreeAnchor,
}

/// What a view that comes, or goes, marks.
fn shown_change<T: PartialEq>(shown: &T, next: &T) -> RenderUpdateImpact {
    if shown == next {
        return RenderUpdateImpact::NONE;
    }
    RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
}

impl RenderVideo {
    /// The width of a picture nobody knows the size of, where the room has none either.
    const UNBOUNDED: f64 = 320.0;

    /// The place of a picture that is not there yet, which `fit` and `alignment` put into the box
    /// once it is. It names itself in `stands`, by which the window reads the size its view starts
    /// with.
    #[must_use]
    pub const fn new(stands: SubtreeAnchor, fit: BoxFit, alignment: Alignment) -> Self {
        Self {
            shown: None,
            is_seen: false,
            picture: None,
            fit,
            alignment,
            stands,
        }
    }

    /// The size of the picture as it is to be shown, once it is known.
    #[must_use]
    pub const fn picture(mut self, size: Option<Size>) -> Self {
        self.picture = size;
        self
    }

    /// Shows `view`, which has a picture; the child alone with `None`.
    #[must_use]
    pub const fn showing(mut self, view: Option<NativeViewId>) -> Self {
        self.shown = view;
        self
    }

    /// Whether the frame on the screen shows the view, by the window's word on it.
    #[must_use]
    pub const fn seen(mut self, is_seen: bool) -> Self {
        self.is_seen = is_seen;
        self
    }

    fn own_size(&self, room: Room) -> Size {
        self.picture.unwrap_or_else(|| {
            let width = match room.limit(Axis::Horizontal) {
                Limit::At(width) => width,
                _ => Self::UNBOUNDED,
            };
            Size::new(width, width * 9.0 / 16.0)
        })
    }

    /// Where the whole of the picture lies in a box of `size`, also past its edges.
    fn place(&self, size: Size) -> Rect {
        let whole = Rect::from_origin_size(Offset::ZERO.into(), size);
        let Some(picture) = self.picture else {
            return whole;
        };
        let fitted = self.fit.apply(picture, size);
        let (source, shown) = (fitted.source, fitted.destination);
        if source.width <= 0.0 || source.height <= 0.0 {
            return whole;
        }
        // The part that is shown lies in the picture as the box does in what the picture leaves.
        let own = Size::new(
            picture.width * shown.width / source.width,
            picture.height * shown.height / source.height,
        );
        let at = self.alignment.along_size(size - own);
        Rect::from_origin_size(at.into(), own)
    }
}

impl Inspect for RenderVideo {
    fn kind(&self) -> &'static str {
        "RenderVideo"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("shown", &self.shown.map(NativeViewId::get));
        out.field("is_seen", &self.is_seen);
        out.field("picture", &self.picture);
        out.field("fit", &self.fit);
        out.field("alignment", &self.alignment);
    }
}

impl Render for RenderVideo {
    type Children = One<BoxProtocol>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .identity(|node| Some(&node.stands))
        .paint(|shown, ctx| {
            let Some(view) = shown.node.shown else {
                ctx.paint_child();
                return;
            };
            let whole = Rect::from_origin_size(Offset::ZERO.into(), shown.size);
            let place = shown.node.place(shown.size);
            let Some(cut) = place.intersect(&whole) else {
                return;
            };
            ctx.with_clip_rect(cut, Clip::HardEdge, |ctx| {
                ctx.paint_child();
                ctx.canvas().draw_native_view(view, place);
            });
        })
        .hit(|node| {
            if node.is_seen {
                Hit::ABSORB
            } else {
                Hit::behind_child(HitTestBehavior::Opaque)
            }
        })
        .visits(|shown, _slot| !shown.node.is_seen);
}

impl BoxLayout for RenderVideo {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let size = room.clamp_keeping_ratio(self.own_size(room));
        if let Some(child) = child {
            child.layout(Room::tight(size))?.place(Offset::ZERO);
        }
        Ok(size)
    }
}
