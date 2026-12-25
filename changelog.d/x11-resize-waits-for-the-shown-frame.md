### Fixed

- A window resized by its edge on X11 answers the window manager once the frame at the new size is on the
  screen, where the GPU driver presents through the Present extension. It answered as the frame was handed to
  the driver, up to a few refreshes earlier, so mutter and KWin could draw the new size around content of the
  old one at each step of the drag.
- xfwm4 waits for that answer. The window also told it that a frame had begun, which xfwm4 took for the answer,
  so it resized faster than the window repainted.
