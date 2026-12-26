### Fixed

- **`flui-interaction`**: a one-finger drag along a list inside an `InteractiveViewer`, or inside
  another `ScaleGestureRecognizer` that pans with one contact, scrolls the list also when the finger
  goes at an angle. The viewer crossed its slop first and took the drag.
