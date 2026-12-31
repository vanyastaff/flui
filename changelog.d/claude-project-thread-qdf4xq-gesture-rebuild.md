### Fixed

- **`flui-rendering`**: a subtree of thousands of marked nodes that leaves before the frame draws
  them costs their number. 10 000 of them took 56 ms and take 0.2 ms now, built with
  optimizations.
- **`flui-widgets`**: a `GestureDetector` rebuilt with the gestures it has keeps the factories of
  its recognizers: 13 allocations a rebuild with a tap and a drag, where there were 18.
