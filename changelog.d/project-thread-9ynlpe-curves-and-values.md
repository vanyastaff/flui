### Fixed

- **`flui-animation`**: a `CurvedAnimation` with a reverse curve stays where it is when a reverse run is
  stopped, or ends, between the bounds. It went over to the forward curve on an unchanged parent value,
  a visible jump.
- **`flui-semantics`**: an empty value no longer stands in the way of a real one. A
  `Semantics::value("")` folded with a part that says `50%` announced nothing.
