### Changed

- **`flui-widgets`**: a `Text` that shows what it showed before is not built again when its parent
  builds, and neither is its paragraph. `Text` is `PartialEq`: a span tree compares span by span, and
  so is the `LinkedText` that `Text::on_link` answers, its handler by instance. Filtering 3000 keyed rows of text builds half the elements it did
  and allocates 42% less.
