//! The application's time is the interface's only time.

use std::fmt::Write as _;
use std::time::Duration;

use flui_embed::{NextTurn, testing};
use flui_foundation::geometry::Size;
use flui_layer::SceneVersion;
use flui_platform::WindowExtent;
use flui_rendering::testing::DrawList;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use web_time::Instant;

use crate::support::{Application, FRAME, Panel, SCALE, WIDENS, draw, pointer};

/// What a scene draws, in paint order.
fn commands(scene: &SceneVersion) -> String {
    let mut text = String::new();
    for command in &DrawList::of_scene(Some(scene), |_| true) {
        writeln!(text, "{:?}", command.command()).expect("a string takes any text");
    }
    text
}

/// One script of taps, a resize and a frame every 16 ms gives the same scenes through the
/// product's headless host and through an application's own loop.
#[test]
fn managed_and_embedded_runs_draw_the_same_scenes() {
    let mut managed = HeadlessHost::new(HeadlessWindow::new(400, 300));
    managed
        .attach(&flui_widgets::app_root(Panel::default()))
        .expect("the panel is the first root");
    let mut embedded = Application::new(Panel::default());
    let mut scenes = [Vec::new(), Vec::new()];
    for step in 0..40 {
        let time = if step == 0 { Duration::ZERO } else { FRAME };
        embedded.now += time;
        managed.advance(time);
        if matches!(step, 3 | 6) {
            for down in [true, false] {
                let at = embedded.ui.event_time(embedded.now);
                let _ = embedded.ui.input(pointer(down, at));
                managed.dispatch(pointer(down, at));
            }
        }
        if step == 12 {
            embedded
                .ui
                .resize(Size::new(500, 200), SCALE)
                .expect("the size has an area");
            let size = WindowExtent::try_new(Size::new(500.0, 200.0)).expect("a finite size");
            managed.set_logical_size(managed.primary_window(), size);
        }
        let submits = managed.sink().submits();
        let _ = managed.pump(Duration::ZERO);
        if managed.sink().submits() != submits {
            let scene = managed.sink().version().expect("a scene was submitted");
            scenes[0].push((step, commands(scene)));
        }
        if let Some(frame) = embedded.turn().frame {
            scenes[1].push((step, commands(&testing::draw(frame).scene)));
        }
    }
    let [managed, embedded] = scenes;
    assert!(managed.len() > 10, "the panel widened over many frames");
    assert_eq!(embedded, managed);
}

/// An animation asks for turns until it is over, and then for none.
#[test]
fn an_animation_runs_to_its_end_and_the_turns_stop() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    panel.toggle();
    let mut frames = 0;
    let mut passed = Duration::ZERO;
    while let NextTurn::Now = {
        let turn = app.turn_after(FRAME);
        frames += usize::from(turn.frame.is_some());
        turn.frame.into_iter().for_each(draw);
        turn.next
    } {
        passed += FRAME;
        assert!(passed < 2 * WIDENS, "the animation is over by now");
    }
    assert!(passed + FRAME >= WIDENS, "it ran its time: {passed:?}");
    assert!(frames > 10, "a frame a turn: {frames}");
    app.settle();
    assert_eq!(app.turn_after(FRAME).next, NextTurn::WhenWoken);
}

/// Time that does not pass moves nothing, and time that goes back is taken as standing still.
#[test]
fn an_animation_stands_still_while_the_applications_time_does() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.begin_widening(&panel);
    let half_way = app.turn_after(WIDENS / 2).frame.expect("half way");
    let half_way = commands(&testing::draw(half_way).scene);
    for back in [Duration::ZERO, FRAME, WIDENS] {
        let earlier = app.now.checked_sub(back).expect("the clock has run longer");
        let turn = app.ui.turn(earlier);
        assert!(turn.frame.is_none(), "the picture stands: {back:?} back");
    }
    app.now += WIDENS;
    let over = app.ui.turn(app.now).frame.expect("the rest of the way");
    assert_ne!(commands(&testing::draw(over).scene), half_way);
}

/// A long press comes due while the render thread holds both frames.
#[test]
fn a_long_press_comes_due_while_two_frames_are_held() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.pointer(true);
    let NextTurn::At(due) = app.turn().next else {
        panic!("the press is waited for with a time");
    };
    app.begin_widening(&panel);
    let mut held = Vec::new();
    for _ in 0..4 {
        held.extend(app.turn_after(FRAME).frame);
    }
    assert_eq!(held.len(), 2);
    assert!(due > app.now, "in the future");
    app.now = due;
    assert_eq!(panel.long_presses.get(), 0);
    let turn = app.turn();
    assert_eq!(panel.long_presses.get(), 1, "at its time");
    assert!(turn.frame.is_none(), "two are alive");
}

/// A timeline may begin long before the process looked at a clock.
#[test]
fn a_timeline_that_starts_in_the_past_delivers_a_double_tap() {
    let start = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);
    let panel = Panel::default();
    let mut app = Application::starting_at(start, panel.clone());
    app.settle();
    app.tap();
    let turn = app.turn_after(Duration::from_millis(100));
    turn.frame.into_iter().for_each(draw);
    app.tap();
    let turn = app.turn();
    turn.frame.into_iter().for_each(draw);
    assert_eq!(panel.double_taps.get(), 1);
}

/// An event that happened after the last turn is counted from when it happened, not from the turn
/// that follows it.
#[test]
fn a_press_between_turns_is_counted_from_when_it_happened() {
    let panel = Panel::default();
    let mut app = Application::new(panel);
    app.settle();
    let NextTurn::At(from_the_turn) = ({
        app.pointer(true);
        app.turn().next
    }) else {
        panic!("the press is waited for with a time");
    };
    let timeout = from_the_turn - app.now;
    let _ = app.turn_after(2 * timeout);
    app.pointer(false);
    app.settle();
    let pressed = app.now + FRAME / 2;
    let down = pointer(true, app.ui.event_time(pressed));
    let _ = app.ui.input(down);
    assert_eq!(app.turn_after(FRAME).next, NextTurn::At(pressed + timeout));
}

/// A loop that always has a frame on its render thread answers a press as soon as a frame that
/// came before it is drawn.
#[test]
fn a_press_is_heard_while_a_frame_is_always_alive() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.begin_widening(&panel);
    let mut held = app.turn_after(FRAME).frame.expect("the panel widens");
    app.tap();
    assert_eq!(
        panel.presses.get(),
        0,
        "the picture it was aimed at is not drawn"
    );
    for presses in [0, 1] {
        let next = app.turn_after(FRAME).frame.expect("the panel widens");
        assert_eq!(panel.presses.get(), presses);
        draw(std::mem::replace(&mut held, next));
    }
}
