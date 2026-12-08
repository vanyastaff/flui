//! InputCapabilities is built by its builder, never written as a literal.

fn main() {
    use flui_platform::Availability;
    use flui_platform::input::capabilities::InputCapabilities;
    use flui_platform::input::capabilities::PointerKindSet;

    let forged = InputCapabilities {
        pen: Availability::Native,
        precise_scroll: Availability::Native,
        trackpad_gestures: Availability::Native,
        touchpad_hold: Availability::Native,
        touchpad_swipe: Availability::Native,
        system_gesture_exclusion: Availability::Native,
        window_move: Availability::Native,
        window_resize: Availability::Native,
        caption_buttons: Availability::Native,
        outgoing_drag: Availability::Native,
        present: PointerKindSet::PEN,
    };
}
