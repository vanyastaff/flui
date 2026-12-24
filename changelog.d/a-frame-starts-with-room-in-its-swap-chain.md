### Added

- **`flui-platform`**: `SurfaceTarget::swap_chain_notify` tells a window's host of each swap chain (`NewSwapChain`) and of a surface left with none, and `DisplayConnection::waits_for_room` says that the host waits for the chain's room itself.

### Changed

- **`flui-native`**: on Windows and X11 a window waits for its swap chain before its frame starts, not in the middle of it, so an animating window no longer holds the thread that takes input until the next refresh. A frame shows input about one refresh newer, and several animating windows no longer share one frame rate.

### Fixed

- **`flui-native`**: a hidden X11 window that animates no longer holds the application's other windows and its input for up to a second a frame.
- **`flui-native`**: an X11 window reports when its frames were shown also where the server completes its first two presents in the other order, as Xvfb and a VNC server may.
