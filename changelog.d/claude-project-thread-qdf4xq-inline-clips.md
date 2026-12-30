### Changed

- `flui-layer`: `Layer::ClipRRect` and `Layer::ClipSuperellipse` hold their layer, not an `Arc` of it. The clip of a
  card, a pill or a chip (four round corners of one radius) asks the heap for nothing, so a frame that paints clipped
  cards again allocates less: a wheel scroll of a table by 15%, a hover by 9%.
