### Changed

- `ListView::new` and `ListView::builder` in `flui-widgets` now panic where
  they're called when the extent isn't finite and positive. Before, the
  panic came at the list's first build, from inside the framework, and
  `ListView::new` didn't document it at all.
