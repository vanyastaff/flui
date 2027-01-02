//! flui-interaction's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).

#[path = "headless_long_press.rs"]
mod headless_long_press;

#[path = "multi_tap.rs"]
mod multi_tap;

#[path = "interaction_lane.rs"]
mod interaction_lane;

mod deadline_recovery;
mod lane_retirement;

#[path = "client_token.rs"]
mod client_token;

#[path = "text_input_autofill.rs"]
mod text_input_autofill;

#[path = "text_input_retirement.rs"]
mod text_input_retirement;

#[path = "hit_test_transform.rs"]
mod hit_test_transform;

#[path = "focus_retention.rs"]
mod focus_retention;

mod focus_keys;

#[path = "composition_ledger.rs"]
mod composition_ledger;

#[path = "ime_projection.rs"]
mod ime_projection;

#[path = "lock_gate.rs"]
mod lock_gate;

#[path = "text_store_host.rs"]
mod text_store_host;

mod arena_claims;
mod arena_ownership;
mod arena_resolution;
mod blocked_completion;
mod button_delivery;
#[path = "gesture_lifecycle.rs"]
mod gesture_lifecycle;
#[path = "mouse_tracking.rs"]
mod mouse_tracking;
#[path = "multi_pointer_recognizers.rs"]
mod multi_pointer_recognizers;
mod one_euro;
mod pointer_identity;
#[path = "pointer_source.rs"]
mod pointer_source;
#[path = "recognizer_api.rs"]
mod recognizer_api;
mod recognizer_containment;
#[path = "recognizer_lifecycle.rs"]
mod recognizer_lifecycle;
#[path = "velocity_and_resampling.rs"]
mod velocity_and_resampling;

mod binding_services;
mod drag_sessions;
mod focus_model;
mod focus_tree;
mod gesture_observer;
mod haptics;
mod hover_and_resampling;
mod input_sequences;
mod pointer_capture;
mod pointer_targets;
mod replay_determinism;
mod scroll_contact;
mod surface_withdrawal;
mod tap_regions;
mod text_input_owner;
mod touchpad_swipes;
mod w3c_stateful_proptest;
mod written_text;
