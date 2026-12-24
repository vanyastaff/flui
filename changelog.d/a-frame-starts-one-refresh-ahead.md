### Changed

- `flui-native`: an animated or scrolled window on Windows and X11 shows input one refresh newer wherever its
  frames fit one: a frame starts once the display took the one before, instead of while that one still waits in
  the swap chain. A window whose frames take longer keeps one waiting there, as before, and the host finds out
  which it is. A long frame that comes less than once in some 140 shows the frame before it for one refresh more,
  where the waiting one hid it. `FrameLatency::Balanced` therefore means at most two frames in flight, one where
  that is enough; `Low` stays one (ADR-0508).
