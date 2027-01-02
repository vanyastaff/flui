//! A node that draws nothing itself is taken for its children: its paint is not called, where it shows
//! and where a clip hides it.
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window over 20 px strips.

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{RenderClipRect, RenderOpacity, RenderPadding, RenderTransform};
use flui_painting::paint::Clip;
use flui_rendering::context::FragmentRecorder;
use flui_rendering::layout::Mounted;
use flui_rendering::protocol::{BoxProtocol, Protocol};
use flui_rendering::testing::box_node;
use flui_rendering::traits::{HitTestOutcome, RenderObject};
use flui_rendering::{RenderResult, TextSource};

use crate::paint_reach::{Stage, Window, strip_at};

/// Lays its child out as a padding of nothing, and has no paint to call.
#[derive(Debug)]
struct Holder(Mounted<RenderPadding>);

impl Inspect for Holder {
    fn kind(&self) -> &'static str {
        "Holder"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderObject<BoxProtocol> for Holder {
    fn perform_layout_raw(
        &mut self,
        ctx: &mut <BoxProtocol as Protocol>::ErasedLayoutContext<'_>,
    ) -> RenderResult<Size> {
        self.0.perform_layout_raw(ctx)
    }

    fn only_holds_children(&self) -> bool {
        true
    }

    fn paint_raw(&self, _: &mut FragmentRecorder, _: TextSource<'_>, _: usize, _: Size) {
        unreachable!("the children are all it shows");
    }

    fn hit_test_raw(
        &self,
        _: Offset,
        _: usize,
        _: Size,
        _: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        HitTestOutcome::miss()
    }
}

/// Two holders around each strip: the three strips in view are drawn, the two below it are measured,
/// and no paint of a holder is asked for, on the first frame and when a strip it holds changes.
#[test]
pub(crate) fn a_node_that_only_holds_children_is_not_asked_to_paint() {
    let holder = || box_node(Holder(Mounted::new(RenderPadding::all(0.0))));
    let mut stage = Stage::mount(Window::new(), |_, strip| {
        holder().child(holder().child(strip))
    });
    let work = |stage: &mut Stage| {
        let before = stage.owner.counters();
        let shown = stage.frame();
        let done = stage.owner.counters().since(before);
        (shown, done.nodes_painted, done.nodes_measured)
    };
    let shown = vec![strip_at(0, 0.0), strip_at(1, 0.0), strip_at(2, 0.0)];
    assert_eq!(work(&mut stage), (shown.clone(), 1 + 3 * 3, 2 * 3));
    assert!(stage.owner.take_paint_panics().panics.is_empty());

    stage.set_rise(4, 5.0);
    assert_eq!(
        work(&mut stage),
        (shown, 1, 3),
        "the strip it hides changed"
    );
    assert!(stage.owner.take_paint_panics().panics.is_empty());
}

/// A configuration holds its children alone where it names no hook that draws, cuts or moves them.
#[test]
pub(crate) fn a_hook_that_changes_the_picture_asks_for_the_paint() {
    fn holds(node: &impl RenderObject<BoxProtocol>) -> bool {
        node.only_holds_children()
    }
    assert!(holds(&Mounted::new(RenderPadding::all(4.0))));
    assert!(!holds(&Mounted::new(RenderOpacity::new(1.0))));
    assert!(!holds(&Mounted::new(RenderClipRect::new(Clip::HardEdge))));
    assert!(!holds(&Mounted::new(RenderTransform::new(
        Matrix4::IDENTITY
    ))));
}
