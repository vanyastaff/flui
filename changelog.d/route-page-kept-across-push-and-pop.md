### Changed

- A route keeps the page its builder made when a route above it is pushed or popped, or when it
  goes offstage: only its transitions are built again, as Flutter's modal route keeps its cached
  page. The page builder runs again when a new `Router` or `WidgetsApp` view reaches the navigator,
  and the page's own element still rebuilds when something it depends on changes.
