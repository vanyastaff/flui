### Changed

- **`flui-engine`**: on a software adapter (lavapipe, WARP) a window's warm-up builds the registered programs and what
  a plain first frame draws with, and no longer every pipeline a frame could ask for. The rest took seconds of the
  cores that draw the frames and about 1 GB of memory; a frame now builds the ones it draws with (ADR-0513 §4).
