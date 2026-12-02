### Changed

- A control rebuilt with the same `WidgetStatesController` keeps its hover
  callbacks registered, instead of building and registering them again on
  every rebuild.
