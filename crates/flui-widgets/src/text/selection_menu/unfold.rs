//! [`ToolbarUnfold`]: shows a toolbar that opened into a taller form by growing it away from the
//! selection, over a layout that is done.

use std::time::Duration;

use flui_animation::{Animation, MotionPolicy, MotionSpec};
use flui_foundation::CreationSite;
use flui_foundation::geometry::{Rect, Size};
use flui_objects::{ClipShape, RenderClip};
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::PaintClip;
use flui_view::prelude::*;
use flui_view::{Child, ConfiguredView, RenderObjectContext, impl_render_view};

use super::placement::{ToolbarPlacementWatch, ToolbarSide};
use flui_view::environment::MediaQuery;

use crate::AnimatedBuilder;
use crate::animated::implicitly_animated::{ImplicitMotion, MotionBuilder};

/// How long a toolbar grows: Flutter's `AnimatedSize` around the Android toolbar
/// (`material/text_selection_toolbar.dart`).
const GROWTH: Duration = Duration::from_millis(140);

/// How far past the toolbar's box the clip leaves alone on the sides that do not move, so that
/// the shadow there is whole while the toolbar grows.
const SHADOW_ROOM: f64 = 64.0;

/// Shows its child whole while it is closed, and grows it from the height of the row to its own
/// once it [opens](Self::new): over 140 ms, away from the selection the toolbar stands beside.
/// A toolbar that stands beside no selection grows down.
///
/// The layout is the child's from the first frame, so FLUI places the open toolbar once, on the
/// side where all of it fits, and nothing moves while it grows. What has not grown yet is not
/// painted, not hit and not told to assistive technology. Closing shows the row at once, for the
/// commands behind it are gone. The first build grows nothing, and under reduced motion or with
/// no `AnimationRegistryScope` above it the toolbar is whole at once.
///
/// A design package puts it around the card of its [`SelectionMenu`](super::SelectionMenu), with
/// the controller of its [`ToolbarItems`](super::ToolbarItems):
///
/// ```rust
/// # use std::rc::Rc;
/// # use flui_widgets::{AnimatedBuilder, SizedBox, ToolbarItemsController, ToolbarPlacementWatch, ToolbarUnfold};
/// # fn card() -> SizedBox { SizedBox::new(100.0, 44.0) }
/// # fn look(controller: &ToolbarItemsController, placement: &ToolbarPlacementWatch) -> AnimatedBuilder {
/// let (open, placement, card) = (controller.clone(), placement.clone(), card());
/// AnimatedBuilder::new(Rc::new(controller.clone()), move || {
///     ToolbarUnfold::new(open.is_expanded(), 44.0, &placement).child(card.clone())
/// })
/// # }
/// ```
#[derive(Clone, StatefulView)]
pub struct ToolbarUnfold {
    open: bool,
    row_height: f64,
    placement: ToolbarPlacementWatch,
    motion: MotionSpec,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl ToolbarUnfold {
    /// A toolbar that is `open` or shows its row, which is `row_height` tall, and that
    /// `placement` puts above the selection or below it. It grows from no height where
    /// `row_height` is negative or not a number.
    #[must_use]
    #[track_caller]
    pub fn new(open: bool, row_height: f64, placement: &ToolbarPlacementWatch) -> Self {
        Self {
            open,
            row_height: row_height.max(0.0),
            placement: placement.clone(),
            motion: MotionSpec::default().duration(GROWTH),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl MotionBuilder for ToolbarUnfold {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for ToolbarUnfold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolbarUnfold")
            .field("open", &self.open)
            .field("row_height", &self.row_height)
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// The state of a [`ToolbarUnfold`]: how much of what the open toolbar adds to its row has
/// grown, from 0 to 1.
#[derive(Debug)]
pub struct ToolbarUnfoldState {
    grown: ImplicitMotion<f64>,
    /// Whether motion is reduced: a run would show the row for a frame before the clock ends it.
    is_motion_reduced: bool,
}

impl StatefulView for ToolbarUnfold {
    type State = ToolbarUnfoldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ToolbarUnfoldState {
            grown: ImplicitMotion::new("ToolbarUnfold", 1.0, 1.0, &self.motion),
            is_motion_reduced: false,
        }
    }
}

impl ToolbarUnfoldState {
    fn read_ambient(&mut self, ctx: &dyn LifecycleContext) {
        self.grown.bind(ctx);
        self.is_motion_reduced = MediaQuery::motion_of(ctx) == Some(MotionPolicy::Reduce);
    }
}

impl ViewState<ToolbarUnfold> for ToolbarUnfoldState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.read_ambient(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.read_ambient(ctx);
    }

    fn did_update_view(&mut self, old_view: &ToolbarUnfold, new_view: &ToolbarUnfold) {
        if new_view.open && !old_view.open && !self.is_motion_reduced {
            // Refused, the toolbar is whole, as the last run left it.
            self.grown.restart_then(0.0, 1.0, &new_view.motion, || {});
        }
    }

    fn build(&self, view: &ToolbarUnfold, _ctx: &dyn BuildContext) -> impl IntoView {
        let grown = self.grown.stream();
        let view = view.clone();
        AnimatedBuilder::new(std::rc::Rc::new(grown.clone()), move || UnfoldClip {
            shape: ToolbarReveal {
                grown: grown.value(),
                row_height: view.row_height,
                placement: view.placement.clone(),
            },
            open: view.open,
            child: view.child.clone(),
        })
    }

    fn dispose(&mut self) {
        self.grown.dispose();
    }
}

/// What shows of a toolbar's box: the row's height beside the selection, and the part `grown`
/// of the rest.
///
/// It reads the side at the cut, since the layout of the frame that opens the toolbar may move
/// it across the selection. The layout that does moves the clip's box too, so it is cut again.
#[derive(Debug, Clone)]
struct ToolbarReveal {
    grown: f64,
    row_height: f64,
    placement: ToolbarPlacementWatch,
}

impl PartialEq for ToolbarReveal {
    fn eq(&self, other: &Self) -> bool {
        self.grown == other.grown
            && self.row_height == other.row_height
            && self.placement.is_same(&other.placement)
    }
}

impl ClipShape for ToolbarReveal {
    const KIND: &'static str = "RenderToolbarUnfold";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        let row = self.row_height.min(size.height);
        let shown = row + (size.height - row) * self.grown;
        let side = self.placement.get().map(|placement| placement.side());
        let (top, bottom) = match side {
            Some(ToolbarSide::Above) => (size.height - shown, size.height + SHADOW_ROOM),
            // A toolbar no selection places grows down from its row.
            Some(ToolbarSide::Below) | None => (-SHADOW_ROOM, shown),
        };
        PaintClip::Rect {
            rect: Rect::from_ltrb(-SHADOW_ROOM, top, size.width + SHADOW_ROOM, bottom),
            behavior,
        }
    }
}

/// The clip of one moment of the growth.
#[derive(Debug, Clone)]
struct UnfoldClip {
    shape: ToolbarReveal,
    open: bool,
    child: Child,
}

impl ConfiguredView for UnfoldClip {
    type Protocol = BoxProtocol;
    type Render = RenderClip<ToolbarReveal>;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderClip<ToolbarReveal>>,
    ) -> RenderClip<ToolbarReveal> {
        // A toolbar at rest has no clip layer, and its shadow no cut.
        let behavior = if self.open && self.shape.grown < 1.0 {
            Clip::HardEdge
        } else {
            Clip::None
        };
        RenderClip::of(self.shape.clone(), behavior)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(UnfoldClip);
