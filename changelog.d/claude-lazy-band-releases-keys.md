### Fixed

- A `GlobalKey` item that scrolls out of one lazy list's band while the same
  key scrolls into another's in one frame no longer reports a duplicate in
  `flui-view`, scrolling either way. Neither does one that the first list
  kept in place earlier in that frame. A lazy host that evicts an item now
  drops what the frame recorded for that item under the host.
