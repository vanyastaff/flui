### Fixed

- A macOS window's accessibility tree ends when VoiceOver and Switch Control both stop, as Windows, Linux, iOS and Android end theirs when nobody listens: `flui-native` observes `NSWorkspace`'s `voiceOverEnabled` and `switchControlEnabled`, ends the tree, and starts it again at the next client's question. A tree an AX client of another kind starts (Accessibility Inspector, an automation tool) still lasts until VoiceOver or Switch Control next stops.
