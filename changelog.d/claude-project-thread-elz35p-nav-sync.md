### Changed

- A frame of an application with a `Router` no longer runs `Routable::to_path` for every page on the stack, nor allocates to compare the locations with those its window was told. `to_path` runs again when the stack changes.
- `UrlOwner::stack` answers `Option<Rc<[RoutePath]>>`, bottom to top, `None` for an owner that publishes no locations.

### Removed

- `UrlOwner::location`: the current location is the last one of `UrlOwner::stack`.
