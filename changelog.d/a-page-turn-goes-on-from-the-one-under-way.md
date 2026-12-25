### Changed

- **`flui-widgets`**: `PageController::jump_to_page`, `animate_to_page`, `next_page` and `previous_page` return
  `Result<(), MutatedDuringBuild>`, as `ScrollController::jump_to` and `animate_to` do: a turn asked for
  while the pager's runtime builds was dropped in silence.

### Fixed

- **`flui-widgets`**: a page turn asked for while another is under way goes on from the page that one goes to, so two steps turn two
  pages: `next_page`, `previous_page`, `PageIntent`, and a tap or an assistive step on `PageIndicator`, which now
  answers whether it turned. `PageIntent` is still offered by the page showing: a turn off the first or the last page can be turned
  back by it once the next page shows.
- **`flui-runtime`**: `element.scroll_until_visible` turns the wheel that uncovers an element where the scroll view it means to move
  takes it, not a list in the way, and moves the scroll view with room for the most of the step.
