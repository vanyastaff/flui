### Changed

- **`flui-painting`**: a text asked for its intrinsic widths, its height or its baseline before it is laid out is
  shaped once, for the questions and the layout together. A `Canvas` that records run after run shares up to 63 paints
  between them in place of four, and `Canvas::record_into` takes each buffer of the list it is handed that has more
  room than its own.
- **`flui-painting`**: `DisplayList::append` and `append_isolated` take the list they empty as `&mut DisplayList`, as
  `Vec::append` does, and leave its buffers to record into again. Pass `&mut run` for `run`.
