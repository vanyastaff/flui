### Fixed

- **`flui-widgets`**: `CarouselItemScope::listenable` also notifies after a frame whose layout
  changed an item's mask or progress, so content that reads them in build, such as
  `flui-material`'s `CarouselView` cards, no longer keeps the mask of the frame before the
  carousel came to rest.
- **`flui-interaction`**: a focus node's listeners hear a change of its `can_request_focus` that
  an ancestor's `set_descendants_are_focusable`, a scope's `set_can_request_focus` or a move under
  another parent makes, so a `Focus` widget or an `EditableText` under a route a popup covers no
  longer keeps announcing itself as focusable. A listener that panics during such a change no
  longer keeps a pending first focus from landing or a reparented attachment from following
  its node.

### Added

- **`flui-objects`**: `CarouselItemFrames::listen` subscribes to the layouts that change the
  record; its listeners run once the layout is complete.
