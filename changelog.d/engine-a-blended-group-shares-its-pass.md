### Changed

- **`flui-engine`**: a group under a blend mode the graphics card mixes by itself (`Multiply`, `Screen`, `Plus` and the
  Porter-Duff modes) is drawn in the pass of the page around it, and such groups beside each other share one target
  (ADR-0429, ADR-0527). Each used to end the page's pass and load the window again.
- **`flui-engine`**: a frame of up to 512 passes has a GPU time, in place of 128: a page of separate panes of glass had none.
