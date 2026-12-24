### Added

- `flui::services::system` gains `Secrets`: a token, a password or a key the system keeps encrypted for the application, read, written and removed by a `SecretName` checked as it compiles. It uses the Keychain on macOS and iOS, the Android Keystore, Windows' data protection and the Secret Service on Linux; the Web answers `Unsupported`. A `SecretBytes` is overwritten when it drops and never printed. `ScriptedSystem::secrets` scripts it in a test.
