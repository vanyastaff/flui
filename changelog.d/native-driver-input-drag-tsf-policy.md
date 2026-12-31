### Fixed

- **`flui-native`**: X11 pointer decoding now tags each decoded input with its target surface (`None` for device broadcasts) so cross-surface pen `Leave`, swipe `Cancel`, and pinch `Cancel` route to the originating window or popup instead of the current event's surface.
- **`flui-native`**: X11 and Wayland touchpad gesture decoders now cancel an active pinch, swipe, or hold on its prior surface before replacing it on overlapping `Begin` or cross-surface `PinchEnd`, preventing contact leaks and compounded pinch transforms.
- **`flui-native`**: Win32 TSF `ITextStoreACP::GetText` now continues reading cleanly when `acpStart` lands on the low surrogate returned as `pacpNext` by a 1-unit buffer read.
- **`flui-native`**: `DragTransport::conclude_drop` while hovering now clears or invalidates hover state across headless, Android, Windows, and Web backends so retired offers emit no further `Moved`, `Exited`, or `Dropped` events.
- **`flui-driver`**: Composed `type_text` and `press_keys` actions now validate `InputPolicy` upfront before locating or focusing elements.
