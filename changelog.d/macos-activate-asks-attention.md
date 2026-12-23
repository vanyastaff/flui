### Fixed

- `WindowCommand::Activate` on a macOS window of an application that is not in front asks AppKit to bring the application forward, and where the system refuses asks for the user's attention (the Dock icon bounces once) without taking the keyboard, as the command's contract says. It used to order the window front and do neither.
