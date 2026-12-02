### Added

- `ScrollListener` hears the scroll views at depth zero below it: its `on_scroll` callback receives a `ScrollNotification` for a scroll's start, each move with its delta, its end and a change of extents, with the scroll view's `ScrollMetrics` and axis direction. Listeners and a `Scrollbar` stacked over one scroll view all follow it, and `ScrollListener::absorb` keeps a scroll view from those above. A notification allocates nothing.

### Removed

- `flui_view::ScrollNotification`, a bubbling notification type nothing sent. Scrolling is heard through `flui_widgets::ScrollListener`.

### Fixed

- A `ScrollController` handed to a mounted scroll view notifies its listeners of the extents its layouts give it. Before, only the controller the scroll view was mounted with did.
