//! The frame overlays a development tool chooses (`overlay.set_debug_overlays`) reach the window
//! the tool addressed, ask for the frame that draws them, and are the tool's to switch off again.

use flui_foundation::DebugOverlays;
use flui_foundation::trail::Trail;
use flui_protocol::error::ErrorObject;
use flui_protocol::method;
use flui_protocol::overlay::DebugOverlaysParams;
use flui_protocol::session::ClientRole;
use flui_view::dev_agent::AgentWindow;

use super::*;

/// A runtime showing a box, and its primary window vended to the agent.
fn shown() -> (UiRuntime, AgentWindow) {
    let ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let window = ui_runtime
        .dev_agent_window(ui_runtime.presentation_id(), &Trail::new())
        .expect("the runtime hosts its primary presentation");
    (ui_runtime, window)
}

/// `flags` (damage, recorded, layer bounds) asked of the window by an observer's call, answered
/// at one drain, and whether serving it asked the primary presentation for a frame.
fn set(
    ui_runtime: &UiRuntime,
    window: &AgentWindow,
    flags: (bool, bool, bool),
) -> (Result<(), ErrorObject>, bool) {
    let mut lease = window.lease(ClientRole::Observer).expect("room");
    let _report = ui_runtime.drain_commands();
    let lease = lease
        .try_take()
        .expect("the drain answers the lease")
        .expect("an observer's lease");
    let id = ui_runtime.presentation_id();
    // What an earlier call left asked for is not this one's.
    let _ = ui_runtime.take_redraw_pending_for_test(id);
    let (damage, recorded, layer_bounds) = flags;
    let mut answer = lease
        .call::<method::OverlaySetDebugOverlays>(DebugOverlaysParams::new(
            window.id(),
            damage,
            recorded,
            layer_bounds,
        ))
        .expect("the inbox has room");
    let _report = ui_runtime.drain_commands();
    let served = answer
        .try_take()
        .expect("the call is answered at the drain")
        .map(|_| ());
    let asked = ui_runtime
        .take_redraw_pending_for_test(id)
        .expect("the runtime hosts its primary presentation");
    (served, asked)
}

/// A call turns on the overlays whose flag is set and asks for the frame that draws them; the
/// same call again changes nothing and asks for none; a call with no flag turns them off.
///
/// Fails if serving the call leaves the window's overlays as they were, or does not ask for a
/// frame, or asks for one when nothing changed.
#[test]
fn a_call_sets_the_windows_overlays_and_asks_for_a_frame() {
    let (ui_runtime, window) = shown();
    assert_eq!(ui_runtime.debug_overlays(), DebugOverlays::NONE);

    let (served, asked) = set(&ui_runtime, &window, (true, false, true));
    served.expect("an observer may annotate");
    assert_eq!(
        ui_runtime.debug_overlays(),
        DebugOverlays::DAMAGE | DebugOverlays::LAYER_BOUNDS,
        "each flag set turns its overlay on and the others stay off"
    );
    assert!(asked, "the overlays are drawn by the next frame");

    let (served, asked) = set(&ui_runtime, &window, (true, false, true));
    served.expect("the same overlays again");
    assert!(!asked, "nothing changed, so no frame is owed");

    let (served, asked) = set(&ui_runtime, &window, (false, false, false));
    served.expect("a call with no flag");
    assert_eq!(ui_runtime.debug_overlays(), DebugOverlays::NONE);
    assert!(asked, "the frame that draws the window without them");
}

/// Changing `DebugOverlays` while `SceneSlot` is lent out to an active frame
/// still records `DebugOverlayDebt::Owed` once a scene has been applied, and a
/// frame settling unshown (`Refused` or while `device_abandoned()`) reverts
/// `DebugOverlayDebt::Submitted` back to `Owed` so the next turn or device
/// recovery republishes cleanly (ADR-0459 §4).
#[test]
fn debug_overlay_debt_survives_lent_scene_and_reverts_on_unshown_settlement() {
    use std::collections::VecDeque;

    use crate::frame_failure::DeviceRecovery;
    use crate::sink::{FrameSink, SubmitVerdict};
    use flui_foundation::{FrameEpoch, ManualClock};
    use flui_layer::ScenePublication;

    struct ScriptedOverlaySink {
        verdicts: VecDeque<SubmitVerdict>,
        overlays: Vec<DebugOverlays>,
        submissions: usize,
    }

    impl FrameSink for ScriptedOverlaySink {
        fn surface_size(&mut self) -> (u32, u32) {
            (40, 40)
        }

        fn set_debug_overlays(&mut self, overlays: DebugOverlays) {
            self.overlays.push(overlays);
        }

        fn submit(&mut self, _epoch: FrameEpoch, _publication: ScenePublication) -> SubmitVerdict {
            self.submissions += 1;
            self.verdicts
                .pop_front()
                .unwrap_or(SubmitVerdict::Presented)
        }
    }

    let mut ui_runtime = UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&SizedBox::new(40.0, 40.0))
        .expect("root attaches");
    let mut clock = ManualClock::new();
    let mut sink = ScriptedOverlaySink {
        verdicts: VecDeque::new(),
        overlays: Vec::new(),
        submissions: 0,
    };

    // Frame 1 applies and shows the initial scene.
    assert!(ui_runtime.pump(&mut clock, &mut sink).presented());
    assert_eq!(sink.submissions, 1);

    // 1. Lend the applied scene and toggle overlays while lent: `has_applied()`
    // must remain true so `owes_debug_overlays()` becomes true.
    {
        let primary = ui_runtime.presentations.primary();
        let _lent = primary.scene.lend().expect("scene free");
        assert!(
            primary.scene.has_applied(),
            "lent applied scene still reports has_applied"
        );
        primary.set_debug_overlays(DebugOverlays::DAMAGE);
        assert!(
            primary.owes_debug_overlays(),
            "setting overlays while scene is lent records DebugOverlayDebt::Owed"
        );
    }

    // 2. Submit under `SubmitVerdict::Refused`: `Submitted` must revert back to
    // `Owed` so the window still owes the overlay republication on its next wake.
    sink.verdicts.push_back(SubmitVerdict::Refused);
    ui_runtime.request_redraw();
    assert!(!ui_runtime.pump(&mut clock, &mut sink).presented());
    assert_eq!(sink.submissions, 2);
    assert!(
        ui_runtime.presentations.primary().owes_debug_overlays(),
        "Refused settlement must revert DebugOverlayDebt::Submitted back to Owed"
    );

    // Next wake with no widget paint (`!painted`) still republishes and settles
    // once shown.
    ui_runtime.request_redraw();
    assert!(ui_runtime.pump(&mut clock, &mut sink).presented());
    assert_eq!(sink.submissions, 3);
    assert_eq!(sink.overlays.last(), Some(&DebugOverlays::DAMAGE));
    assert!(!ui_runtime.presentations.primary().owes_debug_overlays());

    // 3. Toggle to `LAYER_BOUNDS`, simulate an in-flight frame settling unshown
    // after device recovery was abandoned, and verify `Submitted` reverts to
    // `Owed` so recovery presents the overlay change.
    ui_runtime.set_debug_overlays(DebugOverlays::LAYER_BOUNDS);
    let failed_epoch = FrameEpoch::from_raw(99);
    ui_runtime
        .presentations
        .primary()
        .carry_debug_overlays(failed_epoch);
    assert!(
        !ui_runtime.presentations.primary().owes_debug_overlays(),
        "in-flight submission holds DebugOverlayDebt::Submitted"
    );
    ui_runtime.note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts: 3 }));
    ui_runtime
        .presentations
        .primary()
        .debug_overlays_unshown(failed_epoch);
    assert!(
        ui_runtime.presentations.primary().owes_debug_overlays(),
        "unshown settlement while abandoned reverts DebugOverlayDebt back to Owed"
    );

    ui_runtime.note_primary_device_recovery(None);
    assert!(ui_runtime.pump(&mut clock, &mut sink).presented());
    assert_eq!(sink.overlays.last(), Some(&DebugOverlays::LAYER_BOUNDS));
    assert!(!ui_runtime.presentations.primary().owes_debug_overlays());
}
