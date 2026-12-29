### Added

- **`flui-embed`**: a crate for an application that has a loop of its own (a game engine, a CAD viewport, a video player).
  `EmbeddedUi::turn(now)` brings an interface to the application's time and answers a frame, if the picture changed, and when to
  call again. `EmbeddedFrame` is `Send`, and one dropped undrawn is offered again. It draws nothing yet: the painter
  follows
  ([ADR-0554](/docs/adr/ADR-0554-an-application-that-runs-its-own-loop-turns-an-interface-and-draws-it-on-its-own-device.md)).
- **`flui-foundation`**: `ManualClock::starting_at`, a clock whose time begins at a given instant.
- **`flui-runtime`**: `UiRuntime::turn_due` answers which turn a host's loop has to run now, from the list it sleeps by.

### Fixed

- **`flui-runtime`**: an animation of a window whose sink holds as many frames as it may no longer counts as work of the next
  turn: `UiRuntime::unsettled` lists it as waiting for the sink.
