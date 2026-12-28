//! Motion the painter draws from the scene (motion tracks), which no build and no paint moves: each
//! frame shows it at the time of its turn.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_embed::{EmbeddedFrame, NextTurn, testing};
use flui_interaction::events::{PointerEvent, PointerKind, make_down_event, make_up_event};
use flui_layer::{ScenePublication, SceneVersionId};
use flui_objects::TranslationFraction;
use flui_painting::styling::Color;
use flui_platform::PlatformInput;
use flui_view::prelude::*;
use flui_view::{LifecycleContext, RebuildHandle, RebuildReason};
use flui_widgets::{
    AnimatedSlide, ColoredBox, Listener, MotionBuilder as _, Positioned, SizedBox, Stack,
};

use flui_foundation::geometry::Offset;

use crate::support::{Application, FRAME, WIDENS, draw};

/// A box 100 pixels wide in the corner that slides to the right by its own width, over
/// [`WIDENS`], and counts the presses it heard.
#[derive(Clone, Default, StatefulView)]
struct Slider {
    away: Rc<Cell<bool>>,
    presses: Rc<Cell<u32>>,
    builds: Rc<Cell<u32>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct SliderState;

impl Slider {
    fn slide(&self) {
        self.away.set(!self.away.get());
        let rebuild = self.rebuild.borrow().clone().expect("the slider is built");
        rebuild.schedule(RebuildReason::StateChange);
    }
}

impl StatefulView for Slider {
    type State = SliderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> SliderState {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        SliderState
    }
}

impl ViewState<Slider> for SliderState {
    fn build(&self, view: &Slider, _: &dyn BuildContext) -> impl IntoView {
        view.builds.set(view.builds.get() + 1);
        let presses = Rc::clone(&view.presses);
        let across = if view.away.get() { 1.0 } else { 0.0 };
        Stack::new((Positioned::new(
            AnimatedSlide::new(TranslationFraction::new(across, 0.0))
                .duration(WIDENS)
                .child(
                    Listener::new()
                        .on_pointer_down(move |_, _| presses.set(presses.get() + 1))
                        .child(
                            SizedBox::new(100.0, 100.0)
                                .child(ColoredBox::new(Color::RED).child(SizedBox::shrink())),
                        ),
                ),
        )
        .left(0.0)
        .top(0.0),))
    }
}

/// An interface whose slider is under way, and the frame that shows it leave.
fn sliding() -> (Application, Slider, ScenePublication) {
    let slider = Slider::default();
    let mut app = Application::new(slider.clone());
    app.settle();
    slider.slide();
    let frame = app.turn().frame.expect("the slider leaves");
    (app, slider, testing::draw(frame))
}

fn id(publication: &ScenePublication) -> SceneVersionId {
    publication.scene.id()
}

/// The time the frame of `publication` shows its tracks at, since the interface was made.
fn shown_at(publication: &ScenePublication) -> Duration {
    let cadence = publication.cadence.expect("a frame states its time");
    Duration::from_nanos(cadence.anchor().as_nanos())
}

/// Presses at `x` pixels from the left, and lets go.
fn tap(app: &mut Application, x: f64) {
    let time = app.ui.event_time(app.now);
    for make in [make_down_event, make_up_event] {
        let mut event = make(Offset::new(x, 50.0), PointerKind::Touch).expect("a position");
        match &mut event {
            PointerEvent::Down(press) => press.sample.time = time,
            PointerEvent::Up(release) => release.sample.time = time,
            _ => unreachable!("a press or a release was made"),
        }
        let _ = app.ui.input(PlatformInput::Pointer(event));
    }
}

/// Each turn has a frame of the same scene at the turn's time until one shows the tracks at rest;
/// then the scene is drawn once more without them, and the loop sleeps.
#[test]
fn a_track_runs_to_rest_and_the_turns_stop() {
    let (mut app, slider, first) = sliding();
    let builds = slider.builds.get();
    let rests = first
        .scene
        .tracks_settle_at()
        .expect("the slide is a track of the scene");
    let mut frames = 0;
    let last = loop {
        let turn = app.turn_after(FRAME);
        let frame = turn.frame.expect("the slide is on its way");
        assert_ne!(turn.next, NextTurn::At(app.now), "no instant to wait for");
        let publication = testing::draw(frame);
        assert_eq!(id(&publication), id(&first), "nothing is painted");
        frames += 1;
        if shown_at(&publication) >= Duration::from_nanos(rests.as_nanos()) {
            break publication;
        }
        assert_eq!(turn.next, NextTurn::Now, "frame {frames}");
    };
    let expected = WIDENS.as_nanos().div_ceil(FRAME.as_nanos());
    assert_eq!(frames, expected, "one frame for each turn");
    assert!(app.take_wakes() > 0);
    let turn = app.turn_after(FRAME);
    let rested = testing::draw(turn.frame.expect("the scene without the track"));
    assert_ne!(id(&rested), id(&last));
    assert_eq!(rested.scene.tracks_settle_at(), None);
    for _ in 0..3 {
        let turn = app.turn_after(FRAME);
        assert!(turn.frame.is_none(), "the slider rests");
        assert_eq!(turn.next, NextTurn::WhenWoken);
    }
    assert_eq!(slider.builds.get(), builds, "nor is anything built");
}

/// The frame that shows the tracks at rest is the last there is for them, so one that is dropped is
/// offered again, and one that is held is waited for without a turn.
#[test]
fn a_dropped_last_frame_of_a_track_is_drawn_again_at_rest() {
    let (mut app, _slider, first) = sliding();
    for dropped in 0..3 {
        let turn = app.turn_after(WIDENS);
        let frame: EmbeddedFrame = turn.frame.expect("offered again");
        assert_eq!(
            turn.next,
            NextTurn::WhenWoken,
            "{dropped}: it is counted on"
        );
        assert!(app.turn_after(FRAME).frame.is_none(), "while it is alive");
        drop(frame);
    }
    let frame = app.turn_after(FRAME).frame.expect("offered again");
    let publication = testing::draw(frame);
    assert_eq!(id(&publication), id(&first), "the scene with its track");
    app.settle();
}

/// A press meets the slider where the last frame that was drawn shows it, however late it comes,
/// and one made while a frame is being drawn meets what that one shows.
#[test]
fn a_press_meets_what_was_drawn_last() {
    let (mut app, slider, _) = sliding();
    // At its start the slider covers 0 to 100, at its end 100 to 200.
    app.now += WIDENS;
    tap(&mut app, 50.0);
    let held = app.turn().frame.expect("the frame at rest");
    assert_eq!(slider.presses.get(), 1, "it was last seen where it started");
    tap(&mut app, 150.0);
    assert_eq!(slider.presses.get(), 1, "the frame it is on is not drawn");
    draw(held);
    let _ = app.turn();
    assert_eq!(slider.presses.get(), 2);
}

/// A slider that is not shown moves nothing, and shows where it should be once it is shown again.
#[test]
fn a_hidden_interface_moves_no_track() {
    let (mut app, _slider, _) = sliding();
    app.ui.set_visible(false);
    let turn = app.turn_after(FRAME);
    assert!(turn.frame.is_none());
    assert_eq!(turn.next, NextTurn::WhenWoken);
    app.ui.set_visible(true);
    let publication = testing::draw(app.turn_after(FRAME).frame.expect("shown again"));
    let since_made = app.ui.event_time(app.now).as_nanos();
    assert_eq!(shown_at(&publication), Duration::from_nanos(since_made));
}

/// A track stands still while the application's time does: a turn at the time already drawn has no
/// frame, and the slide goes on with the time.
#[test]
fn stopped_time_draws_a_track_once() {
    let (mut app, _slider, _) = sliding();
    app.turn_after(FRAME).frame.into_iter().for_each(draw);
    for _ in 0..3 {
        let turn = app.turn();
        assert!(turn.frame.is_none(), "nothing moved");
        assert_eq!(turn.next, NextTurn::Now, "the slide is not over");
    }
    assert!(app.turn_after(FRAME).frame.is_some());
}
