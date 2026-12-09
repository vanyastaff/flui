//! Every semantics action has a tap class: `Click` and `ShowContextMenu` are what a tap and a
//! long press do and reach the tap regions; every other action reaches none (ADR-0424 §6).

use flui_protocol::semantics::SemanticsAction;

/// Fails if an action joins or leaves the class of a tap: a focus request or a value write
/// that closed a popover elsewhere, or a click that no region heard.
#[test]
fn every_semantics_action_has_a_tap_class() {
    let (activations, others): (Vec<SemanticsAction>, Vec<SemanticsAction>) = SemanticsAction::ALL
        .iter()
        .copied()
        .partition(|action| action.is_activation());
    assert_eq!(
        activations,
        [SemanticsAction::Click, SemanticsAction::ShowContextMenu]
    );
    assert_eq!(
        others,
        [
            SemanticsAction::Focus,
            SemanticsAction::Blur,
            SemanticsAction::Expand,
            SemanticsAction::Collapse,
            SemanticsAction::Increment,
            SemanticsAction::Decrement,
            SemanticsAction::ScrollUp,
            SemanticsAction::ScrollDown,
            SemanticsAction::ScrollLeft,
            SemanticsAction::ScrollRight,
            SemanticsAction::ScrollIntoView,
            SemanticsAction::SetScrollOffset,
            SemanticsAction::SetTextSelection,
            SemanticsAction::ReplaceSelectedText,
            SemanticsAction::SetValue,
            SemanticsAction::SetNumericValue,
            SemanticsAction::ShowTooltip,
            SemanticsAction::HideTooltip,
            SemanticsAction::CustomAction,
        ]
    );
}
