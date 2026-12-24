### Changed

- **`TrackCadence::tick_drawn_at`** in place of `tick_at_or_before`: with `seen_at` a cadence says when its
  frame is seen, and the tick drawn before then is the frame's own time (ADR-0439 §3).

### Fixed

- **An `AnimatedSlide` on a spring draws its window once a frame** on X11, macOS, iOS, Android and the web. A frame that
  changed anything beside it drew and presented the scene twice, first for the slide alone. The window asks for its next
  frame as any animation does, in place of a timer that could miss the display's refresh by a hair and wait for the one
  after.
- **A slide moves by whole refreshes beside the frame's other animations**, however close to a refresh a frame's work ends.
- **A slide goes on after a frame that could not be drawn** (a covered window, a busy GPU, a panic in the painter) and in
  a window that was hidden meanwhile. It stood still on its way until something else in the window changed.

- **A press during a slide on those platforms hits what the window shows** when the application was busy meanwhile. It was
  tested against where the slide would have been by then.
