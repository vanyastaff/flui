### Added

- `WindowHandler::popup` hears what became of a popup its window shows (`PopupEvent`): where the
  window system placed it, or that it took the popup away (`PopupDismissal`). It has no default body,
  as no method of the trait has: a handler that shows no popup leaves it empty (ADR-0536).

### Fixed

- `WindowCommand::Popup` refuses an anchor whose edges are the wrong way round.
