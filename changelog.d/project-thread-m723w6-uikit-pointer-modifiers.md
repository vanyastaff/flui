### Fixed

- A click, a scroll, a pinch or a hover on iOS and iPadOS carries the modifiers held on a hardware
  keyboard, as on every other host, so Shift with a mouse wheel scrolls sideways. These events
  reported none.
- Shift turns the axis of a wheel's step only: two fingers that scroll a trackpad straight with
  Shift held keep their direction on every host, where the scroll jumped to the other axis.
