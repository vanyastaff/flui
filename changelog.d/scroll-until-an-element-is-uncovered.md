### Fixed

- **`flui-runtime`**: `element.scroll_until_visible` brings an element it finds under a pinned header or a
  floating bar out from under it where the scroll view has room to, so a tap on the element it answers
  with is not refused as covered ([#4280](https://github.com/vanyastaff/flui/issues/4280)). An element
  something else lies over, a dialog over the whole list, is answered where it is, with no scroll over the
  dialog. Without a `direction` it goes every way that brings out more of the target: sideways in a
  horizontal scroll view, up in a reversed one, and back from the middle of a list once it has looked at
  the rest, where it went down alone. It passes over a scroll view with nothing more to show, makes no step
  where all of the target shows, and steps by what the scroll view it turns shows, where a list smaller
  than the target ran past rows it never looked at. Once nothing more of the target comes out it turns
  nothing around it, where it scrolled the page on. A direction the call names is tried where nothing in
  the target says that it scrolls, up to the step that moves nothing in it. While the target is out of
  sight or a dialog lies over it, it waits and answers `not_actionable`, where it scrolled what was there.
- **`flui-protocol`, `flui-runtime`**: each step of `element.scroll_until_visible` (`gestures::scroll`) is a
  wheel gesture of its own, begun and ended. A window kept the wheel to the scroll view that took the first
  step for up to 1.5 s, so a row that scrolled no further kept the next steps from the page around it. The
  act's trail no longer says that input still waits.
