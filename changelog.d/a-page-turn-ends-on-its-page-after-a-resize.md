### Added

- **`flui-rendering`**: `ScrollPosition::offset_from_viewport` answers where an offset chosen in a viewport of another length is now, and `ScrollPosition::rest_at_while_collapsed` sets the page a collapsed pager opens on from such an offset, unless a page was asked for since it collapsed. `ScrollPosition::corrected_by_layout` is the sum of the corrections by which layout kept the content in view in place.

### Fixed

- **`flui-widgets`**: a `PageView` whose window is resized while it turns or settles comes to rest on the page it was going to, at the pace it had, where it used to stop between two pages or run back to another one. A pager squeezed to nothing meanwhile opens on that page, and a turn asked for as another is stopped goes on from the page showing. A notch of the wheel after a resize adds to where the last one goes in the window as it is now. An animation to an offset gets there, at the time it ends, also when the content shrinks or rows on the way measure otherwise than they were estimated: a scroll to the start used to come to rest above the first row, and a list that shrank ran past its target. One whose target the content ends short of rests at the end.
