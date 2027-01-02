//! A box that clips its children does so exactly while one of them lies outside it: a scene with
//! nothing to cut off holds no clip. Each box is mounted through the widget that builds it, once
//! with a child past its edge and once with one that fits.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{Animation, ConstantAnimation, curves};
use flui_foundation::geometry::{RelativeRect, Size};
use flui_objects::{RenderAnimatedSize, TrackSize};
use flui_painting::BoxFit;
use flui_painting::paint::Clip;
use flui_protocol::audit::AuditRule;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{FRAME, TestError, Tester};
use flui_view::{IntoView, ViewExt};
use flui_widgets::{
    AnimatedSize, FittedBox, Grid, IndexedStack, MotionBuilder, Positioned, PositionedTransition,
    SizedBox, Stack, UnconstrainedBox, Wrap,
};

/// `view` laid out at 100×100.
fn shown(view: impl IntoView) -> Tester {
    Tester::mount(Constrain::tight(Size::new(100.0, 100.0)).child(view))
}

/// Holds a box to one clip while a child lies outside it and to none while it fits.
#[track_caller]
fn clips_at_overflow(overflowing: impl IntoView, fitting: impl IntoView) {
    let mut t = shown(overflowing);
    assert_eq!(t.frame().clip_rects().len(), 1, "a child outside the box");
    // The audit knows some of these boxes, and reports what their clip hides.
    let audited = t.try_audit(&[AuditRule::ContentOverflow]);
    if matches!(audited, Err(TestError::AuditFailed { .. })) {
        t.expect_finding(
            AuditRule::ContentOverflow,
            "the child is outside on purpose",
        );
    }
    t.finish();
    let mut t = shown(fitting);
    assert_eq!(t.frame().clip_rects().len(), 0, "a child that fits");
    t.finish();
}

#[test]
fn a_stack_clips_at_its_overflow() {
    let stack = |left| {
        Stack::new((Positioned::new(SizedBox::new(50.0, 50.0))
            .left(left)
            .top(0.0),))
    };
    clips_at_overflow(stack(70.0), stack(0.0));
}

#[test]
fn an_indexed_stack_clips_at_its_overflow() {
    let stack = |left| {
        IndexedStack::new(vec![
            Positioned::new(SizedBox::new(50.0, 50.0))
                .left(left)
                .top(0.0)
                .boxed(),
        ])
        .index(Some(0))
    };
    clips_at_overflow(stack(70.0), stack(0.0));
}

#[test]
fn a_wrap_clips_at_its_overflow() {
    let wrap = |height| Wrap::new((SizedBox::new(50.0, height),)).clip_behavior(Clip::HardEdge);
    clips_at_overflow(wrap(150.0), wrap(50.0));
}

#[test]
fn a_grid_clips_at_its_overflow() {
    let grid = |width| {
        Grid::new(vec![SizedBox::new(width, 10.0).boxed()]).columns(vec![TrackSize::Fixed(width)])
    };
    clips_at_overflow(grid(150.0), grid(50.0));
}

#[test]
fn a_fitted_box_clips_at_its_overflow() {
    let fitted = |side| {
        FittedBox::new()
            .fit(BoxFit::None)
            .clip(Clip::HardEdge)
            .child(SizedBox::new(side, side))
    };
    clips_at_overflow(fitted(200.0), fitted(50.0));
}

#[test]
fn an_unconstrained_box_clips_at_its_overflow() {
    let unconstrained = |side| {
        UnconstrainedBox::new()
            .clip_behavior(Clip::HardEdge)
            .child(SizedBox::new(side, side))
    };
    clips_at_overflow(unconstrained(200.0), unconstrained(50.0));
}

#[test]
fn a_positioned_transition_clips_at_its_overflow() {
    let transition = |far_inset| {
        let rect: Rc<dyn Animation<RelativeRect>> = Rc::new(ConstantAnimation::new(
            RelativeRect::from_ltrb(0.0, 0.0, far_inset, far_inset),
        ));
        Stack::new((PositionedTransition::new(rect, SizedBox::shrink()),))
    };
    clips_at_overflow(transition(-100.0), transition(0.0));
}

/// An animated size that grows from 20 to 100: before the resize the child fills it, and on the
/// way the 100-pixel child lies outside the size shown.
#[test]
fn an_animated_size_clips_while_it_resizes() {
    let sized = |side: f64| {
        Constrain::loose(Size::new(200.0, 200.0)).child(
            AnimatedSize::new()
                .duration(Duration::from_millis(100))
                .curve(curves::LINEAR)
                .child(SizedBox::new(side, side)),
        )
    };
    let mut t = Tester::mount(sized(20.0));
    assert_eq!(t.frame().clip_rects(), [], "the child fills it");

    t.replace_root(sized(100.0));
    t.pump_for(FRAME * 2);
    let shown = t
        .frame()
        .only::<Mounted<RenderAnimatedSize>>()
        .expect("one animated size")
        .size
        .expect("laid out")
        .width;
    assert!(
        shown > 20.0 && shown < 100.0,
        "the resize is under way, shown at {shown}"
    );
    assert_eq!(t.frame().clip_rects().len(), 1, "the child is cut off");

    let _ = t.settle();
    assert_eq!(t.frame().clip_rects(), [], "the child fits again");
    t.finish();
}
