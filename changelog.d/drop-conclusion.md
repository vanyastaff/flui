### Changed

- **`flui-platform`**: `DragTransport::conclude_drop` takes a `DropConclusion`: whether the drop's
  target has the data it asked for.
- **`flui-interaction`**: a drag released in its own window, or a cut pasted, whose receiver asked for
  data it did not get ends `DragOutcome::Cancelled`, and `DragAndDrop::paste` returns `None` for it.

### Fixed

- **`flui-interaction`**, **`flui-native`**: a drop whose target went without the data (the source
  timed out or refused, the payload was past its limit, the request was dropped) is told to its
  source as failed on Windows, X11 and Wayland, and to FLUI's own drag on Android. A source told that
  a move was done deletes its own copy, so such a drop lost the data. On the Web a drop that failed
  before its event returned is told the same, except to a source outside the page in Chromium, which
  hears what the last `dragover` answered.
- **`flui-native`**: on the Web a drag that carries files permits a copy or a link and no move: a page
  reads a file only after its source was told how the drop ended.
- **`flui-runtime`**: closing the last window ends a drop its receiver was still taking, and a drag that
  leaves or drops over a window that takes no input ends there, instead of leaving the source waiting
  and the receiver hovered.
