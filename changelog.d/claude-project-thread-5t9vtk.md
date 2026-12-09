### Fixed

- **`flui-widgets`**: `CarouselItemScope::listenable` also notifies after a frame whose layout
  changed an item's mask or progress, so content that reads them in build, such as
  `flui-material`'s `CarouselView` cards, no longer keeps the mask of the frame before the
  carousel came to rest.

### Added

- **`flui-objects`**: `CarouselItemFrames::on_change` installs a hook the sliver calls after a
  layout that changed the record.
