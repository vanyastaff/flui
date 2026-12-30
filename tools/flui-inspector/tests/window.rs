//! What a test sees of the inspector's window.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui::geometry::Rect;
use flui::painting::DrawOp;
use flui::painting::paint::PaintStyle;
use flui::prelude::Color;
use flui::testing::scenario::find::Quantity;
use flui::testing::scenario::gesture::{Gesture, Keys, Pointer};
use flui::testing::scenario::matcher::Matcher;
use flui::testing::scenario::{Find, Tester, find};
use flui::testing::{LogicalPoint, LogicalRect};
use flui_driver::protocol::input::ActionSequence;

/// Waits, in real time, until `find` is as `matcher` says: the app is a thread of its own, and
/// what it tells takes a moment to come. The window need not settle: while there is no app it asks
/// for one again and again.
pub fn eventually<Q: Quantity>(t: &mut Tester, find: &Find<Q>, matcher: fn() -> Matcher) {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(10) {
        t.pump_for(Duration::from_millis(50));
        if t.try_expect(find, matcher()).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    t.expect(find, matcher());
}

/// A line of the pane at the right, `name: value`, that says `told`.
pub fn line(told: &str) -> Find {
    find::text_containing(told).all().first()
}

/// The boxes that something is filled with inside `room`, one that covers more left out.
pub fn filled(t: &mut Tester, room: LogicalRect) -> Vec<Rect> {
    fills(t, room).into_iter().map(|(rect, _)| rect).collect()
}

/// As [`filled`], each with its colour.
pub fn fills(t: &mut Tester, room: LogicalRect) -> Vec<(Rect, Color)> {
    let commands = t.frame().draw_list();
    commands
        .into_iter()
        .filter_map(|command| {
            // A box with round corners is told by its bounds.
            let (rect, paint) = match command.op {
                DrawOp::Rect { rect, paint } => (rect, paint),
                DrawOp::RRect { rrect, ref paint } => {
                    (command.payload(rrect).bounding_rect(), Arc::clone(paint))
                }
                _ => return None,
            };
            let is_filled = paint.style == PaintStyle::Fill && paint.color.opacity() > 0.0;
            is_filled.then(|| (command.transform.transform_rect(&rect), paint.color))
        })
        .filter(|(rect, _)| {
            rect.left() >= room.x - 0.5
                && rect.right() <= room.x + room.width + 0.5
                && rect.top() >= room.y - 0.5
                && rect.bottom() <= room.y + room.height + 0.5
                && rect.height() * rect.width() < room.height * room.width * 1.01
        })
        .collect()
}

/// A tap at `at`, and `key` pressed before a frame shows what came of it.
pub fn tap_and_press(at: LogicalPoint, key: &str) -> ActionSequence {
    // A tick for each: the finger comes, goes down and goes up, and the key is pressed in the last.
    let tap = Pointer::touch(at).down().up();
    let keys = Keys::new().hold(Duration::ZERO).hold(Duration::ZERO);
    let keys = keys.down(key).up(key);
    Gesture::new().pointer(tap).keys(keys).build()
}
