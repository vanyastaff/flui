//! The toolbar a touch shows over a selection, as a field or an area puts it
//! in the overlay beside its handles: laid out in the overlay's space,
//! centred between the selection's two ends over it, or under it, at the
//! depth of the end's handle, while there is no room above, and pinned to
//! the start's leader so it moves with the selection.

use std::any::TypeId;
use std::rc::Rc;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::{TextDirection, ValueKey};
use flui_layer::LayerLink;
use flui_platform::TargetPlatform;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::SingleChildLayoutDelegate;
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::{FrameTiming, PostFrameHandle};
use flui_semantics::HasPopup;
use flui_view::BoxedView;
use flui_view::prelude::*;

use super::SelectionMenu;
use super::host::MenuHost;
use super::placement::{ToolbarPlacementWatch, ToolbarSide};
use crate::interaction::{MenuItem, ShowContextMenuIntent, SingleActivator};
use crate::localization::Directionality;
use crate::overlay::OverlayHandle;
use crate::text::selection_area::handles::LinkFollower;
use crate::{
    AnchoredLayout, CustomSingleChildLayout, NoFit, PlacedPopup, PlacementArea, PlacementMemory,
    PlacementSide, PopupPlacement, Positioned, Semantics, SizedBox,
};

/// How far the toolbar stands off the line it goes over, and off the
/// overlay's edges.
const TOOLBAR_GAP: f64 = 8.0;
/// How far under the line a toolbar flipped below it stands: Flutter's
/// `kToolbarContentDistanceBelow`, a Material handle's 22 px less 2
/// (`material/text_selection_toolbar.dart:95`).
const TOOLBAR_BELOW_GAP: f64 = 20.0;
/// The handle's share of [`TOOLBAR_BELOW_GAP`]: how far the rect the toolbar is
/// placed against reaches under the line.
const HANDLE_ROOM: f64 = TOOLBAR_BELOW_GAP - TOOLBAR_GAP;

/// What a toolbar is placed against, in the overlay's space: `over` (the top
/// middle of the start's line) and `under` (the bottom middle of
/// the end's line), inside a room the overlay's size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToolbarAnchors {
    over: Offset<f64>,
    under: Offset<f64>,
    room: Size<f64>,
}

impl ToolbarAnchors {
    /// The anchors of a selection whose start's line has its middle at
    /// `start` and is `start_height` tall, and whose end's line has its
    /// middle at `end` and is `end_height` tall, all in render-root
    /// coordinates, moved into `overlay`'s space. `None` while the overlay
    /// is not laid out.
    pub(crate) fn in_overlay(
        overlay: &OverlayHandle,
        pipeline: &PipelineCell,
        (start, start_height): (Offset<f64>, f64),
        (end, end_height): (Offset<f64>, f64),
    ) -> Option<Self> {
        let overlay = overlay.render_id()?;
        let points = [
            Offset::new(start.dx, start.dy - start_height / 2.0),
            Offset::new(end.dx, end.dy + end_height / 2.0),
        ];
        pipeline
            .try_with_layout(|owner| {
                let room = owner.box_size(overlay)?;
                let mut moved = points;
                for point in &mut moved {
                    let local =
                        owner.global_to_local(overlay, Point::new(point.dx, point.dy), None)?;
                    *point = Offset::new(local.x, local.y);
                }
                let [over, under] = moved;
                Some(Self { over, under, room })
            })
            .flatten()
    }
}

/// The host's toolbar offering the items it can perform now, placed by
/// `anchors` and pinned to `start`, the leader of the selection's start
/// (the caret while a caret's handle shows), so it moves with the
/// selection (a scroll) and goes while the start is clipped out. Choosing
/// an item, by a touch or by assistive technology, runs `hide` after the
/// frame, once the item has performed. `None` without a look or anything
/// to offer.
pub(crate) fn toolbar(
    host: &MenuHost,
    anchors: ToolbarAnchors,
    start: LayerLink,
    post_frame: Option<PostFrameHandle>,
    hide: Rc<dyn Fn()>,
) -> Option<BoxedView> {
    let look = host.look()?;
    let offered = host.offered();
    if offered.is_empty() {
        return None;
    }
    let chosen: Rc<dyn Fn()> = Rc::new(move || {
        let hide = Rc::clone(&hide);
        if let Some(post_frame) = &post_frame
            && post_frame
                .schedule(move |_timing: &FrameTiming| hide())
                .is_ok()
        {
            // A chosen item need not change the tree, so the frame the
            // menu hides after is asked for.
            let _ = post_frame.schedule_frame();
        }
    });
    let items = offered
        .into_iter()
        .map(|item| item.when_chosen(Rc::clone(&chosen)))
        .collect::<Rc<[MenuItem]>>();
    let ToolbarAnchors { over, under, room } = anchors;
    // The anchor spans the selection's lines and, under the end's line, the
    // handle hanging there, which a toolbar under the selection stands at.
    let anchor = Rect::from_points(
        Point::new(over.dx, over.dy),
        Point::new(under.dx, under.dy + HANDLE_ROOM),
    );
    // The look builds under the owner's reading direction, though the
    // toolbar stands in the overlay.
    let direction = host.direction();
    let bar = Directionality::new(
        direction,
        PlacedToolbar {
            look,
            items,
            anchor,
            direction,
            platform: host.platform(),
        },
    );
    let room = SizedBox::new(room.width, room.height).child(bar);
    let pinned = LinkFollower::pinned(start, Offset::new(-over.dx, -over.dy), room);
    Some(Positioned::new(pinned).left(0.0).top(0.0).boxed())
}

/// Where a toolbar goes in the overlay: over the selection, centred between
/// the x of its two ends, [`TOOLBAR_GAP`] off it, else under it, where it
/// stays until over the selection has room to spare again; then moved
/// sideways and down to stay [`TOOLBAR_GAP`] inside the overlay less the
/// keyboard and the safe area. A toolbar with room on neither side keeps its
/// size on the side with more room and may cover the selection.
fn toolbar_placement() -> PopupPlacement {
    PopupPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(TOOLBAR_GAP)
        .margin(TOOLBAR_GAP)
        .no_fit(NoFit::Overlap)
}

/// The menu's toolbar as its look draws it, built where it stands so the
/// look reads the context above it, and placed against `anchor`, in the
/// overlay's space, inside the room it is given.
#[derive(Clone, StatefulView)]
struct PlacedToolbar {
    look: Rc<dyn SelectionMenu>,
    items: Rc<[MenuItem]>,
    anchor: Rect,
    direction: TextDirection,
    /// The platform the text follows, whose menu key opens the same items.
    platform: TargetPlatform,
}

/// The side the toolbar is on and where it stands against the selection,
/// for as long as it shows.
struct PlacedToolbarState {
    placement: PlacementMemory,
    watch: ToolbarPlacementWatch,
}

impl std::fmt::Debug for PlacedToolbar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacedToolbar")
            .field("items", &self.items.len())
            .field("anchor", &self.anchor)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PlacedToolbarState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacedToolbarState")
            .field("placement", &self.placement)
            .field("watch", &self.watch)
            .finish()
    }
}

impl StatefulView for PlacedToolbar {
    type State = PlacedToolbarState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        PlacedToolbarState {
            placement: PlacementMemory::new(),
            watch: ToolbarPlacementWatch::new(),
        }
    }
}

impl ViewState<PlacedToolbar> for PlacedToolbarState {
    fn build(&self, view: &PlacedToolbar, ctx: &dyn BuildContext) -> impl IntoView {
        let layout = WatchedLayout {
            placed: AnchoredLayout::new(
                toolbar_placement(),
                view.anchor,
                PlacementArea::of(ctx),
                view.direction,
                self.placement.clone(),
            ),
            watch: self.watch.clone(),
        };
        let look = OfferedLook {
            commands: ValueKey::new(
                view.items
                    .iter()
                    .map(|item| (item.label().to_owned(), item.intent_type()))
                    .collect::<Vec<(String, TypeId)>>(),
            ),
            look: view.look.toolbar(&view.items, &self.watch, ctx),
        };
        // The keys stay with the text, so no item takes the focus: the menu key pressed there opens
        // the same items as a popup whose rows do.
        let keys = SingleActivator::aria_list(&ShowContextMenuIntent::default_keys(view.platform));
        let keyed = Semantics::new()
            .container(true)
            .explicit_child_nodes(true)
            .has_popup(HasPopup::Menu)
            .keyboard_shortcut(keys)
            .child(look);
        CustomSingleChildLayout::new(layout).child(keyed)
    }
}

/// The look over the commands it offers. Commands of other labels or intents are
/// another toolbar: a press held on a button ends with the button, so it does not
/// run the command that took its place, whatever look drew it. Two commands of one
/// label and one intent type are one command, as in a rebuilt menu, whatever value
/// their intents hold.
#[derive(Clone, StatelessView)]
struct OfferedLook {
    /// The label and the intent of each command, in order.
    #[view(key)]
    commands: ValueKey<Vec<(String, TypeId)>>,
    look: BoxedView,
}

impl StatelessView for OfferedLook {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.look.clone()
    }
}

/// The toolbar's [`AnchoredLayout`], which also tells the look where it
/// placed the toolbar: the side it chose, and the edge of the selection's line on
/// that side in the toolbar's own coordinates.
#[derive(Debug, Clone)]
struct WatchedLayout {
    placed: AnchoredLayout,
    watch: ToolbarPlacementWatch,
}

impl SingleChildLayoutDelegate for WatchedLayout {
    fn size(&self, constraints: BoxConstraints) -> Size {
        self.placed.size(constraints)
    }

    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        self.placed.constraints_for_child(constraints)
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset<f64> {
        let PlacedPopup { offset, side, .. } = self.placed.place_child(size, child_size);
        let anchor = self.placed.anchor();
        let (side, y) = match side {
            PlacementSide::Below => (ToolbarSide::Below, anchor.bottom() - HANDLE_ROOM),
            // `toolbar_placement` lists only the sides above and below.
            _ => (ToolbarSide::Above, anchor.top()),
        };
        self.watch.set(
            side,
            Offset::new(anchor.center().x - offset.dx, y - offset.dy),
        );
        offset
    }

    fn dry_position_for_child(&self, size: Size, child_size: Size) -> Offset<f64> {
        self.placed.dry_position_for_child(size, child_size)
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| self.placed.should_relayout(&old.placed))
    }
}
