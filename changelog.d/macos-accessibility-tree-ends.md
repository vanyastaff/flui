### Fixed

- A macOS window stops building its accessibility tree when neither VoiceOver nor Switch Control runs, as Windows, Linux, iOS and Android already did: `flui-native` observes `NSWorkspace`'s `voiceOverEnabled` and `switchControlEnabled`, ends the tree, and starts it again at the next client's question.
