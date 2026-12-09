### Changed

- On iOS and Android, the frame an input asks for while the display link or the choreographer is idle runs in the input's turn instead of waiting for the next vsync (ADR-0426). The vsync source now stops only on a tick that finds no frame asked for. A touch on an idle screen is shown up to one refresh sooner.

### Fixed

- On iOS, an input a handler took no longer runs a second frame inline behind the display link's frame.
