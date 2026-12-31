### Added

- **`flui-platform`**, **`flui-sdk`**: `RuntimeCachesCapability` hands a widget the caches its package keeps once for one UI runtime,
  which gives them back as the system runs short of memory
  ([ADR-0633](/docs/adr/ADR-0633-a-package-keeps-its-caches-in-the-ui-runtime-and-the-maps-of-one-share-their-tiles.md)).

### Changed

- **`flui-map`**: the views of an application that show the same tiles load and keep them once. A page with a map that is opened again
  shows it at once, and a map gives back the tiles it does not show as the system runs short of memory.
