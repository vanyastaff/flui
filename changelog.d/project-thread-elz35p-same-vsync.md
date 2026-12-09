### Changed

- On iOS and Android, the frame an input asks for while the display link or the choreographer is idle runs in the input's turn instead of waiting for the next vsync, unless a frame started within the display's period (ADR-0426). A touch on an idle screen is shown up to one refresh sooner.
