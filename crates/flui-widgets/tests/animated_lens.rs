//! The pane of glass of [`AnimatedBackdropBlur`], moved from one lens to another.

use std::time::Duration;

use flui_animation::curves;
use flui_foundation::geometry::Rect;
use flui_layer::{LensMix, LensTrack, TrackTime};
use flui_objects::RenderAnimatedBackdropBlur;
use flui_painting::paint::{FilterLength, GlassLens};
use flui_painting::styling::Color;
use flui_rendering::layout::Mounted;
use flui_testing::scenario::Tester;
use flui_view::prelude::IntoView;
use flui_widgets::{AnimatedBackdropBlur, ColoredBox, MotionBuilder, SizedBox, Stack};

/// A blur of zero, behind which nothing would be read but for the lens.
fn pane(lens: Option<GlassLens>) -> AnimatedBackdropBlur {
    AnimatedBackdropBlur::new(0.0)
        .lens(lens)
        .duration(Duration::from_millis(400))
        .child(SizedBox::new(40.0, 20.0))
}

fn over(pane: AnimatedBackdropBlur) -> impl IntoView {
    let below = ColoredBox::new(Color::RED).child(SizedBox::new(40.0, 20.0));
    Stack::new((below, pane))
}

fn round(radius: f64) -> GlassLens {
    GlassLens::new(radius).bevel(FilterLength::new(6.0))
}

/// The track that is drawn, the lens it rests at, and the tick the window shows.
fn moving(t: &mut Tester) -> (Option<LensTrack>, Option<LensMix>, Option<TrackTime>) {
    let mut frame = t.frame();
    let mut panes = frame.read_all::<Mounted<RenderAnimatedBackdropBlur>, _>(|node| {
        let node = node.configuration();
        (node.drawn_lens_track().cloned(), node.lens().copied())
    });
    assert_eq!(panes.len(), 1, "one pane is mounted");
    let (_, (track, rest)) = panes.remove(0);
    (track, rest, frame.shown_at())
}

fn radius(lens: &LensMix) -> f64 {
    let bounds = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
    lens.over(bounds).parts().corners.top_left.x
}

/// One frame of the tree states the motion, one after it settled lets go of it, and the raster side
/// draws those between. Sent back midway, the corners go on from where they are, at their speed.
#[test]
fn a_lens_states_its_motion_once() {
    let mut t = Tester::mount(over(pane(Some(round(2.0)))));
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, Some(round(2.0).into())));

    t.replace_root(over(pane(Some(round(10.0)))));
    t.pump_for(Duration::from_millis(200));
    let (track, rest, now) = moving(&mut t);
    let (track, now) = (track.expect("a track draws it"), now.expect("a tick"));
    assert_eq!(rest, Some(round(10.0).into()));
    let made = t.frame().report().pipeline;
    assert_eq!(made.frames_produced, 0, "the raster side moves it");
    let shown = radius(&track.mix_at(now));
    assert!(2.5 < shown && shown < 9.5, "{shown}");

    t.replace_root(over(pane(Some(round(2.0)))));
    t.pump();
    let (back, _, turned) = moving(&mut t);
    let (back, turned) = (back.expect("a track draws it"), turned.expect("a tick"));
    let speed = |track: &LensTrack| {
        let later = turned.saturating_add(Duration::from_millis(2));
        (radius(&track.mix_at(later)) - radius(&track.mix_at(turned))) / 0.002
    };
    let (was, is) = (speed(&track), speed(&back));
    assert!(was > 10.0 && (was - is).abs() < 0.4 * was, "{was}, {is}");
    let (was, is) = (track.mix_at(turned), back.mix_at(turned));
    assert!((radius(&was) - radius(&is)).abs() < 0.3);

    t.pump_for(Duration::from_millis(600));
    t.settle();
    let (track, rest, _) = moving(&mut t);
    assert_eq!((track, rest), (None, Some(round(2.0).into())));
    t.finish();
}

/// A curve the raster side is not told is drawn by the tree; a lens where there was none, and none
/// where there was one, show at once.
#[test]
fn a_lens_moves_by_the_tree_where_no_track_can() {
    let bouncing = |lens| over(pane(lens).curve(curves::BOUNCE_OUT));
    let mut t = Tester::mount(bouncing(Some(round(2.0))));
    t.replace_root(bouncing(Some(round(10.0))));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(100));
    let (track, shown, _) = moving(&mut t);
    assert_eq!(track, None);
    let shown = radius(&shown.expect("a lens"));
    assert!(2.0 < shown && shown < 10.0, "{shown}");
    t.pump_for(Duration::from_millis(600));
    assert_eq!(moving(&mut t).1, Some(round(10.0).into()));

    for lens in [None, Some(round(4.0))] {
        t.replace_root(over(pane(lens)));
        t.pump();
        let (track, shown, _) = moving(&mut t);
        assert_eq!((track, shown), (None, lens.map(LensMix::from)));
    }
    t.finish();
}
