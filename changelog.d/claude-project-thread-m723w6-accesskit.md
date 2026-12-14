### Changed

- AccessKit adapters move to `accesskit_consumer` 0.39.3 (a subtree root stays grafted on an update without tree info), `accesskit_windows` 0.35.3, `accesskit_macos` 0.27.3, `accesskit_unix` 0.24.2 and `accesskit_android` 0.10.0, which is built on jni 0.22: Android applications link one jni release, and TalkBack's window-state announcement calls the SDK through the generated bindings.
