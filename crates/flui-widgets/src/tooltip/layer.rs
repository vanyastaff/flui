//! The tip in the overlay: placed beside its view, moved with it, and kept while the pointer is
//! on it.

use std::rc::Weak;

use flui_foundation::geometry::{Offset, Rect, Size};
use flui_interaction::pointer::{HitTestBehavior, TapPhase};
use flui_view::BoxedView;
use flui_view::prelude::*;

use super::tip::Tip;
use crate::interaction::over_popups::OverPopups;
use crate::localization::Directionality;
use crate::text::selection_area::handles::LinkFollower;
use crate::{
    AnchoredLayout, CustomSingleChildLayout, ExcludeSemantics, MouseRegion, NoFit, PlacementArea,
    PlacementMemory, PlacementSide, PopupPlacement, Positioned, SizedBox, TapRegion,
};

/// How far the tip stands off its view and off the edges of the overlay.
const GAP: f64 = 8.0;

/// Where the view was in the overlay as its tip opened, and the size of the overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TipPlacement {
    pub(super) view: Rect,
    pub(super) room: Size,
}

/// The layer of `tip`, nothing once its view is gone.
pub(super) fn shown(tip: &Weak<Tip>, placement: TipPlacement, ctx: &dyn BuildContext) -> BoxedView {
    let Some(live) = tip.upgrade() else {
        return SizedBox::shrink().boxed();
    };
    let direction = live.tip_text.borrow().direction;
    let TipPlacement { view, room } = placement;
    let layout = AnchoredLayout::new(
        PopupPlacement::new(PlacementSide::Below)
            .fallback(PlacementSide::Above)
            .gap(GAP)
            .margin(GAP)
            .no_fit(NoFit::Overlap),
        view,
        PlacementArea::of(ctx),
        direction,
        PlacementMemory::new(),
    );
    let (comes, goes, pressed) = (Weak::clone(tip), Weak::clone(tip), Weak::clone(tip));
    let reads = move |tip: &Weak<Tip>, is_over: bool| {
        if let Some(tip) = tip.upgrade() {
            tip.because(|reasons| reasons.reading = is_over);
        }
    };
    // The view says the same words to assistive technology.
    let content = ExcludeSemantics::new().child(TipContent(Weak::clone(tip)));
    let content = MouseRegion::new()
        .behavior(HitTestBehavior::Opaque)
        .on_enter(move |_ctx, _pointer, _at| reads(&comes, true))
        .on_exit(move |_ctx, _pointer, _at| reads(&goes, false))
        .child(content);
    // A press anywhere is the user going on with something else.
    let content = TapRegion::new(content).on_event(move |_ctx, event, _side| {
        if event.phase == TapPhase::Down
            && let Some(tip) = pressed.upgrade()
        {
            tip.dismiss();
        }
    });
    let page = SizedBox::new(room.width, room.height).child(Directionality::new(
        direction,
        CustomSingleChildLayout::new(layout).child(content),
    ));
    let pinned = LinkFollower::pinned(live.link, Offset::new(-view.left(), -view.top()), page);
    Positioned::new(OverPopups::new(pinned))
        .left(0.0)
        .top(0.0)
        .boxed()
}

/// The look of the tip, built where it stands so that it reads the context there.
#[derive(Clone, StatelessView)]
struct TipContent(Weak<Tip>);

impl StatelessView for TipContent {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        match self.0.upgrade() {
            Some(tip) => tip.content(ctx),
            None => SizedBox::shrink().boxed(),
        }
    }
}
