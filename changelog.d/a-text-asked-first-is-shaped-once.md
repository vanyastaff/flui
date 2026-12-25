### Added

- **`flui-painting`**: `DisplayList::refill` moves what another list recorded into this one, in buffers of its size,
  and leaves that list its own to record into again; `DisplayList::take_room` takes the larger buffers of an emptied
  list, and `DisplayList::shrink_to` gives back what an empty one has past a number of commands.

### Changed

- **`flui-painting`**: a text asked for its intrinsic widths, its height or its baseline before it is laid out is
  shaped once, for the questions and the layout together. A `Canvas` that records run after run shares up to 63 paints
  between them in place of four, and `Canvas::record_into` takes each buffer of the list it is handed that has more
  room than its own.
- **`flui-painting`**: `DisplayList::append` and `append_isolated` take the list they empty as `&mut DisplayList`, as
  `Vec::append` does, and leave its buffers to record into again. Pass `&mut run` for `run`.
