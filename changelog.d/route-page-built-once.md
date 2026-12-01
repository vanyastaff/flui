### Changed

- A route's page builder runs once, not on every frame of its transition nor when a route above
  it is pushed or popped or it goes offstage: those rebuild only the transitions around the page,
  as Flutter's modal route caches its page. The builder runs again when a new `Router` or
  `WidgetsApp` view reaches the navigator, and the page's own element still rebuilds when
  something it depends on changes. A builder that read `primary.value()` directly now reads it
  once; a page that follows the animation wraps the part that moves in an `AnimatedView` or a
  transition widget. The builder's `ctx` now sits below the route's hero and pop scopes.
