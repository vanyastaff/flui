### Added

- **`flui-protocol`**: `SemanticsAction::is_activation`, `true` for `Click` and `ShowContextMenu`, the actions a tap and a long press stand for.
- **`flui-semantics`**: `SemanticsActionInvocation::render_object`, the render object of the node an action was resolved on.
- **`flui-interaction`**: `TapRegionRegistry::tell_activation`, which tells the live tap regions an accessibility activation as `Down`, `Up` and `Tap` from `TapOrigin::Semantics`.

### Changed

- **`flui-runtime`**: a screen reader's click or context menu, and the development agent's, reaches the window's tap regions before the node's handler runs: a `TapRegion` around the node hears it inside, every other live region outside, and no region stops it. A region's callback that closes the window runs no handler, and a region's panic still lets the handler run and resumes after it.
- **`flui-testing`**: `LaidOut::invoke_semantics_action` and `Harness::invoke_semantics_action` hand the decoded request to the presentation's door, so they tell the tap regions and refuse an action for a closing window as production does.
- Calling `SemanticsActionInvocation::invoke` outside the presentation's door is a disallowed method (`clippy.toml`).
