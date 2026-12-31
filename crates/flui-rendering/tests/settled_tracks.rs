//! Who hears that a track came to rest, and how often (ADR-0439 §6).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{Leaf, inspect};
use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, TrackTime};
use flui_objects::RenderRepaintBoundary;
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::testing::{SceneHost, box_node, tree};
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderResult, RenderUpdateImpact};

/// A box that states its track in every scene, at rest too, and paints again when it is told that the
/// track rests.
#[derive(Debug)]
struct Keeps {
    track: ColorTrack,
    told: Rc<Cell<u32>>,
}

impl inspect::Inspect for Keeps {
    fn kind(&self) -> &'static str {
        "Keeps"
    }

    fn inspect(&self, _: &mut inspect::Fields<'_>) {}
}

impl RenderBox for Keeps {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constraints().biggest())
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let whole = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.with_tint(self.track.clone(), |ctx| {
            ctx.canvas().draw_rect(whole, &Paint::fill(Color::WHITE));
        });
    }

    fn track_settled(&mut self, _at: TrackTime) -> RenderUpdateImpact {
        self.told.set(self.told.get() + 1);
        RenderUpdateImpact::PAINT
    }
}

/// A node in view that keeps its settled track is told of it once. The paint its answer asks for states
/// the track again: were it told of that one, the frames would never end.
///
/// Red-check: a node in view all along is told again
/// ```diff
/// src/pipeline/owner/paint/settled_tracks.rs
/// -            if rests && !was_shown() && !hears_later() {
/// +            if rests && !hears_later() {
/// ```
#[test]
fn a_node_that_keeps_its_settled_track_is_told_once() {
    let start = TrackTime::from_nanos(1_000_000_000);
    let whole = Duration::from_millis(100);
    let way = |from, to| {
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, whole, from, to)
            .expect("a track")
            .into()
    };
    let track = ColorTrack::new([way(1.0, 0.0), way(0.0, 0.0), way(0.0, 0.0), way(1.0, 1.0)]);
    let told = Rc::new(Cell::new(0));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let keeps = Keeps {
        track,
        told: Rc::clone(&told),
    };
    let (root, _) = tree::mount(
        &mut owner,
        box_node(Mounted::new(RenderRepaintBoundary)).child(box_node(keeps)),
    );
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(20.0, 20.0))));
    let cell = PipelineCell::new(owner);
    let mut host = SceneHost::new();
    host.run_cell_frame(&cell).expect("the first frame runs");

    let rests = start.saturating_add(whole);
    assert_eq!(cell.with_mut(|owner| owner.settle_tracks(rests)), 1);
    assert_eq!(told.get(), 1);
    for _ in 0..2 {
        host.run_cell_frame(&cell).expect("the frame runs");
        assert_eq!(told.get(), 1, "told of the paint it asked for");
    }
}
