### Fixed

- flui-native: every macOS and iOS clipboard of a process runs its pasteboard work on one shared background thread. Each clipboard had its own thread, and two of them writing one `NSPasteboard` at once crashed inside AppKit.
