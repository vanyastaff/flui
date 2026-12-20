//! `overlay.set_debug_overlays`'s parameters: three plain flags beside the window, every one
//! written by each call.

#![cfg(feature = "serde")]

use flui_protocol::method::{self, Method as _, MethodEffect};
use flui_protocol::overlay::DebugOverlaysParams;
use flui_protocol::tree::WindowId;
use serde_json::{Value, json};

fn window() -> WindowId {
    WindowId::from_u64(3).expect("a window handle is numbered from 1")
}

#[test]
fn the_flags_travel_by_name_beside_the_window() {
    let params = DebugOverlaysParams::new(window(), true, false, true);
    let wire = serde_json::to_value(params).expect("the parameters serialize");
    let window = serde_json::to_value(window()).expect("a window id serializes");
    assert_eq!(
        wire,
        json!({
            "window": window,
            "damage": true,
            "recorded": false,
            "layer_bounds": true,
        })
    );
    assert_eq!(
        serde_json::from_value::<DebugOverlaysParams>(wire).ok(),
        Some(params)
    );
}

#[test]
fn a_call_that_leaves_a_flag_out_is_refused() {
    let window = serde_json::to_value(window()).expect("a window id serializes");
    let missing: Value = json!({ "window": window, "damage": true, "recorded": true });
    assert!(serde_json::from_value::<DebugOverlaysParams>(missing).is_err());
}

#[test]
fn the_row_only_annotates_so_an_observer_may_call_it() {
    assert_eq!(
        method::OverlaySetDebugOverlays::NAME,
        "overlay.set_debug_overlays"
    );
    assert_eq!(
        <method::OverlaySetDebugOverlays as method::Method>::EFFECT,
        MethodEffect::Annotates
    );
}
