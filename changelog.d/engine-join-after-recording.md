### Fixed

- **`flui-engine`**: a display list that faults after it opened and closed a layer is left out
  alone, as before runs were joined. The runs recorded before it could already be joined when it
  was taken back, and replay then read past the images or paths of its segment and lost the frame.
