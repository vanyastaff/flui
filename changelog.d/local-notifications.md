### Added

- `flui::services::system` gains `Notifications` on Windows, Linux and the Web: a title, a body and buttons, posted and withdrawn by a `NotificationId`. A notification and each button name a link of the application, so a press opens it through the `Router` as any deep link, and starts the application if it ended (on Windows and from a Flatpak). `ScriptedSystem::notifications` shows, presses and withdraws them in a test. An application declares a URL scheme to use it, and on Linux keeps one instance (the `single-instance` feature).
- `ProviderContext::app_links` hands a capability's provider the application's own links, or why none would reach it; `ProviderContext::app_name` is its name, and `OwnerPlatform::answers_the_desktop` says whether a desktop's call by that name comes to this process.
- `flui build` puts a bus service into a Flatpak of an application that declares a URL scheme or a file type, so the desktop can start it.
