### Added

- **`flui-painting`, `flui-rendering`**: `draw_within(bounds, draw)` on `CustomPaintContext`, `PaintContext`
  and `Canvas` draws with a bound the painter states. A row out of view takes the bound and does not run
  `draw`, so a list of charts costs its hidden rows neither their points nor their labels. A build with debug
  assertions panics where a shape in a plain colour leaves the bound, or where `draw` starts the canvas anew.
- **`flui-rendering`**: `CustomPaintContext::paint_with` runs a `CustomPainter` on a render object's canvas, in a
  save of its own.
- **`flui-painting`**: `TextPainter::ink_bounds` and `BoxDecoration::ink_bounds` answer how far a text or a
  decoration draws without painting it, and `BlurSigma::reach` how far a blur goes past what it blurs.

### Changed

- **`flui-objects`, `flui-material`**: containers, decorated boxes and table rows whose decoration has no outer
  shadow, no image and no border side wider than the box, plain paragraphs and the linear progress bar are not drawn while a clip hides their row.
- **`flui-rendering`**: a painter's canvas is saved for it when it first uses the canvas, so a painter that
  draws nothing adds no commands.

### Removed

- **`flui-rendering`**: `CustomPaintContext::new`. A render object that delegates to a painter calls
  `CustomPaintContext::paint_with(ctx, painter, settled, language)`.

### Fixed

- **`flui-rendering`**: a render object whose last paint panicked is called again only by a paint. A row that
  scrolled out of view and back no longer reports the same panic each time.
- **`flui-rendering`**: a paint in view that reads back what it drew and then panics is reported.
