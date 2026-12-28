//! What a frame does when it is drawn, dropped or held, and what the application hears of it.

use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use flui_embed::NextTurn;
use flui_foundation::geometry::Size;

use crate::support::{Application, FRAME, Panel, SCALE, WIDENS, draw};

/// Dropping a frame wakes the application, whose turn offers it again; drawing it ends it.
#[test]
fn a_dropped_frame_wakes_a_loop_that_sleeps_and_is_offered_again() {
    let mut app = Application::new(Panel::default());
    let turn = app.turn();
    let frame = turn.frame.expect("the first turn has the whole interface");
    assert_eq!(turn.next, NextTurn::WhenWoken, "the frame is counted on");
    app.take_wakes();
    thread::spawn(move || drop(frame))
        .join()
        .expect("the render thread drops the frame");
    assert_eq!(app.take_wakes(), 1, "the drop wakes");
    let turn = app.turn();
    draw(turn.frame.expect("the picture is offered again"));
    let turn = app.turn();
    assert!(turn.frame.is_none(), "what was drawn is not offered again");
    assert_eq!(turn.next, NextTurn::WhenWoken);
}

/// Frames the application chose not to draw are no failures: each turn offers the next at once.
#[test]
fn two_hundred_dropped_frames_leave_no_backoff() {
    let mut app = Application::new(Panel::default());
    for dropped in 0..200 {
        let turn = app.turn();
        assert!(turn.frame.is_some(), "offered after {dropped} drops");
    }
}

/// While two frames are alive no third is made, and a drawn one makes room.
#[test]
fn a_third_frame_waits_for_one_of_two_to_end() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.begin_widening(&panel);
    let first = app.turn_after(FRAME).frame.expect("the panel widens");
    let turn = app.turn_after(FRAME);
    let _second = turn.frame.expect("a second may be alive");
    assert_eq!(
        turn.next,
        NextTurn::WhenWoken,
        "a loop does not spin on them"
    );
    let turn = app.turn_after(FRAME);
    assert!(turn.frame.is_none(), "two are alive");
    assert_eq!(turn.next, NextTurn::WhenWoken);
    app.take_wakes();
    draw(first);
    assert_eq!(app.take_wakes(), 1, "a drawn frame wakes too");
    assert!(app.turn_after(FRAME).frame.is_some());
}

/// An interface that is not shown offers no frame and asks for no turn, whatever is dropped.
#[test]
fn a_hidden_interface_offers_nothing_until_it_is_shown() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    let frame = app.turn().frame.expect("the first frame");
    app.ui.set_visible(false);
    drop(frame);
    for _ in 0..3 {
        let turn = app.turn_after(FRAME);
        assert!(turn.frame.is_none());
        assert_eq!(turn.next, NextTurn::WhenWoken);
    }
    panel.toggle();
    assert!(app.turn_after(FRAME).frame.is_none(), "nor for a change");
    app.ui.set_visible(true);
    assert!(app.turn_after(FRAME).frame.is_some(), "shown again");
}

/// A new size is laid out by the next turn, and its frame says which size it is.
#[test]
fn a_resized_interface_has_a_frame_of_the_new_size() {
    let mut app = Application::new(Panel::default());
    app.settle();
    let size = Size::new(640, 480);
    app.ui.resize(size, SCALE).expect("the size has an area");
    let frame = app.turn().frame.expect("a new size is a new picture");
    assert_eq!(frame.size(), size);
    draw(frame);
    app.settle();
    app.ui.resize(size, SCALE).expect("the same size");
    assert!(app.turn().frame.is_none(), "the size it has is no change");
    assert!(app.ui.resize(Size::new(0, 480), SCALE).is_err());
    assert!(app.turn().frame.is_none(), "a size it refused is none");
}

/// A frame that outlives its interface ends without waking anybody.
#[test]
fn a_frame_that_outlives_its_interface_wakes_nobody() {
    let mut app = Application::new(Panel::default());
    let frame = app.turn().frame.expect("the first frame");
    let woken = std::sync::Arc::clone(&app.woken);
    drop(app);
    woken.store(0, Ordering::SeqCst);
    drop(frame);
    assert_eq!(woken.load(Ordering::SeqCst), 0);
}

/// What the interface asks for inside a turn is counted by the turn's answer, so it wakes nobody;
/// what it asks for outside one wakes.
#[test]
fn a_turn_wakes_nobody_and_a_change_between_turns_does() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.take_wakes();
    let frame = app.turn().frame;
    assert_eq!(app.take_wakes(), 0, "the turn answered it");
    frame.into_iter().for_each(draw);
    app.settle();
    panel.toggle();
    assert!(
        app.take_wakes() > 0,
        "a loop that sleeps hears of the change"
    );
    for _ in 0..3 {
        app.turn_after(Duration::from_millis(5))
            .frame
            .into_iter()
            .for_each(|frame| {
                draw(frame);
                assert_eq!(app.woken.load(Ordering::SeqCst), 1, "of the frame alone");
            });
        app.take_wakes();
    }
}

/// Two render threads may end in any order: the newer picture stays, and the older frame's end is
/// no news.
#[test]
fn frames_drawn_out_of_order_leave_the_newer_picture() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.begin_widening(&panel);
    let older = app.turn_after(FRAME).frame.expect("the panel widens");
    let newer = app.turn_after(FRAME).frame.expect("the panel widens");
    draw(newer);
    drop(older);
    assert!(
        app.turn_after(FRAME).frame.is_some(),
        "both places are free"
    );
}

/// The newer of two frames dropped leaves the older its answer: once that one is drawn, only what
/// the dropped one held is offered again.
#[test]
fn the_newer_of_two_dropped_leaves_the_older_its_answer() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    app.settle();
    app.begin_widening(&panel);
    let older = app.turn_after(FRAME).frame.expect("the panel widens");
    let newer = app.turn_after(WIDENS).frame.expect("the panel is wide");
    drop(newer);
    app.pointer(true);
    draw(older);
    let turn = app.turn();
    assert_eq!(panel.presses.get(), 0, "the older one shows another tree");
    draw(turn.frame.expect("the dropped picture is offered again"));
    app.settle();
    assert_eq!(panel.presses.get(), 1);
}

/// The interface's own code may hold a frame and let go of it inside a turn, where nothing wakes
/// the loop: the turn answers it.
#[test]
fn a_frame_dropped_inside_a_turn_is_answered_by_that_turn() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    let frame = app.turn().frame.expect("the first frame");
    panel.in_a_build.replace(Some(Box::new(|| drop(frame))));
    panel.rebuild();
    let turn = app.turn();
    assert!(panel.in_a_build.borrow().is_none(), "the panel was built");
    assert_eq!(turn.next, NextTurn::Now);
}

/// A turn that unwinds answered nothing, so the loop is woken for the next one, which goes on.
#[test]
fn a_turn_that_unwinds_asks_for_the_next() {
    let panel = Panel::default();
    let mut app = Application::new(panel.clone());
    let frame = app.turn().frame.expect("the first frame");
    app.pointer(true);
    draw(frame);
    panel
        .in_a_press
        .replace(Some(Box::new(|| panic!("the press fails"))));
    app.take_wakes();
    let turn = flui_foundation::panic::catch(|| drop(app.turn()));
    assert!(turn.is_err(), "the turn delivered the press");
    assert_eq!(app.take_wakes(), 1);
    panel.rebuild();
    app.settle();
}
