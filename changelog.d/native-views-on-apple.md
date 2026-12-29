### Added

- `NativeView` holds a view of AppKit's or UIKit's on macOS and iOS: it lies under FLUI's surface, moves in the same step as the frame that moves it, takes the presses nothing of FLUI's lies over, and takes the keyboard and gives it back. A source gets an `NSView` or a `UIView` to put its own into. On iOS it is turned with the page as well.

### Changed

- macOS: a material (`WindowCommand::SetMaterial`, `set_backdrop`) comes under the window's content instead of around it, so changing it ends no composition and takes the keyboard from nobody.
- A screen reader finds what is in a `NativeView` only while the view's node is in the published semantics, so not under the barrier of a dialog or in `ExcludeSemantics`.

### Fixed

- iOS: the keys of a hardware keyboard reach FLUI while no text field has the focus.
- iOS: a tap on a text field that has the focus brings the keyboard back after the user put it away.
