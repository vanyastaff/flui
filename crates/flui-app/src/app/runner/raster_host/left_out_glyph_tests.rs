//! A window whose image lacks glyphs the next draw of its scene has (ADR-0511 §2): the slot's
//! word for it becomes one frame of the window's, on either placement of the executor.

use std::time::Duration;

use flui_engine::{RasterPlacement, testing::ScriptedSlots};
use flui_layer::DamageRegion;
use flui_widgets::SizedBox;
use web_time::Instant;

use super::RasterSlot;
use super::tests::window_placed;
use crate::app::ui_runtime::UiRuntime;

/// Run the window's frames until none is asked for, a refresh apart and at most `most`; answers
/// how many ran.
fn frames_until_rest(ui_runtime: &mut UiRuntime, slot: &mut RasterSlot, most: usize) -> usize {
    let start = Instant::now();
    let refresh = Duration::from_micros(16_667);
    for ran in 0..most {
        settle(ui_runtime, slot);
        if !ui_runtime.needs_redraw() {
            return ran;
        }
        let _presented = slot.pump(ui_runtime, start + refresh * ran as u32, None);
    }
    most
}

/// Give `ui_runtime` what a raster thread settled of the window's frames; an inline executor
/// settled each in its own frame.
fn settle(ui_runtime: &mut UiRuntime, slot: &mut RasterSlot) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while slot.has_pending() {
        assert!(Instant::now() < deadline, "the raster thread answers");
        std::thread::sleep(Duration::from_millis(1));
        slot.settle(ui_runtime).1.resume();
    }
}

fn full_draws(slots: &ScriptedSlots, from: usize) -> usize {
    let renders = slots.renders();
    assert!(
        (renders[from..].iter()).all(|(_, damage)| matches!(damage, DamageRegion::Full(_))),
        "over the whole window: {renders:?}"
    );
    renders.len() - from
}

/// The frame that left glyphs out is followed by one frame of the scene the window shows, though
/// nothing in the window changed. A second draw that leaves glyphs out as well ends it: the
/// window rests, and its next change asks again.
///
/// Red-check: take the slot's word in no `RasterSlot::settle_picture`, and the window rests with
/// its text cut; ask for the redraw with `mark_primary_needs_full_repaint`, whose frame is a new
/// scene, and the window never rests while each draw leaves glyphs out.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -        let owed = (self.host.try_read(|host| host.take_redraw_owed(address))).unwrap_or(false);
/// +        let owed = (self.host.try_read(|host| host.take_redraw_owed(address))).unwrap_or(false) && false;
/// ```
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            caught.contain(|| ui_runtime.redraw_primary_scene());
/// +            caught.contain(|| ui_runtime.mark_primary_needs_full_repaint());
/// ```
#[test]
fn a_window_whose_frame_left_glyphs_out_draws_its_scene_once_more() {
    for placement in [RasterPlacement::Inline, RasterPlacement::Threaded] {
        for (left_out, follow) in [(1, 1), (2, 1), (0, 0)] {
            let (mut ui_runtime, mut slot, slots) =
                window_placed(&SizedBox::new(10.0, 10.0), placement);
            let what = format!("{placement:?}, {left_out} draws leave glyphs out");
            assert!(frames_until_rest(&mut ui_runtime, &mut slot, 8) < 8);
            assert!(!slots.renders().is_empty(), "{what}: the window drew");

            for change in ["the first change", "the next change"] {
                let before = slots.renders().len();
                slots.leave_glyphs_out(std::iter::repeat_n(true, left_out));
                ui_runtime.mark_primary_needs_full_repaint();
                let ran = frames_until_rest(&mut ui_runtime, &mut slot, 8);
                assert_eq!(ran, 1 + follow, "{what}: {change}, then what it lacked");
                assert_eq!(full_draws(&slots, before + 1), follow, "{what}: {change}");
            }
        }
    }
}
