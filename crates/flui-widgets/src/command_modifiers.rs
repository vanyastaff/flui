//! Which modifiers of a key event are a command.

use flui_platform::input::keyboard::Modifiers;

/// The ordinary command dimensions, independent of incidental source state.
/// Explicit AltGraph owns Control/Alt aliases; Meta and Shift remain commands.
/// The source flags are unchanged and remain available to raw input handlers.
#[inline]
pub(crate) fn command_modifiers(observed: Modifiers) -> Modifiers {
    let alt_graph = observed.contains(Modifiers::ALT_GRAPH);
    let mut commands = Modifiers::NONE;
    for (modifier, admitted) in [
        (Modifiers::CONTROL, !alt_graph),
        (Modifiers::ALT, !alt_graph),
        (Modifiers::META, true),
        (Modifiers::SHIFT, true),
    ] {
        if admitted && observed.contains(modifier) {
            commands |= modifier;
        }
    }
    commands
}

/// Whether `modifiers` holds any of `Control`, `Alt`, or `Meta` (excluding `Shift`).
#[inline]
pub(crate) fn has_any_command_modifier(modifiers: Modifiers) -> bool {
    modifiers.contains(Modifiers::CONTROL)
        || modifiers.contains(Modifiers::ALT)
        || modifiers.contains(Modifiers::META)
}
