### Added

- `flui-rendering`: `BoxLayoutContext::invalidate_dry_cache` and `BoxLayoutCache::clear_dry` let a box render object's layout drop cached dry-layout and dry-baseline answers on itself and its ancestors when layout updates state read by dry queries.

### Fixed

- `flui-objects`: `RenderWrap` invalidates cached dry-layout and dry-baseline answers when layout updates its overflow-indicator reserve, preventing stale dry answers cached before layout or under earlier constraints from being served.
