### Fixed

- **`flui-widgets`**: `CarouselItemScope::listenable` also notifies after a frame whose layout
  changed an item's mask or progress, so content that reads them in build, such as
  `flui-material`'s `CarouselView` cards, no longer keeps the mask of the frame before the
  carousel came to rest.
- **`flui-interaction`**: a focus node's listeners hear a change of its `can_request_focus` that
  an ancestor's `set_descendants_are_focusable` or a scope's `set_can_request_focus` makes, so a
  `Focus` widget under a route a popup covers no longer keeps announcing itself as focusable.

### Added

- **`flui-objects`**: `CarouselItemFrames::on_change` installs a hook the sliver calls after a
  layout that changed the record.
