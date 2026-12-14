### Changed

- `TextPainter` layouts in `flui-painting` broken again at a new width from a paragraph the shape cache still holds copy its shaping and break the copy into lines instead of shaping its spans again, so a window resize shapes none of its kept labels.
