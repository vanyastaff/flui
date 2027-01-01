//! `LaidOut::has_visual_overflow` reads the overflow answer of each box that
//! clips at its overflow, mounted through the widget that builds it: one case
//! where a child lies outside the box and one where it fits, so a box the
//! probe does not read panics and a box read as another answers wrongly.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation, ConstantAnimation, Vsync, curves};
use flui_foundation::RenderId;
use flui_foundation::geometry::RelativeRect;
use flui_objects::TrackSize;
use flui_painting::BoxFit;
use flui_painting::paint::Clip;
use flui_view::ViewExt;
use flui_view::environment::VsyncScope;
use flui_widgets::{
    AnimatedSize, FittedBox, Grid, IndexedStack, MotionBuilder, Positioned, PositionedTransition,
    SizedBox, Stack, UnconstrainedBox, Wrap,
};

use crate::common::{LaidOut, lay_out, lay_out_animated, loose, tight};

/// A box mounted at the root of a 100×100 window, or as its stack's only
/// child: the laid-out tree and the box's id.
fn mounted(laid: LaidOut, nested: bool) -> (LaidOut, RenderId) {
    let root = laid.root();
    let id = if nested { laid.only_child(root) } else { root };
    (laid, id)
}

fn stack(left: f64) -> (LaidOut, RenderId) {
    let view = Stack::new((Positioned::new(SizedBox::new(50.0, 50.0))
        .left(left)
        .top(0.0),));
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

fn indexed_stack(left: f64) -> (LaidOut, RenderId) {
    let view = IndexedStack::new(vec![
        Positioned::new(SizedBox::new(50.0, 50.0))
            .left(left)
            .top(0.0)
            .boxed(),
    ])
    .index(Some(0));
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

fn wrap(height: f64) -> (LaidOut, RenderId) {
    let view = Wrap::new((SizedBox::new(50.0, height),)).clip_behavior(Clip::HardEdge);
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

/// A grid of one column `width` wide holding a box as wide.
fn grid(width: f64) -> (LaidOut, RenderId) {
    let view =
        Grid::new(vec![SizedBox::new(width, 10.0).boxed()]).columns(vec![TrackSize::Fixed(width)]);
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

fn fitted_box(side: f64) -> (LaidOut, RenderId) {
    let view = FittedBox::new()
        .fit(BoxFit::None)
        .clip(Clip::HardEdge)
        .child(SizedBox::new(side, side));
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

fn unconstrained_box(side: f64) -> (LaidOut, RenderId) {
    let view = UnconstrainedBox::new()
        .clip_behavior(Clip::HardEdge)
        .child(SizedBox::new(side, side));
    mounted(lay_out(view, tight(100.0, 100.0)), false)
}

fn positioned_transition(far_inset: f64) -> (LaidOut, RenderId) {
    let rect: Rc<dyn Animation<RelativeRect>> = Rc::new(ConstantAnimation::new(
        RelativeRect::from_ltrb(0.0, 0.0, far_inset, far_inset),
    ));
    let view = Stack::new((PositionedTransition::new(rect, SizedBox::shrink()),));
    mounted(lay_out(view, tight(100.0, 100.0)), true)
}

/// An animated size that grows its child from 20 to 100: before the resize
/// the child fills it, and two frames into the run the 100-pixel child lies
/// outside the size shown.
fn animated_size(mid_resize: bool) -> (LaidOut, RenderId) {
    const RUN: Duration = Duration::from_millis(100);
    const FRAME: Duration = Duration::from_millis(20);
    let vsync = Vsync::new();
    let tree = |side: f64| {
        VsyncScope::new(
            vsync.clone(),
            AnimatedSize::new()
                .duration(RUN)
                .curve(curves::LINEAR)
                .child(SizedBox::new(side, side)),
        )
    };
    let mut laid = lay_out_animated(tree(20.0), loose(200.0), vsync.clone());
    if mid_resize {
        laid.pump_widget(tree(100.0));
        laid.pump_for(FRAME);
        laid.pump_for(FRAME);
        let shown = laid.size(laid.current_root()).width;
        assert!(
            shown > 20.0 && shown < 100.0,
            "precondition: the resize is under way, shown at {shown}"
        );
    }
    let id = laid.current_root();
    (laid, id)
}

#[test]
pub(crate) fn the_overflow_probe_reads_every_box_that_clips_at_its_overflow() {
    type Mount = fn() -> (LaidOut, RenderId);
    let cases: [(&str, Mount, Mount); 8] = [
        ("Stack", || stack(70.0), || stack(0.0)),
        (
            "IndexedStack",
            || indexed_stack(70.0),
            || indexed_stack(0.0),
        ),
        ("Wrap", || wrap(150.0), || wrap(50.0)),
        ("Grid", || grid(150.0), || grid(50.0)),
        ("FittedBox", || fitted_box(200.0), || fitted_box(50.0)),
        (
            "AnimatedSize",
            || animated_size(true),
            || animated_size(false),
        ),
        (
            "UnconstrainedBox",
            || unconstrained_box(200.0),
            || unconstrained_box(50.0),
        ),
        (
            "PositionedTransition",
            || positioned_transition(-100.0),
            || positioned_transition(0.0),
        ),
    ];
    for (name, overflowing, fitting) in cases {
        let (laid, id) = overflowing();
        assert!(
            laid.has_visual_overflow(id),
            "{name}: a child outside the box"
        );
        let (laid, id) = fitting();
        assert!(!laid.has_visual_overflow(id), "{name}: a child that fits");
    }
}
