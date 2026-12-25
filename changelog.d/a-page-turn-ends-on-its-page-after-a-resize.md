### Added

- **`flui-rendering`**: `ScrollPosition::offset_from_viewport` answers where an offset chosen in a viewport of another length is now, and `ScrollPosition::rest_at_while_collapsed` sets the page a collapsed pager opens on from such an offset, unless a page was asked for since it collapsed.

### Fixed

- **`flui-widgets`**: a `PageView` whose window is resized while it turns or settles comes to rest on the page it was going to, at the pace it had, where it used to stop between two pages or run back to another one. A pager squeezed to nothing meanwhile opens on that page, and a turn asked for as another is stopped goes on from the page showing. A notch of the wheel after a resize adds to where the last one goes in the window as it is now. A list whose content shrinks under an animation waits at its new end and comes to rest on the target, where it used to run past it; one whose target the new content ends short of rests at the end.
